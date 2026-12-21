use crate::eigen::{lobpcg, spare_of, unit_peak};
use crate::multigrid::{Multigrid, PcgScratch, pcg_with_scratch};
use crate::numerics::{dot, expansion_sum, grow_expansion, max_nonfinite, two_sum, worse_rhs_pair};
use crate::system::System;
use crate::{MAX_ITER, MODAL_ITER};
use ink_core::{V3, v3};
use rayon::prelude::*;

use super::SolveError;
use super::assemble::{Mesh, Model};
use super::loads::RhsExact;
use super::rigid::Rigid;
use super::study::Study;

pub(super) struct Rhs {
    pub(super) f: Vec<f64>,
    pub(super) f_held: Vec<f64>,
    pub(super) f_loads: Vec<f64>,
}

pub(super) struct Modes {
    pub(super) modes_out: Vec<(f64, [f64; 6])>,
    pub(super) rigid_modes: usize,
    pub(super) mass_kg: f64,
    pub(super) modal_u: Option<Vec<f64>>,
    pub(super) mode_shapes: Vec<Vec<f64>>,
    pub(super) modal_iters: usize,
    pub(super) modal_ok: bool,
}

pub(super) struct Run {
    pub(super) x: Vec<f64>,
    pub(super) iters: usize,
    pub(super) res: f64,
    pub(super) history: Vec<(f64, f64)>,
    pub(super) breaks: Vec<f64>,
    pub(super) peak_time: Option<f64>,
    pub(super) peak: Option<(f64, f64, V3)>,
    pub(super) time_levels: Vec<(usize, f64, f64)>,
}

impl Run {
    pub(super) fn new(ndofs: usize) -> Self {
        Run { x: vec![0.0; ndofs], iters: 0, res: 0.0, history: Vec::new(), breaks: Vec::new(), peak_time: None, peak: None, time_levels: Vec::new() }
    }
}

