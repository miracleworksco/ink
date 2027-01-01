//! Automatic mounting-frame extraction and verification from SolidCore B-rep geometry.
//!
//! Mounting frames:
//! - `bore-N` (+ `bore-N-far` for through-holes)
//! - `bolt-circle-N` (>= 3 co-planar equal-diameter bores on a circle)
//! - `shaft-N-base` / `shaft-N-tip`
//! - `pad-N`

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::math::{add3, cross3, dot3, norm3, round5, round6, scale3, sub3};
use crate::step_io::{CylinderFeature, LoadedStep, PlaneFeature};

#[derive(Clone, Debug, Default, Serialize)]
pub struct MountingFrame {
    pub name: String,
    pub kind: String,
    pub solid_idx: usize,
    pub origin_mm: [f64; 3],
    pub z_axis: [f64; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diameter_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pcd_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bolt_diameter_mm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area_mm2: Option<f64>,
    pub ink_at: String,
}

impl MountingFrame {
    fn base(name: String, kind: &str, solid_idx: usize, origin: [f64; 3], z_dir: [f64; 3], round_z: bool) -> Self {
        Self {
            name,
            kind: kind.into(),
            solid_idx,
            origin_mm: origin.map(round5),
            z_axis: if round_z { z_dir.map(round6) } else { z_dir },
            ink_at: format_at_expr(origin, z_dir),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MountingFrameBundle {
    pub count: usize,
    pub frames: Vec<MountingFrame>,
    pub by_solid: BTreeMap<String, Vec<MountingFrame>>,
}

fn fmt_num(v: f64) -> String {
    if v.abs() < 1e-7 {
        return "0".into();
    }
    let s = format!("{v:.5}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" { "0".into() } else { trimmed.to_string() }
}

pub fn format_at_expr(origin: [f64; 3], z_dir: [f64; 3]) -> String {
    let mag = norm3(z_dir);
    let n = if mag < 1e-12 { [0.0, 0.0, 1.0] } else { [z_dir[0] / mag, z_dir[1] / mag, z_dir[2] / mag] };
    let mut steps = Vec::new();
    let eps = 1e-9;
    if n[2] > 1.0 - eps {
        // already +Z
    } else if n[2] < -1.0 + eps {
        steps.push("(rot-x 180)".into());
    } else if n[0] > 1.0 - eps {
        steps.push("(rot-y 90)".into());
    } else if n[0] < -1.0 + eps {
        steps.push("(rot-y -90)".into());
    } else if n[1] > 1.0 - eps {
        steps.push("(rot-x -90)".into());
    } else if n[1] < -1.0 + eps {
        steps.push("(rot-x 90)".into());
    } else {
        let ax = [-n[1], n[0], 0.0];
        let sin_a = ax[0].hypot(ax[1]);
        let inv = 1.0 / sin_a.max(1e-15);
        let deg = sin_a.atan2(n[2]).to_degrees();
        steps.push(format!("(rot {} {} {} {})", fmt_num(ax[0] * inv), fmt_num(ax[1] * inv), fmt_num(0.0), fmt_num(deg)));
    }

    if origin.iter().any(|&v| v.abs() > 1e-6) {
        steps.push(format!("(move {} {} {})", fmt_num(origin[0]), fmt_num(origin[1]), fmt_num(origin[2])));
    }

    if steps.is_empty() { "(at)".into() } else { format!("(at {})", steps.join(" ")) }
}

fn find_aligned_plane(end_pt: [f64; 3], expected_n: [f64; 3], planes: &[PlaneFeature], tol: f64) -> Option<(usize, &PlaneFeature)> {
    let btol = (tol * 4.0).max(1.0);
    let mut best: Option<(usize, &PlaneFeature)> = None;
    let mut best_area = -1.0;
    for (idx, pl) in planes.iter().enumerate() {
        if dot3(pl.normal, expected_n) < 1.0 - 1e-4 {
            continue;
        }
        let dist = (dot3(end_pt, pl.normal) - pl.offset_mm).abs();
        let in_bounds = (0..3).all(|k| end_pt[k] >= pl.bounds_min_mm[k] - btol && end_pt[k] <= pl.bounds_max_mm[k] + btol);
        if dist <= tol && in_bounds && pl.area_mm2 > best_area {
            best_area = pl.area_mm2;
            best = Some((idx, pl));
        }
    }
    best
}

fn canonical_axis_sign(axis: [f64; 3]) -> f64 {
    for idx in [2, 1, 0] {
        if axis[idx].abs() > 1e-6 {
            return if axis[idx] > 0.0 { 1.0 } else { -1.0 };
        }
    }
    1.0
}

fn sorted_full_cyls<'a>(cyls: &[&'a CylinderFeature], kind: &str) -> Vec<&'a CylinderFeature> {
    let mut out: Vec<&CylinderFeature> = cyls.iter().copied().filter(|c| c.kind == kind && c.angular_span_deg >= 340.0).collect();
    out.sort_by(|a, b| {
        (-a.diameter_mm)
            .total_cmp(&(-b.diameter_mm))
            .then_with(|| a.center_mm[0].total_cmp(&b.center_mm[0]))
            .then_with(|| a.center_mm[1].total_cmp(&b.center_mm[1]))
            .then_with(|| a.center_mm[2].total_cmp(&b.center_mm[2]))
    });
    out
}

fn cyl_endpoints(c: &CylinderFeature) -> ([f64; 3], [f64; 3]) {
    (add3(c.axis_origin_mm, scale3(c.axis, c.axial_span_mm[0])), add3(c.axis_origin_mm, scale3(c.axis, c.axial_span_mm[1])))
}

pub fn extract_mounting_frames(step: &LoadedStep) -> MountingFrameBundle {
    let mut all = Vec::new();
    let mut by_solid = BTreeMap::new();
    for s_idx in 0..step.solid_summaries.len() {
        let cyls: Vec<&CylinderFeature> = step.features.cylinders.iter().filter(|c| c.solid_idx == s_idx).collect();
        let pls: Vec<PlaneFeature> = step.features.planes.iter().filter(|p| p.solid_idx == s_idx).cloned().collect();
        let sf = extract_solid_frames(s_idx, &cyls, &pls, 6);
        all.extend(sf.clone());
        by_solid.insert(s_idx.to_string(), sf);
    }
    MountingFrameBundle { count: all.len(), frames: all, by_solid }
}

fn extract_solid_frames(solid_idx: usize, cyls: &[&CylinderFeature], planes: &[PlaneFeature], max_pads: usize) -> Vec<MountingFrame> {
    let mut frames = Vec::new();
    let mut plane_bore_hits: HashMap<usize, Vec<[f64; 3]>> = HashMap::new();

    // 1. Full cylindrical bores
    let bores = sorted_full_cyls(cyls, "bore");
    let mut bore_records: Vec<MountingFrame> = Vec::new();
    for (bi, c) in bores.iter().enumerate() {
        let ax = c.axis;
        let (p0, p1) = cyl_endpoints(c);
        let pl0 = find_aligned_plane(p0, scale3(ax, -1.0), planes, 0.05);
        let pl1 = find_aligned_plane(p1, ax, planes, 0.05);

        let mut ends: Vec<([f64; 3], [f64; 3], usize, f64)> = Vec::new();
        if let Some((pi, pl)) = pl0 {
            ends.push((p0, pl.normal, pi, pl.area_mm2));
        }
        if let Some((pi, pl)) = pl1 {
            ends.push((p1, pl.normal, pi, pl.area_mm2));
        }

        let (prim_pt, prim_n, far_end, is_through) = if ends.is_empty() {
            if canonical_axis_sign(ax) > 0.0 { (p1, ax, None, false) } else { (p0, scale3(ax, -1.0), None, false) }
        } else if ends.len() == 1 {
            let (pt, n, pi, _) = ends[0];
            plane_bore_hits.entry(pi).or_default().push(pt);
            (pt, n, None, false)
        } else {
            ends.sort_by(|a, b| (-a.3).total_cmp(&(-b.3)).then_with(|| (-a.0[2]).total_cmp(&(-b.0[2]))).then_with(|| (-a.1[2]).total_cmp(&(-b.1[2]))));
            let ((pt_a, n_a, pi_a, _), (pt_b, n_b, pi_b, _)) = (ends[0], ends[1]);
            plane_bore_hits.entry(pi_a).or_default().push(pt_a);
            plane_bore_hits.entry(pi_b).or_default().push(pt_b);
            (pt_a, n_a, Some((pt_b, n_b)), true)
        };

        let mut rec = MountingFrame::base(format!("bore-{bi}"), "bore", solid_idx, prim_pt, prim_n, true);
        rec.diameter_mm = Some(c.diameter_mm);
        rec.radius_mm = Some(c.radius_mm);
        rec.depth_mm = Some(c.length_mm);
        rec.through = Some(is_through);
        rec.seated = Some(!ends.is_empty());
        frames.push(rec.clone());
        bore_records.push(rec);

        if let Some((fpt, fnrm)) = far_end {
            let mut far = MountingFrame::base(format!("bore-{bi}-far"), "bore-far", solid_idx, fpt, fnrm, true);
            far.diameter_mm = Some(c.diameter_mm);
            far.radius_mm = Some(c.radius_mm);
            far.depth_mm = Some(c.length_mm);
            far.through = Some(true);
            far.seated = Some(true);
            frames.push(far);
        }
    }

    // 2. Bolt-circle patterns (>= 3 co-planar equal-diameter bores at equal radius)
    let mut bc_groups: BTreeMap<(i64, i64, i64, i64, i64), Vec<&MountingFrame>> = BTreeMap::new();
    for br in &bore_records {
        let off = dot3(br.origin_mm, br.z_axis);
        let key = (
            (br.diameter_mm.unwrap_or(0.0) * 100.0).round() as i64,
            (br.z_axis[0] * 1000.0).round() as i64,
            (br.z_axis[1] * 1000.0).round() as i64,
            (br.z_axis[2] * 1000.0).round() as i64,
            (off * 100.0).round() as i64,
        );
        bc_groups.entry(key).or_default().push(br);
    }
    let mut bc_idx = 0usize;
    for (_, grp) in bc_groups {
        if grp.len() < 3 {
            continue;
        }
        let n = grp.len() as f64;
        let center =
            [grp.iter().map(|b| b.origin_mm[0]).sum::<f64>() / n, grp.iter().map(|b| b.origin_mm[1]).sum::<f64>() / n, grp.iter().map(|b| b.origin_mm[2]).sum::<f64>() / n];
        let radii: Vec<f64> = grp.iter().map(|b| norm3(sub3(b.origin_mm, center))).collect();
        let r_mean = radii.iter().sum::<f64>() / n;
        let max_dev = radii.iter().map(|r| (r - r_mean).abs()).fold(0.0, f64::max);
        if r_mean > 0.5 && max_dev <= 0.05 {
            let mut f = MountingFrame::base(format!("bolt-circle-{bc_idx}"), "bolt-circle", solid_idx, center, grp[0].z_axis, false);
            f.count = Some(grp.len());
            f.pcd_mm = Some(round5(2.0 * r_mean));
            f.bolt_diameter_mm = grp[0].diameter_mm;
            frames.push(f);
            bc_idx += 1;
        }
    }

    // 3. Cylindrical bosses / shafts
    for (si, c) in sorted_full_cyls(cyls, "boss").iter().enumerate() {
        let ax = c.axis;
        let (p0, p1) = cyl_endpoints(c);
        let (base_pt, tip_pt, out_dir) = if canonical_axis_sign(ax) > 0.0 { (p0, p1, ax) } else { (p1, p0, scale3(ax, -1.0)) };
        for (suffix, kind, pt) in [("base", "shaft-base", base_pt), ("tip", "shaft-tip", tip_pt)] {
            let mut f = MountingFrame::base(format!("shaft-{si}-{suffix}"), kind, solid_idx, pt, out_dir, true);
            f.diameter_mm = Some(c.diameter_mm);
            f.radius_mm = Some(c.radius_mm);
            f.depth_mm = Some(c.length_mm);
            frames.push(f);
        }
    }

    // 4. Exterior mounting pads
    let mut ranked_planes: Vec<(usize, &PlaneFeature)> = planes.iter().enumerate().filter(|(_, p)| p.area_mm2 >= 1.0).collect();
    ranked_planes.sort_by(|(ia, a), (ib, b)| {
        let ha = plane_bore_hits.get(ia).map_or(0, Vec::len);
        let hb = plane_bore_hits.get(ib).map_or(0, Vec::len);
        hb.cmp(&ha).then_with(|| (-a.area_mm2).total_cmp(&(-b.area_mm2)))
    });
    for (pi_out, (pi, pl)) in ranked_planes.into_iter().take(max_pads).enumerate() {
        let origin = if let Some(hits) = plane_bore_hits.get(&pi).filter(|h| h.len() >= 2) {
            let n = hits.len() as f64;
            [hits.iter().map(|p| p[0]).sum::<f64>() / n, hits.iter().map(|p| p[1]).sum::<f64>() / n, hits.iter().map(|p| p[2]).sum::<f64>() / n]
        } else {
            pl.centroid_mm
        };
        let mut f = MountingFrame::base(format!("pad-{pi_out}"), "pad", solid_idx, origin, pl.normal, false);
        f.area_mm2 = Some(pl.area_mm2);
        frames.push(f);
    }

    frames
}

/// Inject `(frame ...)` definitions inside the last top-level `(body ...)` form cleanly
/// (ignoring string literals and `;` comments).
pub fn inject_frames_into_body(ink_src: &str, frames: &[MountingFrame]) -> String {
    if frames.is_empty() {
        return ink_src.to_string();
    }
    let bytes = ink_src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut last_body_close: Option<usize> = None;
    let mut in_body_top = false;

    while i < n {
        let c = bytes[i];
        if c == b';' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'"' {
            i += 1;
            while i < n && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' && i + 1 < n { 2 } else { 1 };
            }
            i = (i + 1).min(n);
            continue;
        }
        if c == b'(' {
            if depth == 0 {
                let mut j = i + 1;
                while j < n && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let start = j;
                while j < n && !bytes[j].is_ascii_whitespace() && bytes[j] != b'(' && bytes[j] != b')' {
                    j += 1;
                }
                in_body_top = &ink_src[start..j] == "body";
            }
            depth += 1;
        } else if c == b')' && depth > 0 {
            depth -= 1;
            if depth == 0 && in_body_top {
                last_body_close = Some(i);
                in_body_top = false;
            }
        }
        i += 1;
    }

