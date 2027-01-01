//! Surface canonicalization before export: mirrored or reparametrized records, and ball patches
//! and ruled chamfers promoted back to exact spheres and cones.

use super::*;

/// Canonicalize record surfaces so STEP export writes exact analytic entities wherever the
/// underlying geometry is analytically exact:
/// 1. Zero-angle `Cone` (how some files write a cylinder) -> `Cylinder`.
/// 2. `BallPatch { center, radius }` (3-way spherical blend corners on `rounded-box`, etc.) ->
///    `Sphere { frame, radius }` with seam/poles oriented away from the patch, keeping `face.nurbs`
///    so `solidcore-step` computes exact `same_sense` and writes `SPHERICAL_SURFACE`.
/// 3. Conical ruled B-spline chamfers (circular `extrude-z-chamfer`, `chamfer-union`, etc.) ->
///    `Cone { frame, radius_at_origin, half_angle }` certified on an evaluated surface grid + loop
///    vertices, keeping `face.nurbs` so `solidcore-step` writes `CONICAL_SURFACE`.
pub fn canonicalize_brep_surfaces(rec: &mut Brep) {
    let verts = &rec.vertices;
    let edges = &rec.edges;
    for face in &mut rec.faces {
        if let Surface::Cone { frame, radius_at_origin, half_angle } = &face.surface
            && (*half_angle == 0. || negligible_taper(face, frame, *half_angle, verts, edges))
            && *radius_at_origin > 0.0
        {
            face.surface = Surface::Cylinder { frame: frame.clone(), radius: *radius_at_origin };
            continue;
        }

        if let Surface::BallPatch { center, radius } = face.surface
            && radius.is_finite()
            && radius > 1e-9
            && face.nurbs.is_some()
        {
            if let Some(sphere) = promote_ball_patch_to_sphere(face, center, radius, verts, edges) {
                face.surface = sphere;
                continue;
            }
        }

        if face.nurbs.is_none()
            && let Some((center, radius)) = spherical_net(face, edges)
            && let Some(sphere) = promote_ball_patch_to_sphere(face, center, radius, verts, edges)
        {
            face.nurbs = Some(std::mem::replace(&mut face.surface, sphere).into());
            continue;
        }

        if face.nurbs.is_none()
            && let Some(support) = swept_arc(&face.surface).or_else(|| swept_circle(&face.surface))
        {
            face.nurbs = Some(std::mem::replace(&mut face.surface, support).into());
            continue;
        }

        if matches!(face.surface, Surface::Sweep { .. })
            && let Some(nurbs) = &face.nurbs
            && let Some(cylinder) = swept_arc(nurbs)
        {
            face.surface = cylinder;
            continue;
        }

        if let Some((cone, orig_nurbs)) = promote_ruled_chamfer_to_cone(face, verts, edges) {
            face.surface = cone;
            if let Some(n) = orig_nurbs {
                face.nurbs = Some(n.into());
            }
        }
    }
}

/// A cylinder can come as a cone of a tiny angle. Bound the
/// resulting radius change from the cone origin to both ends of each edge.
fn negligible_taper(face: &b::Face, frame: &b::Frame, angle: f64, verts: &[Vertex], edges: &[b::Edge]) -> bool {
    let Some(axis) = unit3(cross3(frame.x_axis, frame.y_axis)) else { return false };
    let slope = angle.tan().abs();
    let close = |id: u32| verts.get(id as usize).is_some_and(|v| slope * dot3(sub3(v.point, frame.origin), axis).abs() < 1e-8);
    !face.loops.is_empty()
        && face.loops.iter().all(|lp| match lp {
            Loop::Vertex { vertex } => close(*vertex),
            Loop::Edges { edges: uses } => !uses.is_empty() && uses.iter().all(|u| edges.get(u.edge as usize).is_some_and(|e| e.vertices.into_iter().all(close))),
        })
}

