//! Every full circle a view found, probed with rays just inside and just outside it: what the
//! material they pass through says it is. And the holes frames are at the mouths of: the tapped
//! holes a record, the model or the caller names.

use super::{Hole, Round, RoundKind, same_opt, same_size};
use crate::geom::*;
use crate::model::{Model, NamedBy, Tap};
use crate::trace::{Camera, Crossing, Hits, Tracer};
use crate::view::View;
use ink_core::v3::dot as dot3;

/// `a` less `b`: the spans of `a` not in `b`.
pub(super) fn less(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for &(mut lo, hi) in a {
        for &(x, y) in b {
            if y <= lo || x >= hi {
                continue;
            }
            if x > lo {
                out.push((lo, x));
            }
            lo = lo.max(y);
        }
        if hi > lo {
            out.push((lo, hi));
        }
    }
    out
}

/// How far in degrees a surface's normal `n` leans from the view's direction `d`.
pub(super) fn lean(n: [f32; 3], d: [f64; 3]) -> f64 {
    let along = (n[0] as f64 * d[0] + n[1] as f64 * d[1] + n[2] as f64 * d[2]).abs().min(1.0);
    along.acos().to_degrees()
}

/// Check whether an inner/outer crossing pair `(x, y)` forms a cone rim (countersink or boss
/// chamfer) on the near (`near = true`, entering material) or far (`near = false`, exiting) side.
fn cone_pair(x: &Crossing, y: &Crossing, d: [f64; 3], near: bool, tol: f64) -> Option<RoundKind> {
    let (a, b) = (lean(x.n, d), lean(y.n, d));
    // A surface leaning `a` from square to the axis is a cone of included angle 180 - 2a.
    // Near countersink dips deeper into material (`x.t >= y.t`); far countersink exits shallower
    // (`x.t <= y.t`). Boss chamfers lean on the outer ray with the opposite depth relation.
    if a > 5.0 && a < 85.0 && b < 1.0 && ((near && x.t >= y.t - tol) || (!near && x.t <= y.t + tol)) {
        Some(RoundKind::Cone { hole: true, angle: 180.0 - 2.0 * a, at: y.t, near })
    } else if b > 5.0 && b < 85.0 && a < 1.0 && ((near && y.t >= x.t - tol) || (!near && y.t <= x.t + tol)) {
        Some(RoundKind::Cone { hole: false, angle: 180.0 - 2.0 * b, at: x.t, near })
    } else {
        None
    }
}

/// Find a cone rim on the near (`near = true`) or far (`near = false`) side among a ray pair's
/// crossings (checking the outermost surface first, then any matching internal face pair).
fn find_cone(inner: &[Crossing], outer: &[Crossing], d: [f64; 3], near: bool, max_dt: f64, tol: f64) -> Option<RoundKind> {
    let outermost = if near { inner.first().zip(outer.first()) } else { inner.last().zip(outer.last()) };
    if let Some((x, y)) = outermost
        && x.enter == near
        && y.enter == near
        && let Some(cone) = cone_pair(x, y, d, near, tol)
    {
        return Some(cone);
    }
    for x in inner.iter().filter(|c| c.enter == near) {
        for y in outer.iter().filter(|c| c.enter == near) {
            if (x.t - y.t).abs() <= max_dt
                && let Some(cone) = cone_pair(x, y, d, near, tol)
            {
                return Some(cone);
            }
        }
    }
    None
}

/// Features on a rim, in depth order. Each gap between the two rays
/// opens on the faces of its own material span, even behind another wall.
/// Returns `(kind, cross_gallery)` where `cross_gallery` is true when a bore enters from one
/// exterior face and breaks into an internal perpendicular circular gallery (solid material
/// continues past the gallery), resolving its depth to the exact gallery centreline.
fn probe_detailed(inner: &Hits, outer: &Hits, part: u16, d: [f64; 3], least: f64, tol: f64) -> Vec<(RoundKind, bool)> {
    let (m_in, m_out) = (inner.material(part), outer.material(part));
    let holes: Vec<(f64, f64)> = less(&m_out, &m_in).into_iter().filter(|s| s.1 - s.0 > least).collect();
    let boss = less(&m_in, &m_out).into_iter().find(|s| s.1 - s.0 > least);
    let opens = |at: f64, end: fn(&(f64, f64)) -> f64| m_out.iter().any(|s| (end(s) - at).abs() <= tol);
    let (in_hits, out_hits) = (inner.of(part), outer.of(part));
    // Detect breakthrough into an internal circular cross-gallery: the bore wall exits into a
    // curved gallery wall (`lean > 2 deg`), and the inner ray crosses the open gallery to re-enter
    // solid material on the symmetric opposite wall of the same cylinder (`n_exit` and `n_opp`
    // have opposite axial components and identical components perpendicular to `d`).
    // Their midpoint `0.5 * (exit.t + opp.t)` equals the exact gallery centreline at every azimuth.
    let gallery_center = |at: f64, is_far: bool| -> Option<f64> {
        let exit = if is_far { out_hits.iter().find(|c| !c.enter && (c.t - at).abs() <= tol)? } else { out_hits.iter().find(|c| c.enter && (c.t - at).abs() <= tol)? };
        if lean(exit.n, d) <= 2.0 {
            return None;
        }
        let opp = if is_far { in_hits.iter().find(|c| c.enter && c.t > at + tol)? } else { in_hits.iter().rev().find(|c| !c.enter && c.t < at - tol)? };
        let n1 = exit.n.map(f64::from);
        let n2 = opp.n.map(f64::from);
        let a1 = dot3(n1, d);
        let a2 = dot3(n2, d);
        if a1 * a2 >= 0.0 || (a1 + a2).abs() > 0.05 {
            return None;
        }
        let perp_diff2: f64 = (0..3).map(|k| ((n1[k] - a1 * d[k]) - (n2[k] - a2 * d[k])).powi(2)).sum();
        if perp_diff2.sqrt() > 0.05 {
            return None;
        }
        Some(0.5 * (exit.t + opp.t))
    };
    let hole_of = |h: (f64, f64)| {
        let near = opens(h.0, |s| s.0);
        let far = opens(h.1, |s| s.1);
        if near && far {
            let g_far = gallery_center(h.1, true);
            let g_near = gallery_center(h.0, false);
            if let (Some(mid), None) = (g_far, g_near) {
                return (RoundKind::Hole { from: h.0, to: mid, near: true, far: false }, true);
            }
            if let (None, Some(mid)) = (g_far, g_near) {
                return (RoundKind::Hole { from: mid, to: h.1, near: false, far: true }, true);
            }
        }
        (RoundKind::Hole { from: h.0, to: h.1, near, far }, false)
    };
    let max_dt = 2.5 * least;
    if let Some(b) = boss
        && holes.first().is_none_or(|h| b.0 < h.0)
    {
        return vec![(RoundKind::Boss { from: b.0, to: b.1 }, false)];
    }
    let mut kinds: Vec<_> = holes.into_iter().map(hole_of).collect();
    let cone = |near| find_cone(in_hits, out_hits, d, near, max_dt, tol);
    match kinds.as_slice() {
        [] => {
            kinds.extend(cone(true).map(|k| (k, false)));
            kinds.extend(cone(false).map(|k| (k, false)));
            if kinds.is_empty() {
                kinds.push((RoundKind::Unknown, false));
            }
        }
        [(RoundKind::Hole { near, far, .. }, false)] if near != far => kinds.extend(cone(*far).map(|k| (k, false))),
        _ => {}
    }
    kinds
}

/// Features on a rim, in depth order. Each gap between the two rays
/// opens on the faces of its own material span, even behind another wall.
pub(super) fn probe(inner: &Hits, outer: &Hits, part: u16, d: [f64; 3], least: f64, tol: f64) -> Vec<RoundKind> {
    probe_detailed(inner, outer, part, d, least, tol).into_iter().map(|(k, _)| k).collect()
}

/// Match by depth, not by the order the ray met the walls. A wall
/// missing at one station must not shift the votes for every wall behind it.
/// Consume one observation from each supporting station. A shallow slope
/// can put one sample within tolerance of two others that disagree.
pub(super) fn agreed(probes: &mut [Vec<RoundKind>], need: usize, same: impl Fn(&RoundKind, &RoundKind) -> bool) -> Vec<(RoundKind, Vec<(usize, RoundKind)>)> {
    let mut out = Vec::new();
    while let Some(&k) = probes.iter().flatten().find(|k| probes.iter().filter(|p| p.iter().any(|o| same(k, o))).count() >= need) {
        let votes = probes
            .iter_mut()
            .enumerate()
            .filter_map(|(i, p)| {
                let j = p.iter().position(|o| same(&k, o))?;
                Some((i, p.remove(j)))
            })
            .collect();
        out.push((k, votes));
    }
    out
}