    let Some(close_idx) = last_body_close else {
        return ink_src.to_string();
    };
    let mut clauses = String::new();
    for f in frames {
        clauses.push_str(&format!("\n  (frame {} {})", f.name, f.ink_at));
    }
    let mut out = String::with_capacity(ink_src.len() + clauses.len());
    out.push_str(&ink_src[..close_idx]);
    out.push_str(&clauses);
    out.push_str(&ink_src[close_idx..]);
    out
}

pub fn build_assembly_ink(header: &str, parts: &[(usize, String, Vec<MountingFrame>)], asm_name: &str) -> String {
    let mut out = String::new();
    out.push_str(header);
    out.push_str("(import \"std\")\n");
    for (s_idx, fname, _) in parts {
        out.push_str(&format!("(import \"{fname}\" as p{s_idx})\n"));
    }
    out.push_str(&format!("(assembly {asm_name}\n"));
    for (s_idx, _, _) in parts {
        out.push_str(&format!("  (instance solid_{s_idx} p{s_idx}.part (at))\n"));
    }
    for (s_idx, _, frames) in parts {
        for f in frames {
            if matches!(f.kind.as_str(), "bore" | "bolt-circle" | "shaft-tip") {
                out.push_str(&format!("  (frame solid_{s_idx}-{} (frame-of solid_{s_idx} {}))\n", f.name, f.name));
            }
        }
    }
    out.push_str(")\n");
    out
}

pub(crate) const PLANE_PROBES: usize = 11;
const ARM: f64 = 20.0;

// At a repeat cell wall the field can jump across zero. Its gradient then
// describes a face *inside* one cell, not the boundary of the material.
// Bracket the transition at the centre and at ±ARM along both tangents.
pub(crate) fn plane_probes(point: [f64; 3], normal: [f64; 3], tol_mm: f64) -> [[f64; 3]; PLANE_PROBES] {
    let d = tol_mm.min(0.001);
    let offset = scale3(normal, d);
    let up = if normal[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] };
    let u = scale3(normalize_v(cross3(up, normal)), ARM * d);
    let v = cross3(normal, u);
    let mut probes = [point; PLANE_PROBES];
    for (pair, p) in probes[1..].as_chunks_mut::<2>().0.iter_mut().zip([point, add3(point, u), sub3(point, u), add3(point, v), sub3(point, v)]) {
        pair.copy_from_slice(&[sub3(p, offset), add3(p, offset)]);
    }
    probes
}

