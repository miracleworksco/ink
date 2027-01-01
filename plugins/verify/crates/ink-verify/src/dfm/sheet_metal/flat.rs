//! Explicit folded-first design check: unfold every flange into the flat blank with the
//! K-factor bend allowance and check flange length, hole-to-bend distance, reliefs, and overlap.

use super::{SheetMetalDesign, repair_mm};
use crate::dfm::rules::DfmRules;
use crate::dfm::{DfmDiagnostic, DfmReport, DfmSeverity, ProcessKind, diag};
use ink_core::V3;

/// Check a [`SheetMetalDesign`] on its own.
pub fn check_sheet_metal_spec(spec: &SheetMetalDesign, rules: &DfmRules) -> Result<DfmReport, String> {
    let t0 = std::time::Instant::now();
    let diags = check_spec(spec, rules, None)?;
    Ok(DfmReport::from_diagnostics(ProcessKind::SheetMetal, 1, diags, t0.elapsed().as_secs_f64() * 1000.0))
}

type P2 = [f64; 2];

/// Unfolded flange geometry in the flat blank.
struct FlatFlange {
    /// Zone + flat flange quad (CCW).
    region: Vec<P2>,
    /// Flat flange beyond the mold line (CCW): what lies outside the base outline.
    outer: Vec<P2>,
    /// Zone rectangle in edge coordinates: origin, along-edge unit, outward unit, u and v ranges.
    origin: P2,
    e: P2,
    out: P2,
    u: (f64, f64),
    v_zone: (f64, f64),
    ba: f64,
}