pub(super) fn agree(a: &RoundKind, b: &RoundKind, tol: f64) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= tol;
    match (a, b) {
        (RoundKind::Hole { from: a0, to: a1, near: an, far: af }, RoundKind::Hole { from: b0, to: b1, near: bn, far: bf }) => {
            near(*a0, *b0) && near(*a1, *b1) && an == bn && af == bf
        }
        (RoundKind::Boss { from: a0, to: a1 }, RoundKind::Boss { from: b0, to: b1 }) => near(*a0, *b0) && near(*a1, *b1),
        (RoundKind::Cone { hole: ah, angle: aa, at: a0, near: an }, RoundKind::Cone { hole: bh, angle: ba, at: b0, near: bn }) => {
            ah == bh && an == bn && (aa - ba).abs() < 0.5 && near(*a0, *b0)
        }
        (RoundKind::Blend { radius: a, at: a0 }, RoundKind::Blend { radius: b, at: b0 }) => same_opt(*a, *b) && near(*a0, *b0),
        (RoundKind::Unknown, RoundKind::Unknown) => true,
        _ => false,
    }
}

/// A blind end as a ray inside a hole's wall reads it: its depth, and its outward normal's parts
/// toward the wall and along the view.
type End = (f64, P);

/// Where a blind hole's wall ends, and the radius of the round it runs out through where that
/// lands on no floor; `None` where the end is the floor already, or is not made out.
///
/// `end` reads the blind end on the ray a given way inside the wall. Square to the view a hair
/// (`by`) inside, it is the floor and the wall's end both. Leaning there, the wall runs out
/// through something else (a round, a chamfer, a drill's point) and the ray has read partway
/// down that: far down a round, which leaves the wall tangent to it and so drops fastest right
/// beside it. The profile is read again at half and a quarter of the way in. Two readings give
/// the line or the circle through them square to their normals, and it is followed to the wall;
/// both pairs of readings must say the same. A circle tangent to the wall is a round, and the
/// wall ends level with its centre, wherever the fitted wall is taken to be within `tol`.
///
/// Where the round lands on a floor square to the view, its radius deeper, that floor is the
/// hole's depth, as it is a pocket's (`Walls::rounds_into`). A round that lands on none (a keeper
/// lip's blend into a narrower bore, a ball end) leaves the depth of the full diameter, and its
/// radius is told with it (`Some(Some(r))`).
///
/// Any other blend (an elliptical one, a spline's) is followed to the wall by `blend_foot`; one
/// landing on no floor is told with no radius (`Some(None)`).
fn foot(end: &dyn Fn(f64) -> Option<End>, by: f64, tol: f64) -> Option<(f64, Option<Option<f64>>)> {
    let square = |m: P| m[1].abs() > 1f64.to_radians().cos();
    if end(by).is_none_or(|e| square(e.1)) {
        return None;
    }
    round_foot(end, by, tol).map(|(at, r)| (at, r.map(Some))).or_else(|| blend_foot(end, by, tol))
}

/// `foot` through a round of one radius or a straight slope.
fn round_foot(end: &dyn Fn(f64) -> Option<End>, by: f64, tol: f64) -> Option<(f64, Option<f64>)> {
    let square = |m: P| m[1].abs() > 1f64.to_radians().cos();
    let first = end(by)?;
    let (half, quarter) = (end(0.5 * by)?, end(0.25 * by)?);
    // The second reading is the nearer the wall; depth against distance from the axis.
    let reach = |(ia, (za, ma)): (f64, End), (ib, (zb, mb)): (f64, End)| {
        let (ma, mb) = (unit(ma), unit(mb));
        let (step, turn) = ([ia - ib, zb - za], sub(ma, mb));
        let radius = dot(step, turn) / dot(turn, turn);
        if radius > 0.0 && (ib - radius * (1.0 + mb[0])).abs() <= tol { (zb + radius * mb[1], Some(radius)) } else { (zb - ib * mb[0] / mb[1], None) }
    };
    let (a, b) = (reach((by, first), (0.5 * by, half)), reach((0.5 * by, half), (0.25 * by, quarter)));
    if !((a.0 - b.0).abs() <= tol) {
        return None;
    }
    let radius = match (a.1, b.1) {
        (Some(x), Some(y)) if same_size(x, y) => y,
        (None, None) => return Some((b.0, None)),
        _ => return None,
    };
    let floor = b.0 - radius * quarter.1[1].signum();
    Some(match end(radius + by) {
        Some((z, m)) if square(m) && (z - floor).abs() <= tol => (z, None),
        _ => (b.0, Some(radius)),
    })
}