/// Distance and angle (degrees) at a planar interface or mounting pad.
pub(crate) fn plane_error(normal: [f64; 3], grads: &[[f64; 3]], values: &[f64], tol_mm: f64) -> (f64, f64) {
    let d = tol_mm.min(0.001);
    // Only a jump: a unit-distance field cannot change by more than 2d.
    // Require material on the inward side and air on the outward side at
    // all five stations. Opposite stations bound each slope by 1/ARM.
    if values[0].abs() > d && values[1..PLANE_PROBES].as_chunks::<2>().0.iter().all(|p| p[0] < 0.0 && p[1] > 0.0 && p[1] - p[0] > 2.0 * d) {
        return (d, (std::f64::consts::SQRT_2 / ARM).atan().to_degrees());
    }
    let angle = plane_cosine(normal, grads, values).acos().to_degrees();
    (values[0].abs(), if angle > 5.0 { crossed_angle(values, d).map_or(angle, |a| a.min(angle)) } else { angle })
}

/// The angle of the surface itself, by where it crosses between the inward and the outward probe
/// at each of the five stations. Where one piece ends flush with the face another has there, a
/// gradient is the mean of the two pieces' and no normal of either; the surface goes straight
/// through. `None` where it does not cross at a station, inward to outward, at a distance's own
/// rate: then the gradient stands.
fn crossed_angle(values: &[f64], d: f64) -> Option<f64> {
    let mut at = [0.0; 5];
    for (h, p) in at.iter_mut().zip(values[1..PLANE_PROBES].as_chunks::<2>().0) {
        if !(p[0] < 0.0 && p[1] > 0.0 && (p[1] - p[0] - 2.0 * d).abs() < 0.02 * d) {
            return None;
        }
        *h = -d * (p[0] + p[1]) / (p[1] - p[0]);
    }
    // The steepest way between the middle and any arm; opposite arms alone would pass a ridge.
    let steep = at[1..].iter().map(|h| (h - at[0]).abs()).fold(0.0, f64::max) * std::f64::consts::SQRT_2;
    Some((steep / (ARM * d)).atan().to_degrees())
}

