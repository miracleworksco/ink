//! Load vector: body force, pressures and region loads, less what material a fix holds still carries.

use crate::cells::{ALL, K, SimCell, cell_box, masked, place, touching};
use crate::element::shape_n;
use crate::eval::{eval_interval, eval_points};
use crate::numerics::grow_expansion;
use crate::occupancy::{at_xi, occupied, occupied_spread};
use crate::report::{Footprint, Gather, Incomplete};
use crate::solution::{RHS_SOURCE_MULTI, merge_rhs_source};
use crate::system::{System, cells_at};
use crate::tape::Tape;
use crate::{Boundary, Fix, RegionSel};
use ink_core::interval::add_dir;
use ink_core::{V3, v3};
use rayon::prelude::*;
use std::sync::Arc;

use super::SolveError;
use super::assemble::Model;
use super::holds::{FixMask, Surfaces};
use super::study::Study;

mod pressure;
mod region;

use pressure::pressure_load;
use region::region_load;

#[derive(Clone, Copy, Default)]
pub(super) struct RhsStats {
    pub(super) held_abs_max: [f64; 3],
    pub(super) abs_max: [f64; 3],
    pub(super) net_max: [f64; 3],
    pub(super) lifted_abs_max: [f64; 3],
    pub(super) lifted_net_max: [f64; 3],
    pub(super) source_abs: f64,
    pub(super) source_net: f64,
    pub(super) dof_abs: f64,
    pub(super) dof_net: f64,
    pub(super) lifted_dof_abs: f64,
    pub(super) lifted_dof_net: f64,
}

/// Scratch per-DOF source tracking kept apart from `Loads` so `Land::Keep` does not clone it.
pub(super) struct RhsExact {
    /// Per-DOF sum of `|source_f[i]|` across all distinct folded RHS sources (supports + each load).
    pub(super) src_abs: Vec<f64>,
    /// Per-DOF count of distinct folded RHS sources that meaningfully touch DOF `i`.
    pub(super) src_count: Vec<u8>,
    /// `src_abs` and `src_count` of the body force and loads alone, without the supports.
    pub(super) load_abs: Vec<f64>,
    pub(super) load_count: Vec<u8>,
    /// Nonzero DOF indices for each distinct folded RHS source (for per-(source, axis) conditioning).
    pub(super) source_supports: Vec<Vec<u32>>,
    /// Per-DOF canonical physical source tag (`0` = untouched, `1` = supports, `2` = body,
    /// `3 + li` = load `li`, `RHS_SOURCE_MULTI` = `>= 2` distinct sources).
    pub(super) rhs_source: Vec<u16>,
    /// `rhs_source` of the body force and loads alone, without the supports.
    pub(super) load_source: Vec<u16>,
    /// Index into `exps` for DOFs with `>= 2` nonzero source contributions (`u32::MAX` otherwise).
    pub(super) exp_idx: Vec<u32>,
    /// Exact nonoverlapping expansions of the source sum for each DOF with `>= 2` nonzero sources.
    pub(super) exps: Vec<Vec<f64>>,
}

#[derive(Clone)]
pub(super) struct Loads {
    pub(super) applied: Vec<(String, [f64; 3])>,
    pub(super) applied_moments: Vec<[f64; 3]>,
    pub(super) held_load: Vec<[f64; 3]>,
    pub(super) held_moment: Vec<[f64; 3]>,
    /// Time-varying loads: (load index, node spread per unit total, each fix's share).
    pub(super) timed: Vec<(usize, Vec<f64>, Vec<f64>)>,
    /// Cell shares before the solver releases the clamp samples.
    pub(super) fixed: Vec<f64>,
    /// Per load, (cell, share of it) wherever it lands.
    pub(super) landed: Vec<Vec<(usize, f64)>>,
    /// Pressure force no cell took: (load index, lost, all).
    pub(super) pressure_lost: Vec<(usize, f64, f64)>,
    pub(super) pressure_error: Vec<Option<f64>>,
    pub(super) footprints: Vec<Option<Footprint>>,
    pub(super) rhs_stats: RhsStats,
}

