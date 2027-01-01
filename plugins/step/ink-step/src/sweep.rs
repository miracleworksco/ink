//! Exact B-reps of std's path-following solids — `sweep`, `tube` and `pipe` along a 3D
//! polyline, open or closed — for `ink step export`.
//!
//! std builds all three on `by-nearest-segment`: each point takes the field of the segment whose
//! distance (plus how far the point lies past that segment's mitre planes) is least. Near a joint
//! that choice is exactly the plane bisecting the joint: on segment A's side of it the distance to
//! A's ray is never more than the distance to B's (reflect the point across the plane). So:
//!
//! - `tube` (`polyline-distance - r`) and a `sweep` of a centred circle are unions of capsules
//!   (the sweep's ends cut flat), since min over segments and the nearest segment agree;
//! - `pipe` is `|d - mid| <= wall / 2` with `d` the nearest segment's distance, clamped at inner
//!   joints (round) and unclamped at an open path's flat ends: the rod of radius `outer` less the
//!   rod of radius `outer - wall`, both with ball joints;
//! - `sweep` of any other profile is, per segment, the profile's prism in the segment's
//!   rotation-minimising frame between the joints' mitre planes, kept within the profile's reach
//!   of the segment (the reach sphere rounds a sharp mitre's outer corner).
//!
//! A path closes when its last point is within 1e-9 mm of its first (`path-closes`): it has no
//! ends, and its last segment joins its first like any other joint. On a loop `path-rmf` spreads
//! the frame's closing turn along the loop; a section that turns along its segment is a twisted
//! (non-analytic) surface, so a non-round section is replayed only where that turn is nil.

use cad_values::Region2;
use solidcore_ops::Body;
use solidcore_ops::boolean::{self, BooleanOp};

use crate::brep_ops::{self as ops, Mat4};
use crate::math::{add3, cross3, dot3, scale3, sub3};

/// Smallest size a level set keeps before it counts as vanished.
const TINY: f64 = 1e-9;
/// Largest distance (mm) a loop's closing frame turn may move a section's farthest point before
/// the section counts as twisted. Far below the exporter's 10 µm certification.
const TWIST_MM: f64 = 1e-7;

fn unit3(a: [f64; 3]) -> Result<[f64; 3], String> {
    let l = dot3(a, a).sqrt();
    if l <= TINY {
        return Err("zero-length direction".into());
    }
    Ok(scale3(a, 1.0 / l))
}

/// std's `path-closes`: the last point lies within 1e-9 mm of the first.
pub fn path_closes(pts: &[[f64; 3]]) -> bool {
    pts.len() > 2 && {
        let d = sub3(pts[pts.len() - 1], pts[0]);
        dot3(d, d).sqrt() < 1e-9
    }
}

/// A path's segment tangents, after checking it has segments and none of zero length.
fn tangents(pts: &[[f64; 3]]) -> Result<Vec<[f64; 3]>, String> {
    if pts.len() < 2 {
        return Err("a path needs at least 2 points".into());
    }
    pts.windows(2).map(|w| unit3(sub3(w[1], w[0])).map_err(|_| "a path has a zero-length segment".to_string())).collect()
}

/// The joints of a path as (segment before, segment after): the inner points of an open path,
/// every point of a loop (the last segment then joins the first).
fn joints(n: usize, closed: bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = (1..n).map(|i| (i - 1, i)).collect();
    if closed {
        out.push((n - 1, 0));
    }
    out
}

/// std's `rmf-step`: normal `r0` carried by the rotation taking tangent `t0` to `t1`.
fn rmf_step(t0: [f64; 3], r0: [f64; 3], t1: [f64; 3]) -> Result<[f64; 3], String> {
    let c = cross3(t0, t1);
    let cs = dot3(t0, t1);
    if cs <= -1.0 + 1e-9 {
        return Err("the path doubles back on itself".into());
    }
    unit3(add3(add3(scale3(r0, cs), cross3(c, r0)), scale3(c, dot3(c, r0) / (1.0 + cs))))
}