// Use the surface gradient whenever it exists. Otherwise require a crossing
// in the correct direction and hold *both* nearby gradients to the angle limit.
pub(crate) fn plane_cosine(normal: [f64; 3], grads: &[[f64; 3]], values: &[f64]) -> f64 {
    let cosine = |i: usize| dot3(normal, grads[i]).clamp(-1.0, 1.0);
    if grads[0] == [0.0; 3] && values[1] < 0.0 && values[2] > 0.0 { cosine(1).min(cosine(2)) } else { cosine(0) }
}

/// Prepared mounting-frame surface probes ready to be batched into a single `ink_eval` call.
#[derive(Clone)]
pub struct FrameProbePlan {
    pub probes: Vec<[f64; 3]>,
    // (frame_name, kind, slice_start, slice_end, expected_normal)
    slices: Vec<(String, String, usize, usize, Option<[f64; 3]>)>,
}

impl FrameProbePlan {
    /// Return a copy of this probe plan rigidly mapped by row-vector transform `m`.
    pub fn transformed(&self, m: &crate::brep_ops::Mat4) -> Self {
        Self {
            probes: self.probes.iter().map(|&p| crate::brep_ops::apply_point(m, p)).collect(),
            slices: self.slices.iter().map(|(name, kind, a, b, en)| (name.clone(), kind.clone(), *a, *b, en.map(|n| normalize_v(crate::brep_ops::apply_dir(m, n))))).collect(),
        }
    }
}