/// The lowest modes of K x = w^2 M x, mass-orthogonal to the free rigid motions.
pub(super) fn modal(model: &Model, sys: &System, mg: &Multigrid, rigid: &Rigid, warm: Option<&crate::Solution>) -> Result<Modes, SolveError> {
    let Study { s, ndof, .. } = *model.st;
    let Mesh { nn, ref final_pos, .. } = *model.mesh;
    if s.modes == 0 {
        return Ok(Modes { modes_out: Vec::new(), rigid_modes: 0, mass_kg: 0.0, modal_u: None, mode_shapes: Vec::new(), modal_iters: 0, modal_ok: true });
    }
    let rho = s.density.as_ref().ok_or("modal analysis needs (density ...) in (elastic ...)")?;
    // Lumped mass in tonnes (consistent with N, mm, s).
    let parts: Vec<([f64; 8], f64)> = sys.cells.par_iter().map(|c| model.sample_cell(c, None, Some(rho))).collect();
    let share = model.held_share(&sys.cells);
    let (mut m, mut mdiag) = (vec![0.0; nn], vec![0.0; sys.ndofs]);
    for (ci, (c, (nodal, _))) in sys.cells.iter().zip(&parts).enumerate() {
        let held = share.get(&ci);
        for k in 0..8 {
            m[c.nodes[k] as usize] += nodal[k] * 1e-12;
            for d in 0..ndof {
                mdiag[c.nodes[k] as usize * ndof + d] += nodal[k] * 1e-12 * (1.0 - held.map_or(0.0, |h| h[k][d]));
            }
        }
    }
    sys.fold(&mut m, 1);
    sys.fold(&mut mdiag, ndof);
    let total_mass: f64 = m.iter().sum();
    let mass_kg = total_mass * 1e3;
    // No mass floor: it makes nearly empty cells ring low as their void stiffness vanishes. Massless
    // directions are excluded by the Ritz mass Gram matrix.
    mdiag.iter_mut().for_each(|m| *m = m.max(0.0));
    if total_mass <= 0.0 || !mdiag.iter().any(|&m| m > 0.0) {
        return Err("modal analysis needs positive mass on degrees of freedom left free by the supports".into());
    }
    let hanging = |i: usize| !sys.hang_of.is_empty() && sys.hang_of[i / ndof] != u32::MAX;
    let mdot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).zip(&mdiag).map(|((x, y), m)| x * y * m).sum() };
    let mut free: Vec<Vec<f64>> = Vec::new();
    for g in &rigid.holds {
        let mut y: Vec<f64> = g.iter().enumerate().map(|(i, v)| if hanging(i) { 0.0 } else { *v }).collect();
        let own = mdot(&y, &y);
        // Twice, for what rounding leaves of the earlier ones.
        for _ in 0..2 {
            for q in &free {
                let c = mdot(&y, q);
                y.iter_mut().zip(q).for_each(|(y, q)| *y -= c * q);
            }
        }
        let left = mdot(&y, &y);
        if left > 1e-10 * own {
            let k = 1.0 / left.sqrt();
            free.push(y.iter().map(|v| v * k).collect());
        }
    }
    let rigid_modes = free.len();
    // Hanging dofs are no unknowns, though the coarsest grid's factor holds them at 1.
    let mut scratch2 = mg.scratch::<2>(sys);
    let mut scratch1 = mg.scratch::<1>(sys);
    let mut precond = |r: &[Vec<f64>], spare: &mut Vec<Vec<f64>>| {
        let mut z = mg.vcycle_each_with(sys, r, spare, &mut scratch2, &mut scratch1);
        if !sys.hang_of.is_empty() {
            z.iter_mut().flatten().enumerate().filter(|(i, _)| hanging(*i % sys.ndofs)).for_each(|(_, v)| *v = 0.0);
        }
        z
    };
    // Without `rigid`'s rest-holding terms (kept in the preconditioner, which they make SPD): they would
    // stiffen every mode not orthogonal to them in their own weighting.
    let holding = &sys.lowrank[rigid.support_terms..];
    // Each product written whole over a vector from `spare`.
    let mut products = |vs: &[Vec<f64>], spare: &mut Vec<Vec<f64>>| -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
        let mut ks = Vec::with_capacity(vs.len());
        for chunk in vs.chunks(2) {
            match chunk {
                [v0, v1] => {
                    let (mut o0, mut o1) = (spare_of(spare, sys.ndofs), spare_of(spare, sys.ndofs));
                    sys.applies([v0.as_slice(), v1.as_slice()], [&mut o0, &mut o1]);
                    ks.push(o0);
                    ks.push(o1);
                }
                _ => {
                    let mut o0 = spare_of(spare, sys.ndofs);
                    sys.apply(&chunk[0], &mut o0);
                    ks.push(o0);
                }
            }
        }
        for (v, o) in vs.iter().zip(&mut ks) {
            for (w, h) in holding {
                let c = w * dot(h, v);
                o.par_iter_mut().zip(h).for_each(|(o, h)| *o -= c * h);
            }
        }
        let ms = vs
            .iter()
            .map(|v| {
                let mut o = spare_of(spare, sys.ndofs);
                o.par_iter_mut().zip(v).zip(&mdiag).for_each(|((o, x), m)| *o = x * m);
                o
            })
            .collect();
        (ks, ms)
    };
    // Residual in the dual stiffness norm (via the multigrid correction) over the mode's energy, which
    // for a unit-mass Ritz vector is its eigenvalue.
    let error = |lambda: f64, r: &[f64], z: &[f64], _: &[f64]| {
        let relative = dot(r, z) / lambda;
        if lambda > 0.0 && relative.is_finite() && relative >= 0.0 { relative.sqrt() / 1e-4 } else { f64::INFINITY }
    };
    // Warm-start from a coarser/finer grid's converged mode shapes when available.
    let warm_start: Vec<Vec<f64>> = match warm {
        Some(prev) if prev.physics.ndof() == ndof && prev.mode_shapes.len() == s.modes && prev.report.modes.len() == s.modes => prev
            .mode_shapes
            .iter()
            .map(|shape| {
                let mut v = vec![0.0; sys.ndofs];
                prev.interpolate_field_into(shape, final_pos, &mut v);
                if !sys.hang_of.is_empty() {
                    for (n, &h) in sys.hang_of.iter().enumerate() {
                        if h != u32::MAX {
                            for d in 0..ndof {
                                v[n * ndof + d] = 0.0;
                            }
                        }
                    }
                }
                v
            })
            .collect(),
        _ => Vec::new(),
    };
    // Start from mass-proportional body forces: equal nodal forces let near-massless slivers dominate.
    let (vals, vecs, iters_used, modal_converged) = lobpcg(sys.ndofs, &mut products, &mut precond, (s.modes, s.modes), &error, MODAL_ITER, &free, Some(&mdiag), &warm_start);
    let modal_ok = modal_converged && vals.len() == s.modes;
    // Effective mass fractions along translations x y z, then rotations about the centre of mass.
    let com: V3 = std::array::from_fn(|k| m.iter().zip(final_pos).map(|(m, p)| m * p[k]).sum::<f64>() / total_mass);
    let rigid: Vec<Vec<f64>> = (0..6)
        .map(|r| {
            let mut v = vec![0.0; sys.ndofs];
            for n in 0..nn {
                let q: V3 = std::array::from_fn(|k| final_pos[n][k] - com[k]);
                let e: V3 = std::array::from_fn(|k| (k == r % 3) as u8 as f64);
                let w = if r < 3 { e } else { v3::cross(e, q) };
                for d in 0..3 {
                    v[n * ndof + d] = w[d];
                }
            }
            v
        })
        .collect();
    let rmr: Vec<f64> = rigid.iter().map(|r| mdot(r, r)).collect();
    let modes_out = vals
        .iter()
        .zip(&vecs)
        .map(|(lam, x)| {
            let xmx = mdot(x, x);
            let frac: [f64; 6] = std::array::from_fn(|r| {
                let g = mdot(x, &rigid[r]);
                g * g / xmx / rmr[r].max(1e-300)
            });
            (lam.max(0.0).sqrt() / (2.0 * std::f64::consts::PI), frac)
        })
        .collect();
    let mode_shapes: Vec<Vec<f64>> = vecs
        .into_iter()
        .map(|mut x| {
            sys.expand(&mut x, ndof);
            unit_peak(x, nn)
        })
        .collect();
    let modal_u = mode_shapes.first().cloned();
    Ok(Modes { modes_out, rigid_modes, mass_kg, modal_u, mode_shapes, modal_iters: iters_used, modal_ok })
}