/// std's `path-rmf`: per segment its tangent and normal, the normal carried by parallel
/// transport from the one square to the first tangent towards `up`, and on a loop turned on by
/// its share (by length) of the closing turn, which is returned too (0 on an open path).
pub fn path_rmf(pts: &[[f64; 3]], up: [f64; 3]) -> Result<(Vec<([f64; 3], [f64; 3])>, f64), String> {
    let tans = tangents(pts)?;
    let t0 = tans[0];
    let n0 = unit3(cross3(cross3(t0, up), t0)).map_err(|_| "sweep's up direction runs along its first segment".to_string())?;
    let mut out = vec![(t0, n0)];
    for &t1 in &tans[1..] {
        let (t, r) = *out.last().unwrap();
        out.push((t1, rmf_step(t, r, t1)?));
    }
    if !path_closes(pts) {
        return Ok((out, 0.0));
    }
    let (tl, nl) = *out.last().unwrap();
    let back = rmf_step(tl, nl, t0)?;
    let mut turn = dot3(cross3(back, n0), t0).atan2(dot3(back, n0));
    if turn.abs() < 1e-12 {
        turn = 0.0;
    }
    let lens: Vec<f64> = pts.windows(2).map(|w| dot3(sub3(w[1], w[0]), sub3(w[1], w[0])).sqrt()).collect();
    let total: f64 = lens.iter().sum();
    let mut start = 0.0;
    for (f, l) in out.iter_mut().zip(&lens) {
        let a = turn * start / total;
        let b = cross3(f.0, f.1);
        f.1 = add3(scale3(f.1, a.cos()), scale3(b, a.sin()));
        start += l;
    }
    Ok((out, turn))
}

/// The largest distance from the origin to the profile's boundary (Ink's `profile-reach`, which
/// Ink proves to within 0.3% above this).
pub fn profile_reach(regs: &[Region2]) -> f64 {
    let mut best: f64 = 0.0;
    for r in regs {
        for seg in &r.outer.segs {
            match *seg {
                cad_values::Seg2::Line { a, b } => {
                    best = best.max(a.x.hypot(a.y)).max(b.x.hypot(b.y));
                }
                cad_values::Seg2::Arc { center, radius, start, sweep } => {
                    let ends = [start, start + sweep];
                    for a in ends {
                        best = best.max((center.x + radius * a.cos()).hypot(center.y + radius * a.sin()));
                    }
                    // the arc's point farthest from the origin, if the arc passes it
                    let far = center.y.atan2(center.x);
                    let (lo, hi) = if sweep >= 0.0 { (start, start + sweep) } else { (start + sweep, start) };
                    let mut a = far;
                    while a < lo {
                        a += std::f64::consts::TAU;
                    }
                    while a > hi {
                        a -= std::f64::consts::TAU;
                    }
                    if a >= lo && center.x.hypot(center.y) > TINY {
                        best = best.max(center.x.hypot(center.y) + radius);
                    } else if center.x.hypot(center.y) <= TINY {
                        best = best.max(radius);
                    }
                }
                _ => return f64::NAN,
            }
        }
    }
    best
}