/// Collect all mounting-frame surface probes without spawning an `ink` subprocess.
pub fn collect_mounting_frame_probes(step: &LoadedStep, tol_mm: f64) -> FrameProbePlan {
    let bundle = extract_mounting_frames(step);
    let mut probes: Vec<[f64; 3]> = Vec::new();
    let mut slices: Vec<(String, String, usize, usize, Option<[f64; 3]>)> = Vec::new();

    for f in &bundle.frames {
        let start = probes.len();
        let mut expect_n: Option<[f64; 3]> = None;
        match f.kind.as_str() {
            "bore" | "bore-far" | "shaft-base" | "shaft-tip" => {
                if let Some(r) = f.radius_mm {
                    probes.extend(cylinder_wall_probes(step, f, r));
                }
            }
            "pad" => {
                expect_n = Some(f.z_axis);
                let plane_off = dot3(f.origin_mm, f.z_axis);
                // Probe each coplanar face of the pad at its deepest interior point (clear of
                // boundary rims and pocket seams, matching the planar interface check).
                let mut face_cands: Vec<(f64, [f64; 3])> = Vec::new();
                for fm in &step.face_meshes {
                    if fm.solid_idx != f.solid_idx || fm.stype != "plane" || fm.tris.is_empty() {
                        continue;
                    }
                    let Some((tri0, nrm0)) = fm.tris.first().zip(fm.normals.first()) else {
                        continue;
                    };
                    let c0 = [(tri0[0][0] + tri0[1][0] + tri0[2][0]) / 3.0, (tri0[0][1] + tri0[1][1] + tri0[2][1]) / 3.0, (tri0[0][2] + tri0[1][2] + tri0[2][2]) / 3.0];
                    // Opposite channel walls can share a plane but face away from each other.
                    if dot3(*nrm0, f.z_axis) > 0.999 && (dot3(c0, f.z_axis) - plane_off).abs() <= 0.05 && fm.area_mm2 > 1e-8 {
                        if let Some(p) = crate::step_io::deepest_point(&fm.tris, crate::verify::readback_chord(tol_mm)) {
                            face_cands.push((fm.area_mm2, p));
                        }
                    }
                }
                face_cands.sort_by(|a, b| b.0.total_cmp(&a.0));
                if face_cands.is_empty() {
                    face_cands.push((0.0, f.origin_mm));
                }
                for (_, c) in face_cands.into_iter().take(6) {
                    probes.extend(plane_probes(c, f.z_axis, tol_mm));
                }
            }
            _ => {}
        }
        let end = probes.len();
        if end > start {
            slices.push((f.name.clone(), f.kind.clone(), start, end, expect_n));
        }
    }

    FrameProbePlan { probes, slices }
}