pub(in crate::dfm) fn check_spec(spec: &SheetMetalDesign, rules: &DfmRules, min_radius: Option<(f64, String)>) -> Result<Vec<DfmDiagnostic>, String> {
    let t = spec.thickness_mm;
    if !(t.is_finite() && t > 0.0) {
        return Err(format!("sheet spec '{}': thickness_mm must be > 0", spec.name));
    }
    let nb = spec.base.len();
    if nb < 3 {
        return Err(format!("sheet spec '{}': base needs at least 3 vertices", spec.name));
    }
    if let Some(k) = spec.k_factor
        && !(0.0..=1.0).contains(&k)
    {
        return Err(format!("sheet spec '{}': k_factor must be in [0, 1], got {k}", spec.name));
    }
    if let Some(h) = spec.holes.iter().find(|h| !(h.diameter_mm > 0.0)) {
        return Err(format!("sheet spec '{}': hole diameters must be > 0, got {}", spec.name, h.diameter_mm));
    }
    let mut base = spec.base.clone();
    let area = signed_area(&base);
    if !area.is_finite() || area == 0.0 {
        return Err(format!("sheet spec '{}': base must enclose a nonzero area", spec.name));
    }
    if area < 0.0 {
        base.reverse();
    }
    let mut base_pieces = vec![base];
    let name = &spec.name;
    let at = |p: P2| -> V3 { [p[0], p[1], 0.0] };
    let mut out = Vec::new();

    let mut flats: Vec<(usize, FlatFlange)> = Vec::new();
    let mut k_labels: Vec<String> = Vec::new();
    for (fi, f) in spec.flanges.iter().enumerate() {
        if f.edge >= nb {
            return Err(format!("flange '{}': edge {} out of range (base has {nb} edges)", f.name, f.edge));
        }
        if f.angle_deg == 180.0 {
            return Err(format!("flange '{}': a 180° hem has no finite outside mold line. Specify the hem in the flat sheet model instead.", f.name));
        }
        if !(f.angle_deg > 0.0 && f.angle_deg < 180.0 && f.inside_radius_mm >= 0.0 && f.length_mm > 0.0) {
            return Err(format!("flange '{}': need 0 < angle < 180, radius >= 0, length > 0", f.name));
        }
        // The edge in CCW order: map the caller's edge index onto the (possibly reversed) outline.
        let (a, b) = if area < 0.0 { (spec.base[(f.edge + 1) % nb], spec.base[f.edge]) } else { (spec.base[f.edge], spec.base[(f.edge + 1) % nb]) };
        let len_e = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        if len_e <= 0.0 {
            return Err(format!("flange '{}': its base edge has zero length", f.name));
        }
        let e = [(b[0] - a[0]) / len_e, (b[1] - a[1]) / len_e];
        let outward = [e[1], -e[0]];
        let (s0, s1) = if area < 0.0 { (f.end_inset_mm, len_e - f.start_inset_mm) } else { (f.start_inset_mm, len_e - f.end_inset_mm) };
        if s1 <= s0 {
            return Err(format!("flange '{}': insets leave no width", f.name));
        }
        let r = f.inside_radius_mm;
        let limits = rules.bend_limits(Some(&spec.material), t, Some(f.angle_deg));
        let k = spec.k_factor.or(limits.k_factor).unwrap_or(0.4);
        if !(0.0..=1.0).contains(&k) {
            return Err(format!("sheet spec '{}': k_factor must be in [0, 1], got {k}", spec.name));
        }
        let k_label = format!(
            "K = {k} ({})",
            if spec.k_factor.is_some() {
                "design"
            } else if limits.k_factor.is_some() {
                limits.source.as_str()
            } else {
                "assumed 0.4"
            }
        );
        if !k_labels.contains(&k_label) {
            k_labels.push(k_label);
        }
        let theta = f.angle_deg.to_radians();
        // Both outside dimensions run to the intersection of the extended faces.
        // The tooling rule for short flanges caps its angle, but that would lengthen the blank.
        let (ossb, min_len) = super::flange_dimensions(t, r, theta);
        if f.length_mm < ossb {
            return Err(format!(
                "flange '{}': outside length {:.3} mm is shorter than the {ossb:.3} mm bend setback. Increase length_mm or reduce the bend angle or radius.",
                f.name, f.length_mm
            ));
        }
        let ba = theta * (r + k * t);
        let v0 = -ossb;
        let v1 = v0 + ba;
        let tip = v1 + (f.length_mm - ossb);
        let pt = |u: f64, v: f64| -> P2 { [a[0] + u * e[0] + v * outward[0], a[1] + u * e[1] + v * outward[1]] };
        let mid = pt(0.5 * (s0 + s1), 0.0);
        // On a tight return the entire unfolded flange can end before the
        // virtual corner. Only trim the strip spanned by this flange.
        let strip = ccw(vec![pt(s0, 0.0), pt(s1, 0.0), pt(s1, tip), pt(s0, tip)]);
        if tip < 0.0 {
            let mut kept = Vec::new();
            for piece in base_pieces {
                clip_convex(&piece, &strip, Some(&mut kept));
            }
            base_pieces = kept;
        }

        // The shop override only applies to radius, not K-factor or flange length.
        let min_r = min_radius.as_ref().map_or(limits.min_inside_radius_mm, |r| r.0);
        let radius_source = min_radius.as_ref().map_or(limits.source.as_str(), |r| r.1.as_str());
        if r < min_r * (1.0 - 1e-3) {
            out.push(diag(
                DfmSeverity::Error,
                "sheet_bend_radius",
                name,
                format!("min inside bend radius {:.3} mm ({})", min_r, radius_source),
                r,
                min_r,
                "mm",
                at(mid),
                format!("Flange '{}' bends with inside radius {r:.3} mm, under the {:.3} mm minimum for {t} mm {}.", f.name, min_r, spec.material),
                format!("Set flange '{}' inside_radius_mm to at least {:.3}.", f.name, repair_mm(min_r)),
            ));
        }
        // Flange length.
        let vendor = limits.vendor_min_flange_mm.filter(|v| *v > min_len);
        if f.length_mm < min_len || vendor.is_some_and(|v| f.length_mm < v) {
            let hard = f.length_mm < min_len;
            let lim = if hard { min_len } else { vendor.unwrap_or(min_len) };
            out.push(diag(
                if hard { DfmSeverity::Error } else { DfmSeverity::Warning },
                "sheet_short_flange",
                name,
                if !hard {
                    format!("vendor min flange {lim:.3} mm ({})", limits.source)
                } else if f.angle_deg > 90.0 {
                    format!("min flange 3 t + outside setback = {min_len:.3} mm")
                } else {
                    format!("min flange 4 t + R = {min_len:.3} mm")
                },
                f.length_mm,
                lim,
                "mm",
                at(pt(0.5 * (s0 + s1), tip)),
                format!("Flange '{}' is {:.3} mm long (outside), under the {lim:.3} mm minimum for die support.", f.name, f.length_mm),
                format!("Set flange '{}' length_mm to at least {:.3} mm.", f.name, repair_mm(lim)),
            ));
        }
        // Reliefs at inset ends (the base continues past the flange along the bend line).
        let (u_start, u_stop) = if area < 0.0 { (s1, s0) } else { (s0, s1) };
        for (inset, u_end, label) in [(f.start_inset_mm, u_start, "start"), (f.end_inset_mm, u_stop, "end")] {
            if inset <= 1e-9 {
                continue;
            }
            let need_w = t;
            let need_d = t + r;
            let (ok, measured, lim, what) = match f.relief {
                None => (false, 0.0, need_w, "no relief"),
                Some(rl) if rl.width_mm < need_w => (false, rl.width_mm, need_w, "relief too narrow"),
                Some(rl) if rl.depth_mm < need_d => (false, rl.depth_mm, need_d, "relief too shallow"),
                Some(_) => (true, 0.0, 0.0, ""),
            };
            if !ok {
                out.push(diag(
                    DfmSeverity::Error,
                    "sheet_relief_cut",
                    name,
                    format!("bend relief >= t = {need_w:.5} mm wide and >= t + R = {need_d:.5} mm deep past the zone"),
                    measured,
                    lim,
                    "mm",
                    at(pt(u_end, v0)),
                    format!("Flange '{}' stops {inset:.2} mm short of its edge's {label}, so the base tears where the bend ends ({what}).", f.name),
                    format!(
                        r#"Run the flange to the corner or add a slot at the {label}. Measure depth past the bend zone. Set relief to {{"width_mm": {:.3}, "depth_mm": {:.3}}}"#,
                        repair_mm(need_w),
                        repair_mm(need_d)
                    ),
                ));
            }
        }
        flats.push((
            fi,
            FlatFlange {
                region: ccw(vec![pt(s0, v0), pt(s1, v0), pt(s1, tip), pt(s0, tip)]),
                outer: if tip > 0.0 { strip } else { Vec::new() },
                origin: a,
                e,
                out: outward,
                u: (s0, s1),
                v_zone: (v0, v1),
                ba,
            },
        ));
    }

    // Flat-pattern overlaps: flange pieces with each other, and flanges with the base.
    for i in 0..flats.len() {
        for j in (i + 1)..flats.len() {
            let clip = clip_convex(&flats[i].1.region, &flats[j].1.region, None);
            let area = polygon_area(&clip);
            if area > 1e-6 {
                let c = centroid(&clip);
                let (fa, fb) = (&spec.flanges[flats[i].0].name, &spec.flanges[flats[j].0].name);
                out.push(diag(
                    DfmSeverity::Error,
                    "sheet_flat_overlap",
                    name,
                    "flat blank pieces must not overlap",
                    area,
                    0.0,
                    "mm^2",
                    at(c),
                    format!("Unfolded flanges '{fa}' and '{fb}' overlap by {area:.2} mm^2 in the flat blank around ({:.2}, {:.2}): the blank cannot be cut.", c[0], c[1]),
                    format!(
                        "Inset '{fa}' or '{fb}' from the shared corner (start_inset_mm/end_inset_mm) by at least the overlap width plus a {:.3} mm relief, or shorten one flange.",
                        repair_mm(t)
                    ),
                ));
            }
        }
        if flats[i].1.outer.is_empty() {
            continue;
        }
        let mut area = 0.0;
        let mut c = [0.0; 2];
        for piece in &base_pieces {
            let clip = clip_convex(piece, &flats[i].1.outer, None);
            let a = polygon_area(&clip);
            let p = centroid(&clip);
            area += a;
            for k in 0..2 {
                c[k] += a * p[k];
            }
        }
        if area > 1e-6 {
            let c = c.map(|x| x / area);
            let fname = &spec.flanges[flats[i].0].name;
            out.push(diag(
                DfmSeverity::Error,
                "sheet_flat_overlap",
                name,
                "flat blank pieces must not overlap",
                area,
                0.0,
                "mm^2",
                at(c),
                format!("Unfolded flange '{fname}' lies on top of the base outline by {area:.2} mm^2 around ({:.2}, {:.2}).", c[0], c[1]),
                format!("Shorten flange '{fname}' or move it off the concave part of the base outline."),
            ));
        }
    }

    // Holes near bend zones, minimum hole diameter, and hole-to-hole / hole-to-edge webs.
    let laser = super::laser::Laser { t, named: false, temper: false, row: None, osh: false };
    for (hi, h) in spec.holes.iter().enumerate() {
        let rh = 0.5 * h.diameter_mm;
        out.extend(laser.cut(name, at(h.center), h.diameter_mm, true));
        let mut worst: Option<(f64, f64, usize)> = None;
        for (fi, ff) in &flats {
            let rel = [h.center[0] - ff.origin[0], h.center[1] - ff.origin[1]];
            let u = rel[0] * ff.e[0] + rel[1] * ff.e[1];
            let v = rel[0] * ff.out[0] + rel[1] * ff.out[1];
            // Only the slice of the hole abreast of the actual bend
            // stretches. At an inset end this is a chord, not a diameter.
            let du = (ff.u.0 - u).max(u - ff.u.1).max(0.0);
            let Some(reach) = super::hole_reach(rh, du) else { continue };
            let measured = (ff.v_zone.0 - v).max(v - ff.v_zone.1) - reach;
            let limit = 2.5 * t;
            if measured < limit && worst.is_none_or(|w| measured - limit < w.0 - w.1) {
                worst = Some((measured, limit, *fi));
            }
        }
        if let Some((m, lim, fi)) = worst {
            out.push(diag(
                DfmSeverity::Error,
                "sheet_hole_to_bend",
                name,
                format!("hole edge >= 2.5 t = {lim:.3} mm past the bend zone (Ink's sheet-holes-near-bends)"),
                m,
                lim,
                "mm",
                at(h.center),
                format!(
                    "Hole {hi} (diameter {:.2} mm) at ({:.2}, {:.2}) has {m:.3} mm clearance to the bend zone of flange '{}', under {lim:.3} mm{}.",
                    h.diameter_mm,
                    h.center[0],
                    h.center[1],
                    spec.flanges[fi].name,
                    if m < 0.0 { ": it cuts into the bend zone" } else { ": it will distort when bent" }
                ),
                format!("Move hole {hi} at least {:.3} mm perpendicular to the bend toward the nearer flat face, or add a relief slot along the bend line.", repair_mm(lim - m)),
            ));
        }
        // Hole-to-free-edge web width (only along base edges not covered by a flange at this station).
        // Distance to a segment is independent of winding. Keep the caller's edge numbers for the flanges.
        let mut worst_edge_web: Option<(f64, P2)> = None;
        for ei in 0..nb {
            let (a, b) = (spec.base[ei], spec.base[(ei + 1) % nb]);
            let len_e = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len_e <= 1e-12 {
                continue;
            }
            let ex = (b[0] - a[0]) / len_e;
            let ey = (b[1] - a[1]) / len_e;
            let proj = ((h.center[0] - a[0]) * ex + (h.center[1] - a[1]) * ey).clamp(0.0, len_e);
            let covered_by_flange = flats.iter().any(|(fi, ff)| {
                spec.flanges[*fi].edge == ei && {
                    let rel = [h.center[0] - ff.origin[0], h.center[1] - ff.origin[1]];
                    let u = rel[0] * ff.e[0] + rel[1] * ff.e[1];
                    u >= ff.u.0 - 1e-6 && u <= ff.u.1 + 1e-6
                }
            });
            if covered_by_flange {
                continue;
            }
            let closest = [a[0] + proj * ex, a[1] + proj * ey];
            let web = (h.center[0] - closest[0]).hypot(h.center[1] - closest[1]) - rh;
            if web < 2. * t && worst_edge_web.is_none_or(|(prev, _)| web < prev) {
                worst_edge_web = Some((web, closest));
            }
        }
        if let Some((web, edge_pt)) = worst_edge_web {
            out.extend(laser.web(name, at(edge_pt), web.max(0.), false));
        }
    }
    // Hole-to-hole web width.
    for i in 0..spec.holes.len() {
        for j in (i + 1)..spec.holes.len() {
            let (ha, hb) = (spec.holes[i], spec.holes[j]);
            let d = (ha.center[0] - hb.center[0]).hypot(ha.center[1] - hb.center[1]);
            let web = d - 0.5 * (ha.diameter_mm + hb.diameter_mm);
            if web < 2. * t {
                let mid = [0.5 * (ha.center[0] + hb.center[0]), 0.5 * (ha.center[1] + hb.center[1])];
                out.extend(laser.web(name, at(mid), web.max(0.), false));
            }
        }
    }

    // Flat blank summary.
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in base_pieces.iter().flatten().chain(flats.iter().flat_map(|f| f.1.region.iter())) {
        for a in 0..2 {
            lo[a] = lo[a].min(p[a]);
            hi[a] = hi[a].max(p[a]);
        }
    }
    let bas: Vec<String> = flats.iter().map(|(fi, f)| format!("{} {:.3}", spec.flanges[*fi].name, f.ba)).collect();
    let k_rule = if k_labels.is_empty() {
        let k = spec.k_factor.unwrap_or(0.4);
        format!("K = {k} ({})", if spec.k_factor.is_some() { "design" } else { "assumed 0.4" })
    } else {
        k_labels.join(", ")
    };
    out.push(diag(
        DfmSeverity::Info,
        "sheet_flat_pattern",
        name,
        k_rule,
        (hi[0] - lo[0]) * (hi[1] - lo[1]),
        0.0,
        "mm^2",
        [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), 0.0],
        format!("Flat blank is {:.2} x {:.2} mm; bend allowances (mm): {}.", hi[0] - lo[0], hi[1] - lo[1], if bas.is_empty() { "none".to_string() } else { bas.join(", ") }),
        "None needed.",
    ));
    Ok(out)
}

