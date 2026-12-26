use crate::GRAIN;
use crate::cells::{ALPHA, place};
use crate::eigen::dense_sym_eigen;
use crate::mechanisms::rigid_mode;
use crate::numerics::{dot, max_nonfinite};
use crate::occupancy::at_xi;
use crate::report::{NamedMessage, Subject};
use crate::system::System;
use ink_core::interval::{add_dir, mul_dir};
use ink_core::{V3, v3};
use rayon::prelude::*;

use super::assemble::{Mesh, Model};
use super::holds::Clamp;
use super::study::Study;
use super::{PENALTY, SolveError};

fn dot_abs(a: &[f64], b_abs: &[f64]) -> f64 {
    a.iter().zip(b_abs).fold(0.0_f64, |acc, (&x, &yb)| add_dir(acc, mul_dir(x.abs(), yb, true), true))
}

// Free motions Phi: penalty (u - Phi q - v)^T A (u - Phi q - v), q = C^+ (B^T u - Phi^T A v), B = A Phi,
// C = Phi^T A Phi, leaving A - B C^+ B^T: a low-rank -g g^T, g = B v / sqrt(l), per eigenpair of C.
// A distributing hold keeps the W-projection P onto S (rigid motions R less the free ones): energy
// (u - v)^T W P (u - v) / 2, a +g g^T per W-orthonormal motion of S.
pub(super) struct MeanHold {
    pub(super) held: Vec<(Vec<f64>, f64)>,
    /// Upper-rounded term-by-term absolute bounds `(g_abs, v_abs)` for each entry of `held`.
    pub(super) held_abs: Vec<(Vec<f64>, f64)>,
    pub(super) all: Vec<(f64, Vec<f64>)>,
    pub(super) basis: Vec<[f64; 6]>,
    pub(super) center: V3,
    pub(super) size: f64,
    pub(super) spring_total: f64,
    pub(super) even: f64,
}

// A distributing hold's interior weight matches its boundary's, capped by a rigid hold's penalty.
pub(super) fn mean_material(cl: &Clamp, even: f64) -> [f64; 64] {
    cl.spring.map_or([0.0; 64], |(beta, m)| m.map(|v| v * even.min(beta * PENALTY / ALPHA)))
}

pub(super) struct Freed {
    /// Fixes in this coupled group: `(fix_index, motion_offset, motion_count)`.
    pub(super) fixes: Vec<(usize, usize, usize)>,
    pub(super) b: Vec<Vec<f64>>,
    /// Upper-rounded term-by-term absolute bounds for `b`.
    pub(super) b_abs: Vec<Vec<f64>>,
    /// Coupled Gram matrix C (`k x k`) for rigid groups (for restricting odd mirror sectors).
    pub(super) c: Vec<f64>,
    pub(super) cpinv: Vec<f64>,
    pub(super) terms: std::ops::Range<usize>,
    /// Phi^T A v.
    pub(super) moved: Vec<f64>,
    /// Upper-rounded term-by-term absolute bounds for `moved`.
    pub(super) moved_abs: Vec<f64>,
    pub(super) mean: Option<MeanHold>,
}

pub(super) fn release_terms(c: &[f64], k: usize, cols: &[usize], b: &[Vec<f64>], ndofs: usize, terms: &mut Vec<(f64, Vec<f64>)>) -> Vec<f64> {
    pseudoinverse(c, k, |l, v| {
        let mut g = vec![0.0; ndofs];
        for (&col, &vm) in cols.iter().zip(v) {
            g.par_iter_mut().with_min_len(GRAIN).zip(&b[col]).for_each(|(g, b)| *g += b * vm / l.sqrt());
        }
        terms.push((-1.0, g));
    })
}

