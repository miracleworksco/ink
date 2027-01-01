//! What a cavity's fitted curves and the field say of it: co-circular arcs and collinear lines
//! merged, a wall's coverage, and the walls, floor and rounds its probes read.

use super::super::RoundKind;
use super::super::rounds::{agreed, lean};
use crate::geom::*;
use crate::trace::{Crossing, Hits, Tracer};
use std::f64::consts::TAU;

/// Merged circular arc intervals on one `(c, r)` circle.
#[derive(Clone, Debug)]
pub(super) struct MergedArc {
    pub(super) c: P,
    pub(super) r: f64,
    a0: f64,
    a1: f64,
}

impl MergedArc {
    pub(super) fn ends(&self) -> (f64, f64) {
        (self.a0, self.a1)
    }
    pub(super) fn sweep(&self) -> f64 {
        self.a1 - self.a0
    }
    pub(super) fn mid_angle(&self) -> f64 {
        0.5 * (self.a0 + self.a1)
    }
}

/// Merge contiguous/overlapping arcs on the same circle `(c, r)` within `tol`.
pub(super) fn merge_co_circular_arcs(arcs: &[(P, f64, f64, f64)], tol: f64) -> Vec<MergedArc> {
    let mut buckets: Vec<(P, f64, Vec<(f64, f64)>)> = Vec::new();
    for &(c, r, a0, a1) in arcs {
        if let Some(b) = buckets.iter_mut().find(|(bc, br, _)| dist(*bc, c) <= tol && (*br - r).abs() <= tol) {
            b.2.push((a0, a1));
        } else {
            buckets.push((c, r, vec![(a0, a1)]));
        }
    }
    let ang_tol = 3.0_f64.to_radians();
    let mut out = Vec::new();
    for (c, r, raw) in buckets {
        // Normalize intervals into `[0, TAU)` (splitting any interval that wraps past `TAU`).
        let mut ivs: Vec<(f64, f64)> = Vec::new();
        for (a0, a1) in raw {
            let sweep = a1 - a0;
            if sweep >= TAU - ang_tol {
                ivs.push((0.0, TAU));
                continue;
            }
            let s = a0.rem_euclid(TAU);
            let e = s + sweep;
            if e <= TAU {
                ivs.push((s, e));
            } else {
                ivs.push((s, TAU));
                ivs.push((0.0, e - TAU));
            }
        }
        let mut merged = union_spans(ivs, ang_tol);
        // Stitch wrap-around interval across 0 / TAU.
        if merged.len() >= 2 && merged[0].0 <= ang_tol && merged.last().unwrap().1 >= TAU - ang_tol {
            let last = merged.pop().unwrap();
            let first = merged[0];
            merged[0] = (last.0, first.1 + TAU);
        }
        for (a0, a1) in merged {
            out.push(MergedArc { c, r, a0, a1 });
        }
    }
    out
}

/// A direction turned, where it must be, to point right (or straight up): one way for a line.
pub(super) fn canonical(u: P) -> P {
    if u[0] < -1e-9 || (u[0].abs() <= 1e-9 && u[1] < 0.0) { mul(u, -1.0) } else { u }
}

/// Merge collinear touching or overlapping line segments into maximal segments.
pub(super) fn merge_collinear_lines(lines: &[(P, P)], tol: f64) -> Vec<(P, P)> {
    let mut groups: Vec<(P, P, Vec<(f64, f64)>)> = Vec::new(); // (origin, unit_dir, intervals)
    for &(a, b) in lines {
        let l = dist(a, b);
        if l < 1e-6 {
            continue;
        }
        let d = canonical(unit(sub(b, a)));
        let found = groups.iter_mut().find(|(o, gd, _)| cross(*gd, d).abs() <= 1e-3 && cross(sub(a, *o), *gd).abs() <= tol);
        match found {
            Some((o, gd, ivs)) => {
                let (t0, t1) = (dot(sub(a, *o), *gd), dot(sub(b, *o), *gd));
                ivs.push((t0.min(t1), t0.max(t1)));
            }
            None => {
                let (t0, t1) = (0.0_f64, dot(sub(b, a), d));
                groups.push((a, d, vec![(t0.min(t1), t0.max(t1))]));
            }
        }
    }
    let mut out = Vec::new();
    for (o, d, ivs) in groups {
        for (s, e) in union_spans(ivs, tol) {
            out.push((add(o, mul(d, s)), add(o, mul(d, e))));
        }
    }
    out
}

/// Fraction of segment `p1..p2` covered by lines within perpendicular distance `tol`.
pub(super) fn segment_coverage(lines: &[(P, P)], p1: P, p2: P, tol: f64) -> f64 {
    let seg_len = dist(p1, p2);
    if seg_len < 1e-9 {
        return 0.0;
    }
    let d = unit(sub(p2, p1));
    let mut ivs: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in lines {
        let l = dist(a, b);
        if l < 1e-6 {
            continue;
        }
        let u = unit(sub(b, a));
        if cross(d, u).abs() > 0.03 {
            continue;
        }
        if cross(sub(a, p1), d).abs() > tol || cross(sub(b, p1), d).abs() > tol {
            continue;
        }
        let t0 = dot(sub(a, p1), d).clamp(0.0, seg_len);
        let t1 = dot(sub(b, p1), d).clamp(0.0, seg_len);
        let (lo, hi) = (t0.min(t1), t0.max(t1));
        if hi > lo {
            ivs.push((lo, hi));
        }
    }
    union_spans(ivs, tol).into_iter().fold(0.0, |covered, (s, e)| covered + (e - s)) / seg_len
}