/// `foot` through a blend of no one radius. Leaving the wall tangent, a smooth blend's inset
/// runs as the n-th power of its depth from the wall's end, n = 2 where it leaves with a
/// curvature (a circle's or an ellipse's), 3 where it leaves with none (a G2 spline's), 4 past
/// that; so its depth runs as a power series in the n-th root of the inset `x` (a circle's of
/// radius R as `sqrt(2Rx - x²)`), a straight run-out its linear term. Four readings, a hair inside
/// the wall and a half, a quarter and an eighth of that, fix the first four terms, and the first
/// term is the wall's end; a fifth, at a sixteenth, must fall on the same series, and the surface
/// must lean as it runs at the first and the last. Read outward from the wall, the blend lands on
/// a floor where it meets, with no step, a face square to the view that stays level further in:
/// that floor is the hole's depth.
fn blend_foot(end: &dyn Fn(f64) -> Option<End>, by: f64, tol: f64) -> Option<(f64, Option<Option<f64>>)> {
    // A shallow ellipse itself gets within a degree of square at its tip.
    // Require an axial normal to confirm a flat, especially beside a through bore.
    let flat = |m: P| m[1].abs() > 1f64.to_radians().cos() && m[0].abs() <= f32::EPSILON as f64;
    let read = |j: i32| end(by * 0.5f64.powi(j));
    let e = [read(0)?, read(1)?, read(2)?, read(3)?, read(4)?];
    let z = e.map(|e| e.0);
    // The same readings, on the series in x^(1/n) for each order of contact in turn.
    // A steep blend can satisfy several orders within tolerance. Choose the one
    // predicting the independent fifth depth best before extrapolating to the wall.
    let (_, wall) = (2..=4)
        .filter_map(|n: i32| {
            // z_j = Σ c_i s_j^i with s_j = (x_j / by)^(1/n) = 2^(-j/n): a 4 x 4 solve, by elimination.
            let s = |j: usize| 0.5f64.powf(j as f64 / n as f64);
            let mut a: [[f64; 5]; 4] = std::array::from_fn(|j| std::array::from_fn(|i| if i < 4 { s(j).powi(i as i32) } else { z[j] }));
            for col in 0..4 {
                let pivot = (col..4).max_by(|&p, &q| a[p][col].abs().total_cmp(&a[q][col].abs()))?;
                a.swap(col, pivot);
                for row in 0..4 {
                    if row != col {
                        let f = a[row][col] / a[col][col];
                        for k in col..5 {
                            a[row][k] -= f * a[col][k];
                        }
                    }
                }
            }
            let c: [f64; 4] = std::array::from_fn(|i| a[i][4] / a[i][i]);
            let at = |s: f64| c[0] + s * (c[1] + s * (c[2] + s * c[3]));
            // Its slope against the inset, `dz/dx = dz/ds · s / (n x)` with `x = by s^n`, is what
            // the surface's normal says: `m[0] / m[1]` (the inset runs against the outward radial).
            let slope = |s: f64| (c[1] + s * (2.0 * c[2] + s * 3.0 * c[3])) / (n as f64 * by * s.powi(n - 1));
            let leans = |j: usize| (slope(s(j)).atan() - (e[j].1[0] / e[j].1[1]).atan()).abs() <= 1e-3;
            // Off the series, or straight (`round_foot`'s, which did not agree): not made out.
            let error = (at(s(4)) - z[4]).abs();
            (error <= tol && leans(0) && leans(4) && c[1].abs() > tol).then_some((error, c[0]))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let deeper = (z[0] - wall).signum();
    // Outward from the wall: the blend goes on deeper until it lands, or runs out into nothing.
    let mut last = (by, z[0]);
    // A doubling can pass the axis or a through bore. Once it does,
    // bisect the remaining interval down to one probe width.
    let mut limit = None;
    loop {
        let x = match limit {
            None if last.0 < by * 1e6 => 2.0 * last.0,
            Some(hi) if hi - last.0 > by => 0.5 * (last.0 + hi),
            _ => break,
        };
        let Some((t, m)) = end(x) else {
            limit = Some(x);
            continue;
        };
        if (t - last.1) * deeper < -tol {
            return Some((wall, Some(None)));
        }
        if flat(m) {
            // Locate the first flat before choosing its depth. A doubled probe may
            // already be on the pilot's floor beyond a narrow counterbore ledge.
            let (mut lo, mut hi, mut floor) = (last.0, x, t);
            for _ in 0..48 {
                let mid = 0.5 * (lo + hi);
                if let Some((z, _)) = end(mid).filter(|(_, n)| flat(*n)) {
                    hi = mid;
                    floor = z;
                } else {
                    lo = mid;
                }
            }
            // Use the interior reading. At the boundary a nearly axial normal
            // can still belong to the very tip of an ellipse.
            let Some((depth, _)) = end(hi + by).filter(|(z, n)| flat(*n) && (z - floor).abs() <= tol) else {
                return Some((wall, Some(None)));
            };
            let joined = end(lo).is_some_and(|(z, _)| (z - depth).abs() <= 4.0 * tol);
            return Some(if joined { (depth, None) } else { (wall, Some(None)) });
        }
        last = (x, t);
    }
    Some((wall, Some(None)))
}

/// At the middle of a groove even a thread clipped flat at both ends
/// has a flank around the rim. Follow that flank in both directions. Its
/// tangent (r e_theta, dt/dtheta) is perpendicular to the surface normal,
/// and its rise per radian must stay constant.
fn thread_gap(tracer: &Tracer, part: u16, c: P, r: f64, angle: f64, a: f64, b: f64, tol: f64) -> bool {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    let mid = 0.5 * (a + b);
    let field = |theta, t| tracer.field(part, polar(c, r, theta), t);
    // A gap between lugs is open all around. Otherwise bracket the flank
    // between this ray in air and one in material at the same depth.
    let mut air = angle;
    let Some(mut solid) = [angle + PI, angle + FRAC_PI_2, angle - FRAC_PI_2].into_iter().find(|&q| field(q, mid)[0] < 0.0) else { return false };
    while (solid - air).abs() * r > tol {
        let q = 0.5 * (air + solid);
        if field(q, mid)[0] < 0.0 {
            solid = q;
        } else {
            air = q;
        }
    }
    // The field divided by its axial derivative gives the depth error.
    let sample = |q, t| {
        let [f, x, y, z] = field(q, t);
        let (n, axial) = tracer.cam.project([x, y, z]);
        (f / axial, -cross(polar([0.0; 2], r, q), n) / axial)
    };
    let (offset, rise) = sample(air, mid);
    let pitch = TAU * rise.abs();
    if !pitch.is_finite() || pitch <= b - a {
        return false;
    }
    for end in [a, b] {
        let t = 0.5 * (mid + end);
        let (error, slope) = sample(air + (t - mid + offset) / rise, t);
        if !(error.abs() <= tol && (slope - rise).abs() <= tol) {
            return false;
        }
    }
    // Follow both sides of the groove out to its bottom. A cam slot
    // opening into a jacket loses its sides before reaching the outer wall.
    let mut lo = r;
    let mut step = 0.5 * pitch;
    while step > tol {
        let p = polar(c, lo + step, angle);
        if ![a - tol, b + tol].into_iter().all(|t| tracer.solid_between(part, polar(c, lo, angle), p, t)) {
            step *= 0.5;
        } else if tracer.field(part, p, mid)[0] < 0.0 {
            return true;
        } else {
            lo += step;
            step = (2.0 * step).min(r + pitch - lo);
        }
    }
    false
}

fn rim_offset(r: f64, ext: f64) -> f64 {
    (1e-3 * r).max(1e-6 * ext)
}

/// What the rays a hair inside and outside a circle say it is at one place round it, each blind
/// hole's depth made exact where its wall runs out short of a sharp floor (`foot`).
pub(super) fn probe_rim(tracer: &Tracer, part: u16, c: P, r: f64, angle: f64, ext: f64) -> Vec<RoundKind> {
    let (by, tol, d) = (rim_offset(r, ext), 1e-5 * ext, tracer.cam.d);
    let inner = tracer.cast(polar(c, r - by, angle));
    let mut outer = tracer.cast(polar(c, r + by, angle));
    // Treat a thread groove as part of the wall. Drop each exit/entry
    // pair from the back so the remaining indices stay put.
    let start = outer.c.partition_point(|h| h.part < part);
    let end = outer.c.partition_point(|h| h.part <= part);
    for i in (start + 2..end).step_by(2).rev() {
        if thread_gap(tracer, part, c, r + by, angle, outer.c[i - 1].t, outer.c[i].t, tol) {
            outer.c.drain(i - 1..=i);
        }
    }
    let mut detailed = probe_detailed(&inner, &outer, part, d, 5.0 * by, tol);
    let out = polar([0.0; 2], 1.0, angle);
    let radial: [f64; 3] = std::array::from_fn(|k| out[0] * tracer.cam.u[k] + out[1] * tracer.cam.v[k]);
    let mut blends = Vec::new();
    for (kind, cross_gallery) in &mut detailed {
        let RoundKind::Hole { from, to, near, far } = kind else { continue };
        if *cross_gallery {
            // On a hub the mouth of a radial drill is a saddle. Measure from the
            // crown, not the mean of the rim heights. For concentric cylinders the
            // mouth normal points away from the gallery axis: its radial projection
            // and its axial projection must give the same outside radius.
            let (mouth, mid) = if *near { (from, *to) } else { (to, *from) };
            if let Some(hit) = outer.of(part).iter().find(|h| h.enter == *near && (h.t - *mouth).abs() <= tol) {
                let n = hit.n.map(f64::from);
                let axial = dot3(n, d);
                let radius = (*mouth - mid) / axial;
                let lateral = (r + by) * dot3(radial, n);
                if radius > 0.0 && (radius * (1.0 - axial * axial) - lateral).abs() <= tol {
                    *mouth = mid + radius.copysign(axial);
                }
            }
            continue;
        }
        if near == far {
            continue;
        }
        let near = *near;
        let (mouth, blind) = if near { (*from, *to) } else { (*to, *from) };
        // The first face of the part a ray down the hole meets past its mouth, short of the axis.
        let end = |inset: f64| {
            if inset >= r {
                return None;
            }
            // The first reading of a blind floor is the inner ray we already traced.
            let extra = (inset != by).then(|| tracer.cast(polar(c, r - inset, angle)));
            let mut crossings = extra.as_ref().unwrap_or(&inner).of(part).iter();
            let hit = if near { crossings.find(|h| h.enter && h.t > mouth + tol) } else { crossings.rev().find(|h| !h.enter && h.t < mouth - tol) }?;
            let n = hit.n.map(f64::from);
            Some((hit.t, [dot3(n, radial), dot3(n, d)]))
        };
        // A wall with no length is no hole's: a steep taper's rim reads as one a hair inside it.
        let Some((at, blend)) = foot(&end, by, tol).filter(|f| (f.0 - mouth).abs() > 5.0 * by && (f.0 - mouth) * (blind - mouth) > 0.0) else { continue };
        *(if near { to } else { from }) = at;
        blends.extend(blend.map(|radius| RoundKind::Blend { radius, at }));
    }
    let mut kinds: Vec<RoundKind> = detailed.into_iter().map(|(k, _)| k).collect();
    kinds.extend(blends);
    kinds
}

pub(super) fn quadrants() -> impl Iterator<Item = f64> {
    (0..4).map(|k| (52.0 + 90.0 * k as f64).to_radians())
}

fn classify(mut probes: Vec<Vec<RoundKind>>, tol: f64) -> Vec<RoundKind> {
    // A cross-drill splits the wall at some azimuths. Count the two pieces as
    // one only when two other stations see that exact wall uninterrupted.
    // Otherwise keep separate walls and sloping mouths distinct.
    for i in 0..probes.len() {
        let mut j = 0;
        while j + 1 < probes[i].len() {
            if let [RoundKind::Hole { from, near, far: true, .. }, RoundKind::Hole { to, near: true, far, .. }] = probes[i][j..j + 2] {
                let whole = RoundKind::Hole { from, to, near, far };
                if probes.iter().filter(|p| p.iter().any(|k| agree(k, &whole, tol))).count() >= 2 {
                    probes[i].splice(j..j + 2, [whole]);
                    continue;
                }
            }
            j += 1;
        }
    }
    let mut kinds: Vec<_> = agreed(&mut probes, 3, |a, b| agree(a, b, tol)).into_iter().map(|(k, _)| k).collect();
    // On an oblique face the mouth varies in depth. Match the remaining
    // spans where they overlap, keeping a blind hole's flat floor fixed.
    let oblique = |a: &RoundKind, b: &RoundKind| match (*a, *b) {
        (RoundKind::Hole { from: a0, to: a1, near, far }, RoundKind::Hole { from: b0, to: b1, near: bn, far: bf }) => {
            (near || far) && near == bn && far == bf && a0 < b1 && b0 < a1 && (near || (a0 - b0).abs() <= tol) && (far || (a1 - b1).abs() <= tol)
        }
        _ => false,
    };
    for (kind, votes) in agreed(&mut probes, 3, oblique) {
        let RoundKind::Hole { mut from, mut to, near, far } = kind else { continue };
        let n = votes.len() as f64;
        let mut sum = 0.0;
        for (_, vote) in votes {
            if let RoundKind::Hole { from: a, to: b, .. } = vote {
                if near && far {
                    from = from.min(a);
                    to = to.max(b);
                } else {
                    sum += if near { a } else { b };
                }
            }
        }
        if !near {
            to = sum / n;
        }
        if !far {
            from = sum / n;
        }
        kinds.push(RoundKind::Hole { from, to, near, far });
    }
    if kinds.is_empty() {
        kinds.push(RoundKind::Unknown);
    }
    kinds
}

/// An axis callout needs one identifiable wall, not just a round outline. Cast through
/// *all* parts, including behind a visible assembly edge. The same single material
/// step must survive narrowing the probes to the curve fit precision: a sphere's
/// apparent rim shrinks in depth, and two aligned cheeks give two steps.
pub(crate) fn cylinder_at(model: &Model, view: &View, at: P) -> Option<(P, f64, usize)> {
    let ext = model.extent();
    let exact = 2e-7 * ext; // View::build's curve fit
    let mut edges = view.curves.iter().filter(|e| e.visible && e.prim.distance(at) <= exact);
    let edge = edges.next()?;
    let Prim::Circle { c, r } = edge.prim else { return None };
    if edges.next().is_some() || r <= exact || view.interrupted.iter().any(|b| dist(view.cam.project(b.mouth).0, c) <= exact && (b.dia - 2.0 * r).abs() <= exact) {
        return None;
    }
    let tol = 1e-5 * ext; // as in rounds; keep clear of other diameters even in a press fit
    let pad = [r + tol; 2];
    let tracer = Tracer::new(model, view.cam, (sub(c, pad), add(c, pad)), r, None);
    let mut wall = None;
    for i in 0..16 {
        let angle = std::f64::consts::TAU * (i as f64) / 16.0;
        for inset in [tol, exact] {
            let inner = tracer.cast(polar(c, r - inset, angle));
            let outer = tracer.cast(polar(c, r + inset, angle));
            let mut found = None;
            for part in 0..model.parts.len() as u16 {
                let (a, b) = (inner.material(part), outer.material(part));
                for (boss, steps) in [(true, less(&a, &b)), (false, less(&b, &a))] {
                    for (from, to) in steps {
                        if to - from <= tol {
                            continue;
                        }
                        if part != edge.part || found.is_some() {
                            return None;
                        }
                        found = Some((boss, from, to));
                    }
                }
            }
            let (boss, from, to) = found?;
            // The step must start at this visible rim. A rear bore can
            // share a circle with a conical recess on the front face.
            let (solid, open) = if boss { (&inner, &outer) } else { (&outer, &inner) };
            let front = solid.first()?;
            if front.part != edge.part || front.t != from || open.first().is_some_and(|hit| hit.t <= from + tol) {
                return None;
            }
            let (outside, start, end) = *wall.get_or_insert((boss, from, to));
            if boss != outside || (from - start).abs() > tol || (to - end).abs() > tol {
                return None;
            }
        }
    }
    let part = edge.part as usize;
    // Assembly sheets do not resolve which step a tap names. Do not
    // identify a bore on that axis as a plain cylinder.
    if model.is_assembly() && !wall?.0 && model.parts[part].taps.iter().any(|tap| dist(view.cam.project(tap.at).0, c) <= tol) {
        return None;
    }
    Some((c, r, part))
}

/// Every full circle of a view, said what it is: four pairs of rays round it must agree.
pub fn rounds(view: &View, tracer: &Tracer, ext: f64) -> Vec<Round> {
    let tol = 1e-5 * ext;
    let mut out = Vec::new();
    for curve in &view.curves {
        let Prim::Circle { c, r } = curve.prim else { continue };
        let probes: Vec<_> = quadrants().map(|a| probe_rim(tracer, curve.part, c, r, a, ext)).collect();
        out.extend(classify(probes, tol).into_iter().map(|kind| Round { c, r, visible: curve.visible, part: curve.part, kind }));
    }
    split_bores(view, tracer, ext, &mut out);
    out
}

/// A nearer wall, overhanging flange, or crossing rear-wall edge can split a circular bore or
/// cylindrical boss into visible/hidden arcs or leave a tiny gap in a >300° visible rim. Keep the
/// strokes separate on paper, but recover the certified 3D round whenever the exact field proves
/// the full cylinder exists.
fn split_bores(view: &View, tracer: &Tracer, ext: f64, out: &mut Vec<Round>) {
    use std::f64::consts::TAU;
    let tol = 4e-6 * ext; // same circle tolerance as fit::merge_arcs
    let probe_tol = 1e-5 * ext;
    let d = tracer.cam.d;
    let arcs: Vec<_> = view
        .curves
        .iter()
        .filter_map(|curve| match curve.prim {
            Prim::Arc { c, r, a0, a1 } => Some((curve.part, c, r, a0, a1, curve.visible)),
            _ => None,
        })
        .collect();
    let in_spans = |ang: f64, spans: &[(f64, f64)]| {
        let a = ang.rem_euclid(TAU);
        spans.iter().any(|&(s0, s1)| (a >= s0 && a <= s1) || (a + TAU >= s0 && a + TAU <= s1) || (a - TAU >= s0 && a - TAU <= s1))
    };
    let merged_spans = |items: &[&(u16, P, f64, f64, f64, bool)], gap: f64| {
        let raw: Vec<(f64, f64)> = items
            .iter()
            .flat_map(|a| {
                let lo = a.3.rem_euclid(TAU);
                let hi = lo + a.4 - a.3;
                [(lo - TAU, hi - TAU), (lo, hi)]
            })
            .collect();
        union_spans(raw, gap)
    };
    for &(part, c, r, _, _, _) in &arcs {
        if out.iter().any(|o| o.part == part && dist(o.c, c) <= tol && (o.r - r).abs() <= tol) {
            continue;
        }
        let rim: Vec<_> = arcs.iter().filter(|&&(p, o, radius, ..)| p == part && dist(o, c) <= tol && (radius - r).abs() <= tol).collect();
        let visible = rim.iter().any(|a| a.5);
        let gap = tol / r;
        let by = (1e-3 * r).max(1e-6 * ext);
        // Just outside the rim at `angle`, the part is entered at `from` and left at `to` through
        // faces square to the view, where each is asked for (rejects helical thread flanks).
        let flat = |hits: &Hits, enter: bool, t: f64| hits.of(part).iter().any(|h| h.enter == enter && (h.t - t).abs() <= probe_tol && lean(h.n, d) <= 2.0);
        let flat_ends = |angle: f64, (near, from): (bool, f64), (far, to): (bool, f64)| {
            let hits = tracer.cast(polar(c, r + by, angle));
            (!near || flat(&hits, true, from)) && (!far || flat(&hits, false, to))
        };
        let full_circle = merged_spans(&rim, gap).iter().any(|&(a, b)| a <= gap && b >= TAU - gap);

        // Case 1: full 360° circle composed of visible + hidden arcs.
        if full_circle && visible && !rim.iter().all(|a| a.5) {
            // Check both strokes, even when the shorter one falls between the
            // usual four probes. Complementary notches may lie at different depths.
            let angles = rim.iter().map(|a| 0.5 * (a.3 + a.4)).chain(quadrants());
            let mut probes: Vec<_> = angles.map(|a| probe_rim(tracer, part, c, r, a, ext)).collect();
            let need = probes.len();
            let mut added = false;
            for (kind, _) in agreed(&mut probes, need, |a, b| agree(a, b, probe_tol)) {
                if matches!(kind, RoundKind::Hole { .. } | RoundKind::Blend { .. }) {
                    out.push(Round { c, r, visible, part, kind });
                    added = true;
                }
            }
            if added {
                continue;
            }
            // Overhung bore: a flange/rail overhanging part of a through or blind bore hides that
            // arc behind a nearer solid (`near = false`) while the bore cylinder itself runs
            // continuously through `[from, to]` on the exact same open opposite face.
            let vis_rim: Vec<_> = rim.iter().copied().filter(|a| a.5).collect();
            let hid_rim: Vec<_> = rim.iter().copied().filter(|a| !a.5).collect();
            if !vis_rim.is_empty() && !hid_rim.is_empty() {
                let vis_spans = merged_spans(&vis_rim, gap);
                let vis_angles: Vec<f64> = vis_rim.iter().map(|a| 0.5 * (a.3 + a.4)).chain(quadrants().filter(|&q| in_spans(q, &vis_spans))).collect();
                let hid_angles: Vec<f64> = hid_rim.iter().map(|a| 0.5 * (a.3 + a.4)).chain(quadrants().filter(|&q| !in_spans(q, &vis_spans))).collect();
                let mut vis_probes: Vec<_> = vis_angles.iter().map(|&a| probe_rim(tracer, part, c, r, a, ext)).collect();
                let hid_probes: Vec<_> = hid_angles.into_iter().map(|a| probe_rim(tracer, part, c, r, a, ext)).collect();
                let vis_need = vis_probes.len();
                for (kind, _) in agreed(&mut vis_probes, vis_need, |a, b| agree(a, b, probe_tol)) {
                    let RoundKind::Hole { from, to, near, far } = kind else { continue };
                    if !vis_angles.iter().all(|&a| flat_ends(a, (near, from), (far, to))) {
                        continue;
                    }
                    let supported = hid_probes.iter().all(|hp| {
                        hp.iter().any(|hk| {
                            matches!(
                                *hk,
                                RoundKind::Hole { from: hf, to: ht, near: hnear, far: hfar }
                                    if hf <= from + probe_tol
                                        && ht >= to - probe_tol
                                        && ((far && hfar && (ht - to).abs() <= probe_tol) || (near && hnear && (hf - from).abs() <= probe_tol))
                            )
                        })
                    });
                    if supported {
                        out.push(Round { c, r, visible, part, kind });
                    }
                }
            }
            continue;
        }

        // Case 2: a crossing edge interrupts a rim, even one entirely on the far face.
        // Count both line styles toward a bore, requiring unanimous field probes on
        // every stroke and in every gap. Only visible rims can establish bosses.
        let clipped = union_spans(
            rim.iter()
                .flat_map(|a| {
                    let lo = a.3.rem_euclid(TAU);
                    let hi = lo + (a.4 - a.3).min(TAU);
                    if hi <= TAU { vec![(lo, hi)] } else { vec![(lo, TAU), (0.0, hi - TAU)] }
                })
                .collect(),
            gap,
        );
        let sweep: f64 = clipped.iter().map(|&(a, b)| b - a).sum();
        if sweep < 300.0_f64.to_radians() {
            continue;
        }
        let mut angles: Vec<f64> = quadrants().collect();
        angles.extend(rim.iter().map(|a| 0.5 * (a.3 + a.4)));
        let gaps = angles.len();
        for (k, &(_, end)) in clipped.iter().enumerate() {
            let start = clipped.get(k + 1).map_or(clipped[0].0 + TAU, |s| s.0);
            if start > end || (clipped.len() == 1 && full_circle) {
                angles.push(0.5 * (end + start));
            }
        }
        let mut probes: Vec<_> = angles.iter().map(|&a| probe_rim(tracer, part, c, r, a, ext)).collect();
        // Near a transverse drill's tangent the two rays can also delimit short
        // slivers on its curved wall. They cannot be flat-ended bores. Exclude
        // them before counting candidate walls, then verify the common depths below.
        for (&angle, station) in angles.iter().zip(&mut probes) {
            station.retain(|k| match *k {
                RoundKind::Hole { from, to, near, far } => (near || far) && flat_ends(angle, (near, from), (far, to)),
                _ => true,
            });
        }
        let need = probes.len();
        let mut found_hole = false;
        if probes.iter().all(|p| p.iter().filter(|k| matches!(k, RoundKind::Hole { .. })).count() <= 2) {
            // Only consume hole votes so the boss check can reuse the same quadrant rays.
            let same_hole = |a: &RoundKind, b: &RoundKind| matches!(a, RoundKind::Hole { .. }) && agree(a, b, probe_tol);
            for (kind, _) in agreed(&mut probes, need, same_hole) {
                // Both ends must still be flat (thread flanks also trace long arcs). An
                // open mouth is on the outer ray, a blind floor on the inner one, with
                // the opposite crossing direction. Reject enclosed voids and sloped ends.
                let RoundKind::Hole { from, to, near, far } = kind else { continue };
                let flat_floor = |angle| match (near, far) {
                    (true, true) => true,
                    (true, false) => flat(&tracer.cast(polar(c, r - by, angle)), true, to),
                    (false, true) => flat(&tracer.cast(polar(c, r - by, angle)), false, from),
                    (false, false) => false,
                };
                if angles.iter().all(|&a| flat_ends(a, (near, from), (far, to)) && flat_floor(a)) {
                    out.push(Round { c, r, visible, part, kind });
                    found_hole = true;
                }
            }
        }
        if !found_hole && rim.iter().all(|a| a.5) {
            for (kind, _) in agreed(&mut probes[..4], 4, |a, b| agree(a, b, probe_tol)) {
                let RoundKind::Boss { from, to } = kind else { continue };
                if angles[gaps..].iter().all(|&a| tracer.cast(polar(c, r - by, a)).material(part).iter().any(|&(s0, s1)| s0 <= from + probe_tol && s1 >= to - probe_tol)) {
                    out.push(Round { c, r, visible, part, kind });
                }
            }
        }
    }
}

/// A tapped hole a view sees along its axis (`tapped`): the hole, the depth of its mouth, and
/// which way along the view it runs into the part from there (+1 deeper, -1 nearer).
#[derive(Clone, Debug)]
pub struct Tapped {
    pub hole: Hole,
    pub mouth: f64,
    pub inward: f64,
}

/// A circular wall with material above and below an opening. Keep its dimensions:
/// unlike a merged mouth this is often intentional, for example an oil port.
#[derive(Clone, Copy, Debug)]
pub struct InterruptedBore {
    pub mouth: [f64; 3],
    pub dia: f64,
    /// A point on the nominal wall proven to be in air.
    pub opening: [f64; 3],
}

/// A wide cross-drill can split every classification probe into two walls.
/// Look for one station where material spans both, and another where it opens.
/// A groove or the slot between clevis lugs has no such continuous station.
/// A chamfer or round can lean just as much as a thread flank. Across a
/// diameter its depth repeats, while a helical flank advances half a pitch.
pub fn interrupted_bores(tracer: &Tracer, rounds: &[Round], ext: f64) -> Vec<InterruptedBore> {
    let tol = 1e-5 * ext;
    let mut out = Vec::new();
    // Each fitted rim contributes its rounds together, including those from split_bores.
    for rim in rounds.chunk_by(|a, b| a.part == b.part && a.c == b.c && a.r == b.r) {
        let Round { c, r, part, .. } = rim[0];
        let mut spans: Vec<_> = rim
            .iter()
            .filter_map(|round| match round.kind {
                RoundKind::Hole { from, to, near, far } if near || far => Some((from, to, near, far)),
                _ => None,
            })
            .collect();
        if spans.is_empty() {
            continue;
        }
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let by = (1e-3 * r).max(1e-6 * ext);
        // Include the four classification stations. On a shaft the two
        // diameters can read different depths at the same saddle mouth.
        let stations: Vec<_> = quadrants().chain((0..16).map(|i| std::f64::consts::TAU * i as f64 / 16.0)).map(|angle| (angle, tracer.cast(polar(c, r + by, angle)))).collect();
        let mouth = |t: f64, enter: bool| {
            let sees = |i: usize| stations[i].1.of(part).iter().any(|h| h.enter == enter && (h.t - t).abs() <= tol);
            (sees(0) && sees(2)) || (sees(1) && sees(3))
        };
        let mut spans = spans.into_iter().peekable();
        while let Some((from, mut to, near, mut far)) = spans.next() {
            if near && !mouth(from, true) {
                continue;
            }
            let intact = |end: f64| stations.iter().any(|(_, hits)| hits.of(part).as_chunks::<2>().0.iter().any(|[a, b]| a.t <= from + tol && b.t >= end - tol));
            // With several ports the intermediate ends can all be curved.
            // Test the far mouth only after spanning the last opening.
            while far
                && let Some(&(_, end, true, open)) = spans.peek()
                && intact(end)
            {
                (to, far) = (end, open);
                spans.next();
            }
            if !(near || far) || (far && !mouth(to, false)) || !intact(to) {
                continue;
            }
            let opening = stations.iter().find_map(|(angle, hits)| {
                let angle = *angle;
                hits.of(part).windows(2).find_map(|pair| {
                    let (a, b) = (pair[0].t, pair[1].t);
                    if pair[0].enter || a <= from + tol || b >= to - tol || b - a <= 2.0 * tol || thread_gap(tracer, part, c, r + by, angle, a, b, tol) {
                        return None;
                    }
                    // A neighbouring hole behind a thin web also splits an outer ray.
                    // Prove air across the nominal radius before reporting an opening.
                    let mid = 0.5 * (a + b);
                    tracer.air_between(part, polar(c, r - by, angle), polar(c, r + by, angle), mid - tol, mid + tol).then(|| tracer.cam.point(polar(c, r, angle), mid))
                })
            });
            if let Some(opening) = opening {
                out.push(InterruptedBore { mouth: tracer.cam.point(c, if near { from } else { to }), dia: 2.0 * r, opening });
            }
        }
    }
    out
}

/// A rim more than half round, of a hole no round was certified at, that no one circle bounds
/// (`broken_rims`), and what its gaps open into. Its mouth is at depth `mouth` (on the side
/// facing the viewer where `near`). A wider step ends at its pilot even when the pilot runs
/// through. For other rims, `through` means the centre ray meets none of the part.
#[derive(Clone, Copy, Debug)]
pub struct BrokenRim {
    pub c: P,
    pub r: f64,
    pub part: u16,
    pub mouth: f64,
    pub near: bool,
    pub through: bool,
    pub gap: RimGap,
}

/// What a broken rim's gaps open into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RimGap {
    /// Another hole: one breaks into the other.
    Hole,
    /// A notch out of the rim, an edge running out from each end of a gap: a keyway, a
    /// keyhole's slot, a hole open to the part's edge.
    Notch,
    /// Flats, each gap closed by a line across it from end to end: a D or double-D bore.
    Flat,
    /// An edge or slot breaks a wider step while the pilot stays round.
    Step,
}

/// Does the surviving arc of a wider rim open directly onto this pilot?
/// Return the mouth, side and interior depth interval to probe for air.
fn step_span(pilot: &Round, r: f64, kind: &RoundKind, ext: f64) -> Option<(f64, bool, (f64, f64))> {
    let RoundKind::Hole { from, to, near, far } = pilot.kind else { return None };
    let tol = 1e-5 * ext;
    let (mouth, end, front) = match *kind {
        RoundKind::Cone { hole: true, angle, at, near } => {
            // The pilot's outer ray meets the slope just outside its radius.
            let depth = (r - pilot.r - rim_offset(pilot.r, ext)) / (0.5 * angle.to_radians()).tan();
            (at, if near { at + depth } else { at - depth }, near)
        }
        RoundKind::Hole { from, to, near: true, far: false } => (from, to, true),
        RoundKind::Hole { from, to, near: false, far: true } => (to, from, false),
        _ => return None,
    };
    let joins = if front { near && (end - from).abs() <= tol } else { far && (end - to).abs() <= tol };
    // Leave both boundary faces out. A shallower step has no interior to test.
    let (lo, hi) = if front { (mouth + tol, end - tol) } else { (end + tol, mouth - tol) };
    (joins && lo < hi).then_some((mouth, front, (lo, hi)))
}

/// The rims of a view's arcs that sweep more than half round, about one centre with one radius,
/// that no round of the view (`rounds`) is, and whose gap opens into another hole: where the part
/// is less deep down the centre than just outside the rim, and just outside it across a gap is
/// air in the wall the rim opens in, within the circle of another hole's rim. A tap drilled too
/// near a clearance hole leaves the hole such a rim, which no callout is lettered for as one hole.
/// A fillet, a slot's end or a half bore sweeps half round at most (a twentieth more is the
/// margin); an outside rim (a lug's, a boss's) has the part within it, not air. A gap that opens
/// into no other hole is a keyway's, a keyhole's, an edge's or a flat's (`RimGap`) where the
/// view's edges close it so (`open_gaps`); a rim whose gaps the edges do not account for is left
/// out unless the field shows a wider step opening directly onto a pilot (`step_span`).
pub fn broken_rims(view: &View, tracer: &Tracer, ext: f64, rounds: &[Round]) -> Vec<BrokenRim> {
    use std::f64::consts::{PI, TAU};
    let tol = 4e-6 * ext; // same circle tolerance as `split_bores`
    let probe_tol = 1e-5 * ext;
    let mut out: Vec<BrokenRim> = Vec::new();
    let arcs: Vec<(u16, P, f64, f64, f64)> = view
        .curves
        .iter()
        .filter_map(|curve| match curve.prim {
            Prim::Arc { c, r, a0, a1 } => Some((curve.part, c, r, a0, a1)),
            _ => None,
        })
        .collect();
    let same = |part: u16, c: P, r: f64| move |(p, o, radius): (u16, P, f64)| p == part && dist(o, c) <= tol && (radius - r).abs() <= tol;
    for &(part, c, r, ..) in &arcs {
        let is = same(part, c, r);
        if rounds.iter().any(|o| is((o.part, o.c, o.r))) || out.iter().any(|b| is((b.part, b.c, b.r))) {
            continue;
        }
        let spans = union_spans(
            arcs.iter()
                .filter(|a| is((a.0, a.1, a.2)))
                .flat_map(|a| {
                    let lo = a.3.rem_euclid(TAU);
                    let hi = lo + (a.4 - a.3).min(TAU);
                    if hi <= TAU { vec![(lo, hi)] } else { vec![(lo, TAU), (0.0, hi - TAU)] }
                })
                .collect(),
            tol / r,
        );
        if spans.iter().map(|&(a, b)| b - a).sum::<f64>() <= 1.05 * PI {
            continue;
        }
        let &(a0, a1) = spans.iter().max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0))).unwrap();
        let by = rim_offset(r, ext);
        let mid = 0.5 * (a0 + a1);
        let outside = tracer.cast(polar(c, r + by, mid)).material(part);
        let centre = tracer.cast(c).material(part);
        let deep = |m: &[(f64, f64)]| m.iter().map(|&(a, b)| b - a).sum::<f64>();
        let (Some(first), Some(last)) = (outside.first(), outside.last()) else { continue };
        let face = deep(&outside) - probe_tol;
        if deep(&centre) >= face {
            continue;
        }
        // Its mouth is on the near side where the centre's ray finds the part no nearer than the
        // rim's does, else on the far side; the wall it opens in is the stretch of part there.
        let near = centre.first().is_none_or(|m| m.0 > first.0 + probe_tol);
        let wall = if near { *first } else { *last };
        // A hole's rim, as an arc of the view: air just inside it, the part just outside.
        let rim_of_hole = |o: P, radius: f64, mid: f64| {
            let by = (1e-3 * radius).max(1e-6 * ext);
            deep(&tracer.cast(polar(o, radius - by, mid)).material(part)) < deep(&tracer.cast(polar(o, radius + by, mid)).material(part)) - probe_tol
        };
        // Just outside the rim across a gap (they are sorted round from nought), at its middle:
        // air in the wall the rim opens in, within the circle of another hole's rim. A keyway's,
        // a flat's or an edge's gap is within no other hole's; a hole that only looks into
        // another, seen past it in a nearer wall, has its own wall whole there.
        let into = |q: P| {
            let within: f64 = tracer.cast(q).material(part).iter().map(|&(a, b)| (b.min(wall.1) - a.max(wall.0)).max(0.0)).sum();
            within < wall.1 - wall.0 - probe_tol
                && view.curves.iter().any(|curve| match curve.prim {
                    Prim::Arc { c: o, r: radius, a0, a1 } => curve.part == part && dist(o, c) > tol && dist(q, o) < radius && rim_of_hole(o, radius, 0.5 * (a0 + a1)),
                    Prim::Circle { c: o, r: radius } => curve.part == part && dist(o, c) > tol && dist(q, o) < radius && rim_of_hole(o, radius, 0.0),
                    _ => false,
                })
        };
        let gaps: Vec<(f64, f64)> =
            spans.iter().zip(spans.iter().cycle().skip(1)).map(|(s, next)| (s.1, next.0 + if next.0 <= s.1 { TAU } else { 0.0 })).filter(|(a, b)| b - a > tol / r).collect();
        // A step can leave the outline continuous under it, so no line ends at
        // either tip of its arc. Require a real recess on the surviving arc that
        // meets the smaller wall, and air across the missing rim for its depth.
        let merged = gaps.iter().any(|&(a, b)| into(polar(c, r + by, 0.5 * (a + b))));
        let pilots: Vec<&Round> = rounds.iter().filter(|o| o.part == part && dist(o.c, c) <= tol && o.r + tol < r && matches!(o.kind, RoundKind::Hole { .. })).collect();
        if !merged && !gaps.is_empty() && !pilots.is_empty() {
            let found = out.len();
            for kind in probe_rim(tracer, part, c, r, mid, ext) {
                let Some((mouth, near, (lo, hi))) = pilots.iter().find_map(|p| step_span(p, r, &kind, ext)) else { continue };
                let open = gaps.iter().any(|&(a, b)| {
                    let angle = 0.5 * (a + b);
                    tracer.air_between(part, polar(c, r - by, angle), polar(c, r + by, angle), lo, hi)
                });
                if open {
                    out.push(BrokenRim { c, r, part, mouth, near, through: false, gap: RimGap::Step });
                }
            }
            if out.len() > found {
                continue;
            }
        }
        let gap = if merged {
            Some(RimGap::Hole)
        } else {
            open_gaps(view, part, c, r, &gaps, |mid| tracer.air_between(part, polar(c, r - by, mid), polar(c, r + by, mid), wall.0, wall.1))
        };
        if let Some(gap) = gap {
            out.push(BrokenRim { c, r, part, mouth: if near { first.0 } else { last.1 }, near, through: centre.is_empty(), gap });
        }
    }
    out
}

