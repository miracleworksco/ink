//! Exact Class 1 analytic B-rep for drafted polygons (`(polygon pts drafts z0 z1)`).

use std::f64::consts::TAU;

use solidcore_ops::boolean::{self, BooleanOp};
use solidcore_ops::sweep;
use solidcore_ops::{Body, make_box};

use super::mat_translate;
use super::profiles::{build_polygon_segs, detect_full_circle, polygon_2d};
use super::solids::{extrude_regions, make_halfspace_box};

/// Exact Class 1 analytic B-rep for `(polygon pts drafts z0 z1)`:
/// profile `pts` at z = 0 with walls leaning outward by `drafts` (degrees) as z rises over `[z0, z1]`,
/// and extending straight beyond `z0` and `z1` (as a 3D solid over `[z_ext_lo, z_ext_hi]`).
///
/// Returns `Ok(Some(body))` for supported analytic cases:
///   1. Concentric circular bulge-arc loops (e.g. 2-vertex countersink/taper `(polygon (vec (vec -r 0 ±1) (vec r 0 ±1)) draft z0 z1)`)
///      with uniform draft -> exact analytic revolved `CONICAL_SURFACE` + straight `CYLINDRICAL_SURFACE` extensions.
///   2. Convex straight-edged polygons with uniform or per-edge draft angles -> exact analytic `PLANE` frustum + straight prism extensions.
///
/// Returns `Ok(None)` for complex drafted shapes that should be honestly refused as Class 2.
pub fn drafted_polygon_3d(verts: &[(f64, f64, f64)], drafts_deg: &[f64], z0: f64, z1: f64) -> Result<Option<Body>, String> {
    if verts.len() != drafts_deg.len() {
        return Err(format!("drafted polygon expects {} draft angles, got {}", verts.len(), drafts_deg.len()));
    }
    if !(z0.is_finite() && z1.is_finite() && (z1 - z0).abs() > 1e-12) {
        return Err(format!("drafted polygon requires distinct finite z0..z1, got {z0}..{z1}"));
    }
    for &a in drafts_deg {
        if !(a.is_finite() && a.abs() < 90.0) {
            return Err(format!("draft angle must be within (-90, 90) degrees, got {a}"));
        }
    }
    let (z_lo, z_hi) = (z0.min(z1), z0.max(z1));
    let z_ext_lo = (z_lo - 2000.0).min(-2000.0);
    let z_ext_hi = (z_hi + 2000.0).max(2000.0);

    let (segs, area2) = build_polygon_segs(verts)?;

    // Case 1: Concentric circular loop (including 2-vertex bulge-arc circles) with uniform draft.
    if let Some((center, r0)) = detect_full_circle(&segs) {
        let d0 = drafts_deg[0];
        if drafts_deg.iter().any(|&d| (d - d0).abs() > 1e-7) {
            return Ok(None);
        }
        let slope = d0.to_radians().tan();
        let r_lo = r0 + z_lo * slope;
        let r_hi = r0 + z_hi * slope;
        if r_lo < -1e-6 || r_hi < -1e-6 {
            return Err(format!("drafted circular polygon radius vanishes over [{z_lo}, {z_hi}]: r_lo={r_lo}, r_hi={r_hi}"));
        }
        let r_lo = r_lo.max(0.0);
        let r_hi = r_hi.max(0.0);
        if r_lo <= 1e-6 && r_hi <= 1e-6 {
            return Err("drafted circular polygon has zero radius".into());
        }

        let mut pts_rz: Vec<(f64, f64)> = Vec::with_capacity(6);
        if r_lo > 1e-6 {
            pts_rz.push((0.0, z_ext_lo));
            pts_rz.push((r_lo, z_ext_lo));
            pts_rz.push((r_lo, z_lo));
        } else {
            pts_rz.push((0.0, z_lo));
        }
        if r_hi > 1e-6 {
            pts_rz.push((r_hi, z_hi));
            pts_rz.push((r_hi, z_ext_hi));
            pts_rz.push((0.0, z_ext_hi));
        } else {
            pts_rz.push((0.0, z_hi));
        }

        let mut curves = Vec::with_capacity(pts_rz.len() - 1);
        for w in pts_rz.windows(2) {
            let (r_a, z_a) = w[0];
            let (r_b, z_b) = w[1];
            if (r_b - r_a).hypot(z_b - z_a) > 1e-9 {
                curves.push(sweep::Curve::Line { start: [r_a, 0.0, z_a], end: [r_b, 0.0, z_b] });
            }
        }
        let body = sweep::revolve(&curves, [0.0; 3], [0.0, 0.0, 1.0], TAU, true).map_err(|e| format!("drafted circular polygon revolve: {e}"))?;
        if center.x.abs() > 1e-12 || center.y.abs() > 1e-12 {
            let m = mat_translate(center.x, center.y, 0.0);
            body.transform(&m).map_err(|e| format!("drafted circular polygon translate: {e}"))?;
        }
        return Ok(Some(body));
    }

    // Case 2: Convex straight-edged polygon with uniform or per-edge draft.
    if verts.len() >= 3 && verts.iter().all(|v| v.2.abs() < 1e-9) {
        let n = verts.len();
        let mut pts_ccw: Vec<(f64, f64)> = Vec::with_capacity(n);
        let mut edge_drafts: Vec<f64> = Vec::with_capacity(n);
        if area2 > 0.0 {
            for i in 0..n {
                pts_ccw.push((verts[i].0, verts[i].1));
                edge_drafts.push(drafts_deg[i]);
            }
        } else {
            for i in 0..n {
                let idx = (n - i) % n;
                pts_ccw.push((verts[idx].0, verts[idx].1));
                let orig_edge = (idx + n - 1) % n;
                edge_drafts.push(drafts_deg[orig_edge]);
            }
        }

        let mut edge_planes: Vec<([f64; 2], f64, f64, [f64; 2])> = Vec::with_capacity(n);
        for i in 0..n {
            let p0 = pts_ccw[i];
            let p1 = pts_ccw[(i + 1) % n];
            let p2 = pts_ccw[(i + 2) % n];
            let e0 = [p1.0 - p0.0, p1.1 - p0.1];
            let e1 = [p2.0 - p1.0, p2.1 - p1.1];
            let len0 = e0[0].hypot(e0[1]);
            if len0 < 1e-9 || e0[0] * e1[1] - e0[1] * e1[0] <= 1e-9 {
                return Ok(None);
            }
            let t = [e0[0] / len0, e0[1] / len0];
            let norm = [e0[1] / len0, -e0[0] / len0];
            let d0 = norm[0] * p0.0 + norm[1] * p0.1;
            let slope = edge_drafts[i].to_radians().tan();
            edge_planes.push((norm, d0, slope, t));
        }

        let solve_section = |z: f64| -> Option<Vec<(f64, f64)>> {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let (na, da, sa, _) = edge_planes[(i + n - 1) % n];
                let (nb, db, sb, _) = edge_planes[i];
                let rhs_a = da + sa * z;
                let rhs_b = db + sb * z;
                let det = na[0] * nb[1] - na[1] * nb[0];
                if det.abs() < 1e-10 {
                    return None;
                }
                let vx = (rhs_a * nb[1] - rhs_b * na[1]) / det;
                let vy = (na[0] * rhs_b - nb[0] * rhs_a) / det;
                out.push((vx, vy));
            }
            for i in 0..n {
                let a = out[i];
                let b = out[(i + 1) % n];
                let t = edge_planes[i].3;
                if (b.0 - a.0) * t[0] + (b.1 - a.1) * t[1] <= 1e-5 {
                    return None;
                }
            }
            Some(out)
        };

        let (Some(sec_lo), Some(sec_hi)) = (solve_section(z_lo), solve_section(z_hi)) else {
            return Ok(None);
        };

        let mut xmin = f64::INFINITY;
        let mut xmax = f64::NEG_INFINITY;
        let mut ymin = f64::INFINITY;
        let mut ymax = f64::NEG_INFINITY;
        for &(px, py) in sec_lo.iter().chain(sec_hi.iter()) {
            xmin = xmin.min(px);
            xmax = xmax.max(px);
            ymin = ymin.min(py);
            ymax = ymax.max(py);
        }
        let pad = (xmax - xmin).max(ymax - ymin).max(10.0) * 0.5 + 10.0;

        let mut mid =
            make_box([xmin - pad, ymin - pad, z_lo], [xmax - xmin + 2.0 * pad, ymax - ymin + 2.0 * pad, z_hi - z_lo]).map_err(|e| format!("drafted polygon mid box: {e}"))?;
        for &(norm, d0, slope, _) in &edge_planes {
            let hs = make_halfspace_box([norm[0], norm[1], -slope], d0)?;
            mid = boolean::boolean(mid, hs, BooleanOp::Intersect)
                .map_err(|e| format!("drafted polygon plane clip: {e}"))?
                .ok_or_else(|| "drafted polygon plane clip produced empty solid".to_string())?;
        }

        let reg_lo = polygon_2d(&sec_lo.iter().map(|&(x, y)| (x, y, 0.0)).collect::<Vec<_>>())?;
        let reg_hi = polygon_2d(&sec_hi.iter().map(|&(x, y)| (x, y, 0.0)).collect::<Vec<_>>())?;
        let bot = extrude_regions(&reg_lo, 'z', z_ext_lo, z_lo)?;
        let top = extrude_regions(&reg_hi, 'z', z_hi, z_ext_hi)?;
        let united = boolean::union_all(vec![bot, mid, top]).map_err(|e| format!("drafted polygon union extensions: {e}"))?;
        return Ok(Some(united));
    }

    Ok(None)
}
