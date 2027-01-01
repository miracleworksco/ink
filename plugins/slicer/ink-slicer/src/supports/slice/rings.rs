//! Angular interval arithmetic and exact cusp-snapped ring sampling for overlapping tree discs.

use super::super::targets::hyp;
use std::f64::consts::TAU;

/// Wrap an angular interval `[lo, hi]` into 1 or 2 sub-intervals in `[0, TAU]`.
pub(super) fn wrap_angle_interval(lo: f64, hi: f64) -> Vec<(f64, f64)> {
    if hi - lo >= TAU - 1e-9 {
        return vec![(0.0, TAU)];
    }
    let a = lo.rem_euclid(TAU);
    let b = hi.rem_euclid(TAU);
    if a <= b {
        vec![(a, b)]
    } else {
        vec![(a, TAU), (0.0, b)]
    }
}

/// Subtract angular interval `(lo, hi)` (modulo `TAU`) from a list of kept angular intervals in
/// `[0, TAU]`.
pub(super) fn subtract_angle_interval(ivs: Vec<(f64, f64)>, lo: f64, hi: f64) -> Vec<(f64, f64)> {
    if hi - lo >= TAU - 1e-9 {
        return Vec::new();
    }
    let cut = wrap_angle_interval(lo, hi);
    let mut cur = ivs;
    for (ca, cb) in cut {
        let mut next = Vec::with_capacity(cur.len() + 1);
        for (ia, ib) in cur {
            if cb <= ia + 1e-9 || ca >= ib - 1e-9 {
                next.push((ia, ib));
            } else {
                if ca > ia + 1e-9 {
                    next.push((ia, ca));
                }
                if cb < ib - 1e-9 {
                    next.push((cb, ib));
                }
            }
        }
        cur = next;
    }
    cur
}

/// Angular interval `(lo, hi)` on circle `(c, rho)` lying strictly inside disk `(oc, r_ex)`.
pub(super) fn circle_inside_disk_angles(
    c: [f64; 2],
    rho: f64,
    oc: [f64; 2],
    r_ex: f64,
) -> Option<(f64, f64)> {
    if r_ex <= 1e-9 {
        return None;
    }
    let d = hyp(c, oc);
    if d + rho <= r_ex {
        return Some((0.0, TAU));
    }
    if d >= rho + r_ex || d + r_ex <= rho || d <= 1e-12 || rho <= 1e-12 {
        return None;
    }
    let cos_delta = ((d * d + rho * rho - r_ex * r_ex) / (2.0 * d * rho)).clamp(-1.0, 1.0);
    let delta = cos_delta.acos();
    if delta <= 1e-9 {
        return None;
    }
    let alpha = (oc[1] - c[1]).atan2(oc[0] - c[0]);
    Some((alpha - delta, alpha + delta))
}

pub(in crate::supports) const MIN_RING_SEGMENTS: usize = 12;

fn sample_uniform_circle(c: [f64; 2], rho: f64) -> Vec<[f64; 2]> {
    let n_pts = ((TAU * rho / 0.45).ceil() as usize).clamp(MIN_RING_SEGMENTS, 96);
    (0..n_pts)
        .map(|i| {
            let a = TAU * i as f64 / n_pts as f64;
            [c[0] + rho * a.cos(), c[1] + rho * a.sin()]
        })
        .collect()
}

/// Sample a ring `(c, rho)` on a closed circle or exact kept angular arcs, returning candidate
/// chords `(points, on_union_outline)`.
pub(super) fn sample_ring_with_exact_cusps(
    c: [f64; 2],
    rho: f64,
    excluded_union: &[(f64, f64)],
) -> (Vec<[f64; 2]>, Vec<bool>) {
    // Collect exact cusp angles from union exclusions so chords terminate right on the exact
    // figure-8 intersection points (zero 0.5 mm cusp gap) while keeping uniform ~0.45 mm sampling
    // elsewhere.
    let mut kept_ivs = vec![(0.0, TAU)];
    for &(lo, hi) in excluded_union {
        kept_ivs = subtract_angle_interval(kept_ivs, lo, hi);
    }
    let mut angles: Vec<f64> = Vec::new();
    let step_ang = (0.45 / rho.max(0.1)).clamp(TAU / 96.0, TAU / MIN_RING_SEGMENTS as f64);
    let push_span = |a0: f64, a1: f64, out: &mut Vec<f64>| {
        let span = a1 - a0;
        if span <= 1e-6 {
            return;
        }
        let n = (span / step_ang).ceil().max(1.0) as usize;
        for k in 0..n {
            out.push(a0 + span * k as f64 / n as f64);
        }
    };
    if kept_ivs.len() == 1 && (kept_ivs[0].1 - kept_ivs[0].0) >= TAU - 1e-6 {
        let points = sample_uniform_circle(c, rho);
        let n_pts = points.len();
        return (points, vec![true; n_pts]);
    }
    // Walk around [0, TAU], alternating suppressed and kept spans, inserting exact boundary
    // angles at every transition.
    let mut cursor = 0.0f64;
    let mut chord_union: Vec<bool> = Vec::new();
    for &(a0, a1) in &kept_ivs {
        if a0 > cursor + 1e-6 {
            let before = angles.len();
            push_span(cursor, a0, &mut angles);
            chord_union.resize(angles.len(), false);
            debug_assert!(angles.len() > before);
        }
        push_span(a0, a1, &mut angles);
        chord_union.resize(angles.len(), true);
        cursor = a1;
    }
    if TAU - cursor > 1e-6 {
        push_span(cursor, TAU, &mut angles);
        chord_union.resize(angles.len(), false);
    }
    if angles.len() < 3 {
        let points = sample_uniform_circle(c, rho);
        let n_pts = points.len();
        let kept = !kept_ivs.is_empty();
        return (points, vec![kept; n_pts]);
    }
    let points = angles
        .into_iter()
        .map(|a| [c[0] + rho * a.cos(), c[1] + rho * a.sin()])
        .collect();
    (points, chord_union)
}