/// A flat joins the ends of a gap. A notch runs out from both ends. A rounded
/// outside corner also leaves two arcs running out, but a projected arc may
/// belong to a different face. Require air across the rim through this wall.
fn open_gaps(view: &View, part: u16, c: P, r: f64, gaps: &[(f64, f64)], clear: impl Fn(f64) -> bool) -> Option<RimGap> {
    let meet = 2.0 * view.h;
    let from = |q: P, corner: Option<P>| {
        view.curves.iter().filter(move |curve| curve.part == part).filter_map(move |curve| {
            let (a, b) = curve.prim.ends()?;
            let far = if dist(a, q) <= meet {
                b
            } else if dist(b, q) <= meet {
                a
            } else {
                return None;
            };
            match curve.prim {
                Prim::Line { .. } => Some(far),
                Prim::Arc { c: o, r: radius, a0, a1 } if corner.is_some_and(|mid| dist(mid, o) > radius) => {
                    // On a disc both ends of the same outside arc meet the bore.
                    let mid = polar(o, radius, 0.5 * (a0 + a1));
                    Some(if dist(mid, c) > dist(far, c) { mid } else { far })
                }
                _ => None,
            }
        })
    };
    let mut notched = false;
    for &(a0, a1) in gaps {
        let (p, q) = (polar(c, r, a0), polar(c, r, a1));
        if from(p, None).any(|e| dist(e, q) <= meet) {
            continue;
        }
        let runs_out = |corner| [p, q].iter().all(|&point| from(point, corner).any(|e| dist(e, c) > r + meet));
        let mid = 0.5 * (a0 + a1);
        if !(runs_out(None) || runs_out(Some(polar(c, r, mid))) && clear(mid)) {
            return None;
        }
        notched = true;
    }
    (!gaps.is_empty()).then_some(if notched { RimGap::Notch } else { RimGap::Flat })
}