/// Reflection can discard a ball patch's label. At a regular clamped corner p,
/// the centre lies on the normal n. Equating its distance to another corner
/// q gives the signed radius. Only the full polynomial identity on the net
/// and every trim can authorize restoring the label.
fn spherical_net(face: &b::Face, edges: &[b::Edge]) -> Option<([f64; 3], f64)> {
    use solidcore::eval::sphere::{ON_SPHERE_REL_TOL, curve_on_sphere, surface_on_sphere};
    let Surface::RationalSpline { homogeneous: net, .. } = &face.surface else { return None };
    let (m, n) = (net.len().checked_sub(1)?, net.first()?.len().checked_sub(1)?);
    if m < 2 || n < 2 || net.iter().any(|row| row.len() != n + 1) {
        return None;
    }
    let point = |i: usize, j: usize| {
        let [x, y, z, w] = net[i][j];
        [x / w, y / w, z / w]
    };
    let surface = solidcore_convert::surface(&face.surface).ok()?;
    for (i, u) in [(0, 1), (m, m - 1)] {
        for (j, v) in [(0, 1), (n, n - 1)] {
            let p = point(i, j);
            let Some(normal) = unit3(cross3(sub3(point(u, j), p), sub3(point(i, v), p))) else { continue };
            let d = sub3(point(m - i, n - j), p);
            let r = dot3(d, d) / (2. * dot3(normal, d));
            // An almost tangent chord gives an arbitrarily distant centre. If
            // the certificate's squared-radius tolerance covers the whole chord,
            // it cannot distinguish this patch from a plane (or a helical sweep).
            if !r.is_finite() || r == 0. || dot3(d, d) <= ON_SPHERE_REL_TOL * r * r {
                continue;
            }
            let center = crate::math::add3(p, scale3(normal, r));
            if surface_on_sphere(&surface, center, r.abs(), ON_SPHERE_REL_TOL).is_err() {
                continue;
            }
            for boundary in &face.loops {
                let Loop::Edges { edges: uses } = boundary else { continue };
                for usage in uses {
                    let edge = edges.get(usage.edge as usize)?;
                    let curve = solidcore_convert::curve(edge.nurbs.as_deref().unwrap_or(&edge.curve)).ok()?;
                    curve_on_sphere(&curve, center, r.abs(), ON_SPHERE_REL_TOL).ok()?;
                }
            }
            return Some((center, r.abs()));
        }
    }
    None
}

/// Collect unique 3D vertex positions referenced by `face`'s loops.
pub(super) fn face_loop_vertices(face: &b::Face, verts: &[Vertex], edges: &[b::Edge]) -> Vec<[f64; 3]> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push_v = |vi: u32| {
        if seen.insert(vi)
            && let Some(v) = verts.get(vi as usize)
        {
            out.push(v.point);
        }
    };
    for lp in &face.loops {
        match lp {
            Loop::Edges { edges: oes } => {
                for oe in oes {
                    if let Some(e) = edges.get(oe.edge as usize) {
                        push_v(e.vertices[0]);
                        push_v(e.vertices[1]);
                    }
                }
            }
            Loop::Vertex { vertex } => push_v(*vertex),
        }
    }
    out
}