pub(crate) fn frame_matrix(origin: [f64; 3], x: [f64; 3], y: [f64; 3], z: [f64; 3]) -> Mat4 {
    [[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [origin[0], origin[1], origin[2], 1.0]]
}

fn halfspace(normal: [f64; 3], through: [f64; 3]) -> Result<Body, String> {
    let n = unit3(normal)?;
    ops::make_halfspace_box(n, dot3(n, through))
}

fn intersect(a: Body, b: Body) -> Result<Body, String> {
    boolean::boolean(a, b, BooleanOp::Intersect).map_err(|e| format!("intersect: {e}"))?.ok_or_else(|| "intersection is empty".into())
}

/// A capsule of radius `r` from `a` to `b`.
fn capsule_between(a: [f64; 3], b: [f64; 3], r: f64) -> Result<Body, String> {
    let d = sub3(b, a);
    let len = dot3(d, d).sqrt();
    let cap = ops::prim_capsule_z(len, r)?;
    cap.transform(&along_z(add3(a, scale3(d, 0.5)), d)?).map_err(|e| e.to_string())?;
    Ok(cap)
}

/// Rigid placement taking the z axis through the origin to the line through `at` along `dir`.
fn along_z(at: [f64; 3], dir: [f64; 3]) -> Result<Mat4, String> {
    let z = unit3(dir)?;
    let helper = if z[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let x = unit3(cross3(helper, z))?;
    let y = cross3(z, x);
    Ok(frame_matrix(at, x, y, z))
}

/// The frames a `sweep` replays, after the exporter's own limits: an open path or a loop, no
/// joint sharper than 150 degrees. Also the loop's closing turn.
fn sweep_frames(pts: &[[f64; 3]], up: [f64; 3]) -> Result<(Vec<([f64; 3], [f64; 3])>, f64), String> {
    let (frames, turn) = path_rmf(pts, up)?;
    for (i, j) in joints(frames.len(), path_closes(pts)) {
        if dot3(frames[i].0, frames[j].0) < 150f64.to_radians().cos() {
            return Err("sweep path turns sharper than 150 degrees at a joint".into());
        }
    }
    Ok((frames, turn))
}

/// Ink's path-thickness bend check. Each bisecting plane shifts the end of
/// a segment by a linear function of the transverse position. If the
/// difference can exceed the segment length, its two mitres cross. A flat
/// end also needs to clear the neighbouring cylinder's projection.
fn check_mitres(pts: &[[f64; 3]], reach: f64) -> Result<(), String> {
    let tans = tangents(pts)?;
    let n = tans.len();
    let closed = path_closes(pts);
    for (i, &axis) in tans.iter().enumerate() {
        let mitre = |other: [f64; 3]| {
            let cosine = dot3(axis, other);
            scale3(sub3(other, scale3(axis, cosine)), 1.0 / (1.0 + cosine))
        };
        let prev = if i > 0 || closed { tans[(i + n - 1) % n] } else { axis };
        let next = if i + 1 < n || closed { tans[(i + 1) % n] } else { axis };
        let slope = sub3(mitre(next), mitre(prev));
        let mut need = reach * dot3(slope, slope).sqrt();
        if !closed && (i == 0 || i + 1 == n) {
            let projection = cross3(prev, next);
            need = need.max(reach * dot3(projection, projection).sqrt());
        }
        let len = dot3(sub3(pts[i + 1], pts[i]), axis);
        if len < need - TINY {
            return Err(format!("path segment {} is {len:.4} mm long, shorter than the {need:.4} mm its mitres need at a reach of {reach:.4} mm", i + 1));
        }
    }
    Ok(())
}

/// `(sweep profile pts up)` on an open or closed polyline: each segment's piece is the profile
/// carried in its rotation-minimising frame (profile x along the normal, y along the binormal),
/// cut flat at an open path's ends and by the plane bisecting each joint (Ink's mitre), and, at a
/// joint, kept within `reach` of its segment (Ink's `segment-distance - reach` term: the outer
/// corner of a sharp mitre rounds on the sphere of radius `reach` about the joint).
///
/// `round` says the profile is the same however it turns about the origin (a centred circle or
/// ring), so a loop's closing turn cannot twist it.
pub fn sweep_polyline(profile: &[Region2], pts: &[[f64; 3]], up: [f64; 3], round: bool) -> Result<Body, String> {
    let (frames, turn) = sweep_frames(pts, up)?;
    let reach = profile_reach(profile);
    if !reach.is_finite() {
        return Err("sweeping a profile with spline segments is not replayed".into());
    }
    check_mitres(pts, reach)?;
    if !round && turn.abs() * reach > TWIST_MM {
        return Err(format!(
            "this closed sweep loop's rotation-minimising frame comes back turned {:.4} degrees about the path; \
             std spreads that turn along the loop, twisting the section, which is not an analytic surface \
             (a planar loop, or a centred circle or ring section, has none)",
            turn.to_degrees()
        ));
    }
    let closed = path_closes(pts);
    let n = frames.len();
    let prev = |i: usize| if i > 0 { Some(i - 1) } else { closed.then_some(n - 1) };
    let next = |i: usize| if i + 1 < n { Some(i + 1) } else { closed.then_some(0) };
    let mut pieces = Vec::with_capacity(n);
    for i in 0..n {
        let (a, b) = (pts[i], pts[i + 1]);
        let (t, nrm) = frames[i];
        let bin = cross3(t, nrm);
        let len = dot3(sub3(b, a), sub3(b, a)).sqrt();
        let mut ext = [0.0f64; 2];
        for (k, other) in [(0usize, prev(i)), (1usize, next(i))] {
            if let Some(j) = other {
                let half = 0.5 * dot3(t, frames[j].0).clamp(-1.0, 1.0).acos();
                ext[k] = reach * half.tan() + 1.0;
            }
        }
        let prism = ops::extrude_regions(profile, 'z', -ext[0], len + ext[1])?;
        prism.transform(&frame_matrix(a, nrm, bin, t)).map_err(|e| e.to_string())?;
        let start = match prev(i) {
            Some(j) => scale3(add3(frames[j].0, t), -1.0),
            None => scale3(t, -1.0),
        };
        let end = match next(i) {
            Some(j) => add3(t, frames[j].0),
            None => t,
        };
        let mut piece = intersect(prism, halfspace(start, a)?)?;
        piece = intersect(piece, halfspace(end, b)?)?;
        if n > 1 {
            piece = intersect(piece, capsule_between(a, b, reach)?)?;
        }
        pieces.push(piece);
    }
    if pieces.len() == 1 {
        return Ok(pieces.pop().unwrap());
    }
    boolean::union_all(pieces).map_err(|e| format!("sweep union: {e}"))
}

/// `(sweep (circle-2d r) pts up)`, the circle on the path: [`jointed_rod`] of radius `r`.
pub fn sweep_round(pts: &[[f64; 3]], up: [f64; 3], r: f64) -> Result<Body, String> {
    sweep_frames(pts, up)?;
    check_mitres(pts, r)?;
    jointed_rod(pts, r, 0.0)
}

/// `(tube pts r)` = `polyline-distance - r`: the union of the capsules on its segments (round
/// ends; a ball at every point).
pub fn tube(pts: &[[f64; 3]], r: f64) -> Result<Body, String> {
    if r <= TINY {
        return Err(format!("radius must be positive, got {r}"));
    }
    let tans = tangents(pts)?;
    let mut parts = Vec::with_capacity(2 * pts.len());
    for (w, t) in pts.windows(2).zip(&tans) {
        parts.push(cylinder(w[0], w[1], *t, r)?);
    }
    let ends = if path_closes(pts) { &pts[1..] } else { pts };
    for p in ends {
        parts.push(solidcore_ops::make_sphere(*p, r).map_err(|e| e.to_string())?);
    }
    boolean::union_all(parts).map_err(|e| format!("union: {e}"))
}

/// `(pipe pts outer-r wall)`: `| d - (outer-r - wall/2) | <= wall/2`, `d` the distance to the
/// nearest segment, unclamped at an open path's ends (cut flat, square to the path) and clamped
/// at every joint. Since the nearest segment does not depend on the radius, that is the
/// [`jointed_rod`] of radius `outer-r` less the one of radius `outer-r - wall`. A wall at least
/// the outer radius leaves no bore: the solid rod.
pub fn pipe(pts: &[[f64; 3]], outer: f64, wall: f64) -> Result<Body, String> {
    if !(outer > TINY && wall > TINY) {
        return Err(format!("a pipe needs a positive outer radius and wall, got {outer} and {wall}"));
    }
    let tans = tangents(pts)?;
    for (i, j) in joints(tans.len(), path_closes(pts)) {
        if dot3(tans[i], tans[j]) <= -1.0 + 1e-9 {
            return Err("the pipe's path doubles back on itself".into());
        }
    }
    check_mitres(pts, outer)?;
    let inner = outer - wall;
    if pts.len() == 2 && inner > TINY {
        return straight_pipe(pts[0], pts[1], outer, wall);
    }
    let rod = jointed_rod(pts, outer, 0.0)?;
    if inner <= TINY {
        return Ok(rod);
    }
    // Run the bore on past the flat ends so it cuts through them, by less than reaches any
    // other part of a path that keeps `path-thickness >= outer-r`.
    let bore = jointed_rod(pts, inner, 0.5 * wall.min(inner))?;
    boolean::boolean(rod, bore, BooleanOp::Subtract).map_err(|e| format!("pipe bore: {e}"))?.ok_or_else(|| "the pipe's bore removes all of it".into())
}

/// A straight pipe has a constant annular section and both cut planes normal to the path.
pub fn straight_pipe(a: [f64; 3], b: [f64; 3], outer: f64, wall: f64) -> Result<Body, String> {
    let d = sub3(b, a);
    if !(wall > 0.0 && wall < outer) {
        return Err("a pipe needs a positive wall thinner than its outer radius".into());
    }
    let len = dot3(d, d).sqrt();
    let pose = along_z(add3(a, scale3(d, 0.5)), d)?;
    let cylinder = |r| ops::prim_cylinder('z', r, len);
    let pipe = boolean::boolean(cylinder(outer)?, cylinder(outer - wall)?, BooleanOp::Subtract).map_err(|e| e.to_string())?.ok_or("empty pipe")?;
    pipe.transform(&pose).map_err(|e| e.to_string())?;
    Ok(pipe)
}

/// A cylinder of radius `r` from `a` to `b` (along unit `t`).
fn cylinder(a: [f64; 3], b: [f64; 3], t: [f64; 3], r: f64) -> Result<Body, String> {
    let len = dot3(sub3(b, a), t);
    let c = solidcore_ops::make_cylinder([0.0, 0.0, -0.5 * len], r, len).map_err(|e| e.to_string())?;
    c.transform(&along_z(scale3(add3(a, b), 0.5), t)?).map_err(|e| e.to_string())?;
    Ok(c)
}

/// The points within `r` of the nearest segment, as `by-nearest-segment` picks it where that is
/// the segment on its side of each joint's bisecting plane: a cylinder on every segment, a ball at
/// every joint, and on an open path flat ends `past` mm beyond the end points. Near a joint the
/// union of the two capsules is that choice (on a segment's side of the bisecting plane the
/// distance to its ray is never more than to the other's), so the cylinders meet on the mitre
/// inside the bend and the ball fills its outside. A ball reaching past a flat end is cut there:
/// past its end the end segment is nearest, and std cuts its field flat.
///
/// [`check_mitres`] rejects paths whose neighbouring cuts overlap.
fn jointed_rod(pts: &[[f64; 3]], r: f64, past: f64) -> Result<Body, String> {
    if r <= TINY {
        return Err(format!("radius must be positive, got {r}"));
    }
    let tans = tangents(pts)?;
    let closed = path_closes(pts);
    let (n, last) = (tans.len(), tans.len() - 1);
    // Open ends as (outward tangent, point on the cut plane).
    let ends: Vec<([f64; 3], [f64; 3])> =
        if closed { vec![] } else { vec![(scale3(tans[0], -1.0), sub3(pts[0], scale3(tans[0], past))), (tans[last], add3(pts[n], scale3(tans[last], past)))] };
    let mut parts = Vec::with_capacity(2 * pts.len());
    for (i, w) in pts.windows(2).enumerate() {
        let (mut a, mut b) = (w[0], w[1]);
        if !closed && i == 0 {
            a = ends[0].1;
        }
        if !closed && i == last {
            b = ends[1].1;
        }
        parts.push(cylinder(a, b, tans[i], r)?);
    }
    for (_, j) in joints(n, closed) {
        let mut ball = solidcore_ops::make_sphere(pts[j], r).map_err(|e| e.to_string())?;
        // Only an end segment's own joint: a path hooking back past a far end is not cut by it.
        for (&(out, at), next_to_end) in ends.iter().zip([j == 1, j == last]) {
            if next_to_end && dot3(sub3(at, pts[j]), out) < r {
                ball = intersect(ball, halfspace(out, at)?)?;
            }
        }
        parts.push(ball);
    }
    if parts.len() == 1 {
        return Ok(parts.pop().unwrap());
    }
    boolean::union_all(parts).map_err(|e| format!("rod union: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_path_frames_follow_parallel_transport() {
        let pts = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]];
        let (f, _) = path_rmf(&pts, [0.0, 0.0, 1.0]).unwrap();
        assert!((f[0].1[2] - 1.0).abs() < 1e-12, "{f:?}");
        assert!((f[1].1[2] - 1.0).abs() < 1e-12, "{f:?}");
    }

    #[test]
    fn planar_loops_close_untwisted_and_skew_loops_do_not() {
        let square = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 0.0]];
        for up in [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0]] {
            let (f, turn) = path_rmf(&square, up).unwrap();
            assert_eq!(f.len(), 4);
            assert!(turn.abs() < 1e-12, "a planar loop has no closing turn: {turn} (up {up:?})");
        }
        // A symmetric saddle is not planar but comes back unturned too; this skew loop does not.
        let saddle = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 10.0], [0.0, 20.0, 0.0], [0.0, 0.0, 0.0]];
        assert!(path_rmf(&saddle, [0.0, 0.0, 1.0]).unwrap().1.abs() < 1e-12);
        let skew = [[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 20.0, 0.0], [30.0, 20.0, 15.0], [0.0, 0.0, 0.0]];
        let (_, turn) = path_rmf(&skew, [0.0, 0.0, 1.0]).unwrap();
        assert!((turn.to_degrees().abs() - 56.871088).abs() < 1e-5, "{}", turn.to_degrees());
        // An open path never turns, and the frames stay unit and square to their tangents.
        let (f, turn) = path_rmf(&skew[..4], [0.0, 0.0, 1.0]).unwrap();
        assert_eq!(turn, 0.0);
        for (t, n) in f {
            assert!(dot3(t, n).abs() < 1e-12 && (dot3(n, n) - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn loops_join_their_last_segment_to_their_first() {
        assert!(path_closes(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1e-10]]));
        assert!(!path_closes(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1e-8]]));
        assert_eq!(joints(3, false), vec![(0, 1), (1, 2)]);
        assert_eq!(joints(3, true), vec![(0, 1), (1, 2), (2, 0)]);
    }
}
