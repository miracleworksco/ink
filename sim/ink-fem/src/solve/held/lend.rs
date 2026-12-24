//! Traction a held cell lends across a face to the cell that carries its free material, and the free
//! slivers left behind a hold.

use crate::cells::{LEND, MIN_FRACTION, place, touching};
use crate::element::{element_basis, traction};
use crate::hold;
use crate::occupancy::at_xi;
use crate::solve::holds::{HeldPart, material_of};
use crate::solve::parted::{barriers, parted_from};
use crate::solve::settle::shares_material;
use crate::solve::study::Study;
use ink_core::{V3, eval, v3};
use rayon::prelude::*;
use std::collections::HashMap;

use super::{LIP_VOLUME, Lent, Reads, Slivers, axis, cell_box, clear_past, free_exit, halved, lip_end, parts_in, trace_axes, trace_mask};

pub(super) fn lend(reads: &Reads, held_parts: &mut [HeldPart]) -> (Vec<Lent>, Vec<(usize, usize, hold::Trace)>) {
    let Reads { st, cells, tables, .. } = *reads;
    let Study { s, ndof, ne, ref grid, ref distributing, .. } = *st;
    let classified = &cells.classified;
    let classified_at = |idx: [i64; 3]| cells.classified_at(st, idx);
    let basis = element_basis(s.physics);
    let bar = barriers(st);
    type TractionFn = Box<dyn Fn(V3, V3) -> Vec<f64> + Sync>;
    let parts_out: Vec<(Vec<Lent>, Vec<(usize, usize, hold::Trace)>)> = held_parts
        .par_iter_mut()
        .map_init(HashMap::<(usize, usize), TractionFn>::new, |tractions, p| {
            if p.traces.is_empty() {
                return (Vec::new(), Vec::new());
            }
            let mut lent: Vec<Lent> = Vec::new();
            let mut untraced: Vec<(usize, usize, hold::Trace)> = Vec::new();
            p.lenders = vec![usize::MAX; p.traces.len()];
            // A distributing hold carries weight alone: no traction to lend.
            if distributing[p.fix] {
                return (lent, untraced);
            }
            let c = &classified[p.cell];
            let (ctr, size) = place(grid, c);
            let mat0 = material_of(c)[0];
            let mut own_by_mask: [Option<([f64; 27], f64)>; 8] = [None; 8];
            // Lenders must be free of every hold: free of this hold's axes alone, a guide-held cell lent a
            // constant 850,000 times a cell's.
            // A refined cell can meet a different parent only through a parent face
            // it reaches. Keep the original z/y/x order for equidistant lenders.
            let parents = |a: usize| {
                let low = c.idx[a] - i64::from(c.sub[a] == 0);
                let high = c.idx[a] + i64::from(c.sub[a] + 1 == 1 << c.level);
                low..=high
            };
            let free = |k: usize| reads.share(k, [true; 3]);
            // Only a touching cell sharing its material, not a held laminate: across a gap or into another
            // material, or across a hold that parts them, the lent traction moved with the wrong body.
            let beside: Vec<(usize, V3, f64, f64)> = parents(2)
                .flat_map(|z| parents(1).flat_map(move |y| parents(0).flat_map(move |x| classified_at([x, y, z]))))
                .filter(|&k| k != p.cell && touching(c, &classified[k]) && !parted_from(st, &bar, cells, p.cell, k))
                .map(|k| {
                    let (kc, sk) = place(grid, &classified[k]);
                    (k, kc, sk, free(k))
                })
                .collect();
            let lenders: Vec<(usize, V3, f64, f64)> =
                beside.iter().copied().filter(|l| (classified[l.0].lam.is_none() || !tables.contains_key(&l.0)) && shares_material(c, &classified[l.0])).collect();
            let mut none: Vec<bool> = vec![false; p.traces.len()];
            // A fix holding every axis rigidly can hold a lip whole without dropping a free axis's stiffness.
            let fx = &s.fixes[p.fix];
            let whole_hold = fx.dofs[..ndof].iter().all(|&d| d) && !fx.normal && fx.free.is_empty() && fx.film.is_none();
            // Penalty traces whose lip the part's face closes within the cell, with its thickness.
            let mut lip_ends: Vec<(usize, f64)> = Vec::new();
            let mut cell_tape = None;
            for (i, ((t, lender), none)) in p.traces.iter_mut().zip(p.lenders.iter_mut()).zip(none.iter_mut()).enumerate() {
                let axes = trace_axes(t);
                let mask = trace_mask(axes);
                let (own_material, own) = *own_by_mask[mask].get_or_insert_with(|| {
                    let m = reads.material_where(p.cell, &reads.free_on(axes));
                    (m, m[0] / mat0)
                });
                // Own share: (depth along the free normal, at most twice the free share)^2. Any power >= 1 bounds
                // the cell's constant as its free material vanishes; squared, the own share's part vanishes too.
                let reach: f64 = t.n.iter().map(|v| v.abs()).sum();
                let depth = (1.0 + v3::dot(t.n, t.xi) / reach).min(2.0 * own).clamp(0.0, 1.0);
                // A guide can bound a retained sliver's broad face: the cell-wall distance overstates its free material.
                let span = if c.frac < MIN_FRACTION && own_material[0] > 0.0 {
                    let centre = [own_material[1], own_material[3], own_material[9]].map(|m| m / own_material[0]);
                    2.0 * (v3::dot(t.n, v3::sub(t.xi, centre)) / reach).abs()
                } else {
                    f64::INFINITY
                };
                let shallow = span < 2.0 * MIN_FRACTION;
                let depth = if shallow { depth.min(span) } else { depth };
                let keep = depth.powi(2);
                if keep >= 1.0 {
                    continue;
                }
                // Lender: a cell at least `LEND` free, preferring the one the free normal exits into, then the
                // nearest, within a cell of its size; else the exit cell where freer (a lip beyond a hold's face).
                let q = at_xi(ctr, size, t.xi);
                let over = reads.over(p.cell, t);
                // Only on the piece's free side; 3 is a whole lender cell beyond its face, in its coordinates.
                let near = |l: &&(usize, V3, f64, f64)| v3::dot(v3::sub(l.1, q), t.n) < 0.0 && (0..3).all(|a| ((q[a] - l.1[a]) * 2.0 / l.2).abs() <= 3.0 + 1e-9);
                let Some(&(k, kc, sk, _)) = lenders
                    .iter()
                    .filter(|l| l.3 >= LEND)
                    .filter(near)
                    .min_by(|a, b| (Some(b.0) == over).cmp(&(Some(a.0) == over)).then(v3::norm(v3::sub(a.1, q)).total_cmp(&v3::norm(v3::sub(b.1, q)))))
                    .or_else(|| lenders.iter().filter(near).find(|l| Some(l.0) == over && l.3 > free(p.cell) && l.3 >= MIN_FRACTION))
                else {
                    if shallow {
                        // Penalty on the held axes: a sliver's traction needs a penalty unbounded as its depth vanishes.
                        t.wt = 0.0;
                        continue;
                    }
                    // A trace with almost no free material can still hold the field across the cell boundary.
                    if depth < 2.0 * MIN_FRACTION {
                        // Free material beyond on the hold's axes, of any material: its field carries past the piece.
                        let free_beyond = (0..ndof).any(|d| t.p[d][d] != 0.0 && beside.iter().filter(near).any(|l| reads.share(l.0, axis(d)) >= MIN_FRACTION));
                        let ct = cell_tape.get_or_insert_with(|| st.local.tape_over(&cell_box(ctr, size)));
                        let past = eval::eval_point(ct, st.ctx, v3::sub(q, v3::scale(t.n, free_exit(t, size))));
                        let retained_lip = over.is_some_and(|k| classified[k].frac < MIN_FRACTION && past < 0.0);
                        if let Some(d) = (whole_hold && free_beyond && own < MIN_FRACTION && past > 0.0).then(|| lip_end(st, q, t.n, free_exit(t, size))).flatten() {
                            lip_ends.push((i, d));
                        }
                        if retained_lip || (free_beyond && own < MIN_FRACTION) {
                            // Finite penalty: dropping the hold frees a retained lip's shared nodes, and lending
                            // all its traction to a nearly held cell gives a huge bound.
                            t.wt = 0.0;
                        } else {
                            *none = !free_beyond;
                        }
                    }
                    continue;
                };
                let tr = tractions.entry((k, mask)).or_insert_with(|| {
                    let b = &classified[k];
                    let lender_mat = reads.material_where(k, &reads.free_on(axes));
                    traction(basis, reads.phys_of(b), &lender_mat, b.coef, sk, b.lam.as_deref())
                });
                let f = tr(std::array::from_fn(|a| (q[a] - kc[a]) * 2.0 / sk), t.n);
                let pf = (0..ndof * ne).map(|r| (0..ndof).map(|d| t.p[r / ne][d] * f[d * ne + r % ne]).sum()).collect();
                lent.push(Lent { from: p.cell, to: k, fix: p.fix, t: *t, w: t.w * (1.0 - keep), pf });
                t.wt = t.w * keep;
                *lender = k;
            }
            // A lip the part's face closes within the cell, under MIN_FRACTION of it, is held with a fix holding
            // every axis (in error by its thickness): a penalty on its face pinned the nodes it shares with the
            // free material beyond the hold (a 0.2 mm plate held 1e-5 short of its face read 0.11% stiff in 584
            // iterations for 52). Only if every trace of the cell's hold edge closes it, at one thickness, nothing
            // of the part lies past it in the cell, and it is all of the cell's free material.
            if !lip_ends.is_empty() && lip_ends.len() == p.traces.len() {
                let thickest = lip_ends.iter().map(|x| x.1).fold(0.0, f64::max);
                let lip: f64 = lip_ends.iter().map(|&(i, d)| p.traces[i].w * d).sum();
                let free = reads.free_of(p.cell)[0] / (8.0 * c.coef) * size.powi(3);
                let n = p.traces[0].n;
                let qs: Vec<V3> = p.traces.iter().map(|t| at_xi(ctr, size, t.xi)).collect();
                if lip_ends.iter().all(|x| x.1 > 0.9 * thickest) && p.traces.iter().all(|t| t.n == n) && clear_past(st, ctr, size, &qs, n, thickest) && free <= LIP_VOLUME * lip {
                    for &(i, _) in &lip_ends {
                        p.traces[i].wt = p.traces[i].w;
                        none[i] = true;
                    }
                }
            }
            untraced.extend(p.traces.iter().zip(&none).filter(|x| *x.1).map(|x| (p.cell, p.fix, *x.0)));
            let mut at = none.iter();
            p.traces.retain(|_| !*at.next().expect("a trace's"));
            let mut at = none.iter();
            p.lenders.retain(|_| !*at.next().expect("a trace's"));
            (lent, untraced)
        })
        .collect();
    let mut lent: Vec<Lent> = Vec::new();
    let mut untraced: Vec<(usize, usize, hold::Trace)> = Vec::new();
    for (l, u) in parts_out {
        lent.extend(l);
        untraced.extend(u);
    }
    (lent, untraced)
}