impl Model<'_> {
    pub(super) fn cells_at(&self, cells: &[SimCell], idx: [i64; 3]) -> std::ops::Range<usize> {
        cells_at(cells, &self.mesh.cell_at, self.st.dims, idx)
    }

    /// Load on material a fully fixed fix holds is that fix's reaction, not the nodes' (left on them it pushed the free
    /// field into the held, on every grid alike). Returns (fix, xi, weight) of each held piece of cell `c` on axis `d`.
    pub(super) fn held_still(&self, c: &SimCell, i: usize, d: usize, region: Option<&RegionSel>, weight: Option<&Tape>) -> Vec<(usize, V3, f64)> {
        let Study { s, ctx, ref grid, .. } = *self.st;
        let (tables, classified_of) = (&self.holds.tables, &self.mesh.classified_of);
        let Some(t) = tables.get(&classified_of[i]) else { return Vec::new() };
        let still = |mask: FixMask| (0..t.fixes.len()).find(|&b| mask >> b & 1 == 1 && s.fixes[t.fixes[b]].dofs[d] && s.fixes[t.fixes[b]].free.is_empty()).map(|b| t.fixes[b]);
        let on: Vec<(usize, &(FixMask, V3, f64, V3))> = t.held.iter().filter_map(|x| still(x.0).map(|fi| (fi, x))).collect();
        if on.is_empty() {
            return Vec::new();
        }
        // Region and weight are read per sample as `sample_cell` reads them, so the held share cancels exactly.
        let (ctr, size) = place(grid, c);
        let sample_of = |v: f64| ((v + 1.0) * 0.5 * K as f64).floor().clamp(0.0, K as f64 - 1.0);
        let sample = |xi: V3| -> V3 { xi.map(|v| -1.0 + (2.0 * sample_of(v) + 1.0) / K as f64) };
        let mut xi: Vec<V3> = on.iter().map(|x| x.1.1).collect();
        let centres: Vec<V3> = xi.iter().map(|&x| sample(x)).collect();
        let pts: Vec<V3> = centres.iter().map(|&x| at_xi(ctr, size, x)).collect();
        let mut w: Vec<f64> = on.iter().map(|x| x.1.2).collect();
        if let Some(r) = region {
            let material: Vec<(f64, V3)> =
                if c.frac < 1.0 { occupied(c.tape.as_deref().unwrap_or(&s.shape), ctx, &pts, &centres, size) } else { centres.iter().map(|&x| (1.0, x)).collect() };
            let whole = (size / K as f64).powi(3);
            for (k, (o, off)) in r.occupied(ctx, &pts, size).into_iter().enumerate() {
                let ((m, base), held) = (material[k], w[k] / (material[k].0 * whole));
                if o <= 0.0 || o >= 1.0 || held >= 1.0 - 1e-9 || m <= 0.0 {
                    w[k] *= o;
                    xi[k] = std::array::from_fn(|a| xi[k][a] + off[a]);
                    continue;
                }
                // Region and fix as slabs of the sample: same side, the lesser; facing, their overlap past the whole;
                // crossing, the product (the product everywhere gave a held band heat it never reached).
                let mine: V3 = std::array::from_fn(|a| xi[k][a] - base[a]);
                let (lo, s_held) = (v3::dot(off, off).sqrt(), (1.0 - held) / K as f64);
                let align = if lo > 0.0 && s_held > 0.0 { v3::dot(mine, off) / (lo * s_held) } else { 0.0 };
                let (share, to) = if align > 0.5 {
                    if held <= o { (held, mine) } else { (o, off) }
                } else if align < -0.5 {
                    ((held + o - 1.0).max(0.0), v3::add(mine, off))
                } else {
                    (held * o, v3::add(mine, off))
                };
                w[k] *= share / held;
                xi[k] = v3::add(base, to);
            }
        }
        if let Some(g) = weight {
            // Borrow across the whole piece as `sample_cell` does, so add and subtract read the same density.
            let at = if c.frac < 1.0 {
                let t = c.tape.as_deref().unwrap_or(&s.shape);
                let xis = &self.st.xis;
                let all_pts: Vec<V3> = xis.iter().map(|&x| at_xi(ctr, size, x)).collect();
                let all = self.st.material_pts(t, size, &all_pts, xis, &occupied_spread(t, ctx, &all_pts, xis, size), Some(c.mask));
                let index = |x: V3| {
                    let j = x.map(|v| sample_of(v) as usize);
                    j[0] + K * (j[1] + K * j[2])
                };
                centres.iter().zip(&pts).map(|(&x, &p)| all[index(x)].unwrap_or(p)).collect()
            } else {
                pts.clone()
            };
            let mut v = Vec::new();
            eval_points(g, ctx, &at, &mut v);
            w.iter_mut().zip(v).for_each(|(w, g)| *w *= g);
        }
        on.iter().zip(xi).zip(w).filter(|x| x.1 != 0.0).map(|(((fi, _), xi), w)| (*fi, xi, w)).collect()
    }

    /// int N_i over the cell's material in `region`, weighed by `weight`, and its measure.
    pub(super) fn sample_cell(&self, c: &SimCell, region: Option<&RegionSel>, weight: Option<&Tape>) -> ([f64; 8], f64) {
        let Study { s, ctx, ref grid, ref xis, ref full_xi, .. } = *self.st;
        let const_weight: Option<f64> = match weight {
            None => Some(1.0),
            Some(g) if g.forms.is_empty() && g.opaque.is_empty() && g.ssa.len() == 1 => match g.ssa[0].op {
                ink_core::tape::Op::Const(v) => Some(v),
                _ => None,
            },
            Some(_) => None,
        };
        let (ctr, size) = place(grid, c);
        if region.is_none()
            && c.frac == 1.0
            && c.mask == ALL
            && let Some(w) = const_weight
        {
            let total = w * size * size * size;
            return ([total * 0.125; 8], total);
        }
        let (mut nodal, mut total) = ([0.0; 8], 0.0);
        let mut sample = |ctr, size, xs: &[V3], tape: Option<&Tape>, mask| {
            let pts: Vec<V3> = xs.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
            let reg_occ: Option<Vec<(f64, V3)>> = match region {
                Some(RegionSel::Field(rt)) => {
                    let rv = eval_interval(rt, ctx, cell_box(ctr, size), None);
                    if rv.lo > 0.0 {
                        return;
                    }
                    if rv.hi < 0.0 {
                        None
                    } else {
                        let ro = region.unwrap().occupied(ctx, &pts, size);
                        if ro.iter().all(|x| x.0 == 0.0) {
                            return;
                        }
                        Some(ro)
                    }
                }
                Some(r) => {
                    let ro = r.occupied(ctx, &pts, size);
                    if ro.iter().all(|x| x.0 == 0.0) {
                        return;
                    }
                    Some(ro)
                }
                None => None,
            };
            let need_weight_eval = weight.is_some() && const_weight.is_none();
            let (wt, mut at, wpts): (Vec<f64>, Vec<V3>, Vec<V3>) = match tape {
                Some(t) => {
                    let occ = occupied_spread(t, ctx, &pts, xs, size);
                    let wpts = if need_weight_eval {
                        self.st.material_pts(t, size, &pts, xs, &occ, Some(mask)).into_iter().zip(&pts).map(|(q, &p)| q.unwrap_or(p)).collect()
                    } else {
                        Vec::new()
                    };
                    (occ.iter().map(|o| o.0).collect(), occ.iter().map(|o| o.1).collect(), wpts)
                }
                None => (vec![1.0; pts.len()], xs.to_vec(), if need_weight_eval { pts.clone() } else { Vec::new() }),
            };
            let mut wt = masked(wt, mask);
            if let Some(ro) = reg_occ {
                for ((w, a), (o, off)) in wt.iter_mut().zip(&mut at).zip(ro) {
                    *w *= o;
                    *a = std::array::from_fn(|k| a[k] + off[k]);
                }
            }
            if let Some(w) = const_weight {
                if w != 1.0 {
                    wt.iter_mut().for_each(|x| *x *= w);
                }
            } else if let Some(g) = weight {
                let mut v = Vec::new();
                eval_points(g, ctx, &wpts, &mut v);
                wt.iter_mut().zip(v).for_each(|(w, g)| *w *= g);
            }
            let dv = size * size * size / pts.len() as f64;
            for (xi, w) in at.into_iter().zip(wt).filter(|(_, w)| *w != 0.0) {
                total += w * dv;
                for (k, n) in nodal.iter_mut().enumerate() {
                    *n += w * dv * shape_n(k, xi);
                }
            }
        };
        let xs = if c.frac < 1.0 || region.is_some() { xis } else { full_xi };
        sample(ctr, size, xs, (c.frac < 1.0).then(|| c.tape.as_deref().unwrap_or(&s.shape)), c.mask);
        (nodal, total)
    }
}

