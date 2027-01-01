//! Half bores: the half of a bore a split housing keeps (a pillow block's base or cap, a clamp's
//! jaw), open along its length onto the face the part was split at. Seen down its axis it is a
//! semicircle, no circle, so no round finds it; and a seat cut wider between two shoulders (a
//! bearing's) is behind them, a hidden arc no radius was ever read from.

use super::RoundKind;
use super::rounds::{agree, agreed, probe_rim};
use crate::geom::*;
use crate::model::Model;
use crate::trace::{Camera, Tracer};
use crate::view::View;

/// A half bore a view looks along: a semicircular wall, air within it and the part outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalfBore {
    pub c: P,
    pub r: f64,
    /// The angles its semicircle runs between.
    pub arc: (f64, f64),
    /// The depths of the view its wall runs between.
    pub span: (f64, f64),
    /// Whether it runs out of the part at its nearer and its further end: one that does at
    /// neither is a seat between two shoulders.
    pub near: bool,
    pub far: bool,
    /// Whether any of its arc is seen.
    pub visible: bool,
}

/// The half bores of a lone part's view. Each is arcs of one circle that make half a turn, with a
/// bore's wall along them (rays a hair inside and outside the arc at three places agree on it,
/// as for a whole circle), open past both its ends: beside the arc's end, across its chord, is
/// no part at those depths, where a slot's rounded end has its straight wall. And where one's
/// wall stops and starts again along its axis, the gap is looked into for a wider one about the
/// same axis: a seat between its shoulders, whose own arc is hidden behind them and often
/// traced in pieces.
pub fn half_bores(model: &Model, view: &View, tracer: &Tracer, ext: f64) -> Vec<HalfBore> {
    use std::f64::consts::{FRAC_PI_4, PI, TAU};
    const PART: u16 = 0;
    let (same, tol) = (4e-6 * ext, 1e-5 * ext);
    let arcs: Vec<(P, f64, f64, f64, bool)> = view
        .curves
        .iter()
        .filter_map(|k| match k.prim {
            Prim::Arc { c, r, a0, a1 } if k.part == PART => Some((c, r, a0, a1, k.visible)),
            _ => None,
        })
        .collect();
    // The walls along the semicircle `(a0, a1)` of the circle `r` about `c`, open past its ends.
    let walls = |c: P, r: f64, (a0, a1): (f64, f64), visible: bool| -> Vec<HalfBore> {
        let middle = 0.5 * (a0 + a1);
        let mut probes: Vec<Vec<RoundKind>> = [-FRAC_PI_4, 0.0, FRAC_PI_4].into_iter().map(|a| probe_rim(tracer, PART, c, r, middle + a, ext)).collect();
        let by = 5.0 * (1e-3 * r).max(1e-6 * ext);
        let back = polar([0.0; 2], -by, middle);
        agreed(&mut probes, 3, |a, b| agree(a, b, tol))
            .into_iter()
            .filter_map(|(kind, _)| {
                let RoundKind::Hole { from, to, near, far } = kind else { return None };
                let open = [a0, a1].into_iter().all(|a| !tracer.cast(add(polar(c, r + by, a), back)).material(PART).iter().any(|m| m.0 < to - tol && from + tol < m.1));
                open.then_some(HalfBore { c, r, arc: (a0, a1), span: (from, to), near, far, visible })
            })
            .collect()
    };
    let mut out: Vec<HalfBore> = Vec::new();
    for &(c, r, ..) in &arcs {
        let on = |o: P, q: f64| dist(o, c) <= same && (q - r).abs() <= same;
        if out.iter().any(|h| on(h.c, h.r))
            || view.rounds.iter().any(|rd| on(rd.c, rd.r))
            || view.slots.iter().any(|s| (s.r - r).abs() <= tol && (dist(s.c1, c) <= tol || dist(s.c2, c) <= tol))
        {
            continue;
        }
        let rim: Vec<_> = arcs.iter().filter(|a| on(a.0, a.1)).collect();
        // One run of half a turn, wherever atan2's cut falls in it.
        let spans = union_spans(rim.iter().flat_map(|a| [(a.2, a.3), (a.2 + TAU, a.3 + TAU)]).collect(), same / r);
        let Some(&arc) = spans.iter().find(|s| (s.1 - s.0 - PI).abs() <= 0.01) else { continue };
        let found = walls(c, r, arc, rim.iter().any(|a| a.4));
        // Between two of its walls: how far out from the axis the part begins, half way along.
        let mut ends: Vec<(f64, f64)> = found.iter().map(|h| h.span).collect();
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        let gaps: Vec<f64> = ends.windows(2).filter(|w| w[1].0 - w[0].1 > tol).map(|w| 0.5 * (w[0].1 + w[1].0)).collect();
        out.extend(found);
        for depth in gaps {
            let out_of = polar([0.0; 2], 1.0, 0.5 * (arc.0 + arc.1));
            let way: [f64; 3] = std::array::from_fn(|k| out_of[0] * view.cam.u[k] + out_of[1] * view.cam.v[k]);
            let across = Camera::looking(way);
            let (p, axis) = across.project(view.cam.point(c, depth));
            let pad = 1e-3 * ext;
            let ray = Tracer::of(model, across, ([p[0] - pad, p[1] - pad], [p[0] + pad, p[1] + pad]), 2.0 * pad, None, false, Some(&[PART]));
            let Some(wider) = ray.cast(p).of(PART).iter().find(|h| h.enter && h.t > axis + r + tol).map(|h| h.t - axis) else { continue };
            if !out.iter().any(|h| dist(h.c, c) <= same && (h.r - wider).abs() <= same) {
                let seats = walls(c, wider, arc, arcs.iter().any(|a| a.4 && dist(a.0, c) <= same && (a.1 - wider).abs() <= same));
                out.extend(seats);
            }
        }
    }
    out
}