pub(super) fn slivers_behind(
    reads: &Reads,
    held_parts: &[HeldPart],
    untraced: &[(usize, usize, hold::Trace)],
    absorbed: &HashMap<usize, f64>,
) -> (HashMap<usize, Slivers>, HashMap<usize, f64>) {
    let Study { ctx, ref grid, .. } = *reads.st;
    let classified = &reads.cells.classified;
    let mut by_fix: HashMap<usize, Vec<(usize, f64)>> = HashMap::new();
    for (ci, fi, t) in untraced.iter().filter(|x| !absorbed.contains_key(&x.0)) {
        let c = &classified[*ci];
        let (ctr, size) = place(grid, c);
        let q = at_xi(ctr, size, t.xi);
        let exit = free_exit(t, size);
        let ct = reads.st.local.tape_over(&cell_box(ctr, size));
        let inside = |d: f64| eval::eval_point(&ct, ctx, std::array::from_fn(|a| q[a] - t.n[a] * d)) <= 0.0;
        let hi = if inside(exit) { exit } else { halved(0.0, exit, inside).1 };
        if hi > 0.0 && hi.is_finite() {
            let fixes = by_fix.entry(*ci).or_default();
            if let Some((_, v)) = fixes.iter_mut().find(|(f, _)| f == fi) {
                *v += t.w * hi;
            } else {
                fixes.push((*fi, t.w * hi));
            }
        }
    }
    // Trace volumes use another quadrature than the material: partition the free quadrature with
    // nonnegative weights so its moments stay positive semidefinite.
    by_fix
        .into_iter()
        .filter_map(|(ci, mut held)| {
            let c = &classified[ci];
            let frac = reads.free_of(ci)[0] / (8.0 * c.coef);
            let free = frac * place(grid, c).1.powi(3);
            let all: f64 = held.iter().map(|x| x.1).sum();
            if free <= 0.0 || all <= 0.0 {
                return None;
            }
            // A penalty-only trace cannot carry a sub-floor remainder: the untraced fixes take it.
            let on = parts_in(held_parts, ci);
            let absorb = frac < MIN_FRACTION && on.iter().all(|p| p.traces.iter().zip(&p.lenders).all(|(t, &l)| t.wt == 0.0 && l == usize::MAX));
            let scale = if absorb { all } else { free.max(all) };
            held.iter_mut().for_each(|(_, v)| *v /= scale);
            Some(((ci, Slivers { remaining: 1.0 - all / scale, held }), (ci, free * (all / scale))))
        })
        .unzip()
}
