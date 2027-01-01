//! What stands on a floor with a round end: a tray's standoffs, a boss. Its height is between the flat
//! it ends in and the flat round its foot, and only where its wall runs from one to the other.

use super::RoundKind;
use super::rounds::lean;
use crate::geom::*;
use crate::trace::Tracer;
use crate::view::View;

/// A boss a view sees end on, in the view's millimetres.
#[derive(Clone, Copy, Debug)]
pub struct Post {
    pub c: P,
    pub r: f64,
    /// It stands away from the viewer.
    pub far: bool,
    /// The view's depths at its rim and at the foot of its wall there.
    pub span: (f64, f64),
    /// None for one that tapers, ends in a round, stands across a step or is undercut.
    pub height: Option<f64>,
}

/// Rays round a rim, and how many must agree: a rib or a slot may take a quarter of it.
const STATIONS: usize = 16;
const AGREE: usize = 12;
/// Degrees a flat face may read off square to the axis.
const FLAT: f64 = 0.05;

/// The post whose rim is the circle `r` about `c`, if one stands there.
fn standing(tracer: &Tracer, part: u16, c: P, r: f64, far: bool, ext: f64) -> Option<Post> {
    let (by, tol) = ((1e-3 * r).max(1e-6 * ext), 1e-5 * ext);
    let deep = |t: f64| if far { -t } else { t };
    let post = |start: f64, end: f64, height| Some(Post { c, r, far, span: (deep(start), deep(end)), height });
    // The surface facing its end at `at` from the axis: how deep, how far off square to the axis, and
    // where the material under it stops.
    let skin = |angle: f64, at: f64| {
        let hits = tracer.cast(polar(c, at, angle));
        let mut of = hits.of(part).to_vec();
        if far {
            of.reverse();
        }
        of.first().map(|h| (deep(h.t), lean(h.n, tracer.cam.d), of.get(1).map(|h| deep(h.t))))
    };
    // Its wall runs between what the surface comes to at the rim from inside and from outside: a
    // flat, a chamfer or a round there comes to the wall's end, a dome or a taper to the other side.
    let angles = || (0..STATIONS).map(|k| std::f64::consts::TAU * (k as f64 + 0.5) / STATIONS as f64);
    let walls: Vec<(f64, f64, f64)> = angles()
        .filter_map(|angle| {
            let to_rim = |by: f64| Some(2.0 * skin(angle, r + 0.25 * by)?.0 - skin(angle, r + by)?.0);
            let (start, end) = (to_rim(-by)?, to_rim(by)?);
            (end - start > 5.0 * by).then_some((angle, start, end))
        })
        .collect();
    if walls.len() < AGREE {
        // One that tapers: steeper than any chamfer, from a flat end.
        let leaning = |angle: f64| Some((skin(angle, r - by).filter(|s| s.1 < FLAT)?.0, skin(angle, r + by).filter(|s| s.1 > 70.0)?.0));
        let sides: Vec<(f64, f64)> = angles().filter_map(leaning).filter(|(a, b)| b - a > by).collect();
        return if sides.len() >= AGREE { post(sides[0].0, sides[0].1, None) } else { None };
    }
    let whole = walls.iter().filter(|w| skin(w.0, r - by).and_then(|s| s.2).is_some_and(|stop| stop >= w.2 - by)).count();
    if whole < AGREE {
        return post(walls[0].1, walls[0].2, None);
    }
    // Its end is the flat its chamfer or round leads up to, and its foot the lowest flat round it,
    // past any fillet. What stands higher than its end out there is a wall beside it. A flat the surface
    // has turned back to (`turn`: 1 where it leads up, -1 down) is the bottom of a hole in its end.
    let flats = |ways: &[f64], turn: f64| -> Vec<f64> {
        let first = |angle: f64| {
            let mut most = f64::INFINITY;
            ways.iter().filter_map(|f| skin(angle, r + f * r)).find_map(|s| {
                most = most.min(turn * s.0);
                (s.1 < FLAT).then_some((s.0, turn * s.0 <= most + tol))
            })
        };
        walls.iter().filter_map(|w| first(w.0)).filter(|f| f.1).map(|f| f.0).collect()
    };
    let common = |found: &[f64], level: f64| (found.iter().filter(|t| (**t - level).abs() <= tol).count() >= AGREE).then_some(level);
    let edge = by / r;
    let (tips, feet) = (flats(&[-edge, -0.05, -0.1, -0.15, -0.2, -0.25, -0.3, -0.35, -0.4, -0.45, -0.5], 1.0), flats(&[edge, 0.1, 0.2, 0.35, 0.5, 0.75, 1.0], -1.0));
    let tip = common(&tips, tips.iter().copied().fold(f64::INFINITY, f64::min));
    let foot = common(&feet, feet.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    post(walls[0].1, walls[0].2, tip.zip(foot).map(|(a, b)| b - a).filter(|h| *h > 5.0 * by))
}

/// Every post of a lone part's view, but for the islands its grooves are called out with.
pub fn posts(view: &View, tracer: &Tracer, ext: f64) -> Vec<Post> {
    let mut out: Vec<Post> = Vec::new();
    // Behind a rim that is seen, one as wide may stand on the far face at the same place.
    for (rd, far) in view.rounds.iter().flat_map(|rd| [(rd, false), (rd, true)]).filter(|(rd, far)| rd.visible || *far) {
        let same = |c: P, r: f64| dist(c, rd.c) <= 1e-4 * ext && (r - rd.r).abs() <= 1e-4 * ext;
        if matches!(rd.kind, RoundKind::Boss { .. } | RoundKind::Cone { hole: false, .. } | RoundKind::Unknown)
            && !out.iter().any(|b| b.far == far && same(b.c, b.r))
            && !view.pockets.iter().any(|p| p.ring.is_some_and(|ring| same(p.centre, 0.5 * p.length - ring)))
        {
            out.extend(standing(tracer, rd.part, rd.c, rd.r, far, ext));
        }
    }
    out
}