/// A cavity's walls as probes a hair inside and outside them read them (`probe`): holes opening on
/// the same face or faces, at one depth there. Where a blind cavity's floor runs into its walls
/// through a round, a probe a hair inside a wall ends on that round, rising near-vertically
/// there and so read only roughly: blind ends need only lie within `reach` (the cavity's half
/// width, the widest a round can be) of one another. The floor is then read in the cavity's
/// interior (`Walls::floor`) and is its own only where each wall runs down into it through a
/// round (`Walls::rounds_into`).
#[derive(Clone, Debug)]
pub(super) struct Walls {
    /// The hole each wall bounds, from its opening to its shallowest foot.
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) near: bool,
    pub(super) far: bool,
    /// The deepest wall's foot.
    pub(super) deep: f64,
    /// Each agreeing probe's blind end (its foot), by its station's index.
    feet: Vec<(usize, f64)>,
}

impl Walls {
    /// Each set of walls at least `need` distinct stations agree on.
    pub(super) fn agreed(mut probes: Vec<Vec<RoundKind>>, need: usize, tol: f64, reach: f64) -> Vec<Walls> {
        let same = |a: &RoundKind, b: &RoundKind| match (*a, *b) {
            (RoundKind::Hole { from: a0, to: a1, near: an, far: af }, RoundKind::Hole { from: b0, to: b1, near: bn, far: bf }) => {
                (an || af) && an == bn && af == bf && (a0 - b0).abs() <= if an { tol } else { reach } && (a1 - b1).abs() <= if af { tol } else { reach }
            }
            _ => false,
        };
        agreed(&mut probes, need, same)
            .into_iter()
            .filter_map(|(k, votes)| {
                let RoundKind::Hole { from, to, near, far } = k else { return None };
                let feet: Vec<_> = votes
                    .into_iter()
                    .filter_map(|(i, vote)| match vote {
                        RoundKind::Hole { from, to, .. } if near != far => Some((i, if near { to } else { from })),
                        _ => None,
                    })
                    .collect();
                let (lo, hi) = feet.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), f| (lo.min(f.1), hi.max(f.1)));
                Some(match (near, far) {
                    (true, false) => Walls { from, to: lo, near, far, deep: hi, feet },
                    (false, true) => Walls { from: hi, to, near, far, deep: lo, feet },
                    _ => Walls { from, to, near, far, deep: to, feet },
                })
            })
            .collect()
    }

    /// Where the ray at `p` down the cavity first meets `part` past its opening: its depth.
    fn bottom(&self, tracer: &Tracer, p: P, part: u16, tol: f64) -> Option<f64> {
        let hits = tracer.cast(p);
        let mut crossings = hits.of(part).iter();
        let hit = if self.near { crossings.find(|h| h.enter && h.t > self.from + tol) } else { crossings.rev().find(|h| !h.enter && h.t < self.to - tol) };
        hit.map(|h| h.t)
    }

    /// Where a ray down the cavity's interior meets its blind floor: the first face of `part`
    /// square to the view past the opening, no shallower than the deepest wall's foot (by `tol`)
    /// and within `reach` of the shallowest.
    pub(super) fn floor(&self, hits: &Hits, part: u16, d: [f64; 3], tol: f64, reach: f64) -> Option<f64> {
        let mut crossings = hits.of(part).iter();
        let square = |h: &&Crossing| lean(h.n, d) < 1.0;
        match (self.near, self.far) {
            (true, false) => crossings.find(|h| h.enter && h.t >= self.deep - tol && h.t <= self.to + reach && square(h)),
            (false, true) => crossings.rev().find(|h| !h.enter && h.t <= self.deep + tol && h.t >= self.from - reach && square(h)),
            _ => None,
        }
        .map(|h| h.t)
    }

    /// Whether every wall meets `floor`: at its foot, or running down into it through a round.
    /// A foot `h` above the floor a hair (`by`) from its wall lies on a round of radius
    /// `by + h + sqrt(2 by h)`, no wider than `reach`; rays across that round must find its rise
    /// half way across, `(1 - sqrt(3)/2)` of the radius, and the floor just past it. A step down to
    /// a deeper floor within the cavity is no round, and that floor is not the cavity's.
    pub(super) fn rounds_into(&self, floor: f64, stations: &[(P, P)], tracer: &Tracer, part: u16, tol: f64, reach: f64) -> bool {
        let down = if self.near { 1.0 } else { -1.0 };
        self.feet.iter().all(|&(i, foot)| {
            let h = down * (floor - foot);
            if h <= tol {
                return h >= -tol;
            }
            let (pin, pout) = stations[i];
            let (wall, inward) = (lerp(pin, pout, 0.5), unit(sub(pin, pout)));
            let by = dist(wall, pin);
            let radius = by + h + (2.0 * by * h).sqrt();
            let rise = |x: f64| self.bottom(tracer, add(wall, mul(inward, x)), part, tol).map(|t| down * (floor - t));
            radius <= reach
                && rise(0.5 * radius).is_some_and(|r| (r - (1.0 - 0.75_f64.sqrt()) * radius).abs() <= 0.05 * radius + tol)
                && rise(1.1 * radius).is_some_and(|r| r.abs() <= tol)
        })
    }
}