/// A cylinder's wall as read from the STEP's own tessellation: an axis through `start`,
/// running `len` along unit `depth`, radius `r`, on solid `solid_idx`, read around `u`, `v`.
pub(crate) struct CylWall {
    pub solid_idx: usize,
    pub start: [f64; 3],
    pub depth: [f64; 3],
    pub len: f64,
    pub r: f64,
    /// A bore's outward normal faces its axis; a shaft's faces away.
    pub bore: bool,
    pub u: [f64; 3],
    pub v: [f64; 3],
}

impl CylWall {
    /// Where the STEP has this wall, as (foot on the axis, unit radial direction) per azimuth
    /// sector (`sectors` of them, the k-th centred on `cos(k·2π/sectors) u + sin(..) v`) and
    /// axial band (`bands` equal parts of `len`), bucket `sector + band * sectors`.
    ///
    /// Each comes from the largest triangle of the cylinder's faces in that bucket (same solid,
    /// every vertex at radius `r` within the span, outward normal facing the bore's axis or
    /// away from the shaft's), its centroid pushed out onto the exact cylinder (a chord's
    /// centroid sits up to `r (1 - cos(dθ/2))` inside it). So the wall is read on every side
    /// and along its length, but never in a clamp slit or a cross-hole, nor past the floor of
    /// a shallow recess, where the B-rep has no wall. `None` where the STEP has none.
    pub fn stations(&self, step: &LoadedStep, sectors: usize, bands: usize) -> Vec<Option<([f64; 3], [f64; 3])>> {
        const R_TOL: f64 = 1e-3;
        let facing = if self.bore { -1.0 } else { 1.0 };
        let polar = |p: [f64; 3]| {
            let d = sub3(p, self.start);
            let t = dot3(d, self.depth);
            let rad = sub3(d, scale3(self.depth, t));
            (t, norm3(rad), rad)
        };
        let mut best: Vec<Option<(f64, [f64; 3], [f64; 3])>> = vec![None; sectors * bands];
        for fm in &step.face_meshes {
            if fm.solid_idx != self.solid_idx || fm.stype != "cylinder" {
                continue;
            }
            for (tri, nrm) in fm.tris.iter().zip(&fm.normals) {
                let on_wall = tri.iter().all(|&p| {
                    let (t, rho, _) = polar(p);
                    (rho - self.r).abs() <= R_TOL && t >= -R_TOL && t <= self.len + R_TOL
                });
                if !on_wall {
                    continue;
                }
                let (t, rho, rad) = polar(scale3(add3(add3(tri[0], tri[1]), tri[2]), 1.0 / 3.0));
                let area = 0.5 * norm3(cross3(sub3(tri[1], tri[0]), sub3(tri[2], tri[0])));
                if rho < 1e-9 || area <= 1e-12 {
                    continue;
                }
                let rdir = scale3(rad, 1.0 / rho);
                if facing * dot3(*nrm, rdir) < 0.5 {
                    continue;
                }
                let turns = dot3(rdir, self.v).atan2(dot3(rdir, self.u)) / std::f64::consts::TAU;
                let sector = ((turns * sectors as f64).round() as i64).rem_euclid(sectors as i64) as usize;
                let band = ((t / self.len * bands as f64) as usize).min(bands - 1);
                let slot = &mut best[sector + band * sectors];
                if slot.is_none_or(|(a, _, _)| area > a) {
                    *slot = Some((area, add3(self.start, scale3(self.depth, t)), rdir));
                }
            }
        }
        best.into_iter().map(|b| b.map(|(_, foot, dir)| (foot, dir))).collect()
    }