pub(super) fn add_axis_moment(ndof: usize, m: &mut [f64; 3], p: V3, d: usize, val: f64) {
    if ndof == 3 {
        let mut fv = [0.0; 3];
        fv[d] = val;
        let c = v3::cross(p, fv);
        for k in 0..3 {
            m[k] += c[k];
        }
    }
}

pub(super) fn holds_still(fx: &Fix) -> bool {
    fx.free.is_empty() && fx.film.is_none() && !fx.normal && !matches!(fx.boundary, Boundary::Mirror { .. })
}

/// A force and a clamp are integrated separately. At a cut face their
/// quadrature can differ even for identical regions. Ask whether any of
/// the loaded material lies outside all clamps on the same samples.
fn reaches_free(model: &Model, sys: &System, region: &RegionSel, landed: &[(usize, f64)]) -> bool {
    use crate::occupancy::{occupied_parts_with_tangents, region_faces, sets_part};
    let RegionSel::Field(load) = region else { return true };
    let Study { s, ctx, ref grid, ref xis, .. } = *model.st;
    landed.iter().any(|&(i, _)| {
        let Some(t) = model.holds.tables.get(&model.mesh.classified_of[i]) else { return true };
        let cell = &sys.cells[i];
        let (ctr, h) = place(grid, cell);
        let pts: Vec<_> = xis.iter().map(|&xi| at_xi(ctr, h, xi)).collect();
        let faces = |field| region_faces(field, ctx, &pts, h, cell.lam.is_none(), false);
        let fixed: Vec<_> = t
            .fixes
            .iter()
            .filter_map(|&fi| {
                let fix = &s.fixes[fi];
                let RegionSel::Field(field) = &fix.region else { return None };
                (holds_still(fix) && fix.dofs == [true; 3]).then(|| faces(field))
            })
            .collect();
        if fixed.is_empty() {
            return true;
        }
        let (loaded, boundary) = faces(load);
        let mat = (cell.frac < 1.).then(|| occupied_parts_with_tangents(cell.tape.as_deref().unwrap_or(&s.shape), ctx, &pts, h));
        (0..pts.len()).any(|k| {
            if cell.mask >> k & 1 == 0 || loaded[k].0 <= 0. || fixed.iter().any(|(w, _)| w[k].0 >= 1.) {
                return false;
            }
            let mut sets = vec![boundary[k].set(true)];
            sets.extend(fixed.iter().filter(|(w, _)| w[k].0 > 0.).map(|(_, b)| b[k].set(false)));
            sets_part(mat.as_ref().map(|(_, g)| &g[k]), &sets, h / K as f64).0 > 0.
        })
    })
}