/// Held values lifted onto held dofs. Solving from them measures the residual against the solution's
/// forces, not the penalty RHS beta A v (~PENALTY times larger).
pub(super) fn lift(model: &Model, sys: &System) -> Vec<Option<f64>> {
    let Study { s, ndof, .. } = *model.st;
    let (clamps, clamp_cells) = (&model.holds.clamps, &model.mesh.clamp_cells);
    let (mut num, mut den) = (vec![0.0; sys.ndofs], vec![0.0; sys.ndofs]);
    for &(cell, k) in clamp_cells.iter().filter(|c| s.fixes[clamps[c.1].fix].film.is_none() && clamps[c.1].t.kh.iter().any(|&v| v != 0.0)) {
        let (cl, nodes) = (&clamps[k], sys.cells[cell].nodes);
        for i in 0..8 {
            let row: f64 = cl.t.mass[i * 8..i * 8 + 8].iter().sum();
            for d in (0..ndof).filter(|&d| s.fixes[cl.fix].dofs[d]) {
                num[nodes[i] as usize * ndof + d] += cl.t.lift[i * ndof + d];
                den[nodes[i] as usize * ndof + d] += row;
            }
        }
    }
    num.iter().zip(&den).map(|(n, d)| (*d > 0.0).then(|| n / d)).collect()
}