fn signed_area(p: &[P2]) -> f64 {
    let n = p.len();
    0.5 * (0..n)
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
}

pub(super) fn ccw(mut p: Vec<P2>) -> Vec<P2> {
    if signed_area(&p) < 0.0 {
        p.reverse();
    }
    p
}

pub(super) fn polygon_area(p: &[P2]) -> f64 {
    if p.len() < 3 { 0.0 } else { signed_area(p).abs() }
}

pub(super) fn centroid(p: &[P2]) -> P2 {
    let a = signed_area(p);
    if a.abs() < 1e-12 {
        let n = p.len().max(1) as f64;
        return [p.iter().map(|q| q[0]).sum::<f64>() / n, p.iter().map(|q| q[1]).sum::<f64>() / n];
    }
    let n = p.len();
    let (mut cx, mut cy) = (0.0, 0.0);
    for i in 0..n {
        let (q, r) = (p[i], p[(i + 1) % n]);
        let w = q[0] * r[1] - r[0] * q[1];
        cx += (q[0] + r[0]) * w;
        cy += (q[1] + r[1]) * w;
    }
    [cx / (6.0 * a), cy / (6.0 * a)]
}

/// Sutherland–Hodgman: clip any `subject` polygon by a convex counter-clockwise `clip` polygon.
/// When subtracting a strip, save the disjoint pieces outside each successive half-plane.
pub(super) fn clip_convex(subject: &[P2], clip: &[P2], mut outside: Option<&mut Vec<Vec<P2>>>) -> Vec<P2> {
    let mut poly = subject.to_vec();
    let n = clip.len();
    for i in 0..n {
        if poly.is_empty() {
            break;
        }
        let (a, b) = (clip[i], clip[(i + 1) % n]);
        let side = |p: P2| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        let input = std::mem::take(&mut poly);
        let mut offcut = Vec::new();
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                poly.push(p);
            } else if outside.is_some() {
                offcut.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let s = sp / (sp - sq);
                let cut = [p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1])];
                poly.push(cut);
                if outside.is_some() {
                    offcut.push(cut);
                }
            }
        }
        if let Some(out) = &mut outside
            && polygon_area(&offcut) > 0.0
        {
            out.push(offcut);
        }
    }
    poly
}