pub(super) fn loads(
    model: &Model,
    sys: &mut System,
    f: &mut [f64],
    f_loads: &mut [f64],
    f_held_abs: &[f64],
    f_loads_abs: &mut [f64],
    surf: &mut Surfaces,
    incomplete: &mut Vec<Incomplete>,
    dropped: (usize, f64),
) -> Result<(Loads, RhsExact), SolveError> {
    let s = model.st.s;
    let ndof = model.st.ndof;
    let mut out = Loads {
        applied: Vec::new(),
        applied_moments: Vec::new(),
        held_load: vec![[0.0; 3]; s.fixes.len()],
        held_moment: vec![[0.0; 3]; s.fixes.len()],
        timed: Vec::new(),
        fixed: super::fully_held(model, sys),
        landed: vec![Vec::new(); s.loads.len()],
        pressure_lost: Vec::new(),
        pressure_error: Vec::new(),
        footprints: Vec::new(),
        rhs_stats: RhsStats::default(),
    };
    let mut exact = RhsExact {
        src_abs: vec![0.0; f.len()],
        src_count: vec![0u8; f.len()],
        load_abs: vec![0.0; f.len()],
        load_count: vec![0u8; f.len()],
        source_supports: Vec::new(),
        rhs_source: vec![0u16; f.len()],
        load_source: vec![0u16; f.len()],
        exp_idx: vec![u32::MAX; f.len()],
        exps: Vec::new(),
    };
    let mut nonzero_count = vec![0u8; f.len()];
    // Source 0 (tag 1): folded support/prescribed-move RHS already in `f`.
    {
        let mut held_supp = Vec::new();
        for (i, (&v, &h_abs)) in f.iter().zip(f_held_abs).enumerate() {
            let av = v.abs();
            if av > 0.0 || v.is_nan() {
                exact.src_abs[i] = add_dir(exact.src_abs[i], av, true);
                nonzero_count[i] = 1;
                if av > 1e-12 * h_abs || !v.is_finite() {
                    exact.src_count[i] = exact.src_count[i].saturating_add(1);
                    exact.rhs_source[i] = merge_rhs_source(exact.rhs_source[i], 1);
                    held_supp.push(i as u32);
                }
            }
        }
        if !held_supp.is_empty() {
            exact.source_supports.push(held_supp);
        }
    }
    let mut src_f = vec![0.0; f.len()];
    let mut src_micro_abs = vec![0.0; f.len()];
    let commit_source =
        |sys: &System, f: &mut [f64], f_loads_abs: &mut [f64], exact: &mut RhsExact, nonzero_count: &mut [u8], src_f: &mut [f64], src_micro_abs: &mut [f64], source_tag: u16| {
            sys.fold(src_f, ndof);
            sys.fold_abs(src_micro_abs, ndof);
            let mut supp = Vec::new();
            for i in 0..f.len() {
                let v = src_f[i];
                let ma = src_micro_abs[i];
                if ma != 0.0 || ma.is_nan() {
                    f_loads_abs[i] = add_dir(f_loads_abs[i], ma, true);
                }
                if v != 0.0 || v.is_nan() {
                    match nonzero_count[i] {
                        0 => nonzero_count[i] = 1,
                        1 => {
                            nonzero_count[i] = 2;
                            let mut exp = Vec::with_capacity(4);
                            if !grow_expansion(&mut exp, f[i]) || !grow_expansion(&mut exp, v) {
                                exp.clear();
                                exp.push(f64::NAN);
                            }
                            exact.exp_idx[i] = exact.exps.len() as u32;
                            exact.exps.push(exp);
                        }
                        _ => {
                            nonzero_count[i] = nonzero_count[i].saturating_add(1);
                            let exp = &mut exact.exps[exact.exp_idx[i] as usize];
                            if !exp.first().is_some_and(|x| x.is_nan()) && !grow_expansion(exp, v) {
                                exp.clear();
                                exp.push(f64::NAN);
                            }
                        }
                    }
                    f[i] += v;
                    let av = v.abs();
                    exact.src_abs[i] = add_dir(exact.src_abs[i], av, true);
                    exact.load_abs[i] = add_dir(exact.load_abs[i], av, true);
                    if av > 1e-12 * ma || !v.is_finite() {
                        exact.src_count[i] = exact.src_count[i].saturating_add(1);
                        exact.load_count[i] = exact.load_count[i].saturating_add(1);
                        exact.rhs_source[i] = merge_rhs_source(exact.rhs_source[i], source_tag);
                        exact.load_source[i] = merge_rhs_source(exact.load_source[i], source_tag);
                        supp.push(i as u32);
                    }
                }
            }
            if !supp.is_empty() {
                exact.source_supports.push(supp);
                true
            } else {
                false
            }
        };
    if let Some((rho, g)) = &s.body {
        src_f.fill(0.0);
        src_micro_abs.fill(0.0);
        body_load(model, sys, &mut src_f, &mut src_micro_abs, &mut out, rho, g)?;
        commit_source(sys, f, f_loads_abs, &mut exact, &mut nonzero_count, &mut src_f, &mut src_micro_abs, 2);
        f_loads.iter_mut().zip(&src_f).for_each(|(l, v)| *l += v);
    }
    out.pressure_error = vec![None; out.applied.len() + s.loads.len()];
    for (li, l) in s.loads.iter().enumerate() {
        super::halt()?;
        src_f.fill(0.0);
        src_micro_abs.fill(0.0);
        let applied = match &l.pressure {
            Some(pt) => pressure_load(model, sys, &mut src_f, &mut src_micro_abs, surf, incomplete, &mut out, li, l, pt)?,
            None => {
                region_load(model, sys, &mut src_f, &mut src_micro_abs, &mut out, li, l, dropped)?;
                src_micro_abs.iter().any(|&x| x > 0.)
            }
        };
        let tag = u16::try_from(li + 3).ok().filter(|&t| t < RHS_SOURCE_MULTI).unwrap_or(RHS_SOURCE_MULTI);
        // Use the same per-source test as the assembled RHS. A clamp can
        // take all of a force even in a cell it only partly covers.
        let acts = commit_source(sys, f, f_loads_abs, &mut exact, &mut nonzero_count, &mut src_f, &mut src_micro_abs, tag);
        if ndof == 3 && applied && (!acts || !reaches_free(model, sys, &l.region, &out.landed[li])) {
            incomplete.push(Incomplete::NoFreeLoad { load: li });
        }
        f_loads.iter_mut().zip(&src_f).for_each(|(l, v)| *l += v);
    }
    if !out.timed.is_empty() && s.transient.is_none() {
        return Err("loads that depend on t need a (transient ...) study".into());
    }
    Ok((out, exact))
}

