//! A field fix's holds, cell by cell: each sample's material under the fixes whose regions reach it.

use crate::cells::{K, cell_box, lattice, place};
use crate::element::shape_n;
use crate::eval::{Ctx, eval_interval};
use crate::numerics::max_nonfinite;
use crate::occupancy::{
    Cov, Faces, at_xi, clipped_cov, occupied_centroid, occupied_parts_with_tangents, planes_part, region_faces, sets_part, spread_moments, unit_normal, unit_plane,
};
use crate::octree::Cell;
use crate::report::{NamedMessage, Subject};
use crate::solve::SolveError;
use crate::solve::settle::Cells;
use crate::solve::study::Study;
use crate::tape::Tape;
use crate::{RegionSel, hold};
use ink_core::{V3, interval, v3};
use rayon::prelude::*;

use super::{CellHolds, FixMask, HeldPart, MAX_CELL_FIXES, MAX_SAMPLE_CROSSING, add, contradiction, held_part, on_face, sample_coefs};

pub(super) fn field_holds(st: &Study, cells: &Cells, field: &[usize], held_parts: &mut Vec<HeldPart>) -> Result<std::collections::HashMap<usize, CellHolds>, SolveError> {
    let Study { s, ctx, ndof, ne, ref grid, ref xis, ref distributing, .. } = *st;
    let Cells { ref classified, depth, .. } = *cells;
    let padded_box = |b: [interval::I; 3]| -> [interval::I; 3] {
        let pad = 1e-9 * grid.h;
        b.map(|i| interval::I::new(i.lo - pad, i.hi + pad))
    };
    // Pre-screen each field fix on coarse 8x8x8 grid blocks so cells far outside skip per-cell
    // interval evals and cells strictly inside skip both per-cell interval evals and `region_faces`.
    const BLOCK: i64 = 8;
    let block_key = |idx: [i64; 3]| idx.map(|v| v.div_euclid(BLOCK));
    let block_states: Vec<ink_core::hash::FxMap<[i64; 3], u8>> = if classified.len() >= 512 && !field.is_empty() {
        let mut uniq_blocks: Vec<[i64; 3]> = classified.iter().map(|c| block_key(c.idx)).collect();
        uniq_blocks.sort_unstable();
        uniq_blocks.dedup();
        field
            .iter()
            .map(|&fi| {
                let RegionSel::Field(rt) = &s.fixes[fi].region else {
                    return ink_core::hash::FxMap::default();
                };
                uniq_blocks
                    .par_iter()
                    .map(|&bk| {
                        let lo = grid.pos(bk.map(|v| v * BLOCK));
                        let hi = grid.pos(bk.map(|v| (v + 1) * BLOCK));
                        let bx: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lo[a], hi[a]));
                        let iv = eval_interval(rt, ctx, padded_box(bx), None);
                        let state = if iv.lo > 0.0 {
                            0u8 // strictly outside
                        } else if iv.hi < 0.0 {
                            2u8 // strictly inside
                        } else {
                            1u8 // boundary / crossing
                        };
                        (bk, state)
                    })
                    .collect()
            })
            .collect()
    } else {
        Vec::new()
    };
    let found: Vec<(usize, CellHolds, Vec<HeldPart>, Option<(usize, usize, V3, f64, f64)>)> = classified
        .par_iter()
        .enumerate()
        .filter_map(|(ci, c)| {
            if let Err(e) = crate::solve::halt() {
                return Some(Err(e));
            }
            let (ctr, size) = place(grid, c);
            let cell_box = cell_box(ctr, size);
            let bk = block_key(c.idx);
            // Padded a rounding past the box: a region face on the cell plane, a rounding short,
            // is this cell's to trace. Coordinate-space, so downscaled far fields never slip in.
            let mut reach: Vec<usize> = Vec::new();
            let mut inside_all: Vec<bool> = Vec::new();
            for (fj, &fi) in field.iter().enumerate() {
                let RegionSel::Field(rt) = &s.fixes[fi].region else { continue };
                let bstate = block_states.get(fj).and_then(|m| m.get(&bk).copied()).unwrap_or(1);
                if bstate == 0 {
                    continue;
                }
                if bstate == 2 {
                    reach.push(fi);
                    inside_all.push(true);
                } else {
                    let iv = eval_interval(rt, ctx, padded_box(cell_box), None);
                    if iv.lo <= 0.0 {
                        reach.push(fi);
                        inside_all.push(iv.hi < 0.0);
                    }
                }
            }
            if reach.is_empty() {
                return None;
            }
            if reach.len() > MAX_CELL_FIXES {
                return Some(Err(format!(
                    "cell near {:?} mm is reached by {} field fixes (at most {} supported in one cell)",
                    ctr.map(|v| (v * 1000.0).round() / 1000.0),
                    reach.len(),
                    MAX_CELL_FIXES,
                )
                .into()));
            }
            let rts: Vec<&Tape> = reach
                .iter()
                .map(|&fi| match &s.fixes[fi].region {
                    RegionSel::Field(rt) => &**rt,
                    RegionSel::Face { .. } => unreachable!("a field's region"),
                })
                .collect();
            let (sub, to_xi) = (size / K as f64, 2.0 / size);
            let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
            let tape = c.tape.as_deref().unwrap_or(&s.shape);
            let whole = sub * sub / 12.0;
            let (mat, mg): (Vec<(f64, V3, Cov)>, Vec<[f64; 4]>) = if c.frac < 1.0 {
                occupied_parts_with_tangents(tape, ctx, &pts, size)
            } else {
                (vec![(1.0, [0.0; 3], [whole, whole, whole, 0.0, 0.0, 0.0]); pts.len()], vec![[-1.0, 0.0, 0.0, 0.0]; pts.len()])
            };
            // A laminate's moments are its mean's; its stiffness is its own.
            let co = if c.moments.is_some() && c.lam.is_none() && c.frac < 1.0 {
                let occ: Vec<(f64, V3, Cov)> = mat.iter().zip(xis).map(|(&(o, off, cov), xi)| (o, std::array::from_fn(|a| xi[a] + off[a] * to_xi), cov)).collect();
                sample_coefs(st, c, &st.material_pts(tape, size, &pts, xis, &occ, Some(c.mask)))
            } else if c.moments.is_some() && c.lam.is_none() {
                st.coef_at(&pts)
            } else {
                vec![c.coef; pts.len()]
            };
            // No share is rounded to all or none: a sample 3% free counted all held left seams.
            // A cell its bound proves strictly inside is held whole, without `region_faces`: exact,
            // where a sample's tangent plane past a concave rim could cut a corner of it free.
            let regs: Vec<(Vec<f64>, Vec<V3>, Vec<Faces>)> = rts
                .iter()
                .zip(&inside_all)
                .map(|(&rt, &all_in)| {
                    if all_in {
                        (vec![1.0; pts.len()], vec![[0.0; 3]; pts.len()], (0..pts.len()).map(|_| Faces { planes: Vec::new(), any: false, read: Vec::new() }).collect())
                    } else {
                        let (share, mut faces) = region_faces(rt, ctx, &pts, size, c.lam.is_none(), false);
                        let mut shares: Vec<f64> = share.iter().map(|x| x.0.clamp(0.0, 1.0)).collect();
                        // Read off tangent planes, a region a gap away from a curved part in the same sample overlaps it.
                        for k in (0..pts.len()).filter(|&k| c.mask >> k & 1 == 1 && mat[k].0 > 0.0 && mat[k].0 < 1.0) {
                            if shares[k] > 0.0 && shares[k] < 1.0 && clear_of(rt, tape, ctx, pts[k], sub) {
                                (shares[k], faces[k]) = (0.0, Faces { planes: Vec::new(), any: false, read: Vec::new() });
                            }
                        }
                        (shares, share.iter().map(|x| x.1).collect(), faces)
                    }
                })
                .collect();
            // The free part is summed over samples too: as the cell's less the held samples, a
            // 0.5% free part had indefinite moments.
            let mut pieces = vec![(0 as FixMask, [0.0; 27])];
            let (mut held, mut bound, mut shares) = (Vec::new(), vec![Vec::new(); reach.len()], Vec::<(FixMask, f64, f64)>::new());
            let mut free_any = false;
            // A laminate's material shares per combination: the free part's are not the cell's
            // (held 0.05 mm off a k 0.2/200 face, a bar read 4.4 K hot).
            let face = c.lam.as_deref().and_then(|l| Some((l.n, l.d?)));
            let mut share = |k: usize, mask: FixMask, v: f64, planes: &[[f64; 4]], whole_sample: bool| {
                let Some((n, d)) = face else { return };
                let g = [v3::dot(n, xis[k]) - d, n[0] * to_xi, n[1] * to_xi, n[2] * to_xi];
                let first = (!whole_sample).then_some(&mg[k]);
                let all = planes_part(first, planes, sub).0;
                let a = if g[0].abs() > 0.5 * sub * 3f64.sqrt() * v3::norm([g[1], g[2], g[3]]) || all <= 0.0 {
                    (g[0] < 0.0) as u8 as f64
                } else if first.is_none() && planes.is_empty() {
                    crate::query::occupancy(&g, [sub; 3])
                } else {
                    planes_part(first, &[planes, &[g][..]].concat(), sub).0 / all
                };
                match shares.iter_mut().find(|x| x.0 == mask) {
                    Some(x) => (x.1, x.2) = (x.1 + v, x.2 + v * a),
                    None => shares.push((mask, v, v * a)),
                }
            };
            for k in (0..pts.len()).filter(|&k| c.mask >> k & 1 == 1 && mat[k].0 > 0.0) {
                let (sv, so, scov) = mat[k];
                // Within 1e-9 of whole is whole: a face on the cell plane left samples 1 - 1e-15.
                let whole_sample = sv > 1.0 - 1e-9;
                let inside = (0..reach.len()).filter(|&j| regs[j].0[k] >= 1.0).fold(0 as FixMask, |m, j| m | (1 as FixMask) << j);
                let crossing: Vec<usize> = (0..reach.len()).filter(|&j| regs[j].0[k] > 0.0 && regs[j].0[k] < 1.0).collect();
                let xi_of = |d: V3| -> V3 { std::array::from_fn(|a| xis[k][a] + d[a] * to_xi) };
                let moments = |d: V3, cov: &Cov| spread_moments(xi_of(d), &cov.map(|v| v * to_xi * to_xi));
                if inside == 0 && crossing.is_empty() {
                    free_any = true;
                    share(k, 0, sv, &[], whole_sample);
                    add(&mut pieces, 0, moments(so, &scov), 8.0 / pts.len() as f64 * co[k] * sv);
                } else {
                    // Split exactly across one plane, by points across more; coincident planes split
                    // as one (by points, a clamp written as three one-axis fixes read 0.045% soft).
                    let mut across: Vec<(FixMask, usize)> = Vec::new();
                    for &j in &crossing {
                        let one = |i: usize| (regs[i].2[k].planes.len() == 1).then(|| unit_plane(&regs[i].2[k].planes[0])).flatten().map(|(n, d)| [-d, n[0], n[1], n[2]]);
                        let gj = one(j);
                        match across.iter_mut().find(|(_, i)| gj.zip(one(*i)).is_some_and(|(gj, gi)| gi.iter().zip(&gj).all(|(a, b)| (a - b).abs() <= 1e-12 * (1.0 + sub)))) {
                            Some(a) => a.0 |= (1 as FixMask) << j,
                            None => across.push(((1 as FixMask) << j, j)),
                        }
                    }
                    if across.len() > MAX_SAMPLE_CROSSING {
                        return Some(Err(format!(
                            "sample near {:?} mm is crossed by {} distinct field-fix boundaries (at most {} supported in one sample)",
                            pts[k].map(|v| (v * 1000.0).round() / 1000.0),
                            across.len(),
                            MAX_SAMPLE_CROSSING,
                        )
                        .into()));
                    }
                    let parts: Vec<(FixMask, f64, V3, Cov, Vec<[f64; 4]>)> = match across[..] {
                        [] => vec![(inside, sv, so, scov, Vec::new())],
                        [(m, j)] if whole_sample && regs[j].2[k].planes.len() == 1 => {
                            let (r, g) = (regs[j].0[k], regs[j].2[k].planes[0]);
                            let away = g.map(|v| -v);
                            vec![
                                (inside | m, r, regs[j].1[k], clipped_cov(&g, sub), vec![g]),
                                (inside, 1.0 - r, occupied_centroid(&away, sub), clipped_cov(&away, sub), vec![away]),
                            ]
                        }
                        _ => {
                            let mut out: Vec<(FixMask, f64, V3, Cov, Vec<[f64; 4]>)> = (0..(1 as FixMask) << across.len())
                                .map(|t| {
                                    let first = (!whole_sample).then_some(&mg[k]);
                                    let single = across.iter().all(|&(_, j)| regs[j].2[k].planes.len() == 1);
                                    let planes: Vec<[f64; 4]> = if single {
                                        across.iter().enumerate().map(|(q, &(_, j))| regs[j].2[k].planes[0].map(|v| if t >> q & 1 == 1 { v } else { -v })).collect()
                                    } else {
                                        Vec::new()
                                    };
                                    let (v, d, cov) = sets_part(first, &across.iter().enumerate().map(|(q, &(_, j))| regs[j].2[k].set(t >> q & 1 == 1)).collect::<Vec<_>>(), sub);
                                    (across.iter().enumerate().filter(|(q, _)| t >> q & 1 == 1).fold(inside, |m, (_, &(a, _))| m | a), v, d, cov, planes)
                                })
                                .collect();
                            let total: f64 = out.iter().map(|p| p.1).sum();
                            if total > 0.0 {
                                out.iter_mut().for_each(|p| p.1 *= sv / total);
                            }
                            out
                        }
                    };
                    for (mask, v, d, cov, planes) in parts.into_iter().filter(|p| p.1 > 0.0) {
                        add(&mut pieces, mask, moments(d, &cov), 8.0 / pts.len() as f64 * co[k] * v);
                        share(k, mask, v, &planes, whole_sample);
                        if mask == 0 {
                            free_any = true;
                        } else {
                            held.push((mask, xi_of(d), v * sub.powi(3), v3::add(pts[k], d)));
                        }
                    }
                }
                // Each region boundary through the sample, on axes no other region holds there; of a
                // shared boundary, the first's (else that axis was held twice).
                for (j, pi) in (0..reach.len()).flat_map(|j| (0..regs[j].2[k].planes.len()).map(move |pi| (j, pi))) {
                    let fj = &regs[j].2[k];
                    let g = fj.planes[pi];
                    let Some(n) = unit_normal(&g).map(|n| n.map(|v| -v)) else { continue };
                    let mut clips: Vec<[f64; 4]> = if whole_sample { Vec::new() } else { vec![mg[k]] };
                    clips.extend(fj.planes.iter().enumerate().filter(|(q, _)| *q != pi).map(|(_, o)| if fj.any { o.map(|v| -v) } else { *o }));
                    // A plane on a sample face is traced by exactly one of the two samples, decided
                    // from the face centre's lattice place so both compute one number; if that
                    // sample lacks the plane (a region corner), the other traces it.
                    let owns = |axis: usize, side: f64| {
                        let (cl, cs) = lattice(c, depth);
                        let at = [k % K, (k / K) % K, k / (K * K)];
                        let unit = grid.h / ((2 * K as i64) << depth) as f64;
                        let face: V3 = std::array::from_fn(|a| {
                            let l = cl[a] * 2 * K as i64 + cs * (2 * at[a] as i64 + 1) + if a == axis { side as i64 * cs } else { 0 };
                            grid.origin[a] + unit * l as f64
                        });
                        let rt = rts[j];
                        let at_face = crate::eval::eval_grads(rt, ctx, &[face])[0];
                        if (at_face[0] > 0.0) == (g[0] < 0.0) {
                            return true;
                        }
                        let on_edge = match unit_plane(&at_face) {
                            Some((_, d)) => d.abs() <= 1e-6 * sub,
                            None => at_face[0] == 0.0,
                        };
                        if !on_edge {
                            return false;
                        }
                        // The other sample's plane as it reads it, placed as its own cell places it.
                        let mut o = at.map(|v| v as i64);
                        o[axis] += side as i64;
                        let other: Faces = if (0..K as i64).contains(&o[axis]) {
                            regs[j].2[(o[0] + K as i64 * (o[1] + K as i64 * o[2])) as usize].clone()
                        } else {
                            let mut low = cl;
                            low[axis] += side as i64 * cs;
                            o[axis] = o[axis].rem_euclid(K as i64);
                            let idx: [i64; 3] = std::array::from_fn(|a| low[a] >> depth);
                            if eval_interval(rt, ctx, padded_box(grid.cell_box(Cell { i: idx, size: 1 })), None).lo > 0.0 {
                                return true;
                            }
                            let lo = grid.pos(idx);
                            let ctr: V3 = std::array::from_fn(|a| lo[a] + size * (((low[a] - (idx[a] << depth)) / cs) as f64 + 0.5));
                            region_faces(rt, ctx, &[at_xi(ctr, size, xis[(o[0] + K as i64 * (o[1] + K as i64 * o[2])) as usize])], size, c.lam.is_none(), false).1.remove(0)
                        };
                        let Some((mn, md)) = unit_plane(&g) else { return true };
                        let same = |o: &[f64; 4]| {
                            unit_plane(o).is_some_and(|(on, od)| (0..3).all(|a| (mn[a] - on[a]).abs() <= 1e-6) && (md - od - mn[axis] * side * sub).abs() <= 1e-6 * sub)
                        };
                        !other.planes.iter().any(same)
                    };
                    let piece = hold::polygon_points(&hold::plane_piece(&g, sub, &clips, &owns));
                    // A region face on the part's own face has air beyond: no held/free edge (traced,
                    // a rod held under its round face read 0.7% stiff). Per point, so curved works.
                    let on_part: Vec<bool> = if whole_sample || piece.is_empty() {
                        vec![false; piece.len()]
                    } else {
                        let rt = rts[j];
                        let at: Vec<V3> = piece.iter().map(|p| v3::add(pts[k], p.0)).collect();
                        let (region, part) = (crate::eval::eval_grads(rt, ctx, &at), crate::eval::eval_grads(tape, ctx, &at));
                        region.iter().zip(&part).zip(&at).map(|((r, m), &q)| on_face(q, &g, r, m, sub)).collect()
                    };
                    for ((d, w), _) in piece.into_iter().zip(on_part).filter(|x| !x.1) {
                        let mut axes = s.fixes[reach[j]].dofs;
                        for i in (0..reach.len()).filter(|&i| i != j && !distributing[reach[i]]) {
                            let at = regs[i].2[k].at(d);
                            if regs[i].0[k] >= 1.0 || at < -1e-9 * sub || (at.abs() <= 1e-9 * sub && i < j) {
                                (0..3).for_each(|a| axes[a] &= !s.fixes[reach[i]].dofs[a]);
                            }
                        }
                        if (0..ndof).any(|a| axes[a]) {
                            bound[j].push((xi_of(d), w, n, v3::add(pts[k], d), axes, k));
                        }
                    }
                }
            }
            if held.is_empty() && bound.iter().all(|b| b.is_empty()) {
                return None;
            }
            // A distributing hold's material is free material.
            let rigid = (0..reach.len()).filter(|&j| !distributing[reach[j]]).fold(0 as FixMask, |m, j| m | (1 as FixMask) << j);
            if pieces.iter().any(|p| p.0 & !rigid != 0) {
                free_any |= pieces.iter().any(|p| p.0 != 0 && p.0 & rigid == 0 && p.1[0] > 0.0);
                let mut merged = vec![(0 as FixMask, [0.0; 27])];
                for (mask, m) in pieces {
                    add(&mut merged, mask & rigid, m, 1.0);
                }
                pieces = merged;
                let mut kept: Vec<(FixMask, f64, f64)> = Vec::new();
                for (mask, v, a) in shares {
                    match kept.iter_mut().find(|x| x.0 == mask & rigid) {
                        Some(x) => (x.1, x.2) = (x.1 + v, x.2 + a),
                        None => kept.push((mask & rigid, v, a)),
                    }
                }
                shares = kept;
            }
            if !free_any {
                pieces[0].1 = [0.0; 27];
            }
            let mut parts = Vec::new();
            for (j, &fi) in reach.iter().enumerate() {
                let fx = &s.fixes[fi];
                let mine: Vec<&(FixMask, V3, f64, V3)> = held.iter().filter(|x| x.0 >> j & 1 == 1).collect();
                if mine.is_empty() && bound[j].is_empty() {
                    continue;
                }
                let values = st.values_at(fx, &mine.iter().map(|x| x.3).chain(bound[j].iter().map(|x| x.3)).collect::<Vec<V3>>());
                let mut p = held_part(ne, ci, fi, Vec::new());
                // A distributing hold keeps only int N_i N_j, for its weights (`freeing`).
                for (&&(mask, xi, dv, _), v) in mine.iter().zip(&values) {
                    let n: [f64; 8] = std::array::from_fn(|i| shape_n(i, xi));
                    if !distributing[fi] {
                        p.vol += dv;
                    }
                    for i in 0..8 {
                        for d in (0..ndof).filter(|&d| fx.dofs[d] && !distributing[fi]) {
                            let term = dv * n[i] * v[d];
                            let idx = i * ndof + d;
                            p.g[idx] += term;
                            let term_abs = ink_core::interval::mul_dir(ink_core::interval::mul_dir(dv.abs(), n[i].abs(), true), v[d].abs(), true);
                            let ta = max_nonfinite(term_abs, term.abs());
                            p.g_abs[idx] = ink_core::interval::add_dir(p.g_abs[idx], ta, true);
                            if (0..j).all(|b| mask >> b & 1 == 0 || !s.fixes[reach[b]].dofs[d]) {
                                p.hn[d][i] += dv * n[i];
                            }
                        }
                        for jj in 0..8 {
                            p.m[i * 8 + jj] += dv * n[i] * n[jj];
                        }
                    }
                }
                p.whole = !distributing[fi] && (0..pts.len()).filter(|&k| c.mask >> k & 1 == 1 && mat[k].0 > 0.0).all(|k| regs[j].0[k] >= 1.0);
                p.samples = bound[j].iter().map(|b| b.5).collect();
                p.traces = bound[j]
                    .iter()
                    .zip(&values[mine.len()..])
                    .map(|(b, v)| hold::Trace {
                        hold: 0,
                        xi: b.0,
                        w: b.1,
                        wt: b.1,
                        n: b.2,
                        v: *v,
                        p: std::array::from_fn(|a| std::array::from_fn(|q| if a == q && a < ndof && b.4[a] { 1.0 } else { 0.0 })),
                    })
                    .collect();
                parts.push(p);
            }
            let clash = held.iter().filter(|h| h.2 > 0.0 && h.0.count_ones() > 1).find_map(|h| {
                let on: Vec<usize> = (0..reach.len()).filter(|&j| h.0 >> j & 1 == 1).map(|j| reach[j]).collect();
                let vals: Vec<[f64; 3]> = on.iter().map(|&f| st.values_at(&s.fixes[f], &[h.3])[0]).collect();
                (0..on.len()).flat_map(|a| (a + 1..on.len()).map(move |b| (a, b))).find_map(|(a, b)| {
                    let (fa, fb) = (&s.fixes[on[a]], &s.fixes[on[b]]);
                    if !(fa.free.is_empty() && fb.free.is_empty()) {
                        return None;
                    }
                    (0..ndof).filter(|&d| fa.dofs[d] && fb.dofs[d]).find_map(|d| {
                        let (x, y) = (vals[a][d], vals[b][d]);
                        ((x - y).abs() > 1e-9 * x.abs().max(y.abs()).max(1e-12)).then_some((on[a], on[b], h.3, x, y))
                    })
                })
            });
            Some(Ok((ci, CellHolds { fixes: reach, pieces, held, shares }, parts, clash)))
        })
        .collect::<Result<Vec<_>, SolveError>>()?;
    let mut tables: std::collections::HashMap<usize, CellHolds> = std::collections::HashMap::new();
    for (ci, table, parts, clash) in found {
        if let Some((a, b, at, x, y)) = clash {
            return Err(contradiction(s, a, Some(b), at, x, y));
        }
        held_parts.extend(parts);
        tables.insert(ci, table);
    }
    if let Some(&fi) = field.iter().find(|&&fi| !touches(st, cells, &tables, fi)) {
        return Err(SolveError::named(s, NamedMessage::with_subject("fix '", Subject::Fix(fi), "' touches no material (its region and the shape do not overlap)")));
    }
    // Only a shared hold, a body force or a region load reaching this cell can
    // read its samples again. Use the same cell test as region_load.
    if s.body.is_none() {
        for (&ci, table) in &mut tables {
            if table.fixes.len() == 1 && !s.loads.iter().any(|l| l.pressure.is_none() && st.region_overlaps(&l.region, classified[ci].idx)) {
                table.held = Vec::new();
            }
        }
    }
    Ok(tables)
}