/// The hole a frame is at the mouth of, as a view looking along the frame's z sees it
/// (`opening`): where, how deep its mouth is and which way it runs in from there, where it ends
/// and whether that is out of the part's far side, and how wide it is across.
#[derive(Clone, Copy, Debug)]
pub struct Opening {
    pub at: P,
    pub mouth: f64,
    pub inward: f64,
    pub end: f64,
    pub through: bool,
    pub width: f64,
}

/// The hole of a lone part that the frame at `at`, its z `out`, is at the mouth of, where the
/// view looks along it; `None` where it looks across it. Where `certify`, `None` too where the
/// frame is at no hole: the part is solid just inside it, or nothing walls it in across (a face,
/// a step, an open slot's end). A catalog's `tap` frame is taken at its record's word.
///
/// Whether the hole runs through is the ray down its axis, which is air for its length however
/// it is modelled (a thread's helix is no circle, so no round finds it): it runs through where
/// that ray meets no more of the part. Its width (for where a leader meets it) is the rays
/// across it a little inside its mouth. A blind one's thread depth is not read: the axis ray
/// finds the drill's point, not the thread's end.
pub fn opening(model: &Model, cam: &Camera, ext: f64, at: [f64; 3], out: [f64; 3], certify: bool) -> Option<Opening> {
    const PART: u16 = 0;
    let tol = 1e-7 * ext;
    let along = dot3(out, cam.d);
    if along.abs() < 1.0 - 1e-9 {
        return None;
    }
    let (_, _, depths) = cam.window(model.lo, model.hi);
    // The crossings of the part along the ray through world point `w` seen by `c`, and `w`'s depth.
    let ray = |c: Camera, w: [f64; 3]| {
        let (p, t) = c.project(w);
        let pad = 1e-3 * ext;
        let tracer = Tracer::of(model, c, ([p[0] - pad, p[1] - pad], [p[0] + pad, p[1] + pad]), 2.0 * pad, None, false, Some(&[PART]));
        (tracer.cast(p).of(PART).to_vec(), t)
    };
    // Whether a ray is in material at depth `t`: its crossings bound the material span by span.
    let solid = |hits: &[Crossing], t: f64| hits.chunks(2).any(|c| c.len() == 2 && c[0].t <= t && t <= c[1].t);
    let inward = -along.signum();
    let (axis, mouth) = ray(*cam, at);
    let (p, _) = cam.project(at);
    let at_depth = |down: f64| -> [f64; 3] { std::array::from_fn(|k| at[k] - down * out[k]) };
    // The bore's widths at a depth below its mouth, across it square to the view each way it
    // is walled in; and whether its axis is air there, walled in both ways.
    let across = |down: f64| -> (Vec<f64>, bool) {
        let mut walled = true;
        let widths: Vec<f64> = [Camera { u: cam.v, v: cam.d, d: cam.u }, Camera { u: cam.d, v: cam.u, d: cam.v }]
            .into_iter()
            .filter_map(|c| {
                let (hits, t) = ray(c, at_depth(down));
                let before = hits.iter().map(|h| h.t).filter(|&h| h < t).fold(f64::NEG_INFINITY, f64::max);
                let after = hits.iter().map(|h| h.t).filter(|&h| h > t).fold(f64::INFINITY, f64::min);
                walled &= (after - before).is_finite() && !solid(&hits, t);
                (after - before).is_finite().then_some(after - before)
            })
            .collect();
        (widths, walled)
    };
    let width = |down: f64| -> Option<f64> {
        let widths = across(down).0;
        (!widths.is_empty()).then(|| widths.iter().sum::<f64>() / widths.len() as f64)
    };
    let start = 1e-3 * ext;
    if certify && (axis.iter().any(|c| (c.t - mouth) * inward < -tol) || solid(&axis, mouth + inward * start) || !across(start).1) {
        return None;
    }
    // Where the wall round the hole ends, down lines beside its axis (half its width out of
    // the bore, either way across): a hole runs through where it does before the axis meets
    // material again (a set screw's into a hub's bore, a tap through a tube's wall).
    let near = width(start).unwrap_or(0.0);
    // A frame halfway down a cavity also has air and side walls. Look for the
    // entrance to the surrounding material at the frame itself on opposite sides.
    let mut rim = [false; 4];
    let wall = [cam.u, cam.v, cam.u.map(|x| -x), cam.v.map(|x| -x)]
        .into_iter()
        .enumerate()
        .filter(|_| near > 0.0)
        .filter_map(|(i, side)| {
            let w: [f64; 3] = std::array::from_fn(|k| at[k] + 0.75 * near * side[k]);
            let (hits, t) = ray(*cam, w);
            let s = t + inward * start;
            let span = hits.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].t, c[1].t)).find(|(a, b)| *a <= s && s <= *b)?;
            let entry = if inward > 0.0 { span.0 } else { span.1 };
            rim[i] = (entry - mouth).abs() <= tol;
            Some(if inward > 0.0 { span.1 } else { span.0 })
        })
        .max_by(|a, b| ((a - mouth) * inward).total_cmp(&((b - mouth) * inward)));
    if certify && !(rim[0] && rim[2] || rim[1] && rim[3]) {
        return None;
    }
    // Material again down the axis is the hole's bottom (where the ray, read inward, enters it).
    let bottom =
        axis.iter().filter(|c| (c.t - mouth) * inward > tol && c.enter == (inward > 0.0)).map(|c| c.t).min_by(|a, b| ((a - mouth) * inward).total_cmp(&((b - mouth) * inward)));
    let through = match (bottom, wall) {
        (None, _) => true,
        (Some(b), Some(w)) => (b - w) * inward > tol,
        (Some(_), None) => false,
    };
    let end = match (through, bottom) {
        (false, Some(b)) => b,
        _ => wall.unwrap_or(if inward > 0.0 { depths.1 } else { depths.0 }),
    };
    Some(Opening { at: p, mouth, inward, end, through, width: width(0.25 * (end - mouth).abs()).unwrap_or(near) })
}