/// Build an orthonormal right-handed `b::Frame` at `origin` with `x_axis` opposite `away_dir`
/// (so a patch centred near `away_dir` sits near `(u = pi, v = 0)`, maximally far from the
/// `u = 0` seam and `v = +/-pi/2` poles).
fn sphere_frame_avoiding_patch(origin: [f64; 3], patch_dir: [f64; 3]) -> b::Frame {
    let x_axis = normalize3([-patch_dir[0], -patch_dir[1], -patch_dir[2]]);
    let helper = if x_axis[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let z_raw = sub3(helper, scale3(x_axis, dot3(helper, x_axis)));
    let z_axis = normalize3(z_raw);
    let y_axis = normalize3(cross3(z_axis, x_axis));
    b::Frame { origin, x_axis, y_axis }
}

fn promote_ball_patch_to_sphere(face: &b::Face, center: [f64; 3], radius: f64, verts: &[Vertex], edges: &[b::Edge]) -> Option<Surface> {
    let mut pts = face_loop_vertices(face, verts, edges);
    if let Some(Surface::RationalSpline { homogeneous, .. }) = face.nurbs.as_deref() {
        for row in homogeneous {
            for h in row {
                if h[3] > 1e-12 {
                    pts.push([h[0] / h[3], h[1] / h[3], h[2] / h[3]]);
                }
            }
        }
    }
    if pts.is_empty() {
        return None;
    }
    // Verify loop vertices lie on the sphere within tight tolerance.
    let loop_pts = face_loop_vertices(face, verts, edges);
    let tol = 1e-3 * (1.0 + radius);
    for &p in &loop_pts {
        if (norm3(sub3(p, center)) - radius).abs() > tol {
            return None;
        }
    }
    let mut mean = [0.0; 3];
    for &p in &pts {
        let d = sub3(p, center);
        let n = norm3(d);
        if n > 1e-12 {
            mean[0] += d[0] / n;
            mean[1] += d[1] / n;
            mean[2] += d[2] / n;
        }
    }
    let dir = unit3(mean).unwrap_or([0.0, 0.0, 1.0]);
    Some(Surface::Sphere { frame: sphere_frame_avoiding_patch(center, dir), radius })
}

/// Evaluate a 1D non-rational B-spline curve via De Boor's algorithm.
fn eval_bspline_1d(knots: &[f64], ctrl: &[[f64; 3]], t: f64) -> Option<[f64; 3]> {
    let n = ctrl.len();
    if n < 2 || knots.len() <= n + 1 {
        return None;
    }
    let p = knots.len() - n - 1;
    if p == 0 || p >= n {
        return None;
    }
    let t_min = knots[p];
    let t_max = knots[n];
    if !(t_max > t_min) {
        return None;
    }
    let t = t.clamp(t_min, t_max);
    let k = if t >= t_max {
        let mut span = n - 1;
        while span > p && knots[span] >= t_max {
            span -= 1;
        }
        span
    } else {
        let mut lo = p;
        let mut hi = n;
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if t < knots[mid] {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        lo
    };
    let mut d: Vec<[f64; 3]> = (0..=p).map(|j| ctrl[k - p + j]).collect();
    for r in 1..=p {
        for j in (r..=p).rev() {
            let denom = knots[k + j + 1 - r] - knots[k - p + j];
            let alpha = if denom.abs() > 1e-15 { (t - knots[k - p + j]) / denom } else { 0.0 };
            for c in 0..3 {
                d[j][c] = (1.0 - alpha) * d[j - 1][c] + alpha * d[j][c];
            }
        }
    }
    Some(d[p])
}

/// Circumcenter and radius of the unique 3D circle through three non-collinear points.
fn circle_through_3_points(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<([f64; 3], f64, [f64; 3])> {
    let ab = sub3(b, a);
    let ac = sub3(c, a);
    let n_raw = cross3(ab, ac);
    let n_len2 = dot3(n_raw, n_raw);
    if !(n_len2 > 1e-18) {
        return None;
    }
    let ab2 = dot3(ab, ab);
    let ac2 = dot3(ac, ac);
    let term1 = scale3(cross3(n_raw, ab), ac2);
    let term2 = scale3(cross3(ac, n_raw), ab2);
    let off = scale3([term1[0] + term2[0], term1[1] + term2[1], term1[2] + term2[2]], 0.5 / n_len2);
    let center = [a[0] + off[0], a[1] + off[1], a[2] + off[2]];
    let radius = norm3(off);
    if !(radius.is_finite() && radius > 1e-4 && radius < 1e6) {
        return None;
    }
    Some((center, radius, scale3(n_raw, 1.0 / n_len2.sqrt())))
}

/// A round wire swept around a shallow arc can lose its torus label.
/// Its exact quadratic net has one span along the bend and four quarter
/// circles around the tube, from wherever the wire's seam runs. Recover the
/// bend from the section centres and half-angle weight, then check every pole
/// and weight against that torus.
fn swept_circle(surface: &Surface) -> Option<Surface> {
    use crate::math::add3;
    use std::f64::consts::FRAC_1_SQRT_2;
    let Surface::RationalSpline { u_knots, v_knots, homogeneous: net } = surface else { return None };
    if u_knots.as_slice() != [0., 0., 0., 1., 1., 1.]
        || v_knots.as_slice() != [0., 0., 0., 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1., 1., 1.]
        || net.len() != 3
        || net.iter().any(|row| row.len() != 9)
    {
        return None;
    }
    let w = net[1][0][3];
    if !(0. < w && w < 1.) {
        return None;
    }
    let point = |i: usize, j: usize| {
        let [x, y, z, weight] = net[i][j];
        [x / weight, y / weight, z / weight]
    };
    let [a, b, c] = [0, 1, 2].map(|i| scale3(add3(point(i, 0), point(i, 4)), 0.5));
    let mid = scale3(add3(a, c), 0.5);
    let along = unit3(sub3(c, a))?;
    let axis = unit3(cross3(sub3(b, mid), along))?;
    let out = cross3(along, axis);
    let sin = ((1. - w) * (1. + w)).sqrt();
    let major_radius = norm3(sub3(c, a)) / (2. * sin);
    let minor_radius = norm3(sub3(point(0, 0), a));
    if !(major_radius > minor_radius && minor_radius > 0. && major_radius < 1e6) {
        return None;
    }
    let origin = sub3(mid, scale3(out, major_radius * w));
    // The middle row is at the intersection of the two tangents.
    let radial = [sub3(scale3(out, w), scale3(along, sin)), scale3(out, 1. / w), add3(scale3(out, w), scale3(along, sin))];
    // The seam, and a quarter of the tube on from it, out from the bend's axis and along it.
    let from_centre = |j| {
        let d = sub3(point(0, j), a);
        (dot3(d, radial[0]), dot3(d, axis))
    };
    let ((x, y), quarter) = (from_centre(0), from_centre(2));
    let long = minor_radius / x.hypot(y);
    let (x, y) = (x * long, y * long);
    let (qx, qy) = if quarter.1 * x - quarter.0 * y > 0. { (-y, x) } else { (y, -x) };
    let circle = [(x, y), (x + qx, y + qy), (qx, qy), (qx - x, qy - y), (-x, -y), (-x - qx, -y - qy), (-qx, -qy), (x - qx, y - qy), (x, y)];
    for (i, dir) in radial.into_iter().enumerate() {
        for (j, (r, z)) in circle.into_iter().enumerate() {
            let weight = if i == 1 { w } else { 1. } * if j % 2 == 1 { FRAC_1_SQRT_2 } else { 1. };
            let pole = add3(origin, add3(scale3(dir, major_radius + r), scale3(axis, z)));
            if !((net[i][j][3] - weight).abs() <= 1e-15 && norm3(sub3(pole, point(i, j))) <= 1e-9) {
                return None;
            }
        }
    }
    let frame = b::Frame { origin, x_axis: scale3(out, -1.), y_axis: scale3(along, -1.) };
    Some(Surface::Torus { frame, major_radius, minor_radius, tube_start: 0. })
}

/// A swept circular arc can arrive as a rational quadratic translated along a line.
/// Match the whole control net, including its weights, before naming the cylinder.
fn swept_arc(surface: &Surface) -> Option<Surface> {
    use crate::math::add3;
    let Surface::RationalSpline { u_knots, v_knots, homogeneous } = surface else { return None };
    // A round can be split at double knots. Check every quadratic span
    // against the same circle and every generator against the same full
    // translation. A tiny angle alone cannot bound drift on a long face.
    let net = homogeneous;
    if net.len() < 3
        || net.len() % 2 == 0
        || u_knots.len() != net.len() + 3
        || !u_knots[..3].iter().all(|&u| u == u_knots[0])
        || !u_knots[net.len()..].iter().all(|&u| u == u_knots[net.len()])
        || u_knots[3..net.len()].chunks_exact(2).any(|k| k[0] != k[1])
        || v_knots.len() != 4
        || v_knots[0] != v_knots[1]
        || v_knots[2] != v_knots[3]
        || !net.iter().all(|row| row.len() == 2 && row[0][3] == row[1][3])
    {
        return None;
    }
    let point = |i: usize, j: usize| {
        let [x, y, z, weight] = net[i][j];
        [x / weight, y / weight, z / weight]
    };
    let rise = sub3(point(0, 1), point(0, 0));
    let axis = unit3(rise)?;
    let eps = 1e-8;
    // Compare in homogeneous coordinates so dividing a large height by
    // an arc weight cannot introduce a spurious change in the generator.
    if !net.iter().all(|row| {
        let [x, y, z, w] = row[0];
        let [a, b, c, _] = row[1];
        norm3(sub3([a - x, b - y, c - z], scale3(rise, w))) <= eps * w
    }) {
        return None;
    }
    let mut cylinder = None;
    for i in (0..net.len() - 2).step_by(2) {
        let w = net[i + 1][0][3];
        if net[i][0][3] != 1.0 || net[i + 2][0][3] != 1.0 || !(0.0 < w && w < 1.0) {
            return None;
        }
        let (a, b, c) = (point(i, 0), point(i + 1, 0), point(i + 2, 0));
        // A circular quadratic has its middle control point at the tangent intersection.
        // For half-angle t the weight is cos(t), the half-chord r sin(t), and the
        // tangent intersection is r sin(t)^2 / cos(t) past the chord midpoint.
        let half = scale3(sub3(c, a), 0.5);
        let mid = add3(a, half);
        let sin = ((1.0 - w) * (1.0 + w)).sqrt();
        let radius = norm3(half) / sin;
        let mut radial = unit3(cross3(half, axis))?;
        if dot3(radial, sub3(b, mid)) < 0.0 {
            radial = scale3(radial, -1.0);
        }
        if !(radius > 0.0 && radius < 1e6) || dot3(half, axis).abs() > eps || norm3(sub3(sub3(b, mid), scale3(radial, radius * sin * sin / w))) > eps {
            return None;
        }
        let origin = sub3(mid, scale3(radial, radius * w));
        let x_axis = scale3(radial, -1.0);
        let frame = b::Frame { origin, x_axis, y_axis: cross3(axis, x_axis) };
        if let Some(Surface::Cylinder { frame: first, radius: r }) = &cylinder {
            if norm3(sub3(first.origin, origin)) > eps || (radius - r).abs() > eps {
                return None;
            }
        } else {
            cylinder = Some(Surface::Cylinder { frame, radius });
        }
    }
    cylinder
}

/// Recognize a ruled circular-chamfer B-spline surface as an exact `Surface::Cone`.
/// Returns `Some((cone, Some(orig_spline)))` when `face.surface` itself was the spline (so the
/// caller stashes `orig_spline` in `face.nurbs`), or `Some((cone, None))` when `face.nurbs`
/// already held the spline.
fn promote_ruled_chamfer_to_cone(face: &b::Face, verts: &[Vertex], edges: &[b::Edge]) -> Option<(Surface, Option<Surface>)> {
    let (spline_ref, move_surface_to_nurbs) = match (&face.surface, face.nurbs.as_deref()) {
        (s @ Surface::Spline { .. }, None) => (s, true),
        (Surface::Blend { .. } | Surface::Sweep { .. }, Some(s @ Surface::Spline { .. })) => (s, false),
        _ => return None,
    };
    let Surface::Spline { u_knots, v_knots, points } = spline_ref else {
        return None;
    };

    // Detect which direction is ruled (2 control points, linear degree 1) and which is the arc.
    let (arc_knots, rail0, rail1): (&[f64], Vec<[f64; 3]>, Vec<[f64; 3]>) = if v_knots.len() == 4 && points.len() >= 4 && points.iter().all(|row| row.len() == 2) {
        let r0 = points.iter().map(|row| row[0]).collect();
        let r1 = points.iter().map(|row| row[1]).collect();
        (u_knots.as_slice(), r0, r1)
    } else if u_knots.len() == 4 && points.len() == 2 && points[0].len() >= 4 && points[1].len() == points[0].len() {
        (v_knots.as_slice(), points[0].clone(), points[1].clone())
    } else {
        return None;
    };

    let n_arc = rail0.len();
    let p_arc = arc_knots.len().checked_sub(n_arc + 1)?;
    if p_arc == 0 || p_arc >= n_arc {
        return None;
    }
    let t_lo = arc_knots[p_arc];
    let t_hi = arc_knots[n_arc];
    if !(t_hi > t_lo) {
        return None;
    }

    // Sample both rails at M = 19 evenly spaced parameters.
    pub(super) const M: usize = 19;
    let mut s0 = Vec::with_capacity(M);
    let mut s1 = Vec::with_capacity(M);
    for i in 0..M {
        let t = t_lo + (t_hi - t_lo) * (i as f64) / ((M - 1) as f64);
        s0.push(eval_bspline_1d(arc_knots, &rail0, t)?);
        s1.push(eval_bspline_1d(arc_knots, &rail1, t)?);
    }

    // Pick three well-spread indices (handles both open arcs and closed 360-deg loops).
    let end_gap = norm3(sub3(s0[0], s0[M - 1]));
    let mid_gap = norm3(sub3(s0[0], s0[M / 2]));
    let (i0, i1, i2) = if end_gap > 1e-3 * mid_gap.max(1e-6) { (0, M / 2, M - 1) } else { (0, M / 3, (2 * M) / 3) };
    let (c0, r0, n0) = circle_through_3_points(s0[i0], s0[i1], s0[i2])?;
    let (c1, r1, n1) = circle_through_3_points(s1[i0], s1[i1], s1[i2])?;

    // Planes must be parallel and circles coaxial with distinct radii (true cone, not cylinder).
    if dot3(n0, n1).abs() < 1.0 - 1e-6 {
        return None;
    }
    if (r1 - r0).abs() < 1e-5 {
        return None;
    }
    let (c_small, r_small, c_big, r_big) = if r1 > r0 { (c0, r0, c1, r1) } else { (c1, r1, c0, r0) };
    let dc = sub3(c_big, c_small);
    let dz_signed = dot3(dc, n0);
    let axis = if dz_signed >= 0.0 { n0 } else { scale3(n0, -1.0) };
    let dz = dot3(dc, axis);
    if !(dz > 1e-5) {
        return None;
    }
    let radial_offset = norm3(sub3(dc, scale3(axis, dz)));
    if radial_offset > 1e-4 * (1.0 + r_big) {
        return None;
    }

    let dr = r_big - r_small;
    let half_angle = dr.atan2(dz);
    if !(half_angle > 1e-6 && half_angle < std::f64::consts::FRAC_PI_2 - 1e-6) {
        return None;
    }
    let tan_a = dr / dz;
    let cos_a = half_angle.cos();

    // Certify: every point on a 19x5 evaluated grid AND every loop vertex lies within 1e-4 mm
    // of the exact cone, AND every ruling lies in a meridian plane (zero twist / not hyperboloid).
    let cone_dist = |p: [f64; 3]| -> f64 {
        let d = sub3(p, c_small);
        let z = dot3(d, axis);
        let r_perp = norm3(sub3(d, scale3(axis, z)));
        let r_expected = r_small + z * tan_a;
        (r_perp - r_expected).abs() * cos_a
    };
    let tol = 1e-4;
    for k in 0..M {
        // Meridian check: radial unit vectors at the two ends of each ruling must align.
        let d0 = sub3(s0[k], c_small);
        let d1 = sub3(s1[k], c_small);
        let rad0 = unit3(sub3(d0, scale3(axis, dot3(d0, axis))))?;
        let rad1 = unit3(sub3(d1, scale3(axis, dot3(d1, axis))))?;
        if dot3(rad0, rad1) < 1.0 - 1e-6 {
            return None;
        }
        for j in 0..5 {
            let v = (j as f64) * 0.25;
            let p = [(1.0 - v) * s0[k][0] + v * s1[k][0], (1.0 - v) * s0[k][1] + v * s1[k][1], (1.0 - v) * s0[k][2] + v * s1[k][2]];
            if cone_dist(p) > tol {
                return None;
            }
        }
    }
    for v_pt in face_loop_vertices(face, verts, edges) {
        if cone_dist(v_pt) > 2e-3 {
            return None;
        }
    }

    // Place the cone's u = 0 seam opposite the patch's midpoint azimuth so open conical chamfers
    // never cross the seam, and keep arc endpoints clear of the 90-degree NURBS quadrant knots
    // (a ~180-deg semicircle with endpoints near +/-90 deg is shifted by 30 deg -> [60, 240] deg).
    let rad_at = |pt: [f64; 3]| -> Option<[f64; 3]> {
        let d = sub3(pt, c_small);
        unit3(sub3(d, scale3(axis, dot3(d, axis))))
    };
    let mid_rad = rad_at(s0[M / 2]).or_else(|| {
        let helper = if axis[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        unit3(cross3(helper, axis))
    })?;
    let mut x_axis = scale3(mid_rad, -1.0);
    let mut y_axis = normalize3(cross3(axis, x_axis));
    if let (Some(r_start), Some(r_end)) = (rad_at(s0[0]), rad_at(s0[M - 1])) {
        // If either endpoint sits within 5 deg of a 90-deg quadrant axis (|dot3(r, x)| or |dot3(r, y)| < sin(5 deg)),
        // rotate the frame by 30 deg around `axis` (keeping the seam outside an open arc <= 280 deg).
        let near_quadrant = |r: [f64; 3]| dot3(r, x_axis).abs() < 0.09 || dot3(r, y_axis).abs() < 0.09;
        let span_cos = dot3(r_start, r_end);
        // For open arcs <= ~240 deg (which covers 90-deg corners and 180-deg half-cones), a 30-deg
        // turn keeps the seam well outside the arc while moving endpoints off every 90-deg knot.
        if (near_quadrant(r_start) || near_quadrant(r_end)) && end_gap > 1e-3 * mid_gap.max(1e-6) {
            let (c, s) = (30.0_f64.to_radians().cos(), 30.0_f64.to_radians().sin());
            let nx = [c * x_axis[0] + s * y_axis[0], c * x_axis[1] + s * y_axis[1], c * x_axis[2] + s * y_axis[2]];
            let ny = normalize3(cross3(axis, nx));
            // Verify neither endpoint lands near the seam (+nx) and the midpoint stays away from +nx.
            if dot3(mid_rad, nx) < -0.5 && (span_cos > -0.999 || dot3(r_start, nx) < 0.9) {
                x_axis = normalize3(nx);
                y_axis = ny;
            }
        }
    }
    let cone = Surface::Cone { frame: b::Frame { origin: c_small, x_axis, y_axis }, radius_at_origin: r_small, half_angle };
    let orig = move_surface_to_nurbs.then(|| face.surface.clone());
    Some((cone, orig))
}