fn body_load(model: &Model, sys: &System, f: &mut [f64], f_loads_abs: &mut [f64], out: &mut Loads, rho: &Arc<Tape>, g: &[f64; 3]) -> Result<(), SolveError> {
    let Model { st, cells, mesh, .. } = *model;
    let final_pos = &mesh.final_pos;
    let Study { s, ctx, ndof, ref grid, ref xis, .. } = *st;
    let slivers_left = &cells.slivers.left;
    let Loads { ref mut applied, ref mut applied_moments, ref mut held_load, ref mut held_moment, ref mut footprints, .. } = *out;
    let parts: Vec<([f64; 8], f64)> = sys.cells.par_iter().map(|c| super::halt().map(|()| model.sample_cell(c, None, Some(rho)))).collect::<Result<_, _>>()?;
    let mut total = [0.0; 3];
    let mut total_m = [0.0; 3];
    let mut footprint = Gather::new();
    footprint.volume = mesh.volume;
    for (c, (nodal, _)) in sys.cells.iter().zip(&parts) {
        let (ctr, size) = place(grid, c);
        footprint.cell(ctr, size);
        for k in 0..8 {
            let p = final_pos[c.nodes[k] as usize];
            footprint.weigh(p, nodal[k]);
            for d in 0..ndof {
                let v = nodal[k] * g[d];
                let dof = c.nodes[k] as usize * ndof + d;
                f[dof] += v;
                f_loads_abs[dof] = add_dir(f_loads_abs[dof], v.abs(), true);
                total[d] += v;
                add_axis_moment(ndof, &mut total_m, p, d, v);
            }
        }
    }
    applied.push(("body".to_string(), total));
    applied_moments.push(total_m);
    footprints.push(footprint.footprint((s.lo, s.hi)));
    for (i, c) in sys.cells.iter().enumerate() {
        let (ctr, size) = place(grid, c);
        for d in (0..ndof).filter(|&d| g[d] != 0.0) {
            for (fi, xi, w) in model.held_still(c, i, d, None, Some(rho)) {
                for k in 0..8 {
                    let dof = c.nodes[k] as usize * ndof + d;
                    let v = g[d] * w * shape_n(k, xi);
                    f[dof] -= v;
                    f_loads_abs[dof] = add_dir(f_loads_abs[dof], v.abs(), true);
                }
                held_load[fi][d] += g[d] * w;
                add_axis_moment(ndof, &mut held_moment[fi], at_xi(ctr, size, xi), d, g[d] * w);
            }
        }
    }
    // A still-dropped sliver has no cell: what a fix holds of it is that fix's reaction and counts in the body's weight.
    let mut dropped_weight = [0.0; 3];
    let mut dropped_moment = [0.0; 3];
    for sl in slivers_left {
        super::halt()?;
        let (ctr, size) = place(grid, sl);
        let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
        let tape = sl.tape.as_deref().unwrap_or(&s.shape);
        let occ = occupied_spread(tape, ctx, &pts, xis, size);
        // Weight at each sample's material centroid, not its centre (a thin lip's moment read 1.5e-5 over).
        let at: Vec<V3> = occ.iter().map(|o| at_xi(ctr, size, o.1)).collect();
        let mut left: Vec<[f64; 3]> = masked(occ.iter().map(|o| o.0).collect(), sl.mask).into_iter().map(|o| [o; 3]).collect();
        let mut density = Vec::new();
        let solid: Vec<V3> = st.material_pts(tape, size, &pts, xis, &occ, Some(sl.mask)).into_iter().zip(&pts).map(|(q, &p)| q.unwrap_or(p)).collect();
        eval_points(rho, ctx, &solid, &mut density);
        let dv = size * size * size / pts.len() as f64;
        let mut hang = |fi: usize, k: usize, d: usize, share: f64, held_load: &mut Vec<[f64; 3]>, held_moment: &mut Vec<[f64; 3]>| {
            let w = g[d] * share * density[k] * dv;
            held_load[fi][d] += w;
            dropped_weight[d] += w;
            add_axis_moment(ndof, &mut held_moment[fi], at[k], d, w);
            add_axis_moment(ndof, &mut dropped_moment, at[k], d, w);
        };
        let of: Vec<usize> = (0..pts.len()).filter(|&k| left[k][0] > 0.0).collect();
        let (solid_probes, spans) = lip_solid_probes(st, tape, size, &pts, &occ, &at, &of);
        for (fi, fx) in s.fixes.iter().enumerate().filter(|(_, fx)| !solid_probes.is_empty() && holds_still(fx)) {
            let hit = fx.region.contains_points(ctx, &solid_probes);
            for &(k, start, count) in &spans {
                if count == 0 {
                    continue;
                }
                let share = hit[start..start + count].iter().filter(|&&b| b).count() as f64 / count as f64;
                if share <= 0.0 {
                    continue;
                }
                for d in (0..ndof).filter(|&d| fx.dofs[d]) {
                    let held = left[k][d] * share.min(1.0);
                    if held <= 0.0 {
                        continue;
                    }
                    left[k][d] -= held;
                    if g[d] != 0.0 {
                        hang(fi, k, d, held, held_load, held_moment);
                    }
                }
            }
        }
        // The free rest of a lip past holds that wholly hold every cell it touches (`absorb_slivers`) hangs on the nearest.
        if !(0..pts.len()).any(|k| (0..ndof).any(|d| g[d] != 0.0 && left[k][d] > 0.0)) {
            continue;
        }
        let holder = |i: usize| {
            let (ctr, size) = place(grid, &cells.classified[i]);
            let b = cell_box(ctr, size * (1.0 - 1e-9));
            s.fixes
                .iter()
                .position(|fx| holds_still(fx) && (0..ndof).all(|d| fx.dofs[d]) && matches!(&fx.region, RegionSel::Field(rt) if eval_interval(rt, ctx, b, None).hi <= 0.0))
        };
        let held_by: Option<Vec<(V3, usize)>> = (-1..=1i64)
            .flat_map(|z| (-1..=1i64).flat_map(move |y| (-1..=1i64).map(move |x| [x, y, z])))
            .flat_map(|o| cells.classified_at(st, std::array::from_fn(|a| sl.idx[a] + o[a])))
            .filter(|&i| touching(sl, &cells.classified[i]))
            .map(|i| holder(i).map(|fi| (place(grid, &cells.classified[i]).0, fi)))
            .collect();
        let Some(held_by) = held_by.filter(|h| !h.is_empty()) else {
            continue;
        };
        for k in 0..pts.len() {
            let near = |c: &&(V3, usize)| v3::norm(v3::sub(c.0, at[k]));
            let fi = held_by.iter().min_by(|a, b| near(a).total_cmp(&near(b))).expect("a hold").1;
            for d in (0..ndof).filter(|&d| g[d] != 0.0 && left[k][d] > 0.0) {
                hang(fi, k, d, left[k][d], held_load, held_moment);
            }
        }
    }
    if let Some(body) = applied.last_mut() {
        body.1.iter_mut().zip(dropped_weight).for_each(|(t, w)| *t += w);
    }
    if let Some(body_m) = applied_moments.last_mut() {
        body_m.iter_mut().zip(dropped_moment).for_each(|(t, w)| *t += w);
    }
    Ok(())
}