pub(super) struct LiftedStats {
    /// The RHS PCG solves with moved supports lifted, `f - K * lift`, on every row (held rows
    /// too: PCG solves them), and its source tags: the loads' own, with the supports' tag `1`
    /// merged only where their lifted term stands above its own rounding (tag `0` on a nonzero
    /// row: rounding alone); both empty when no support moves.
    pub(super) rhs: Vec<f64>,
    pub(super) rhs_source: Vec<u16>,
    /// Each row's scale of the supports' lifted term, `|f_held| + |K| |lift|`, whose rounding
    /// rides on that row whatever survives its cancellation; empty when no support moves.
    pub(super) held_abs: Vec<f64>,
    pub(super) held_abs_max: [f64; 3],
    pub(super) lifted_abs_max: [f64; 3],
    pub(super) lifted_net_max: [f64; 3],
    pub(super) lifted_dof_abs: f64,
    pub(super) lifted_dof_net: f64,
}

pub(super) fn solve_static(
    sys: &System,
    mg: &Multigrid,
    rhs: &Rhs,
    f_held_abs: &[f64],
    f_loads_abs: &[f64],
    mut rhs_exact: RhsExact,
    lift_opt: &[Option<f64>],
    tol: f64,
    warm: Option<(&crate::Solution, &[V3])>,
    run: &mut Run,
) -> LiftedStats {
    use ink_core::interval::add_dir;
    let Run { ref mut x, ref mut iters, ref mut res, .. } = *run;
    let Rhs { ref f, ref f_held, ref f_loads } = *rhs;
    let lift: Vec<f64> = lift_opt.iter().map(|v| v.unwrap_or(0.0)).collect();
    let has_lift = lift.iter().any(|&v| v != 0.0);
    let mut ax = vec![0.0; sys.ndofs];
    let mut ax_abs = vec![0.0; sys.ndofs];
    if has_lift {
        sys.apply(&lift, &mut ax);
        sys.apply_abs(&lift, &mut ax_abs);
    }
    // The loads join the supports' lifted term only once `K * lift` has cancelled its penalty
    // part: added to `f_held` first, a load far below it rounds away to that term's ulp.
    let b: Vec<f64> = if has_lift {
        (0..sys.ndofs)
            .map(|i| {
                let (s_hi, s_lo) = two_sum(f_held[i], -ax[i]);
                let (t_hi, t_lo) = two_sum(s_hi, f_loads[i]);
                let b = t_hi + (t_lo + s_lo);
                if b.is_finite() { b } else { f[i] - ax[i] }
            })
            .collect()
    } else {
        f.to_vec()
    };
    let (mut held_abs_max, mut lifted_abs_max, mut lifted_net_max) = ([0.0_f64; 3], [0.0_f64; 3], [0.0_f64; 3]);
    let mut lifted_dof_pair = (0.0_f64, 0.0_f64);
    let mut supported = vec![false; if has_lift { sys.ndofs } else { 0 }];
    let mut held_abs = Vec::with_capacity(supported.len());
    let ndof = sys.ndof;
    for i in 0..sys.ndofs {
        let d = i % ndof;
        let a_abs = max_nonfinite(ax_abs[i], ax[i].abs());
        let h_abs = add_dir(f_held_abs[i], a_abs, true);
        held_abs_max[d] = max_nonfinite(held_abs_max[d], h_abs);
        if !has_lift {
            continue;
        }
        held_abs.push(h_abs);
        let t_abs = add_dir(h_abs, f_loads_abs[i], true);
        lifted_abs_max[d] = max_nonfinite(lifted_abs_max[d], t_abs);
        lifted_net_max[d] = max_nonfinite(lifted_net_max[d], b[i].abs());
        // On every row PCG solves, the supports' lifted term `f_held - K * lift` is one source:
        // its own rounding is relative to its penalty scale, so like `f_held` in `loads` it
        // counts only above that rounding. Two or more counted sources can cancel.
        let (s_hi, s_lo) = two_sum(f_held[i], -ax[i]);
        let s_abs = if s_hi.is_finite() && s_lo.is_finite() { add_dir(s_hi.abs(), s_lo.abs(), true) } else { f64::INFINITY };
        let support = !s_abs.is_finite() || s_abs > 1e-12 * h_abs;
        supported[i] = support;
        // Beside a load, though, any support term at all is checked, and at its penalty scale:
        // that term's rounding grows with `h_abs`, not with what survives its cancellation, and
        // can swamp the load there even where it counts as no source (a 1e12 mm move rounded a
        // 1 N load's share by 0.0625 N on rows where it cancelled to rounding).
        let beside = rhs_exact.load_count[i] > 0 && h_abs > 0.0;
        if !beside && usize::from(support) + usize::from(rhs_exact.load_count[i]) < 2 {
            continue;
        }
        let abs_i = add_dir(h_abs.max(s_abs), rhs_exact.load_abs[i], true);
        let exact_b = if rhs_exact.exp_idx[i] != u32::MAX {
            let exp = &mut rhs_exact.exps[rhs_exact.exp_idx[i] as usize];
            if exp.first().is_some_and(|x| x.is_nan()) || !grow_expansion(exp, -ax[i]) { None } else { expansion_sum(exp) }
        } else {
            let mut exp = Vec::with_capacity(2);
            if grow_expansion(&mut exp, f[i]) && grow_expansion(&mut exp, -ax[i]) { expansion_sum(&mut exp) } else { None }
        };
        let bi = b[i];
        match exact_b {
            Some(eb) if bi.is_finite() && abs_i.is_finite() => lifted_dof_pair = worse_rhs_pair(lifted_dof_pair, (abs_i, eb.abs().min(bi.abs()))),
            _ => lifted_dof_pair = (f64::INFINITY, 0.0),
        }
    }
    // The lifted tags start from the loads' own and add the supports' only where their lifted
    // term survives its rounding: `f_held` alone can stand far above it while `K * lift` cancels it.
    let (lifted_rhs, lifted_source) = if has_lift {
        let tags = rhs_exact.load_source.iter().zip(&supported).map(|(&tag, &support)| if support { crate::solution::merge_rhs_source(tag, 1) } else { tag }).collect();
        (b.clone(), tags)
    } else {
        (Vec::new(), Vec::new())
    };
    drop(rhs_exact);
    if let Some((prev, final_pos)) = warm
        && prev.physics.ndof() == ndof
    {
        prev.interpolate_into(final_pos, x);
        if has_lift {
            x.iter_mut().zip(&lift).for_each(|(xv, &l)| *xv -= l);
        }
        if !sys.hang_of.is_empty() {
            for (n, &h) in sys.hang_of.iter().enumerate() {
                if h != u32::MAX {
                    for d in 0..ndof {
                        x[n * ndof + d] = 0.0;
                    }
                }
            }
        }
    }
    let mut scratch = mg.scratch::<1>(sys);
    let mut precond = |r: &[f64], z: &mut [f64]| mg.vcycle_into(sys, r, z, &mut scratch);
    let mut pcg_scratch = PcgScratch::new(b.len());
    let (it, r) = pcg_with_scratch(sys, &[], &mut precond, &b, x, tol, MAX_ITER, &mut pcg_scratch);
    (*iters, *res) = (*iters + it, r);
    if has_lift {
        x.iter_mut().zip(&lift).for_each(|(x, l)| *x += l);
    }
    LiftedStats {
        rhs: lifted_rhs,
        rhs_source: lifted_source,
        held_abs,
        held_abs_max,
        lifted_abs_max,
        lifted_net_max,
        lifted_dof_abs: lifted_dof_pair.0,
        lifted_dof_net: lifted_dof_pair.1,
    }
}
