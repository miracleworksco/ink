//! Holes along axes square to no view: their axes found from the ellipses and tilted faces the
//! orthographic views see, certified against the field, and each read in a view down its axis.

use super::{Hole, group_holes, individual_holes, tapped, walls};
use crate::geom::*;
use crate::model::{Model, Tap};
use crate::trace::{Camera, Tracer};
use crate::view::View;
use ink_core::v3::{cross as cross3, dot as dot3, norm as norm3};

fn unit3(a: [f64; 3]) -> Option<[f64; 3]> {
    let l = norm3(a);
    (l > 1e-12 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// The model points and unit normals where the ray through picture point `p` crosses `part`'s
/// surface (not a section's cut), added to `out`.
fn surface_hits(tracer: &Tracer, p: P, part: u16, out: &mut Vec<([f64; 3], [f64; 3])>) {
    for c in tracer.cast(p).of(part) {
        if !c.cut
            && let Some(nu) = unit3(c.n.map(f64::from))
        {
            out.push((tracer.cam.point(p, c.t), nu));
        }
    }
}

/// Whether unit vector `u` is off every cardinal axis x, y, z by more than 2 degrees.
fn is_off_axis(u: [f64; 3]) -> bool {
    let axis_cos = 2f64.to_radians().cos();
    u[0].abs().max(u[1].abs()).max(u[2].abs()) < axis_cos
}

/// Certify a non-axis-aligned cylindrical hole axis `u` from 3D surface hits `(w, n)` collected
/// around a curved feature: wall normals must be perpendicular to `u` (`n . u = 0`), span >= 60 deg,
/// fit an inward-facing circular cross-section perpendicular to `u`, be translation-invariant along
/// `u` over a macro step (rejecting helical threads, spheres, cones, and involute gear flanks),
/// and have air along the bore interior with solid material just outside the bore radius.
fn vote_cylinder_axis(tracer: &Tracer, part: u16, wall_hits: &[([f64; 3], [f64; 3])], h: f64, ext: f64) -> Option<[f64; 3]> {
    let mut uniq: Vec<([f64; 3], [f64; 3])> = Vec::new();
    for &(w, nu) in wall_hits {
        if !uniq.iter().any(|&(_, q)| dot3(q, nu) >= 4f64.to_radians().cos()) {
            uniq.push((w, nu));
            if uniq.len() >= 24 {
                break;
            }
        }
    }
    if uniq.len() < 4 {
        return None;
    }
    let pair_max_cos = 20f64.to_radians().cos();
    let perp_tol = 1.5f64.to_radians().sin();
    let tried_cos = 2f64.to_radians().cos();
    let mut tried: Vec<[f64; 3]> = Vec::new();
    let mut best: Option<([f64; 3], usize)> = None;
    for i in 0..uniq.len() {
        for j in i + 1..uniq.len() {
            let (ni, nj) = (uniq[i].1, uniq[j].1);
            if dot3(ni, nj).abs() > pair_max_cos {
                continue;
            }
            let Some(cand) = unit3(cross3(ni, nj)) else { continue };
            if !is_off_axis(cand) || tried.iter().any(|&t| dot3(t, cand).abs() >= tried_cos) {
                continue;
            }
            tried.push(cand);
            let inliers: Vec<([f64; 3], [f64; 3])> = uniq.iter().copied().filter(|&(_, q)| dot3(q, cand).abs() <= perp_tol).collect();
            if inliers.len() < 4 || best.is_some_and(|b| inliers.len() <= b.1) {
                continue;
            }
            // Verify inliers span at least 60 degrees around the axis (rejects a 2-plane corner).
            let e1 = inliers[0].1;
            let e2 = cross3(cand, e1);
            let mut angs: Vec<f64> = inliers.iter().map(|&(_, q)| dot3(q, e2).atan2(dot3(q, e1)).rem_euclid(std::f64::consts::TAU)).collect();
            angs.sort_by(f64::total_cmp);
            let max_gap = (0..angs.len()).map(|m| if m + 1 < angs.len() { angs[m + 1] - angs[m] } else { angs[0] + std::f64::consts::TAU - angs[m] }).fold(0.0_f64, f64::max);
            if std::f64::consts::TAU - max_gap < 60f64.to_radians() {
                continue;
            }
            // Refine axis by averaging aligned cross products of up to 12 inliers.
            let m = inliers.len().min(12);
            let mut acc = [0.0; 3];
            for a in 0..m {
                for b in a + 1..m {
                    if dot3(inliers[a].1, inliers[b].1).abs() <= pair_max_cos {
                        let c = cross3(inliers[a].1, inliers[b].1);
                        let s = if dot3(c, cand) >= 0.0 { 1.0 } else { -1.0 };
                        acc[0] += s * c[0];
                        acc[1] += s * c[1];
                        acc[2] += s * c[2];
                    }
                }
            }
            let Some(u) = unit3(acc) else { continue };
            if !is_off_axis(u) {
                continue;
            }
            // Project inlier hits onto the plane perpendicular to `u`: must lie on one inward-facing circle.
            let ref_ax = if u[0].abs() <= u[1].abs() && u[0].abs() <= u[2].abs() {
                [1.0, 0.0, 0.0]
            } else if u[1].abs() <= u[2].abs() {
                [0.0, 1.0, 0.0]
            } else {
                [0.0, 0.0, 1.0]
            };
            let Some(b1) = unit3(cross3(u, ref_ax)) else { continue };
            let b2 = cross3(u, b1);
            let pts2: Vec<P> = inliers.iter().map(|&(w, _)| [dot3(w, b1), dot3(w, b2)]).collect();
            let Some((ctr, r)) = circle_fit(&pts2) else { continue };
            if r < 0.5 * h || r > 0.5 * ext {
                continue;
            }
            let r_tol = 0.01 * r + 1e-3;
            let good_circle = inliers.iter().zip(&pts2).all(|(&(_, nu), &q)| {
                let m = unit([dot3(nu, b1), dot3(nu, b2)]);
                let to_c = unit(sub(ctr, q));
                (dist(q, ctr) - r).abs() <= r_tol && dot(m, to_c) >= 0.995
            });
            if !good_circle {
                continue;
            }
            // Verify air inside the bore and solid material just outside the bore around 4 azimuths
            // at the mean axial coordinate (rejects helical flanks, spheres, cones, and exterior fillets).
            let s_mean = inliers.iter().map(|&(w, _)| dot3(w, u)).sum::<f64>() / inliers.len() as f64;
            let w_axis = std::array::from_fn(|k| ctr[0] * b1[k] + ctr[1] * b2[k] + s_mean * u[k]);
            if ink_core::sign::inside(tracer.field_world(part, w_axis)[0]) {
                continue;
            }
            let by = (0.05 * r).max(1e-3);
            let ring_ok = (0..4)
                .filter(|&k| {
                    let ang = (45.0 + 90.0 * k as f64).to_radians();
                    let (sa, ca) = ang.sin_cos();
                    let rad: [f64; 3] = std::array::from_fn(|i| ca * b1[i] + sa * b2[i]);
                    let w_in: [f64; 3] = std::array::from_fn(|i| w_axis[i] + (r - by) * rad[i]);
                    let w_out: [f64; 3] = std::array::from_fn(|i| w_axis[i] + (r + by) * rad[i]);
                    !ink_core::sign::inside(tracer.field_world(part, w_in)[0]) && ink_core::sign::inside(tracer.field_world(part, w_out)[0])
                })
                .count();
            if ring_ok < 3 {
                continue;
            }
            // Certify translation invariance along `u` over a macro step (0.25 * r) at >= 3 inlier
            // points (eliminates helical V-thread flanks which only look linear over tiny steps).
            let delta = (0.25 * r).max(h);
            let same_cos = 0.5f64.to_radians().cos();
            let mut invariant = 0usize;
            for &(w, nu) in &inliers {
                let ok_one = [-1.0_f64, 1.0].into_iter().any(|sign| {
                    let ws = [w[0] + sign * delta * u[0], w[1] + sign * delta * u[1], w[2] + sign * delta * u[2]];
                    let g = tracer.field_world(part, ws);
                    let gl = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
                    gl > 1e-12 && gl.is_finite() && g[0].abs() <= 0.01 * delta * gl && dot3([g[1] / gl, g[2] / gl, g[3] / gl], nu) >= same_cos
                });
                if ok_one {
                    invariant += 1;
                    if invariant >= 3 {
                        break;
                    }
                }
            }
            if invariant >= 3 {
                best = Some((u, inliers.len()));
            }
        }
    }
    best.map(|(u, _)| u)
}

/// Discover candidate off-axis cylindrical bore axes from non-circular curves (closed or split
/// ellipses) in an orthographic view, using its already-built `tracer`. Works even for oblique
/// holes drilled directly into axis-aligned faces (no tilted planar face required).
pub fn ellipse_axes(view: &View, tracer: &Tracer, ext: f64) -> Vec<[f64; 3]> {
    let mut axes: Vec<[f64; 3]> = Vec::new();
    let cluster_cos = 1.5f64.to_radians().cos();
    let mut push_axis = |u: [f64; 3]| {
        if !is_off_axis(u) {
            return;
        }
        let u = if dot3(u, view.cam.d) > 0.0 { [-u[0], -u[1], -u[2]] } else { u };
        if !axes.iter().any(|&a| dot3(a, u).abs() >= cluster_cos) {
            axes.push(u);
        }
    };
    let loop_tol = 3.0 * view.h;
    // Collect polyline indices and bboxes so split arcs of one ellipse can be probed together.
    let polys: Vec<(usize, (P, P))> = view
        .curves
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| match &c.prim {
            Prim::Poly { pts, .. } if pts.len() >= 4 && c.prim.length() >= 2.0 * view.h => Some((idx, c.prim.bbox())),
            _ => None,
        })
        .collect();
    if polys.is_empty() {
        return axes;
    }

    // 1. Closed polyline loops: probe interior ring + exterior ring.
    for &(idx, _) in &polys {
        let curve = &view.curves[idx];
        let Prim::Poly { pts, closed } = &curve.prim else { continue };
        if pts.len() < 8 {
            continue;
        }
        let is_loop = *closed || dist(pts[0], *pts.last().unwrap()) <= loop_tol;
        if !is_loop {
            continue;
        }
        let n = if !*closed && dist(pts[0], *pts.last().unwrap()) <= loop_tol { pts.len() - 1 } else { pts.len() };
        if n < 8 {
            continue;
        }
        let mid = [pts[..n].iter().map(|p| p[0]).sum::<f64>() / n as f64, pts[..n].iter().map(|p| p[1]).sum::<f64>() / n as f64];
        let rmax = pts[..n].iter().map(|p| dist(*p, mid)).fold(0.0_f64, f64::max);
        if rmax < 2.5 * view.h || rmax > 0.48 * ext {
            continue;
        }
        let mut wall_hits: Vec<([f64; 3], [f64; 3])> = Vec::new();
        for k in 0..8 {
            surface_hits(tracer, lerp(mid, pts[(k * n) / 8], 0.72), curve.part, &mut wall_hits);
        }
        let mut out_hits: Vec<([f64; 3], [f64; 3])> = Vec::new();
        for k in 0..4 {
            let p = lerp(mid, pts[(k * n) / 4], 1.15);
            if let Some(c) = tracer.cast(p).of(curve.part).first()
                && !c.cut
                && let Some(nu) = unit3(c.n.map(f64::from))
            {
                out_hits.push((tracer.cam.point(p, c.t), nu));
            }
        }
        if out_hits.len() >= 3 && out_hits.iter().all(|&(_, nu)| dot3(nu, out_hits[0].1) >= 0.5f64.to_radians().cos()) && is_off_axis(out_hits[0].1) {
            let avg = [out_hits.iter().map(|(_, v)| v[0]).sum::<f64>(), out_hits.iter().map(|(_, v)| v[1]).sum::<f64>(), out_hits.iter().map(|(_, v)| v[2]).sum::<f64>()];
            if let Some(u) = unit3(avg) {
                // Only accept the tilted face normal if stepping slightly inward from the loop
                // centroid hits air while stepping inward from the surrounding face hits material
                // (proving this loop is actually a bore opening on that tilted face).
                let ud = dot3(u, tracer.cam.d);
                if ud.abs() > 1e-3 {
                    let w0 = out_hits[0].0;
                    let o_mid = tracer.cam.point(mid, 0.0);
                    let t_plane = dot3([w0[0] - o_mid[0], w0[1] - o_mid[1], w0[2] - o_mid[2]], u) / ud;
                    let w_ctr = tracer.cam.point(mid, t_plane);
                    let step = (2.0 * view.h).min(0.4 * rmax).max(1e-3);
                    let w_in_ctr = std::array::from_fn(|k| w_ctr[k] - step * u[k]);
                    let ctr_air = !ink_core::sign::inside(tracer.field_world(curve.part, w_in_ctr)[0]);
                    let wall_solid = out_hits
                        .iter()
                        .filter(|&&(w, _)| {
                            let wi = std::array::from_fn(|k| w[k] - step * u[k]);
                            ink_core::sign::inside(tracer.field_world(curve.part, wi)[0])
                        })
                        .count()
                        >= 3;
                    // Also require at least two interior wall hits to be perpendicular to `u`
                    // (proving a bore drilled along `u`, not a chamfer around an orthogonal hole).
                    let wall_perp = wall_hits.iter().filter(|&&(_, nu)| dot3(nu, u).abs() <= 2f64.to_radians().sin()).count() >= 2;
                    if ctr_air && wall_solid && wall_perp {
                        push_axis(u);
                    }
                }
            }
        }
        if let Some(u) = vote_cylinder_axis(tracer, curve.part, &wall_hits, view.h, ext) {
            push_axis(u);
        }
    }

    // 2. Open/split polyline pieces (e.g. an ellipse partially fit as arcs + polylines, or split
    //    by a silhouette limb): group nearby polylines, probe slightly off both sides along each
    //    curve, and certify cylindrical wall hits.
    let pad = (4.0 * view.h).max(0.02 * ext);
    let mut visited = vec![false; polys.len()];
    for start in 0..polys.len() {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let mut group = vec![start];
        let mut head = 0;
        while head < group.len() {
            let (_, (alo, ahi)) = polys[group[head]];
            head += 1;
            for j in 0..polys.len() {
                if visited[j] {
                    continue;
                }
                let (_, (blo, bhi)) = polys[j];
                if alo[0] <= bhi[0] + pad && blo[0] <= ahi[0] + pad && alo[1] <= bhi[1] + pad && blo[1] <= ahi[1] + pad {
                    visited[j] = true;
                    group.push(j);
                }
            }
        }
        let part = view.curves[polys[group[0]].0].part;
        let mut wall_hits: Vec<([f64; 3], [f64; 3])> = Vec::new();
        let off = 3.0 * view.h;
        for &gi in group.iter().take(12) {
            let curve = &view.curves[polys[gi].0];
            let Prim::Poly { pts, .. } = &curve.prim else { continue };
            let m = pts.len();
            let samples = 5.min(m.saturating_sub(2));
            for s in 0..samples {
                let k = 1 + (s * (m - 2)) / samples.max(1);
                let tang = unit(sub(pts[(k + 1).min(m - 1)], pts[k - 1]));
                let n2 = perp(tang);
                for sign in [-1.0_f64, 1.0] {
                    surface_hits(tracer, add(pts[k], mul(n2, sign * off)), curve.part, &mut wall_hits);
                }
            }
        }
        if let Some(u) = vote_cylinder_axis(tracer, part, &wall_hits, view.h, ext) {
            push_axis(u);
        }
    }
    axes
}

/// An off-axis (angled) hole group detected along an arbitrary 3D unit axis, projected onto the
/// best orthographic view for callout placement, with 3D bore endpoints for centre lines.
#[derive(Clone, Debug)]
pub struct OffAxisHole {
    pub view: String,
    pub hole: Hole,
    /// 3D bore axis endpoints `(world_a, world_b, outer_radius)` for each hole in the group.
    pub axes_3d: Vec<([f64; 3], [f64; 3], f64)>,
}

/// Detect cylindrical holes (plain, blind, counterbored, countersunk, tapped) along arbitrary
/// non-axis-aligned 3D unit axes by scanning auxiliary views aligned with discovered candidate axes.
pub fn off_axis_holes(model: &Model, ortho_views: &[(&str, &View)], h: f64, threads: &[([f64; 3], String)], taps: &[Tap]) -> Vec<OffAxisHole> {
    off_axis_holes_at(model, ortho_views, h, threads, taps, &super::Precision::default())
}

pub(crate) fn off_axis_holes_at(
    model: &Model,
    ortho_views: &[(&str, &View)],
    h: f64,
    threads: &[([f64; 3], String)],
    taps: &[Tap],
    precision: &super::Precision,
) -> Vec<OffAxisHole> {
    use rayon::prelude::*;
    if model.is_assembly() || model.parts.is_empty() {
        return Vec::new();
    }
    let ext = model.extent();
    let cluster_cos = 1.5f64.to_radians().cos();
    let mut candidates: Vec<[f64; 3]> = Vec::new();
    let mut add_cand = |u: [f64; 3], prefer_sign: bool| {
        let Some(u) = unit3(u) else { return };
        if !is_off_axis(u) {
            return;
        }
        if let Some(existing) = candidates.iter_mut().find(|a| dot3(**a, u).abs() >= cluster_cos) {
            if prefer_sign && dot3(*existing, u) < 0.0 {
                *existing = u;
            }
        } else {
            candidates.push(u);
        }
    };

    // 1. Angled tap frames (exact outward mouth axis).
    for tap in taps {
        add_cand(tap.out, true);
    }
    // 2. Certified cylindrical hole axes and tilted-face normals adjacent to elliptical curves in
    //    the orthographic views (zero false triggers on helical threads, bearing balls, or plain
    //    hex/chamfer flats).
    for (_, v) in ortho_views {
        for &ax in &v.off_axes {
            add_cand(ax, false);
        }
    }
    // Refine sign of any discovered axis against matching visible tilted faces if available.
    for (_, v) in ortho_views {
        for &(n, _) in &v.scan.tilted_faces {
            if let Some(existing) = candidates.iter_mut().find(|a| dot3(**a, n).abs() >= cluster_cos)
                && dot3(*existing, n) < 0.0
            {
                *existing = n;
            }
        }
    }
    candidates.truncate(8);
    if candidates.is_empty() {
        return Vec::new();
    }

    candidates
        .par_iter()
        .flat_map(|&raw_axis| {
            // Pick the orthographic view most face-on to this axis (tie-break: top, front, right)
            // and orient `out_axis` toward that view's viewer (`dot(out_axis, view.d) < 0`) so
            // `aux_cam` looks from the same side and `FAR SIDE` matches the callout view!
            let rank = |name: &str| match name {
                "top" => 0,
                "front" => 1,
                "right" => 2,
                _ => 3,
            };
            let (best_name, best_view) = ortho_views
                .iter()
                .copied()
                .max_by(|(na, va), (nb, vb)| {
                    let da = dot3(raw_axis, va.cam.d).abs();
                    let db = dot3(raw_axis, vb.cam.d).abs();
                    if (da - db).abs() <= 1e-4 { rank(nb).cmp(&rank(na)) } else { da.total_cmp(&db) }
                })
                .unwrap();
            let out_axis = if dot3(raw_axis, best_view.cam.d) > 0.0 { [-raw_axis[0], -raw_axis[1], -raw_axis[2]] } else { raw_axis };
            let aux_cam = Camera::looking([-out_axis[0], -out_axis[1], -out_axis[2]]);
            let aux_view = View::without_tangents(model, aux_cam, None, true, h, None, true);
            let aux_threads: Vec<(P, f64, String)> = threads
                .iter()
                .map(|(at, spec)| {
                    let (p, t) = aux_cam.project(*at);
                    (p, t, spec.to_uppercase())
                })
                .collect();
            let aux_tapped = tapped(model, &aux_cam, ext, taps);
            let mut each = individual_holes(&aux_view.rounds, ext, &aux_threads, &aux_tapped, precision);
            walls::locate(model, &aux_view, &mut each, true);
            for hole in &mut each {
                hole.axis = Some(out_axis);
            }
            let found = group_holes(&each, &aux_view.rounds, ext);
            let tilt_deg = dot3(out_axis, best_view.cam.d).abs().min(1.0).acos().to_degrees();
            found
                .into_iter()
                .map(|mut hole| {
                    let outer_r = 0.5 * hole.max_diameter();
                    let t_mouth = if hole.far_side { hole.span.1 } else { hole.span.0 };
                    let mut projected_at = Vec::with_capacity(hole.at.len());
                    let mut axes_3d = Vec::with_capacity(hole.at.len());
                    for &c_aux in &hole.at {
                        let wa = aux_cam.point(c_aux, hole.span.0);
                        let wb = aux_cam.point(c_aux, hole.span.1);
                        let w_mouth = aux_cam.point(c_aux, t_mouth);
                        projected_at.push(best_view.cam.project(w_mouth).0);
                        axes_3d.push((wa, wb, outer_r));
                    }
                    let ru = best_view.cam.project(aux_cam.u).0;
                    let rv = best_view.cam.project(aux_cam.v).0;
                    let orient = if hole.far_side { [-out_axis[0], -out_axis[1], -out_axis[2]] } else { out_axis };
                    hole.at = projected_at;
                    hole.bolt_circle = None;
                    hole.axis = Some(orient);
                    hole.tilt_deg = Some(tilt_deg);
                    hole.rim = Some((ru, rv));
                    OffAxisHole { view: best_name.to_string(), hole, axes_3d }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}
