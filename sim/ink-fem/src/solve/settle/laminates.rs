//! Laminates fitted in cut cells, and the interfaces the cells step across, glue, or share with a
//! coarser grid.

use crate::cells::{ALL, K, PROPERTY_SHRINK, place, rounded};
use crate::eval::eval_points;
use crate::laminate;
use crate::laminate::Laminate;
use crate::occupancy::{Classified, at_xi, glued_gap, spread_moments};
use crate::solve::study::{Study, same, width};
use ink_core::V3;
use rayon::prelude::*;

/// Pieces are separated by an empty sample, so a boundary point belongs to at most one.
fn in_piece(xi: V3, mask: u64) -> bool {
    let range = |v: f64| {
        let u = (v + 1.0) * 0.5 * K as f64;
        let lo = ((u - 1e-12).floor() as isize).clamp(0, (K - 1) as isize) as usize;
        let hi = ((u + 1e-12).floor() as isize).clamp(0, (K - 1) as isize) as usize;
        lo..=hi
    };
    for iz in range(xi[2]) {
        for iy in range(xi[1]) {
            for ix in range(xi[0]) {
                if mask >> (ix + K * iy + K * K * iz) & 1 == 1 {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn laminates(st: &Study, classified: &mut [Classified]) {
    let Study { s, ctx, w_q, ref grid, ref xis, .. } = *st;
    let laminates: Vec<Option<(Box<Laminate>, Option<[f64; 27]>)>> = classified
        .par_iter()
        .map(|c| {
            let (ctr, size) = place(grid, c);
            if c.unconfirmed_material || !st.stiffness_varies(ctr, size) {
                return None;
            }
            let (weight, moments, sample_pts) = match (&c.tape, &c.moments) {
                (Some(t), Some(_)) => {
                    let (pts, occ, _) = st.sampled(t, ctr, size);
                    let mut m = [0.0; 27];
                    let mut w = vec![0.0; 64];
                    for (i, &(o, xi, cov)) in occ.iter().enumerate() {
                        if c.mask >> i & 1 == 1 {
                            w[i] = o;
                            for (m, v) in m.iter_mut().zip(spread_moments(xi, &cov)) {
                                *m += w_q * o * v;
                            }
                        }
                    }
                    let spts = st.solid_sample_pts(t, size, &pts, &occ);
                    (w, Some(m), Some(spts))
                }
                _ => (vec![1.0; 64], None, None),
            };
            let key = |at: &[V3]| -> Vec<Option<(f64, f64)>> {
                let pts: Vec<V3> = at.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
                let mats = st.coef_at(&pts).into_iter().zip(st.nu_at(&pts));
                match &c.tape {
                    Some(t) => {
                        let mut sv = Vec::new();
                        eval_points(t, ctx, &pts, &mut sv);
                        at.iter().zip(sv).zip(mats).map(|((&xi, s), m)| (in_piece(xi, c.mask) && s <= 0.0).then_some(m)).collect()
                    }
                    None => mats.map(Some).collect(),
                }
            };
            let sample_keys: Option<Vec<Option<(f64, f64)>>> = sample_pts.as_ref().map(|spts| {
                let mut out = vec![None; spts.len()];
                let (idx, pts): (Vec<usize>, Vec<V3>) = spts.iter().enumerate().filter_map(|(i, p)| (c.mask >> i & 1 == 1).then_some(*p).flatten().map(|q| (i, q))).unzip();
                if !pts.is_empty() {
                    let cs = st.coef_at(&pts);
                    let ns = st.nu_at(&pts);
                    for ((i, c), n) in idx.into_iter().zip(cs).zip(ns) {
                        out[i] = Some((c, n));
                    }
                }
                out
            });
            let mut lam = laminate::measure(&key, &same, &weight, sample_keys.as_deref())?;
            if let Some(y) = &s.strength {
                let pts: Vec<V3> = match &sample_pts {
                    Some(spts) => spts.iter().zip(&weight).filter_map(|(p, &w)| (w > 0.0).then_some(*p).flatten()).collect(),
                    None => xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect(),
                };
                if !pts.is_empty() {
                    let mut ys = Vec::new();
                    eval_points(y, ctx, &pts, &mut ys);
                    let keys: Vec<(f64, f64)> = st.coef_at(&pts).into_iter().zip(st.nu_at(&pts)).collect();
                    let one = |a: bool| -> Option<f64> {
                        let of: Vec<f64> = keys.iter().zip(&ys).filter(|(k, _)| lam.is_a(**k, &same) == a).map(|(_, &y)| y).collect();
                        let first = *of.first()?;
                        of.iter().all(|&y| same(y, first)).then_some(first)
                    };
                    lam.yields = one(true).zip(one(false)).map(|(a, b)| [a, b]);
                }
            }
            Some((Box::new(lam), moments))
        })
        .collect();
    for (c, l) in classified.iter_mut().zip(laminates) {
        if let Some((lam, m)) = l {
            (c.coef, c.nu) = lam.mean();
            if let Some(m) = m {
                c.moments = Some(m.map(|v| v * c.coef));
            }
            c.lam = Some(lam);
        }
    }
}

/// A laminate normal this far off an axis is still flat along the cells: the fit's rounding.
const FLAT_NORMAL: f64 = 1e-9;

/// An interface the cells step across rather than lie along is a stair on every grid, outside the
/// grid error: a soft band turned 1 degree in a pulled bar read 36 times its stress.
pub(super) fn stepped(st: &Study, classified: &[Classified]) -> Option<(usize, V3)> {
    let Study { s, ref grid, ref xis, .. } = *st;
    if s.coef_const.is_some() {
        return None;
    }
    let held: Vec<(usize, Option<(usize, u8)>)> = classified
        .par_iter()
        .enumerate()
        .filter(|(_, c)| c.moments.is_none())
        .filter_map(|(i, c)| {
            let (ctr, size) = place(grid, c);
            if width(&st.hulls(ctr, size)[0]) == 0.0 || !st.material_held(ctr, size, c.level) {
                return None;
            }
            let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
            Some((i, st.layered(&st.coef_at(&pts), ALL)?))
        })
        .collect();
    let slab = |i: usize, a: usize| (a, classified[i].level, classified[i].idx[a], classified[i].sub[a]);
    let mut slabs: std::collections::HashMap<(usize, u8, i64, u16), Option<u8>> = std::collections::HashMap::new();
    for (i, l) in &held {
        if let Some((a, bits)) = l {
            slabs.entry(slab(*i, *a)).and_modify(|b| *b = b.filter(|b| b == bits)).or_insert(Some(*bits));
        }
    }
    let mut off: Vec<usize> = held.iter().filter(|(i, l)| l.is_none_or(|(a, _)| slabs[&slab(*i, a)].is_none())).map(|h| h.0).collect();
    // A face fitted off the axes steps across the cells even where every slab reads alike:
    // turned 1 degree, it moves less than a sample across one.
    off.extend(
        classified
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.lam.as_deref().is_some_and(|l| {
                    let mut n = l.n.map(f64::abs);
                    n.sort_by(f64::total_cmp);
                    n[0].hypot(n[1]) > FLAT_NORMAL
                })
            })
            .map(|(i, _)| i),
    );
    off.sort_unstable();
    off.dedup();
    off.first().map(|&i| (off.len(), rounded(place(grid, &classified[i]).0)))
}

pub(super) fn glued(st: &Study, classified: &[Classified]) -> Option<(usize, V3, f64)> {
    let Study { s, ctx, ref grid, ref xis, ref local, .. } = *st;
    let mut cut: Vec<&Classified> = classified.iter().filter(|c| c.moments.is_some() && c.partial != 0).collect();
    cut.dedup_by_key(|c| (c.idx, c.level, c.sub));
    let glued_cells: Vec<(f64, V3)> = cut
        .par_iter()
        .filter_map(|c| {
            let t = c.tape.as_ref().expect("a cut cell's tape");
            let (ctr, size) = place(grid, *c);
            let pts: Vec<V3> = xis.iter().map(|&xi| at_xi(ctr, size, xi)).collect();
            glued_gap(t, &s.shape, Some(local), ctx, &pts, c.partial, size, ctr)
        })
        .collect();
    glued_cells.iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|&(w, at)| (glued_cells.len(), rounded(at), (w * 1000.0).round() / 1000.0))
}

/// A whole-cell interface parallel to a wall, on a plane a claim's grid shares with the next
/// coarser one, is placed alike on both, so the grids' difference misses its error.
pub(super) fn interface_shared(st: &Study, classified: &[Classified]) -> Option<(usize, V3, f64)> {
    let Study { s, h, ref grid, ref props, .. } = *st;
    if props.is_empty() || s.split_as.is_some_and(|j| j < h * (1.0 - 1e-9)) {
        return None;
    }
    let at: Vec<(V3, f64)> = classified
        .par_iter()
        .filter(|c| c.moments.is_none() && c.lam.is_none())
        .filter_map(|c| {
            let (ctr, size) = place(grid, c);
            let cut = PROPERTY_SHRINK * size;
            // One material across the cell of the grid twice as coarse: a face both grids place alike.
            let block: V3 = ctr.map(|v| (v / (2.0 * size)).floor() * 2.0 * size);
            let values = |a: usize, sg: f64, t0: f64, t1: f64| -> Option<Vec<f64>> {
                let (mut lo, mut hi): (V3, V3) = (block.map(|v| v + cut), block.map(|v| v + 2.0 * size - cut));
                let (p, q) = (ctr[a] + sg * t0 * size, ctr[a] + sg * t1 * size);
                (lo[a], hi[a]) = (p.min(q), p.max(q));
                st.one_material(lo, hi)
            };
            let one = |a: usize, sg: f64, t0: f64, t1: f64| values(a, sg, t0, t1).is_some();
            const SLABS: usize = 32;
            (0..3)
                .any(|a| {
                    [1.0f64, -1.0].into_iter().any(|sg| {
                        let wall = ctr[a] + sg * 0.5 * size;
                        let q = wall / (2.0 * size);
                        if (q - q.round()).abs() > 1e-6 || !one(a, -sg, 0.0, 0.5 - cut / size) || one(a, sg, 0.0, 0.5 - cut / size) {
                            return false;
                        }
                        // Parallel to the wall: at most two adjacent slabs vary, and those beyond are one other material.
                        let slab = |k: usize| (0.5 * k as f64 / SLABS as f64, (0.5 * (k + 1) as f64 / SLABS as f64).min(0.5 - cut / size));
                        let varied: Vec<usize> = (0..SLABS).filter(|&k| !one(a, sg, slab(k).0, slab(k).1)).collect();
                        let (Some(&k0), Some(&k1)) = (varied.first(), varied.last()) else { return false };
                        varied.len() <= 2
                            && k1 - k0 < 2
                            && k1 + 1 < SLABS
                            && values(a, sg, slab(k1 + 1).0, 0.5 - cut / size).zip(values(a, -sg, 0.0, 0.5 - cut / size)).is_some_and(|(beyond, inner)| beyond != inner)
                    })
                })
                .then_some((ctr, 2.0 * size))
        })
        .collect();
    at.first().map(|&(p, plane)| (at.len(), rounded(p), plane))
}
