//! Locate individual cuts before like bores lose their spans. The printed
//! visibility of a rim says nothing about material elsewhere along the axis.

use super::Hole;
use crate::geom::{P, dist, polar};
use crate::model::Model;
use crate::text::number;
use crate::trace::{Crossing, Tracer};
use crate::view::View;
use ink_core::v3::dot as dot3;
use std::f64::consts::FRAC_PI_4;

/// A return can cross the inside of the opening without touching any rim
/// probe or the axis. Use every occupied sample of the existing view scan.
/// Test the depth too, so the pilot's own seat or blind floor doesn't count.
fn inside(view: &View, c: P, r: f64, part: u16, hit: impl Fn(P) -> bool) -> bool {
    let scan = &view.scan;
    let range = |k: usize, count: usize| {
        let i = |delta| (((c[k] + delta - scan.origin[k]) / scan.pitch[k]) as usize).min(count - 1);
        i(-r)..=i(r)
    };
    range(1, scan.ny).any(|j| {
        range(0, scan.nx).any(|i| {
            if scan.seen[j * scan.nx + i] != part {
                return false;
            }
            let p = scan.node(i, j);
            dist(p, c) < r && hit(p)
        })
    })
}

/// Record candidate intervals. For principal views use the nearest outside
/// plane of the part. For tilted bores the projected bounding box is not a
/// face. Measure along the bore from the first common planar face at its rim.
pub(crate) fn locate(model: &Model, view: &View, holes: &mut [Hole], tilted: bool) -> bool {
    let cam = view.cam;
    let (_, _, (near, far)) = cam.window(model.lo, model.hi);
    let tol = 1e-7 * model.extent();
    let inset = |h: &Hole| {
        let (a, b) = h.span;
        ((h.through || !h.far_side) && a > near + tol) || ((h.through || h.far_side) && b < far - tol)
    };
    if !holes.iter().any(inset) {
        return false;
    }
    let tracer = Tracer::new(model, cam, (view.lo, view.hi), 8.0 * view.h, None);
    let mut multiple = false;
    for h in holes.iter_mut().filter(|h| inset(h)) {
        let (a, b) = h.span;
        let c = h.at[0];
        let r = 0.5 * h.max_diameter();
        let by = (1e-3 * r).max(1e-6 * model.extent());
        let mut datum = near;
        let mut flat = tilted || dot3(model.loose, cam.d).abs() < 0.005;
        let beyond = |x: &Crossing| (!x.enter && (h.through || !h.far_side) && x.t < a - tol) || (x.enter && (h.through || h.far_side) && x.t > b + tol);
        let other = |p| tracer.cast(p).of(h.part).iter().any(beyond);
        let mut obstructed = other(c);
        for i in 0..8 {
            let angle = i as f64 * FRAC_PI_4;
            let outer = tracer.cast(polar(c, r + by, angle));
            let hits = outer.of(h.part);
            let face = |t: f64, enter| hits.iter().any(|x| x.enter == enter && (x.t - t).abs() <= tol && dot3(x.n.map(f64::from), cam.d).abs() > 1.0 - 1e-7);
            flat &= (!h.through && h.far_side || face(a, true)) && (!h.through && !h.far_side || face(b, false));
            if tilted {
                if i == 0
                    && let Some(first) = hits.first()
                {
                    datum = first.t;
                }
                flat &= hits.first().is_some_and(|x| (x.t - datum).abs() <= tol) && face(datum, true);
            }
            obstructed |= hits.iter().any(beyond) || other(polar(c, r - by, angle));
        }
        if !obstructed {
            obstructed = inside(view, c, r, h.part, other);
        }
        multiple |= obstructed;
        if !obstructed && (tilted || !h.through) {
            continue;
        }
        let start = number(a - datum, 2);
        let end = number(b - datum, 2);
        if flat && !h.across && h.blend.is_none() && (h.through || h.depth.is_some()) && start != end && a >= datum - tol {
            h.wall = Some(format!("{start}-{end}"));
        } else if obstructed {
            h.wall = Some(Hole::HOLD.into());
        }
    }
    multiple
}