/// Whether fix `fi`'s region overlaps material in a cell it holds, certified by `overlap`. One cell
/// shows it: the cells holding the most of it are asked first, a few at a time, since a cell its
/// region only grazes can halve a sheet of boxes to the floor (the topology bracket's part, held
/// at a wall its layout leaves in places: 19 minutes of a 20 minute run asking every cell).
pub(super) fn touches(st: &Study, cells: &Cells, tables: &std::collections::HashMap<usize, CellHolds>, fi: usize) -> bool {
    let Study { s, ctx, ref grid, .. } = *st;
    let RegionSel::Field(rt) = &s.fixes[fi].region else { return false };
    let mut asked: Vec<(f64, usize)> = tables
        .iter()
        .filter_map(|(&ci, t)| {
            let j = t.fixes.iter().position(|&f| f == fi)?;
            Some((t.held.iter().filter(|h| h.0 >> j & 1 == 1).map(|h| h.2).sum(), ci))
        })
        .collect();
    asked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    asked.chunks(4 * rayon::current_num_threads()).any(|some| {
        some.par_iter().any(|&(_, ci)| {
            let c = &cells.classified[ci];
            let (ctr, size) = place(grid, c);
            let (lo, hi): (V3, V3) = (std::array::from_fn(|a| ctr[a] - 0.5 * size), std::array::from_fn(|a| ctr[a] + 0.5 * size));
            overlap(rt, c.tape.as_deref().unwrap_or(&s.shape), ctx, lo, hi, size / K as f64 * f64::EPSILON.sqrt())
        })
    })
}