    /// The unit radial direction at the centre of `sector` of `sectors`.
    pub fn sector_dir(&self, sector: usize, sectors: usize) -> [f64; 3] {
        let a = std::f64::consts::TAU * sector as f64 / sectors as f64;
        add3(scale3(self.u, a.cos()), scale3(self.v, a.sin()))
    }
}

/// Points on a bore's or shaft's own STEP wall ([`CylWall::stations`]): one per 8 azimuth
/// sectors and 2 axial halves where the STEP has wall. A STEP without a mesh of it falls
/// back to 8 points at a quarter and half of its depth.
fn cylinder_wall_probes(step: &LoadedStep, f: &MountingFrame, r: f64) -> Vec<[f64; 3]> {
    let z = normalize_v(f.z_axis);
    let up = if z[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let u = normalize_v(cross3(up, z));
    // Depth runs from the frame origin along +z for a shaft base, along -z otherwise.
    let depth = if f.kind == "shaft-base" { z } else { scale3(z, -1.0) };
    let wall = CylWall {
        solid_idx: f.solid_idx,
        start: f.origin_mm,
        depth,
        len: f.depth_mm.filter(|d| *d > 0.0).unwrap_or(1.0),
        r,
        bore: !f.kind.starts_with("shaft"),
        u,
        v: normalize_v(cross3(z, u)),
    };
    let probes: Vec<[f64; 3]> = wall.stations(step, 8, 2).into_iter().flatten().map(|(foot, dir)| add3(foot, scale3(dir, r))).collect();
    if !probes.is_empty() {
        return probes;
    }
    let mut grid = Vec::with_capacity(8);
    for frac in [0.25_f64, 0.5] {
        let c = add3(f.origin_mm, scale3(depth, frac * wall.len));
        for k in 0..4 {
            grid.push(add3(c, scale3(wall.sector_dir(k, 4), r)));
        }
    }
    grid
}

/// Score mounting-frame probes against pre-evaluated `signed_dists` and `unit_grads` slices.
pub fn score_mounting_frame_probes(plan: &FrameProbePlan, signed_dists: &[f64], unit_grads: &[[f64; 3]], tol_mm: f64) -> serde_json::Value {
    if plan.probes.is_empty() {
        return serde_json::json!({
            "checked": 0,
            "all_passed": true,
            "frames": []
        });
    }
    let mut all_passed = true;
    let mut results = Vec::with_capacity(plan.slices.len());
    for (name, kind, a, b, expect_n) in &plan.slices {
        let mut err = 0.0f64;
        let mut max_ang = 0.0f64;
        for idx in (*a..*b).step_by(if expect_n.is_some() { PLANE_PROBES } else { 1 }) {
            if let Some(en) = expect_n {
                let (distance, angle) = plane_error(*en, &unit_grads[idx..], &signed_dists[idx..], tol_mm);
                err = err.max(distance);
                max_ang = max_ang.max(angle);
            } else {
                err = err.max(signed_dists[idx].abs());
            }
        }
        let ok = err <= tol_mm && (expect_n.is_none() || max_ang <= 5.0);
        if !ok {
            all_passed = false;
        }
        let mut entry = serde_json::json!({
            "name": name,
            "kind": kind,
            "surface_err_mm": round5(err),
            "passed": ok
        });
        if expect_n.is_some() {
            entry["max_normal_angle_deg"] = serde_json::json!((max_ang * 1000.0).round() / 1000.0);
        }
        results.push(entry);
    }
    serde_json::json!({
        "checked": results.len(),
        "all_passed": all_passed,
        "frames": results
    })
}

fn normalize_v(a: [f64; 3]) -> [f64; 3] {
    let n = norm3(a);
    if n > 1e-15 { [a[0] / n, a[1] / n, a[2] / n] } else { [1.0, 0.0, 0.0] }
}

#[test]
fn an_undefined_plane_normal_needs_a_crossing_and_two_matching_normals() {
    let x = [1.0, 0.0, 0.0];
    let y = [0.0, 1.0, 0.0];
    let zero = [0.0; 3];
    let crossing = [0.0, -0.001, 0.001];
    assert_eq!(plane_cosine(x, &[zero, x, x], &crossing), 1.0);
    assert_eq!(plane_cosine(x, &[zero, x, y], &crossing), 0.0);
    assert_eq!(plane_cosine(x, &[zero, y, x], &crossing), 0.0);
    assert_eq!(plane_cosine(x, &[y, x, x], &crossing), 0.0);
    assert_eq!(plane_cosine(x, &[zero, x, x], &[0.0, 0.001, 0.001]), 0.0);

    // A block ends flush in the middle of the face: the gradient there is the mean of its two
    // faces' and the wall's, and the surface is flat. Creased or tilted, it is not: past
    // atan(1/ARM) an arm's probes no longer straddle the surface, and the gradient stands.
    let n = [1., 0., 0.];
    let probes = plane_probes([0.; 3], n, 0.05);
    let tied = [normalize_v([0.75, 0., 0.25]); PLANE_PROBES];
    let read = |f: &dyn Fn([f64; 3]) -> f64| plane_error(n, &tied, &probes.map(f), 0.05).1;
    assert!(read(&|p| p[0]) < 1e-6);
    assert!(read(&|p| p[0] + 0.2 * p[2].abs()) > 5.0);
    let flat_slope = |deg: f64| read(&move |p: [f64; 3]| p[0] + deg.to_radians().tan() * p[2]);
    assert!(flat_slope(2.0) < 5.0 && flat_slope(8.0) > 5.0);
}

#[test]
fn a_jump_plane_needs_an_outward_crossing_across_both_tangents() {
    let n = [1., 0., 0.];
    let probes = plane_probes([0.; 3], n, 0.05);
    let check = |field: fn([f64; 3]) -> f64| {
        let (d, angle) = plane_error(n, &[[0., 1., 0.]; PLANE_PROBES], &probes.map(field), 0.05);
        d <= 0.05 && angle <= 5.0
    };
    assert!(check(|p| p[0].signum()));
    assert!(!check(|p| -p[0].signum()));
    assert!(!check(|p| (p[0] + 0.1 * p[1]).signum()));
    assert!(!check(|p| (p[0] + 0.1 * p[2]).signum()));
    assert!(!check(|p| (p[0] - 0.1).signum()));
}