fn pseudoinverse(c: &[f64], k: usize, mut retain: impl FnMut(f64, &[f64])) -> Vec<f64> {
    let (vals, vecs) = dense_sym_eigen(c, k);
    let top = vals.iter().fold(0.0f64, |a, &v| a.max(v));
    let mut inverse = vec![0.0; k * k];
    for (col, &l) in vals.iter().enumerate().filter(|(_, l)| **l > 1e-12 * top) {
        let v: Vec<f64> = (0..k).map(|m| vecs[m * k + col]).collect();
        for i in 0..k {
            for j in 0..k {
                inverse[i * k + j] += v[i] * v[j] / l;
            }
        }
        retain(l, &v);
    }
    inverse
}

impl Model<'_> {
    pub(super) fn freeing(&self, sys: &System) -> Result<(Vec<Freed>, Vec<(f64, Vec<f64>)>), SolveError> {
        let Model { st, cells, holds, lent, mesh } = *self;
        let clamps = &holds.clamps;
        let cross = &holds.cross;
        let Study { s, ne, h, ref grid, ref distributing, .. } = *st;
        let classified = &cells.classified;
        let Mesh { ref final_of, ref final_pos, ref clamp_cells, ref cross_cells, .. } = *mesh;
        let (mut freed, mut terms) = (Vec::new(), Vec::new());
        let no_motion = |fi: usize, m: usize| {
            SolveError::named(
                s,
                NamedMessage::with_subject(
                    "fix '",
                    Subject::Fix(fi),
                    format!("': its free {} moves nothing the fix holds (its (dofs ...) leave that motion free already)", s.fixes[fi].free[m].describe()),
                ),
            )
        };
        let mut rigid_moving: Vec<usize> = Vec::new();
        for (fi, fx) in s.fixes.iter().enumerate().filter(|(_, f)| !f.free.is_empty()) {
            let k = fx.free.len();
            if !distributing[fi] {
                rigid_moving.push(fi);
                continue;
            }
            {
                let mine: Vec<(usize, usize)> = clamp_cells.iter().filter(|cc| clamps[cc.1].fix == fi).copied().collect();
                // Weight = boundary's + material's (equal in total, capped per volume by PENALTY). Boundary alone
                // can't tell a turn from a slide; unscaled, a thin slab's solve ran 55 vs 16 iterations.
                let total = |f: &dyn Fn(&Clamp) -> f64| mine.iter().map(|&(cell, ki)| sys.cells[cell].mult * f(&clamps[ki])).sum::<f64>();
                let spring_total = total(&|cl| cl.spring.map_or(0.0, |x| x.1.iter().sum()));
                let even = if spring_total > 0.0 { total(&|cl| cl.t.mass.iter().sum()) / spring_total } else { 0.0 };
                let material = |cl: &Clamp| mean_material(cl, even);
                let weight = |cl: &Clamp| -> (Vec<f64>, [f64; 64]) {
                    let (m, mut ww, mut mass) = (material(cl), cl.t.kww().to_vec(), cl.t.mass);
                    for ij in 0..64 {
                        mass[ij] += m[ij];
                        for d in (0..3).filter(|&d| fx.dofs[d]) {
                            ww[((ij / 8) * 3 + d) * ne + (ij % 8) * 3 + d] += m[ij];
                        }
                    }
                    (ww, mass)
                };
                let (mut wsum, mut cen, mut spread) = (0.0, [0.0; 3], 0.0);
                for pass in 0..2 {
                    for &(cell, ki) in &mine {
                        let (nodes, mult) = (sys.cells[cell].nodes, sys.cells[cell].mult);
                        for i in 0..8 {
                            let row = mult * weight(&clamps[ki]).1[i * 8..i * 8 + 8].iter().sum::<f64>();
                            let at = final_pos[nodes[i] as usize];
                            if pass == 0 {
                                wsum += row;
                                (0..3).for_each(|a| cen[a] += row * at[a]);
                            } else {
                                spread += row * (0..3).map(|a| (at[a] - cen[a]).powi(2)).sum::<f64>();
                            }
                        }
                    }
                    if pass == 0 {
                        if !(wsum > 0.0) {
                            return Err(SolveError::named(
                                s,
                                NamedMessage::with_subject("fix '", Subject::Fix(fi), "' holds nothing: its region's boundary with the part's free material is all other fixes'"),
                            ));
                        }
                        cen = cen.map(|v| v / wsum);
                    }
                }
                let size = (spread / wsum).sqrt().max(1e-6 * h);
                let (mut wr, mut wr_abs, mut g6, mut rv, mut rv_abs, mut c_all) =
                    (vec![vec![0.0; sys.ndofs]; 6], vec![vec![0.0; sys.ndofs]; 6], [0.0; 36], [0.0; 6], [0.0; 6], vec![0.0; k]);
                for &(cell, ki) in &mine {
                    let t = &clamps[ki].t;
                    let (ww, mass) = weight(&clamps[ki]);
                    let (nodes, mult) = (sys.cells[cell].nodes, sys.cells[cell].mult);
                    let held = st.values_at(fx, &nodes.map(|n| final_pos[n as usize]));
                    let m = material(&clamps[ki]);
                    let mut gw = t.gw.clone();
                    let mut gw_abs = t.gw_abs.clone();
                    for ij in 0..64 {
                        for d in (0..3).filter(|&d| fx.dofs[d]) {
                            let idx = (ij / 8) * 3 + d;
                            let term = m[ij] * held[ij % 8][d];
                            gw[idx] += term;
                            let ta = max_nonfinite(mul_dir(m[ij].abs(), held[ij % 8][d].abs(), true), term.abs());
                            gw_abs[idx] = max_nonfinite(add_dir(gw_abs[idx], ta, true), gw[idx].abs());
                        }
                    }
                    let r: Vec<Vec<f64>> = (0..6).map(|m| (0..ne).map(|i| rigid_mode(final_pos[nodes[i / 3] as usize], cen, size, m)[i % 3]).collect()).collect();
                    for m in 0..6 {
                        let wph: Vec<f64> = (0..ne).map(|i| (0..ne).map(|j| ww[i * ne + j] * r[m][j]).sum()).collect();
                        let wph_abs: Vec<f64> = (0..ne)
                            .map(|i| {
                                let s = (0..ne).fold(0.0_f64, |acc, j| add_dir(acc, mul_dir(ww[i * ne + j].abs(), r[m][j].abs(), true), true));
                                max_nonfinite(s, wph[i].abs())
                            })
                            .collect();
                        for (i, (&v, &va)) in wph.iter().zip(&wph_abs).enumerate() {
                            let dof = nodes[i / 3] as usize * 3 + i % 3;
                            let term = mult * v;
                            wr[m][dof] += term;
                            let ta = max_nonfinite(mul_dir(mult.abs(), va, true), term.abs());
                            wr_abs[m][dof] = max_nonfinite(add_dir(wr_abs[m][dof], ta, true), wr[m][dof].abs());
                        }
                        let rv_term = mult * dot(&r[m], &gw);
                        rv[m] += rv_term;
                        let rva = max_nonfinite(mul_dir(mult.abs(), dot_abs(&r[m], &gw_abs), true), rv_term.abs());
                        rv_abs[m] = max_nonfinite(add_dir(rv_abs[m], rva, true), rv[m].abs());
                        for m2 in 0..6 {
                            g6[m * 6 + m2] += mult * dot(&r[m2], &wph);
                        }
                    }
                    for (q, mo) in fx.free.iter().enumerate() {
                        let ph: Vec<V3> = nodes.iter().map(|&n| mo.at(final_pos[n as usize])).collect();
                        c_all[q] += mult * (0..64).map(|ij| mass[ij] * v3::dot(ph[ij / 8], ph[ij % 8])).sum::<f64>();
                    }
                }
                let a: Vec<[f64; 6]> = fx
                    .free
                    .iter()
                    .map(|mo| {
                        let t = mo.at(cen);
                        [t[0], t[1], t[2], mo.omega[0] * size, mo.omega[1] * size, mo.omega[2] * size]
                    })
                    .collect();
                let gram = |x: &[f64; 6], y: &[f64; 6]| (0..36).map(|ij| x[ij / 6] * g6[ij] * y[ij % 6]).sum::<f64>();
                if let Some(q) = (0..k).find(|&q| !(gram(&a[q], &a[q]) > 1e-9 * c_all[q])) {
                    return Err(no_motion(fi, q));
                }
                let (vals, vecs) = dense_sym_eigen(&g6, 6);
                let top = vals.iter().fold(0.0f64, |a, &v| a.max(v));
                let kept: Vec<usize> = (0..6).filter(|&c| vals[c] > 1e-12 * top).collect();
                let n = kept.len();
                let to_y = |x: &[f64; 6]| -> Vec<f64> { kept.iter().map(|&c| vals[c].sqrt() * (0..6).map(|m| vecs[m * 6 + c] * x[m]).sum::<f64>()).collect() };
                let from_y = |y: &[f64]| -> [f64; 6] { std::array::from_fn(|m| kept.iter().zip(y).map(|(&c, y)| vecs[m * 6 + c] / vals[c].sqrt() * y).sum()) };
                let fy: Vec<Vec<f64>> = a.iter().map(to_y).collect();
                let mut cf = vec![0.0; k * k];
                for i in 0..k {
                    for j in 0..k {
                        cf[i * k + j] = dot(&fy[i], &fy[j]);
                    }
                }
                let mut perp: Vec<f64> = (0..n * n).map(|ij| if ij / n == ij % n { 1.0 } else { 0.0 }).collect();
                let cpinv = pseudoinverse(&cf, k, |l, v| {
                    let e: Vec<f64> = (0..n).map(|d| (0..k).map(|m| v[m] * fy[m][d]).sum::<f64>() / l.sqrt()).collect();
                    for ij in 0..n * n {
                        perp[ij] -= e[ij / n] * e[ij % n];
                    }
                });
                let term = |c: [f64; 6]| -> ((f64, Vec<f64>), f64, Vec<f64>, f64) {
                    // Each dof's sum over the modes in one pass, written once: summed into zeroed vectors a
                    // mode at a time, each page was faulted in twice from every thread (read, then copied on
                    // write, flushing every core's TLB), a fifth of a pinned beam's solve.
                    let modes: Vec<usize> = (0..6).filter(|&m| c[m] != 0.0).collect();
                    let (g, g_abs): (Vec<f64>, Vec<f64>) = (0..sys.ndofs)
                        .into_par_iter()
                        .with_min_len(GRAIN)
                        .map(|i| {
                            let (mut g, mut ga) = (0.0_f64, 0.0_f64);
                            for &m in &modes {
                                let t = c[m] * wr[m][i];
                                g += t;
                                let ta = max_nonfinite(mul_dir(c[m].abs(), wr_abs[m][i], true), t.abs());
                                ga = max_nonfinite(add_dir(ga, ta, true), g.abs());
                            }
                            (g, ga)
                        })
                        .unzip();
                    let v: f64 = (0..6).map(|m| c[m] * rv[m]).sum();
                    let v_abs = (0..6).fold(0.0_f64, |acc, m| {
                        let t = c[m] * rv[m];
                        let ta = max_nonfinite(mul_dir(c[m].abs(), rv_abs[m], true), t.abs());
                        add_dir(acc, ta, true)
                    });
                    ((1.0, g), v, g_abs, max_nonfinite(v_abs, v.abs()))
                };
                let (pv, pvecs) = if n > 0 { dense_sym_eigen(&perp, n) } else { (Vec::new(), Vec::new()) };
                let first_term = terms.len();
                let mut held = Vec::new();
                let mut held_abs = Vec::new();
                for col in (0..n).filter(|&col| pv[col] > 0.5) {
                    let (t, v, ga, va) = term(from_y(&(0..n).map(|d| pvecs[d * n + col]).collect::<Vec<f64>>()));
                    held.push((t.1.clone(), v));
                    held_abs.push((ga, va));
                    terms.push(t);
                }
                let basis: Vec<[f64; 6]> = (0..n).map(|d| from_y(&(0..n).map(|e| (e == d) as u8 as f64).collect::<Vec<f64>>())).collect();
                let all = sys.folded(basis.iter().map(|&c| term(c).0).collect());
                let mut b = Vec::with_capacity(a.len());
                let mut b_abs = Vec::with_capacity(a.len());
                let mut moved = Vec::with_capacity(a.len());
                let mut moved_abs = Vec::with_capacity(a.len());
                for &am in &a {
                    let ((_, g), v, ga, va) = term(am);
                    b.push(g);
                    b_abs.push(ga);
                    moved.push(v);
                    moved_abs.push(va);
                }
                let mean = MeanHold { held, held_abs, all, basis, center: cen, size, spring_total, even };
                freed.push(Freed { fixes: vec![(fi, 0, k)], b, b_abs, c: Vec::new(), cpinv, moved, moved_abs, terms: first_term..terms.len(), mean: Some(mean) });
            }
        }
        // Rigid moving fixes coupled through shared material (`cross`) solve their free motions jointly.
        let mut group_of: Vec<usize> = (0..s.fixes.len()).collect();
        let find_root = |p: &mut [usize], mut x: usize| {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        };
        let is_rigid_moving = |fi: usize| !s.fixes[fi].free.is_empty() && !distributing[fi];
        for &(_, ki) in cross_cells {
            let cr = &cross[ki];
            if is_rigid_moving(cr.fix_a) && is_rigid_moving(cr.fix_b) {
                let (ra, rb) = (find_root(&mut group_of, cr.fix_a), find_root(&mut group_of, cr.fix_b));
                if ra != rb {
                    let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
                    group_of[hi] = lo;
                }
            }
        }
        let mut components: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
        for fi in rigid_moving {
            let r = find_root(&mut group_of, fi);
            components.entry(r).or_default().push(fi);
        }
        for comp in components.into_values() {
            let mut fixes: Vec<(usize, usize, usize)> = Vec::with_capacity(comp.len());
            let mut slot_of: Vec<Option<(usize, usize)>> = vec![None; s.fixes.len()];
            let mut k_tot = 0;
            for fi in comp {
                let k = s.fixes[fi].free.len();
                fixes.push((fi, k_tot, k));
                slot_of[fi] = Some((k_tot, k));
                k_tot += k;
            }
            let mut b = vec![vec![0.0; sys.ndofs]; k_tot];
            let mut b_abs = vec![vec![0.0; sys.ndofs]; k_tot];
            let (mut c, mut c_all, mut moved, mut moved_abs) = (vec![0.0; k_tot * k_tot], vec![0.0; k_tot], vec![0.0; k_tot], vec![0.0; k_tot]);
            // B = -uw Phi, C = Phi^T ww Phi (diagonal blocks per fix).
            for &(fi, off, _) in &fixes {
                let fx = &s.fixes[fi];
                for &(cell, ki) in clamp_cells.iter().filter(|cc| clamps[cc.1].fix == fi) {
                    let t = &clamps[ki].t;
                    let (nodes, mult) = (sys.cells[cell].nodes, sys.cells[cell].mult);
                    let (uw, ww, gw, gw_abs, mass) = (&t.kuw(), t.kww(), &t.gw, &t.gw_abs, &t.mass);
                    let phi: Vec<Vec<f64>> = fx.free.iter().map(|mo| nodes.iter().flat_map(|&n| mo.at(final_pos[n as usize])).collect()).collect();
                    for (m, ph) in phi.iter().enumerate() {
                        let gm = off + m;
                        let m_term = mult * ph.iter().zip(gw).map(|(p, g)| p * g).sum::<f64>();
                        moved[gm] += m_term;
                        let ma = max_nonfinite(mul_dir(mult.abs(), dot_abs(ph, gw_abs), true), m_term.abs());
                        moved_abs[gm] = max_nonfinite(add_dir(moved_abs[gm], ma, true), moved[gm].abs());
                        let bph: Vec<f64> = (0..ne).map(|r| -(0..ne).map(|q| uw[r * ne + q] * ph[q]).sum::<f64>()).collect();
                        let bph_abs: Vec<f64> = (0..ne)
                            .map(|r| {
                                let s = (0..ne).fold(0.0_f64, |acc, q| add_dir(acc, mul_dir(uw[r * ne + q].abs(), ph[q].abs(), true), true));
                                max_nonfinite(s, bph[r].abs())
                            })
                            .collect();
                        let wph: Vec<f64> = (0..ne).map(|r| (0..ne).map(|q| ww[r * ne + q] * ph[q]).sum()).collect();
                        for (r, (&v, &va)) in bph.iter().zip(&bph_abs).enumerate() {
                            let dof = nodes[r / 3] as usize * 3 + r % 3;
                            let term = mult * v;
                            b[gm][dof] += term;
                            let ta = max_nonfinite(mul_dir(mult.abs(), va, true), term.abs());
                            b_abs[gm][dof] = max_nonfinite(add_dir(b_abs[gm][dof], ta, true), b[gm][dof].abs());
                        }
                        for (m2, ph2) in phi.iter().enumerate() {
                            c[gm * k_tot + (off + m2)] += mult * ph2.iter().zip(&wph).map(|(p, q)| p * q).sum::<f64>();
                        }
                        c_all[gm] += mult * (0..64).map(|ij| mass[ij] * (0..3).map(|d| ph[(ij / 8) * 3 + d] * ph[(ij % 8) * 3 + d]).sum::<f64>()).sum::<f64>();
                    }
                }
                for l in lent.iter().filter(|l| l.fix == fi) {
                    let (ctr, size) = place(grid, &classified[l.from]);
                    let nodes = sys.cells[final_of[l.to] as usize].nodes;
                    let scale = self.lent_scale(sys, l);
                    let sw_abs = mul_dir(scale.abs(), l.w.abs(), true);
                    let pf = l.pf(3, ne);
                    for (m, mo) in fx.free.iter().enumerate() {
                        let gm = off + m;
                        let ph = mo.at(at_xi(ctr, size, l.t.xi));
                        for col in 0..ne {
                            let dof = nodes[col / 3] as usize * 3 + col % 3;
                            let inner: f64 = (0..3).map(|a| pf[a * ne + col] * ph[a]).sum();
                            let inner_abs = (0..3).fold(0.0_f64, |acc, a| add_dir(acc, mul_dir(pf[a * ne + col].abs(), ph[a].abs(), true), true));
                            let term = scale * l.w * inner;
                            b[gm][dof] -= term;
                            let ta = max_nonfinite(mul_dir(sw_abs, max_nonfinite(inner_abs, inner.abs()), true), term.abs());
                            b_abs[gm][dof] = max_nonfinite(add_dir(b_abs[gm][dof], ta, true), b[gm][dof].abs());
                        }
                    }
                }
            }
            // Off-diagonal C blocks from shared material between coupled fixes.
            if fixes.len() > 1 {
                for &(cell, ki) in cross_cells {
                    let cr = &cross[ki];
                    let (Some((off_a, _)), Some((off_b, _))) = (slot_of[cr.fix_a], slot_of[cr.fix_b]) else { continue };
                    let (nodes, mult) = (sys.cells[cell].nodes, sys.cells[cell].mult);
                    let (fa, fb) = (&s.fixes[cr.fix_a], &s.fixes[cr.fix_b]);
                    let phi_a: Vec<Vec<f64>> = fa.free.iter().map(|mo| nodes.iter().flat_map(|&n| mo.at(final_pos[n as usize])).collect()).collect();
                    let phi_b: Vec<Vec<f64>> = fb.free.iter().map(|mo| nodes.iter().flat_map(|&n| mo.at(final_pos[n as usize])).collect()).collect();
                    for (mb, phb) in phi_b.iter().enumerate() {
                        let wph: Vec<f64> = (0..ne).map(|r| (0..ne).map(|q| cr.kww[r * ne + q] * phb[q]).sum()).collect();
                        for (ma, pha) in phi_a.iter().enumerate() {
                            let val = mult * pha.iter().zip(&wph).map(|(p, q)| p * q).sum::<f64>();
                            c[(off_a + ma) * k_tot + (off_b + mb)] += val;
                            c[(off_b + mb) * k_tot + (off_a + ma)] += val;
                        }
                    }
                }
            }
            for &(fi, off, k) in &fixes {
                if let Some(m) = (0..k).find(|&m| !(c[(off + m) * k_tot + (off + m)] > 1e-9 * c_all[off + m])) {
                    return Err(no_motion(fi, m));
                }
            }
            let first_term = terms.len();
            let cols: Vec<usize> = (0..k_tot).collect();
            let cpinv = release_terms(&c, k_tot, &cols, &b, sys.ndofs, &mut terms);
            freed.push(Freed { fixes, b, b_abs, c, cpinv, moved, moved_abs, terms: first_term..terms.len(), mean: None });
        }
        Ok((freed, terms))
    }
}