/// Probes strictly in solid (`tape <= 0`) over each sample's spread box, else its own solid point, so a hold
/// wholly in air takes none of a dropped lip's weight. Returns the probes and (sample, start, count) spans.
fn lip_solid_probes(st: &Study, tape: &Tape, size: f64, pts: &[V3], occ: &[(f64, V3, crate::occupancy::Cov)], at: &[V3], of: &[usize]) -> (Vec<V3>, Vec<(usize, usize, usize)>) {
    let reach: Vec<V3> = of.iter().map(|&k| std::array::from_fn(|a| (3.0 * occ[k].2[a].max(0.0)).sqrt() * 0.5 * size)).collect();
    let thirds: Vec<V3> = of
        .iter()
        .zip(&reach)
        .flat_map(|(&k, e)| {
            let c = at[k];
            (0..27).map(move |j| std::array::from_fn(|a| c[a] + ([j % 3, j / 3 % 3, j / 9][a] as f64 - 1.0) * 2.0 / 3.0 * e[a]))
        })
        .collect();
    let mut sv = Vec::new();
    eval_points(tape, st.ctx, &thirds, &mut sv);
    let own_solid = st.solid_sample_pts(tape, size, pts, occ);
    let mut solid_probes = Vec::with_capacity(thirds.len());
    let mut spans: Vec<(usize, usize, usize)> = Vec::with_capacity(of.len());
    for (m, &k) in of.iter().enumerate() {
        let start = solid_probes.len();
        for j in m * 27..(m + 1) * 27 {
            if sv[j] <= 0.0 {
                solid_probes.push(thirds[j]);
            }
        }
        if solid_probes.len() == start
            && let Some(p) = own_solid[k]
        {
            solid_probes.push(p);
        }
        spans.push((k, start, solid_probes.len() - start));
    }
    (solid_probes, spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Setup;
    use crate::eval::Ctx;
    use crate::solve::study::Study;
    use ink_core::graph::{Graph, Var};

    #[test]
    fn oblique_guide_in_air_takes_no_dropped_lip_weight() {
        // Solid x + y <= 0.12; the spread box reaches x + y ~ 0.145, so a guide over x + y >= 0.135 must hit no probe.
        let ctx = Ctx::new(0.0, Vec::new());
        let mut g = Graph::new();
        let [x, y] = [Var::X, Var::Y].map(|v| g.var(v));
        let sum = g.add(x, y);
        let c12 = g.constant(0.12);
        let solid = g.sub(sum, c12);
        let shape = Arc::new(Tape::new(&g, solid));
        let one_n = g.constant(1.0);
        let one = Arc::new(Tape::new(&g, one_n));

        let mut gg = Graph::new();
        let [gx, gy] = [Var::X, Var::Y].map(|v| gg.var(v));
        let gsum = gg.add(gx, gy);
        let c135 = gg.constant(0.135);
        let gdiff = gg.sub(c135, gsum);
        let guide = RegionSel::Field(Arc::new(Tape::new(&gg, gdiff)));

        let setup = Setup::heat(shape.clone(), one, Some(1.0), [0.0; 3], [4.0; 3], 4.0);
        let st = Study::new(&setup, &ctx).expect("study");
        let (ctr, size) = ([2.0; 3], 4.0);
        let pts: Vec<V3> = st.xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
        let occ = occupied_spread(&shape, &ctx, &pts, &st.xis, size);
        let at: Vec<V3> = occ.iter().map(|o| at_xi(ctr, size, o.1)).collect();
        let of: Vec<usize> = (0..pts.len()).filter(|&k| occ[k].0 > 0.0).collect();
        assert!(!of.is_empty());
        let (probes, spans) = lip_solid_probes(&st, &shape, size, &pts, &occ, &at, &of);
        assert!(!probes.is_empty());
        let hit = guide.contains_points(&ctx, &probes);
        for &(_, start, count) in &spans {
            assert!(hit[start..start + count].iter().all(|&b| !b), "oblique air guide must not hit any solid lip probe");
        }
    }

    #[test]
    fn held_still_borrows_density_from_whole_piece_matching_sample_cell() {
        // Sample 0 (x = 0.5, air) must borrow solid sample 1's point across the piece: density 10 (solid), not 999 (air).
        let ctx = Ctx::new(0.0, Vec::new());
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let c11 = g.constant(1.1);
        let shape_n = g.sub(c11, x);
        let shape = Arc::new(Tape::new(&g, shape_n));
        let past = g.sub(x, c11);
        let (air, solid) = (g.constant(999.0), g.constant(10.0));
        let rho_n = g.select(past, air, solid);
        let rho = Arc::new(Tape::new(&g, rho_n));
        let one_n = g.constant(1.0);
        let one = Arc::new(Tape::new(&g, one_n));

        let setup = Setup { density: Some(rho.clone()), ..Setup::heat(shape.clone(), one, Some(1.0), [0.0; 3], [4.0; 3], 4.0) };
        let st = Study::new(&setup, &ctx).expect("study");
        let (ctr, size) = ([2.0; 3], 4.0);
        let all_pts: Vec<V3> = st.xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
        let mut occ = occupied_spread(&shape, &ctx, &all_pts, &st.xis, size);
        occ[0] = (0.2, st.xis[0], [0.0; 6]);
        let whole = st.material_pts(&shape, size, &all_pts, &st.xis, &occ, Some(0b11));
        let held_only = st.material_pts(&shape, size, &[all_pts[0]], &[st.xis[0]], &[occ[0]], None);
        assert!(held_only[0].is_none(), "held-only search has no solid donor");
        assert!(whole[0].is_some(), "whole-piece search borrows free sample 1's solid point");
        let mut v_whole = Vec::new();
        eval_points(&rho, &ctx, &[whole[0].unwrap()], &mut v_whole);
        assert!((v_whole[0] - 10.0).abs() < 1e-12, "expected solid density 10, got {}", v_whole[0]);
    }
}