/// Whether bounds show that the region holds none of the material in the sample of side `sub` about `p`.
fn clear_of(rt: &Tape, shape: &Tape, ctx: &Ctx, p: V3, sub: f64) -> bool {
    const LEAST: f64 = 1.0 / 16.0;
    let mut open = vec![(p, 0.5)];
    while let Some((p, half)) = open.pop() {
        let b: [interval::I; 3] = p.map(|v| interval::I::new(v - half * sub, v + half * sub));
        if eval_interval(rt, ctx, b, None).lo > 0.0 || eval_interval(shape, ctx, b, None).lo > 0.0 {
            continue;
        }
        if half <= LEAST {
            return false;
        }
        let q = 0.5 * half;
        open.extend((0..8).map(|k| (std::array::from_fn(|a| p[a] + if k >> a & 1 == 1 { q * sub } else { -q * sub }), q)));
    }
    true
}

/// Region and material overlap, certified by intervals on boxes halved down to
/// sqrt(eps) of a sample: point probes missed a 1e-6 mm hold at an end face.
pub(super) fn overlap(rt: &Tape, shape: &Tape, ctx: &Ctx, lo: V3, hi: V3, finest: f64) -> bool {
    let b: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lo[a], hi[a]));
    let (r, m) = (eval_interval(rt, ctx, b, None), eval_interval(shape, ctx, b, None));
    if r.lo > 0.0 || m.lo > 0.0 {
        return false;
    }
    if (r.hi <= 0.0 && m.hi <= 0.0) || hi[0] - lo[0] <= finest {
        return true;
    }
    let mid: V3 = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a]));
    (0..8).any(|q| {
        let (l, h): (V3, V3) = (std::array::from_fn(|a| if q >> a & 1 == 0 { lo[a] } else { mid[a] }), std::array::from_fn(|a| if q >> a & 1 == 0 { mid[a] } else { hi[a] }));
        overlap(rt, shape, ctx, l, h, finest)
    })
}
