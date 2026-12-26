//! Each held cell's terms: its free stiffness and geometry, its holds' clamps, and its bound.

use crate::cells::{ALPHA, MIN_FRACTION, place, void_stiffness};
use crate::element::{element_basis, full_moments, laminate_extended, laminate_matrix, shape_n, signs, traction, uncondensed};
use crate::laminate::Laminate;
use crate::numerics::max_nonfinite;
use crate::occupancy::at_xi;
use crate::solve::PENALTY;
use crate::solve::holds::{Clamp, Cross, FixMask, clamp, material_of};
use crate::solve::settle::Cells;
use crate::solve::study::Study;
use crate::{Physics, hold};
use ink_core::V3;
use std::collections::HashMap;

use super::{Built, CellTerms, Reads, axis, parts_in, trace_axes, trace_mask};

impl CellTerms<'_> {
    /// With no `constants`, only the cell's bound.
    pub(super) fn build(&self, ci: usize, constants: Option<&HashMap<usize, f64>>) -> Built {
        let CellTerms { reads, held_parts, lent, lent_to, absorbed, inert } = *self;
        let Reads { st, cells, tables, ref slivers } = *reads;
        let Study { s, ndof, ne, ref grid, ref distributing, .. } = *st;
        let Cells { ref classified, ref cell_nodes, .. } = *cells;
        let basis = element_basis(s.physics);
        let fm = full_moments();
        let on = parts_in(held_parts, ci);
        let (c, table) = (&classified[ci], tables.get(&ci));
        let (ctr, size) = place(grid, c);
        let half = 0.5 * size;
        let phys = reads.phys_of(c);
        // A sliver under MIN_FRACTION skips incompatible modes: condensed that thin they ran to 1e15.
        let stiff = |m: &[f64; 27], lam: Option<&Laminate>| -> Vec<f64> {
            let sliver = m[0] < MIN_FRACTION * 8.0 * c.coef;
            match (lam, phys) {
                (Some(lam), Physics::Elastic { .. }) if sliver => uncondensed(&laminate_extended(lam, &m.map(|v| v / c.coef)).expect("an elastic basis").0, half),
                (None, Physics::Elastic { nu }) if sliver => uncondensed(&basis.extended(nu, m).expect("an elastic basis").0, half),
                (Some(lam), _) => laminate_matrix(lam, s.physics, &m.map(|v| v / c.coef), half),
                (None, _) => basis.matrix(phys, m, half),
            }
        };
        let lam_where = |keep: &dyn Fn(&[usize], FixMask) -> bool| -> Option<Laminate> {
            let l = c.lam.as_deref()?;
            let (v, a) = table.map_or((0.0, 0.0), |t| t.shares.iter().filter(|x| keep(&t.fixes, x.0)).fold((0.0, 0.0), |(v, a), x| (v + x.1, a + x.2)));
            Some(Laminate { fa: if v > 0.0 { a / v } else { l.fa }, ..l.clone() })
        };
        let full: Vec<f64> = match c.lam.as_deref() {
            Some(lam) => laminate_matrix(lam, s.physics, &fm, half),
            None => basis.matrix(phys, &fm, half).iter().map(|v| v * c.coef).collect(),
        };
        let mat = material_of(c);
        let is_absorbed = absorbed.contains_key(&ci);
        let free_where = |keep: &dyn Fn(&[usize], FixMask) -> bool| if is_absorbed { [0.0; 27] } else { reads.material_where(ci, keep) };
        let (free, lam_free) = (free_where(&|_, mask| mask == 0), lam_where(&|_, mask| mask == 0));
        let holds = on.iter().any(|p| p.vol > 0.0);
        let any_free = free[0] > 1e-9 * mat[0];
        let void = void_stiffness(c.frac);
        let kf: Vec<f64> = match (holds, &c.moments) {
            (false, None) => full.clone(),
            (false, Some(m)) => stiff(m, c.lam.as_deref()).iter().zip(&full).map(|(k, f)| k + void * f).collect(),
            (true, _) if any_free => stiff(&free, lam_free.as_ref()).iter().zip(&full).map(|(k, f)| k + void * f).collect(),
            (true, _) => full.iter().map(|f| void * f).collect(),
        };
        let corners: Vec<V3> = (0..8).map(|i| at_xi(ctr, size, signs(i))).collect();
        let mut terms: Vec<hold::Terms> = on.iter().map(|_| hold::Terms::zero(ndof)).collect();
        let mut cross: HashMap<(usize, usize), Vec<f64>> = HashMap::new();
        // Held material's stiffness counts on free axes only where its holder does not move (a beam on a
        // roller's pivot did not converge counting it whole).
        let mut k_act = kf.clone();
        // Material in several regions is held on each axis by the first that holds it, free on the rest.
        if let Some(tb) = table {
            let index = |fi: usize| on.iter().position(|p| p.fix == fi);
            let mut at: HashMap<usize, Vec<f64>> = HashMap::new();
            let mut held_pieces: Vec<(FixMask, [f64; 27])> = tb.pieces.iter().filter(|p| p.0 != 0).copied().collect();
            if !is_absorbed {
                for &(fi, weight) in slivers.get().and_then(|s| s.get(&ci)).into_iter().flat_map(|s| &s.held) {
                    if let Some(b) = tb.fixes.iter().position(|&f| f == fi) {
                        let mask = (1 as FixMask) << b;
                        crate::solve::holds::add(&mut held_pieces, mask, tb.pieces[0].1, weight);
                    }
                }
            }
            for (mask, m) in held_pieces.iter().filter(|p| p.1[0] > 1e-12 * 8.0 * c.coef) {
                let owner = reads.owners(tb, *mask);
                let all_held = (0..ndof).all(|d| owner[d].is_some());
                let multi_owner = owner[..ndof].iter().flatten().any(|&o| owner[..ndof].iter().flatten().any(|&o2| o2 != o));
                let has_free = owner[..ndof].iter().flatten().any(|&o| !s.fixes[o].free.is_empty());
                if all_held && !(multi_owner && has_free) {
                    continue;
                }
                for &fi in owner.iter().flatten() {
                    at.entry(fi).or_insert_with(|| st.values_at(&s.fixes[fi], &corners).iter().flat_map(|v| v[..ndof].to_vec()).collect());
                }
                let first = index(tb.fixes[mask.trailing_zeros() as usize]);
                let kb = stiff(m, lam_where(&|_, b| b == *mask).as_ref());
                let still = (0..tb.fixes.len()).all(|b| mask >> b & 1 == 0 || s.fixes[tb.fixes[b]].free.is_empty());
                for i in 0..ne {
                    for j in 0..ne {
                        let v = kb[i * ne + j];
                        match (owner[i % ndof], owner[j % ndof]) {
                            (None, None) => {
                                if let Some(k) = first {
                                    terms[k].kh[i * ne + j] += v;
                                }
                                if still {
                                    k_act[i * ne + j] += v;
                                }
                            }
                            (None, Some(o)) => {
                                if let Some(k) = index(o) {
                                    terms[k].kuw_mut()[i * ne + j] += v;
                                    let term = v * at[&o][j];
                                    terms[k].gu[i] -= term;
                                    let ta = ink_core::interval::mul_dir(v.abs(), at[&o][j].abs(), true);
                                    let ta = max_nonfinite(ta, term.abs());
                                    terms[k].gu_abs[i] = ink_core::interval::add_dir(terms[k].gu_abs[i], ta, true);
                                }
                            }
                            (Some(o), Some(o2)) => {
                                if let Some(k) = index(o) {
                                    if o == o2 {
                                        terms[k].kww_mut()[i * ne + j] += v;
                                    } else if o < o2 && (!s.fixes[o].free.is_empty() || !s.fixes[o2].free.is_empty()) {
                                        cross.entry((o, o2)).or_insert_with(|| vec![0.0; ne * ne])[i * ne + j] += v;
                                    }
                                    let term = v * at[&o2][j];
                                    terms[k].gw[i] += term;
                                    let ta = ink_core::interval::mul_dir(v.abs(), at[&o2][j].abs(), true);
                                    let ta = max_nonfinite(ta, term.abs());
                                    terms[k].gw_abs[i] = ink_core::interval::add_dir(terms[k].gw_abs[i], ta, true);
                                }
                            }
                            (Some(_), None) => {}
                        }
                    }
                }
            }
        }
        // A trace's traction reads material free of its own held axes, keyed by axis mask so traces with
        // different axes in one cell never union their masks.
        let mut mask_used = [false; 8];
        for p in on {
            for t in &p.traces {
                mask_used[trace_mask(trace_axes(t))] = true;
            }
        }
        let fluxes: [Option<Box<dyn Fn(V3, V3) -> Vec<f64> + Send + Sync + '_>>; 8] = std::array::from_fn(|mask| {
            if !mask_used[mask] {
                return None;
            }
            let axes = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0];
            let keep = reads.free_on(axes);
            let only_free = table.is_none_or(|t| t.pieces.iter().all(|q| keep(&t.fixes, q.0) == (q.0 == 0)));
            let (gf, lam) = if only_free { (free, lam_free.clone()) } else { (free_where(&keep), lam_where(&keep)) };
            Some(traction(basis, phys, &gf, c.coef, size, lam.as_ref()))
        });
        let traces: Vec<hold::Trace> = on.iter().enumerate().flat_map(|(k, p)| p.traces.iter().map(move |t| hold::Trace { hold: k, ..*t })).collect();
        // A cell none of whose pieces lends is built once at unit constant and scaled (`Terms::at`); one
        // that lends is rebuilt with its own and its lenders' constants.
        let alone = constants.is_none() && on.iter().all(|p| p.traces.iter().zip(&p.lenders).all(|(t, &l)| l == usize::MAX && t.wt != 0.0));
        let constant = |k: usize| constants.and_then(|g| g.get(&k)).copied().unwrap_or(0.0);
        let gammas: Vec<f64> = on
            .iter()
            .flat_map(|p| {
                p.traces.iter().zip(&p.lenders).map(move |(t, &l)| {
                    if l == usize::MAX && t.wt == 0.0 {
                        PENALTY * c.coef / size
                    } else {
                        let keep = if l == usize::MAX { 1.0 } else { t.wt / t.w };
                        if alone { 1.0 } else { keep * constant(ci) + (1.0 - keep) * constant(l) }
                    }
                })
            })
            .collect();
        let pass = match (alone, constants) {
            (true, _) => hold::Nitsche::Both,
            (false, None) => hold::Nitsche::Bound,
            (false, Some(_)) => hold::Nitsche::Terms,
        };
        let (held, mut gram) = if traces.is_empty() {
            (Vec::new(), vec![0.0; ne * ne])
        } else {
            let flux = |t: &hold::Trace| fluxes[trace_mask(trace_axes(t))].as_ref().map_or_else(|| vec![0.0; ndof * ne], |f| f(t.xi, t.n));
            hold::nitsche(ndof, &traces, &flux, on.len(), &gammas, pass)
        };
        // Symmetric to the bit (`hold::nitsche`): the upper triangle summed, then mirrored.
        let lenders = if constants.is_none() { lent_to.get(&ci).map_or(&[][..], |v| &v[..]) } else { &[] };
        for l in lenders.iter().map(|&i| &lent[i]) {
            let pf = l.pf(ndof, ne);
            for i in 0..ne {
                for j in i..ne {
                    gram[i * ne + j] += l.w * (0..ndof).map(|a| pf[a * ne + i] * pf[a * ne + j]).sum::<f64>();
                }
            }
        }
        if !lenders.is_empty() {
            for i in 0..ne {
                for j in 0..i {
                    gram[i * ne + j] = gram[j * ne + i];
                }
            }
        }
        let bound = if constants.is_none() && gram.iter().any(|v| *v != 0.0) { hold::largest(ndof, &k_act, &gram) } else { 0.0 };
        if constants.is_none() && !alone {
            return (ci, None, Vec::new(), Vec::new(), bound, false);
        }
        for (t, n) in terms.iter_mut().zip(held) {
            if let Some(n) = n {
                t.add(&if alone { n.at(2.0 * bound) } else { n });
            }
        }
        for (p, t) in on.iter().zip(terms.iter_mut()) {
            let fx = &s.fixes[p.fix];
            t.add(&hold::penalty_with_abs(ndof, &fx.dofs, if distributing[p.fix] { &[0.0; 64] } else { &p.m }, &p.g, Some(&p.g_abs), ALPHA * c.coef / (size * size)));
            if !any_free && p.vol > 0.0 {
                let held_at: Vec<usize> = (0..8).filter(|&k| (0..ndof).any(|d| fx.dofs[d] && inert[cell_nodes[ci][k] as usize][d])).collect();
                let values = st.values_at(fx, &held_at.iter().map(|&k| corners[k]).collect::<Vec<V3>>());
                for (&k, v) in held_at.iter().zip(&values) {
                    let (mut m, mut g) = ([0.0; 64], vec![0.0; ne]);
                    m[k * 8 + k] = 1.0;
                    let axes: [bool; 3] = std::array::from_fn(|d| d < ndof && fx.dofs[d] && inert[cell_nodes[ci][k] as usize][d]);
                    (0..ndof).filter(|&d| axes[d]).for_each(|d| g[k * ndof + d] = v[d]);
                    t.add(&hold::penalty(ndof, &axes, &m, &g, PENALTY * c.coef * size / 8.0));
                }
            }
        }
        let spring = ALPHA * c.coef / (size * size);
        let mut clamps: Vec<Clamp> =
            on.iter().zip(terms).map(|(p, t)| Clamp { vol: p.vol, hn: p.hn, whole: p.whole || is_absorbed, spring: Some((spring, p.m)), ..clamp(ci, p.fix, t) }).collect();
        // Shared material on shared axes: tie moving rigid fixes directly by beta |P (w_a - w_b)|^2 / 2
        // (leaving free material untouched); one stationary fix holds the moving one's held value alone.
        if let Some(tb) = table {
            for (a, pa) in on.iter().enumerate() {
                for pb in on[a + 1..].iter().filter(|pb| pb.fix != pa.fix) {
                    let (fa, fb) = (&s.fixes[pa.fix], &s.fixes[pb.fix]);
                    let (Some(ba), Some(bb)) = (tb.fixes.iter().position(|&f| f == pa.fix), tb.fixes.iter().position(|&f| f == pb.fix)) else { continue };
                    if fa.free.is_empty() && fb.free.is_empty() {
                        continue;
                    }
                    let axes: [bool; 3] = std::array::from_fn(|d| d < ndof && fa.dofs[d] && fb.dofs[d]);
                    if !axes.iter().any(|a| *a) {
                        continue;
                    }
                    let shared: Vec<&(FixMask, V3, f64, V3)> = tb.held.iter().filter(|x| x.0 >> ba & 1 == 1 && x.0 >> bb & 1 == 1).collect();
                    let vol: f64 = shared.iter().map(|x| x.2).sum();
                    if vol <= 0.0 {
                        continue;
                    }
                    let mut m = [0.0; 64];
                    for x in &shared {
                        (0..64).for_each(|ij| m[ij] += x.2 * shape_n(ij / 8, x.1) * shape_n(ij % 8, x.1));
                    }
                    let beta = PENALTY * c.coef * size / vol;
                    let at: Vec<V3> = shared.iter().map(|x| x.3).collect();
                    if !fa.free.is_empty() && !fb.free.is_empty() {
                        if !distributing[pa.fix] && !distributing[pb.fix] {
                            let (va, vb) = (st.values_at(fa, &at), st.values_at(fb, &at));
                            let (mut ga, mut ga_abs) = (vec![0.0; ne], vec![0.0; ne]);
                            for ((x, v_a), v_b) in shared.iter().zip(&va).zip(&vb) {
                                for i in 0..8 {
                                    let w = x.2 * shape_n(i, x.1);
                                    let wa = ink_core::interval::mul_dir(x.2.abs(), shape_n(i, x.1).abs(), true);
                                    for d in (0..ndof).filter(|&d| axes[d]) {
                                        let diff = v_a[d] - v_b[d];
                                        let term = w * diff;
                                        let idx = i * ndof + d;
                                        ga[idx] += term;
                                        let diff_abs = ink_core::interval::add_dir(v_a[d].abs(), v_b[d].abs(), true);
                                        let ta = ink_core::interval::mul_dir(wa, diff_abs, true);
                                        let ta = max_nonfinite(ta, term.abs());
                                        ga_abs[idx] = ink_core::interval::add_dir(ga_abs[idx], ta, true);
                                    }
                                }
                            }
                            let gb: Vec<f64> = ga.iter().map(|&v| -v).collect();
                            let ta = hold::penalty_with_abs(ndof, &axes, &m, &ga, Some(&ga_abs), beta).held_value_alone();
                            let tb_t = hold::penalty_with_abs(ndof, &axes, &m, &gb, Some(&ga_abs), beta).held_value_alone();
                            clamps.push(clamp(ci, pa.fix, ta));
                            clamps.push(clamp(ci, pb.fix, tb_t));
                            let (lo, hi) = if pa.fix < pb.fix { (pa.fix, pb.fix) } else { (pb.fix, pa.fix) };
                            let ck = cross.entry((lo, hi)).or_insert_with(|| vec![0.0; ne * ne]);
                            for ij in 0..64 {
                                for d in (0..ndof).filter(|&d| axes[d]) {
                                    let (r, col) = ((ij / 8) * ndof + d, (ij % 8) * ndof + d);
                                    ck[r * ne + col] -= beta * m[ij];
                                }
                            }
                        } else {
                            for p in [pa, pb] {
                                let fx = &s.fixes[p.fix];
                                let (mut g, mut g_abs) = (vec![0.0; ne], vec![0.0; ne]);
                                for (x, v) in shared.iter().zip(st.values_at(fx, &at)) {
                                    for i in 0..8 {
                                        let w = x.2 * shape_n(i, x.1);
                                        let wa = ink_core::interval::mul_dir(x.2.abs(), shape_n(i, x.1).abs(), true);
                                        for d in (0..ndof).filter(|&d| axes[d]) {
                                            let term = w * v[d];
                                            let idx = i * ndof + d;
                                            g[idx] += term;
                                            let ta = ink_core::interval::mul_dir(wa, v[d].abs(), true);
                                            let ta = max_nonfinite(ta, term.abs());
                                            g_abs[idx] = ink_core::interval::add_dir(g_abs[idx], ta, true);
                                        }
                                    }
                                }
                                clamps.push(clamp(ci, p.fix, hold::penalty_with_abs(ndof, &axes, &m, &g, Some(&g_abs), beta)));
                            }
                        }
                        continue;
                    }
                    // `by` holds `moving`'s free motions on both's axes: beta |P (w - g_by)|^2 / 2.
                    let (moving, by) = if fa.free.is_empty() { (pb.fix, pa.fix) } else { (pa.fix, pb.fix) };
                    let (fm, fby) = (&s.fixes[moving], &s.fixes[by]);
                    let (vm, vb) = (st.values_at(fm, &at), st.values_at(fby, &at));
                    let (mut g, mut g_abs) = (vec![0.0; ne], vec![0.0; ne]);
                    for ((x, gm), gb) in shared.iter().zip(&vm).zip(&vb) {
                        for i in 0..8 {
                            let w = x.2 * shape_n(i, x.1);
                            let wa = ink_core::interval::mul_dir(x.2.abs(), shape_n(i, x.1).abs(), true);
                            for d in (0..ndof).filter(|&d| axes[d]) {
                                let diff = gm[d] - gb[d];
                                let term = w * diff;
                                let idx = i * ndof + d;
                                g[idx] += term;
                                let diff_abs = ink_core::interval::add_dir(gm[d].abs(), gb[d].abs(), true);
                                let ta = ink_core::interval::mul_dir(wa, diff_abs, true);
                                let ta = max_nonfinite(ta, term.abs());
                                g_abs[idx] = ink_core::interval::add_dir(g_abs[idx], ta, true);
                            }
                        }
                    }
                    let t = hold::penalty_with_abs(ndof, &axes, &m, &g, Some(&g_abs), beta).held_value_alone();
                    clamps.push(Clamp { other: Some(by), ..clamp(ci, moving, t) });
                }
            }
        }
        let mut cross_out: Vec<Cross> = cross.into_iter().map(|((fix_a, fix_b), kww)| Cross { cell: ci, fix_a, fix_b, kww }).collect();
        cross_out.sort_unstable_by_key(|c| (c.fix_a, c.fix_b));
        // Geometric stiffness per held axis uses material outside the regions holding it (else a y-guide
        // left no free z material and the beam buckled 13% over Euler).
        let mut axes = [false; 3];
        for p in on.iter().filter(|p| p.vol > 0.0) {
            (0..ndof).for_each(|d| axes[d] |= s.fixes[p.fix].dofs[d] || is_absorbed);
        }
        let per_axis: [[f64; 27]; 3] = std::array::from_fn(|d| {
            if !axes[d] {
                return [0.0; 27];
            }
            let f = free_where(&reads.free_on(axis(d)));
            if f[0] > 1e-9 * mat[0] { f.map(|v| v / c.coef) } else { [0.0; 27] }
        });
        (ci, holds.then(|| (std::sync::Arc::new(kf), Box::new((free.map(|v| if any_free { v / c.coef } else { 0.0 }), per_axis, axes)))), clamps, cross_out, bound, true)
    }
}
