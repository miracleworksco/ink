//! Exact O(N log N + K) 3D Sweep-and-Prune (SAP) broadphase.
//!
//! Finds all pairs `(i < j)` with exact Euclidean AABB gap `<= max_gap_mm`.
//!
//! A box that is not finite and ordered (a NaN, an infinite extent, `lo > hi`) cannot be
//! swept. It fails closed: it is paired with every other box at gap 0, so nothing near it is
//! skipped.

use crate::types::Aabb;
use ink_core::interval::add_dir;

/// Exact 3D Sweep-and-Prune returning `(i, j, aabb_gap_mm)` for all `i < j` with `gap <= max_gap`.
///
/// A negative or NaN `max_gap` is taken as 0. Pairs with an invalid box come last, at gap 0.
pub fn sap_aabb_pairs(aabbs: &[Aabb], max_gap: f64) -> Vec<(usize, usize, f64)> {
    let n = aabbs.len();
    if n < 2 {
        return Vec::new();
    }
    let mg = max_gap.max(0.0);
    let valid: Vec<usize> = (0..n).filter(|&i| aabbs[i].is_valid()).collect();

    // Sweep the axis with the fewest candidates: sorted by low end, a box's candidates are
    // those after it whose low end is within reach of its high end.
    let mut best: Option<(usize, usize, Vec<usize>)> = None;
    for ax in 0..3 {
        let mut order = valid.clone();
        order.sort_unstable_by(|&a, &b| aabbs[a].lo[ax].total_cmp(&aabbs[b].lo[ax]));
        let mut cost = 0usize;
        for (pos, &i) in order.iter().enumerate() {
            let limit = add_dir(aabbs[i].hi[ax], mg, true);
            cost += order[pos + 1..].partition_point(|&j| aabbs[j].lo[ax] <= limit);
        }
        if best.as_ref().is_none_or(|b| cost < b.0) {
            best = Some((cost, ax, order));
            if cost == 0 {
                break;
            }
        }
    }
    let (cost, ax, order) = best.unwrap_or((0, 0, Vec::new()));
    let (ax1, ax2) = ((ax + 1) % 3, (ax + 2) % 3);
    let mut out = Vec::with_capacity(cost.min(n.saturating_mul(16)));
    for (pos, &i) in order.iter().enumerate() {
        let bi = &aabbs[i];
        let limit = add_dir(bi.hi[ax], mg, true);
        for &j in &order[pos + 1..] {
            let bj = &aabbs[j];
            if bj.lo[ax] > limit {
                break;
            }
            let d1 = add_dir(bi.lo[ax1], -bj.hi[ax1], false).max(add_dir(bj.lo[ax1], -bi.hi[ax1], false)).max(0.0);
            if d1 > mg {
                continue;
            }
            let d2 = add_dir(bi.lo[ax2], -bj.hi[ax2], false).max(add_dir(bj.lo[ax2], -bi.hi[ax2], false)).max(0.0);
            if d2 > mg {
                continue;
            }
            let g = bi.gap_down(bj);
            if g <= mg {
                out.push((i.min(j), i.max(j), g));
            }
        }
    }
    if valid.len() < n {
        for i in (0..n).filter(|&i| !aabbs[i].is_valid()) {
            // Each pair once: an invalid partner with a lower index has already listed it.
            out.extend((0..n).filter(|&j| j != i && (j > i || aabbs[j].is_valid())).map(|j| (i.min(j), i.max(j), 0.0)));
        }
    }
    out
}