pub(super) fn free_supports(model: &Model, sys: &mut System, f: &mut [f64], f_abs: &mut [f64]) -> Result<Vec<Freed>, SolveError> {
    let (freed, terms) = model.freeing(sys)?;
    sys.lowrank = sys.folded(terms).into();
    for fr in &freed {
        if let Some(mean) = &fr.mean {
            for ((g, v), (g_abs, v_abs)) in mean.held.iter().zip(&mean.held_abs) {
                if *v == 0.0 && *v_abs == 0.0 {
                    continue;
                }
                let (v, va) = (*v, *v_abs);
                f.par_iter_mut().with_min_len(GRAIN).zip(f_abs.par_iter_mut()).zip(g).zip(g_abs).for_each(|(((f, fa), &g), &ga)| {
                    let term = v * g;
                    *f += term;
                    let ta = max_nonfinite(mul_dir(va, ga, true), term.abs());
                    *fa = max_nonfinite(add_dir(*fa, ta, true), f.abs());
                });
            }
            continue;
        }
        let k = fr.b.len();
        for (i, (bi, bi_abs)) in fr.b.iter().zip(&fr.b_abs).enumerate() {
            let w: f64 = (0..k).map(|j| fr.cpinv[i * k + j] * fr.moved[j]).sum();
            let w_abs = max_nonfinite(
                (0..k).fold(0.0_f64, |acc, j| {
                    let prod = fr.cpinv[i * k + j] * fr.moved[j];
                    let pa = max_nonfinite(mul_dir(fr.cpinv[i * k + j].abs(), fr.moved_abs[j], true), prod.abs());
                    add_dir(acc, pa, true)
                }),
                w.abs(),
            );
            if w != 0.0 || w_abs != 0.0 {
                f.iter_mut().zip(f_abs.iter_mut()).zip(bi).zip(bi_abs).for_each(|(((f, fa), &b), &ba)| {
                    let term = w * b;
                    *f -= term;
                    let ta = max_nonfinite(mul_dir(w_abs, ba, true), term.abs());
                    *fa = max_nonfinite(add_dir(*fa, ta, true), f.abs());
                });
            }
        }
    }
    Ok(freed)
}