/// The tapped holes of a lone part that a view looks along: each of `taps` (`model::Tap`, the
/// frame at its mouth and the thread named for it), with which of `taps` it is (`Hole::taps`).
/// One the model or the caller names is a hole only where its frame is at one (`opening`).
pub fn tapped(model: &Model, cam: &Camera, ext: f64, taps: &[Tap]) -> Vec<Tapped> {
    let mut out = Vec::new();
    for (k, tap) in taps.iter().enumerate() {
        // A catalog's tap is taken at its record's word, and a helix named at a point of it at
        // its teeth's (`features::helices`): a thread tapped into a hub has no flat rim.
        let Some(o) = opening(model, cam, ext, tap.at, tap.out, !matches!(tap.by, NamedBy::Record | NamedBy::Point)) else { continue };
        let explicit_reach = matches!(tap.by, NamedBy::Model | NamedBy::Caller);
        let through_thread = tap.thread.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("THRU") || w.eq_ignore_ascii_case("THROUGH"));
        let hole = Hole {
            at: vec![o.at],
            dia: o.width,
            across: true,
            through: o.through,
            far_side: o.inward < 0.0 && (!o.through || (explicit_reach && !through_thread)),
            span: (o.mouth.min(o.end), o.mouth.max(o.end)),
            part: 0,
            thread: Some(tap.thread.to_uppercase()),
            taps: vec![k],
            explicit_reach,
            ..Hole::default()
        };
        out.push(Tapped { hole, mouth: o.mouth, inward: o.inward });
    }
    // A helix's width across it turns with it: holes of one thread are one width, so like ones
    // are counted together however each is clocked. A mouth too narrow or too wide for its
    // thread is like none: it keeps its own width, to be refused by it (`every_thread_fits`),
    // and takes no part in another's.
    let widths: Vec<Option<f64>> = out.iter().map(|t| t.hole.thread.as_deref().is_none_or(|thread| crate::drawing::cut_across(thread, t.hole.dia)).then_some(t.hole.dia)).collect();
    for k in 0..out.len() {
        if widths[k].is_none() {
            continue;
        }
        let like: Vec<f64> = out.iter().zip(&widths).filter(|(o, _)| o.hole.thread == out[k].hole.thread).filter_map(|(_, w)| *w).collect();
        out[k].hole.dia = like.iter().sum::<f64>() / like.len() as f64;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_hidden_and_partly_visible_rims_require_material_evidence_in_the_gap() {
        use crate::fit::Curve;
        use std::f64::consts::{PI, TAU};

        // A blind bore from below and a through vent behind the edge of another wall.
        let src = r#"(import "std")
            (body plate (shape (min
                (subtract (extrude-z (rect-2d 24 12) 0 4)
                    (move (extrude-z (circle-2d 2) -1 3) -6 0 0)
                    (move (extrude-z (circle-2d 2) -1 5) 6 0 0))
                (move (extrude-z (rect-2d 10 6) 8 10) 6 3 0))))"#;
        let model = Model::of(src);
        let mut view = View::without_tangents(&model, Camera::TOP, None, true, 0.5, None, false);
        let tracer = Tracer::new(&model, view.cam, (view.lo, view.hi), 4.0, None);
        let arc = |x, a0, a1, visible| Curve { prim: Prim::Arc { c: [x, 0.0], r: 2.0, a0, a1 }, visible, part: 0 };
        view.curves = vec![arc(-6.0, 0.2, TAU, false), arc(6.0, 0.01, PI, false), arc(6.0, PI, TAU, true), arc(0.0, 0.2, TAU, false)];
        let found = rounds(&view, &tracer, model.extent());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().any(|r| !r.visible && r.c[0] == -6.0 && matches!(r.kind, RoundKind::Hole { near: false, far: true, .. })));
        assert!(found.iter().any(|r| r.visible && r.c[0] == 6.0 && matches!(r.kind, RoundKind::Hole { near: true, far: true, .. })));
    }

    #[test]
    fn a_sloping_exit_means_one_bore_even_in_front_of_another_wall() {
        let through = |from, to| RoundKind::Hole { from, to, near: true, far: true };
        let shallow = [10.0008, 10.0, 9.9992, 10.0].map(|to| vec![through(0.0, to)]);
        assert_eq!(classify(shallow.into(), 0.001).len(), 1);
        let back = through(12.0, 14.0);
        let steep = [2.2, 2.0, 1.8, 2.0].map(|to| vec![through(0.0, to), back]);
        let kinds = classify(steep.into(), 0.001);
        assert_eq!(kinds.len(), 2);
        assert!(kinds.contains(&through(0.0, 2.2)) && kinds.contains(&back));
    }

    #[test]
    fn a_wall_ends_where_its_round_or_slope_begins_and_a_round_s_floor_is_the_depth() {
        // A wall at radius 10 ending 20 deep, read 0.01 inside it and nearer. Past a 6.35 round:
        // its floor 26.35 deep from 3.65 out, or the mouth of a narrower bore and no floor.
        let (r, s, by, tol) = (6.35f64, 20.0, 0.01, 1e-4);
        let round = |floor: bool| {
            move |inset: f64| {
                let x = r - inset;
                Some(if x > 0.0 {
                    (s + (r * r - x * x).sqrt(), [-x / r, -(r * r - x * x).sqrt() / r])
                } else if floor {
                    (s + r, [0.0, -1.0])
                } else {
                    return None;
                })
            }
        };
        let (at, blend) = foot(&round(false), by, tol).unwrap();
        assert!((at - s).abs() < 1e-9 && (blend.flatten().unwrap() - r).abs() < 1e-9, "{at} {blend:?}");
        assert_eq!(foot(&round(true), by, tol), Some((s + r, None)));
        // A 118 degree drill's point: the full diameter ends where the cone begins.
        let point = |inset: f64| Some((s + inset * 31f64.to_radians().tan(), [-31f64.to_radians().sin(), -31f64.to_radians().cos()]));
        let (at, blend) = foot(&point, by, tol).unwrap();
        assert!((at - s).abs() < 1e-12 && blend.is_none());
        // A sharp floor is left as read; so is an end whose surface leans other than its depths run.
        assert_eq!(foot(&|_| Some((s, [0.0, -1.0])), by, tol), None);
        assert_eq!(foot(&|inset: f64| Some((s + inset.sqrt().sin(), [-0.6, -0.8])), by, tol), None);
    }

    #[test]
    fn a_wall_ends_where_an_elliptical_blend_begins_and_its_floor_is_the_depth() {
        // The wall at 20 deep runs out through a quarter ellipse reaching a in and b down.
        let (s, by, tol) = (20.0f64, 0.01, 1e-4);
        let oval = |a: f64, b: f64, floor: bool| {
            move |inset: f64| {
                let u = a - inset;
                Some(if u > 0.0 {
                    let dz = b * (1.0 - u * u / (a * a)).sqrt();
                    let n = [-u / (a * a), -dz / (b * b)];
                    let len = (n[0] * n[0] + n[1] * n[1]).sqrt();
                    (s + dz, [n[0] / len, n[1] / len])
                } else if floor && inset < 3.0 * a {
                    (s + b, [0.0, -1.0])
                } else {
                    return None;
                })
            }
        };
        for (a, b) in [(5.0, 2.5), (5.0, 10.0), (1.0, 0.3)] {
            // Was None: the circle fit `round_foot` makes cannot follow it, and the end stayed as read.
            assert_eq!(round_foot(&oval(a, b, false), by, tol), None, "{a} x {b}");
            let (at, blend) = foot(&oval(a, b, false), by, tol).unwrap();
            assert!((at - s).abs() < 1e-6 && blend == Some(None), "{a} x {b}: {at} {blend:?}");
            assert_eq!(foot(&oval(a, b, true), by, tol), Some((s + b, None)), "{a} x {b}");
        }
        // A floor near the axis can end before the next doubled probe, or before
        // the confirmation probe. It is still a floor, from either direction.
        for limit in [5.05, 6.0, 8.0] {
            for sign in [1.0, -1.0] {
                let narrow = |x: f64| {
                    let (z, n) = oval(5.0, 2.5, true)(x)?;
                    (x < limit).then_some((sign * z, [n[0], sign * n[1]]))
                };
                assert_eq!(foot(&narrow, by, tol), Some((sign * (s + 2.5), None)), "{limit}");
            }
        }
        // A floor a step below where the blend ends is not landed on.
        let stepped = |inset: f64| {
            if inset < 5.0 {
                oval(5.0, 2.5, false)(inset)
            } else if inset < 15.0 {
                Some((s + 4.0, [0.0, -1.0]))
            } else {
                None
            }
        };
        let (at, blend) = foot(&stepped, by, tol).unwrap();
        assert!((at - s).abs() < 1e-6 && blend == Some(None), "{at} {blend:?}");
    }

    #[test]
    fn a_wall_ends_where_a_blend_leaving_it_with_no_curvature_begins() {
        // The wall at 20 deep runs out through a blend whose inset grows as the cube of its depth
        // (a G2 spline's: tangent to the wall, its curvature nil there), reaching `a` in and `b`
        // down. Was read a hair inside the wall: off the square-root series an ellipse is on.
        let (s, by, tol) = (20.0f64, 0.01, 1e-4);
        let cubic = |a: f64, b: f64, power: i32, floor: bool| {
            move |inset: f64| {
                let k = a / b.powi(power);
                Some(if inset < a {
                    let t = (inset / k).powf(1.0 / power as f64);
                    // The profile (R - k t^n, s + t) leans by its tangent (-n k t^(n-1), 1).
                    let n = [-1.0, -(power as f64) * k * t.powi(power - 1)];
                    let len = n[0].hypot(n[1]);
                    (s + t, [n[0] / len, n[1] / len])
                } else if floor && inset < 3.0 * a {
                    (s + b, [0.0, -1.0])
                } else {
                    return None;
                })
            }
        };
        for (a, b, power) in [(5.0, 2.5, 3), (2.0, 6.0, 3), (1.0, 0.4, 3), (4.0, 3.0, 4)] {
            let (at, blend) = foot(&cubic(a, b, power, false), by, tol).unwrap();
            assert!((at - s).abs() < 1e-6 && blend == Some(None), "{a} x {b}, power {power}: {at} {blend:?}");
            assert_eq!(foot(&cubic(a, b, power, true), by, tol), Some((s + b, None)), "{a} x {b}, power {power}");
        }
        // The square-root fit also passes the depth and angle checks on this steep
        // cubic but extrapolates 0.0118 mm beyond the wall.
        let (at, blend) = foot(&cubic(1.0, 1.0, 3, false), 0.001, 0.0005).unwrap();
        assert!((at - s).abs() < 1e-6 && blend == Some(None), "{at} {blend:?}");
        // Doubling from 2.56 to 5.12 skips the annular floor before the pilot hole.
        for sign in [1.0, -1.0] {
            let stepped = |x: f64| {
                let (z, n) = if x < 5.05 { cubic(5.0, 2.5, 3, true)(x)? } else { (s + 4.0, [0.0, -1.0]) };
                Some((sign * z, [n[0], sign * n[1]]))
            };
            assert_eq!(foot(&stepped, by, tol), Some((sign * (s + 2.5), None)));
        }
        // A blend that leans other than its depths run (the cube's depths, a square's lean) is
        // still not made out.
        let liar = |inset: f64| {
            let (z, _) = cubic(5.0, 2.5, 3, false)(inset)?;
            let (_, m) = cubic(5.0, 2.5, 2, false)(inset)?;
            Some((z, m))
        };
        assert_eq!(foot(&liar, by, tol), None);
    }

    #[test]
    fn spans_subtract() {
        assert_eq!(less(&[(0.0, 10.0)], &[(6.0, 10.0)]), [(0.0, 6.0)]);
        assert_eq!(less(&[(0.0, 10.0)], &[(2.0, 3.0), (5.0, 6.0)]), [(0.0, 2.0), (3.0, 5.0), (6.0, 10.0)]);
        assert_eq!(less(&[(0.0, 10.0)], &[]), [(0.0, 10.0)]);
        assert!(less(&[(2.0, 3.0)], &[(0.0, 10.0)]).is_empty());
    }
}