/// Closed outlines of the union of discs `(centre, radius)`: each circle keeps the arcs lying
/// outside every other disc, and those arcs, which meet exactly at circle-circle intersection
/// points, are chained end to start into counter-clockwise loops sampled about every 0.45 mm.
/// The outline of a cluster of overlapping discs is one continuous loop with no shards between
/// neighbours, and concentric equal discs print once.
pub(super) fn union_of_discs_outlines(discs: &[([f64; 2], f64)]) -> Vec<Vec<[f64; 2]>> {
    // Kept arcs `(disc, a0, a1)` with `a0 < a1` in radians, counter-clockwise.
    let mut arcs: Vec<(usize, f64, f64)> = Vec::new();
    let mut loops: Vec<Vec<[f64; 2]>> = Vec::new();
    for (i, &(c, r)) in discs.iter().enumerate() {
        if r <= 1e-9 {
            continue;
        }
        let mut kept = vec![(0.0, TAU)];
        for (j, &(oc, or)) in discs.iter().enumerate() {
            if j == i || kept.is_empty() {
                continue;
            }
            if hyp(c, oc) <= 1e-9 && (r - or).abs() <= 1e-9 {
                if j < i {
                    kept.clear();
                }
                continue;
            }
            if let Some((lo, hi)) = circle_inside_disk_angles(c, r, oc, or) {
                kept = subtract_angle_interval(kept, lo, hi);
            }
        }
        match kept.as_slice() {
            [] => {}
            [(a0, a1)] if a1 - a0 >= TAU - 1e-9 => loops.push(sample_uniform_circle(c, r)),
            _ => {
                // An arc crossing angle 0 is split in two; join it back into one.
                let wraps = kept.first().is_some_and(|f| f.0 <= 1e-9)
                    && kept.last().is_some_and(|l| l.1 >= TAU - 1e-9);
                if wraps && kept.len() >= 2 {
                    let (_, head_end) = kept.remove(0);
                    let last = kept.last_mut().expect("at least one arc left");
                    last.1 = TAU + head_end;
                }
                arcs.extend(kept.into_iter().map(|(a0, a1)| (i, a0, a1)));
            }
        }
    }
    let at = |i: usize, a: f64| {
        let (c, r) = discs[i];
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    };
    let mut used = vec![false; arcs.len()];
    for first in 0..arcs.len() {
        if used[first] {
            continue;
        }
        let start = at(arcs[first].0, arcs[first].1);
        let mut pts: Vec<[f64; 2]> = Vec::new();
        let mut cur = first;
        loop {
            used[cur] = true;
            let (i, a0, a1) = arcs[cur];
            let r = discs[i].1;
            let step = (0.45 / r.max(0.1)).clamp(TAU / 96.0, TAU / MIN_RING_SEGMENTS as f64);
            let n = ((a1 - a0) / step).ceil().max(1.0) as usize;
            // Every point but the arc's end, which is the next arc's start.
            pts.extend((0..n).map(|k| at(i, a0 + (a1 - a0) * k as f64 / n as f64)));
            let end = at(i, a1);
            let next = (0..arcs.len())
                .filter(|&k| !used[k])
                .map(|k| (hyp(end, at(arcs[k].0, arcs[k].1)), k))
                .min_by(|x, y| x.0.total_cmp(&y.0));
            match next {
                Some((d, k)) if d <= 1e-6 && d < hyp(end, start) => cur = k,
                _ => break,
            }
        }
        if pts.len() >= 3 {
            loops.push(pts);
        }
    }
    loops
}
