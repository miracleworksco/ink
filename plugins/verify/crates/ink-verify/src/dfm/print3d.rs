//! `3d-print`: minimum wall, small holes, bores broken out through a side, unsupported overhangs and bridges, floating islands,
//! trapped hollow cavities, thin or slender pins, bed contact, and heat-set insert bosses.

use super::bore::printed_breakouts;
use super::geom::{PartField, Sample, axpy, basis, cluster, cluster_radius, cross, dist, dot, normalize, scale, sub};
use super::{DfmDiagnostic, DfmSeverity, PartCtx, PrintTech, diag, fmt_pt, sort_take, thin_wall_diags};
use crate::types::Aabb;
use crate::wall::{FDM_MIN_WALL_MM, SLA_MIN_WALL_MM};
use ink_core::V3;
use ink_core::interval::I;
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

const FDM_MIN_HOLE_MM: f64 = 1.5;
const SLA_MIN_HOLE_MM: f64 = 0.6;
/// Height above a part's own build bed below which features count as bed-supported (1 FDM layer).
const BED_MARGIN_MM: f64 = 0.25;

pub(super) fn check(ctx: &PartCtx) -> Result<Vec<DfmDiagnostic>, String> {
    let o = &ctx.opts.print;
    let b = normalize(o.build_dir).ok_or("print.build_dir must be a non-zero vector")?;
    if !(o.max_overhang_deg > 0.0 && o.max_overhang_deg < 90.0 && o.min_pin_mm > 0.0 && o.max_bridge_mm > 0.0) {
        return Err("print: max_overhang_deg must be in (0, 90); min_pin_mm and max_bridge_mm must be > 0".into());
    }
    if let Some(n) = o.nozzle_mm
        && !(n.is_finite() && n > 0.0)
    {
        return Err(format!("print: nozzle_mm must be finite and positive, got {n}"));
    }
    if let Some(h) = o.min_hole_mm
        && !(h.is_finite() && h > 0.0)
    {
        return Err(format!("print: min_hole_mm must be > 0, got {h}"));
    }
    let part = &ctx.scene.parts[ctx.idx];
    // How it is laid down where it says so. A part of an assembly that does not may lie on any side.
    let stated = part.print_plan.orient.map(|pose| if pose == ink_lang::print_plan::Orientation::AsPlaced { [0., 0., 1.] } else { part.pose.apply_vec(pose.up()) });
    let up = stated.or((!o.any_side_up || ctx.scene.parts.len() == 1).then_some(b));
    if o.build_dir_explicit
        && let (Some(pose), Some(up)) = (part.print_plan.orient, stated)
        && dot(up, b) < 1. - 1e-9
    {
        return Err(format!("{} states (attr orient \"{}\"). That conflicts with --build-dir {}.", part.name, pose.label(), axis_flag(b)));
    }
    let tech = PrintTech::of(ctx.opts, part);
    let pfx = match tech {
        PrintTech::Fdm => "fdm",
        PrintTech::Sla => "sla",
        PrintTech::Sls => "sls",
        PrintTech::Mjf => "mjf",
    };
    let powder = matches!(tech, PrintTech::Sls | PrintTech::Mjf);
    if powder && o.nozzle_mm.is_some() {
        return Err(format!("{pfx} uses a powder bed. A nozzle diameter does not apply."));
    }
    // Two lines of the nozzle, and one: under two a wall is one weak line, and under one there is not even that.
    let lines = o.min_wall_mm.is_none() && (tech == PrintTech::Fdm || o.nozzle_mm.is_some());
    let (min_wall, wall_src) = match (o.min_wall_mm, o.nozzle_mm) {
        (Some(w), _) => (w, "min_wall_mm option".to_string()),
        (None, Some(nz)) => (2.0 * nz, format!("two lines of a {nz} mm nozzle; under one line fails")),
        (None, None) => match tech {
            PrintTech::Fdm => (FDM_MIN_WALL_MM, "two lines of a 0.4 mm nozzle; under one line fails".into()),
            PrintTech::Sls | PrintTech::Mjf => (0.7, "Protolabs Design Rules for 3D Printing (SLS/MJF)".into()),
            PrintTech::Sla => (SLA_MIN_WALL_MM, "SLA default".into()),
        },
    };
    let (min_hole, hole_src) = match (o.min_hole_mm, o.nozzle_mm) {
        (Some(h), _) => (h, "min_hole_mm option".to_string()),
        (None, Some(nz)) => ((3.75 * nz).max(0.8), format!("3.75 x {nz} mm nozzle")),
        (None, None) => match tech {
            PrintTech::Fdm => (FDM_MIN_HOLE_MM, "FDM default".into()),
            PrintTech::Sls | PrintTech::Mjf => (1.5, "Protolabs Design Rules for 3D Printing (SLS/MJF)".into()),
            PrintTech::Sla => (SLA_MIN_HOLE_MM, "SLA default".into()),
        },
    };
    let rule = format!("{pfx} min wall {min_wall} mm ({wall_src})");
    let fix = |t| {
        if powder {
            format!("Thicken this wall from {t:.2} mm to at least {min_wall:.2} mm, or remove it.")
        } else {
            format!("Thicken this wall from {t:.2} mm to at least {min_wall:.2} mm (an exact multiple of the extrusion width prints best), or remove it.")
        }
    };
    let (mut out, placed) = thin_wall_diags(
        ctx,
        &format!("{pfx}_thin_wall"),
        min_wall,
        lines.then_some((0.5 * min_wall, if tech == PrintTech::Fdm { "It may print as a single line, and is weak." } else { "It prints as a single line, and is weak." })),
        &rule,
        |_| false,
        fix,
        |s| {
            // A minimum the caller gives is a thickness, and says nothing of lines or layers.
            if tech != PrintTech::Fdm || !lines {
                return None;
            }
            // The layer height is the slicer's to choose. Half the nozzle is usual, and makes the limits two and four.
            let nozzle = o.nozzle_mm.unwrap_or(0.4);
            let layer = 0.5 * nozzle;
            let n = (s.thickness_mm / layer).round().max(1.0);
            let layers = if n == 1.0 { "1 layer".to_owned() } else { format!("{n} layers") };
            let along = up.and_then(|up| Some(dot(normalize(sub(s.point_b, s.point_a))?, up).abs()));
            let (limits, why) = match along {
                None => (
                    format!("two lines of a {nozzle} mm nozzle if it prints on edge, about four layers of {layer} mm if flat; under half that fails"),
                    format!("On edge it may print as a single line. Printed flat, at {layer} mm a layer, it is about {layers}. Either is weak."),
                ),
                // Within 25 degrees of lying flat.
                Some(along) if along > 0.9 => {
                    (format!("lying flat, about four layers of {layer} mm; under two fails"), format!("At {layer} mm a layer it is about {layers} high, and is weak."))
                }
                // It leans so far that one layer cuts it two lines wide.
                Some(along) if s.thickness_mm + 1e-4 >= 2.0 * nozzle * (1.0 - along * along).max(0.0).sqrt() => (wall_src.clone(), "It is weak.".to_owned()),
                Some(_) => return None,
            };
            Some([format!("{pfx} min wall {min_wall} mm ({limits})"), why, format!("Thicken this wall from {:.2} mm to at least {min_wall:.2} mm, or remove it.", s.thickness_mm)])
        },
    )?;

    let field = PartField::new(ctx.scene, ctx.idx);
    if let Some(metal) = ctx.material().filter(|m| super::rules::names_metal(m)) {
        out.push(diag(
            DfmSeverity::Warning,
            NOT_PLASTIC,
            &field.name,
            "rules of plastic printing",
            0.0,
            0.0,
            "",
            field.aabb.center(),
            format!("'{metal}' names a metal, and only the rules of plastic printing were asked of it. They may not apply."),
            "Name the plastic it is printed in, or the process its metal is made by. For printed metal, ask the print service for its rules.",
        ));
    }
    let samples = placed.surface_samples();
    if samples.is_empty() {
        return Err(format!("part '{}': no surface samples converged", field.name));
    }
    // The surrounding powder supports the part in every orientation.
    if !powder {
        out.extend(standing_checks(ctx, &field, &placed, &samples, b, pfx));
    }
    out.extend(small_holes(ctx, &field, &samples, min_hole, min_wall, &hole_src, pfx));
    let (breakouts, rims) = printed_breakouts(ctx, &field, &samples, min_wall, pfx);
    out.extend(sort_take(breakouts, ctx.opts.max_findings_per_check));
    match tech {
        PrintTech::Sls | PrintTech::Mjf => out.extend(super::powder::check(ctx, &field, &samples, &rims, pfx)),
        PrintTech::Sla => out.extend(resin_cavities(ctx)),
        PrintTech::Fdm => out.extend(filament_cavities(ctx, &field, &samples)),
    }
    out.extend(super::heat_set::check(ctx, &field));
    Ok(out)
}

fn standing_checks(ctx: &PartCtx, field: &PartField, placed: &crate::wall::PlacedWall<'_>, samples: &[Sample], b: V3, pfx: &str) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.print;
    // A post's shape and free tips are the same in every print orientation.
    let (probe, candidates) = pin_candidates(ctx, field, placed, samples);
    // What hangs on which way up it prints.
    let standing = |b: V3| {
        let h_min = samples.iter().map(|s| dot(s.p, b)).fold(f64::INFINITY, f64::min);
        let (mut found, island_boxes) = floating_islands(ctx, field, samples, b, h_min, pfx);
        found.extend(overhangs(ctx, field, samples, b, h_min, &island_boxes, pfx));
        found.extend(pins(ctx, field, probe, &candidates, b, h_min, pfx));
        found.extend(bed_contact(ctx, field, samples, b, h_min, pfx));
        found
    };
    let faults = |found: &[DfmDiagnostic]| [DfmSeverity::Error, DfmSeverity::Warning].map(|s| found.iter().filter(|d| d.severity == s).count());
    let part = &ctx.scene.parts[ctx.idx];
    let plan = part.print_plan;
    let b = match plan.orient {
        Some(ink_lang::print_plan::Orientation::AsPlaced) => [0., 0., 1.],
        Some(pose) => part.pose.apply_vec(pose.up()),
        None => b,
    };
    let mut found = standing(b);
    if plan.orient.is_none() && o.any_side_up && ctx.scene.parts.len() > 1 && faults(&found) != [0, 0] {
        // How its body is drawn first: a part is mostly drawn as it is printed.
        let r = ctx.scene.parts[ctx.idx].pose.r;
        let sides = [4, 5, 0, 1, 2, 3].map(|k| scale([r[0][k / 2], r[1][k / 2], r[2][k / 2]], if k % 2 == 0 { 1.0 } else { -1.0 }));
        let as_placed = faults(&found);
        let mut best: Option<([usize; 2], Vec<DfmDiagnostic>, V3)> = None;
        for d in sides.into_iter().filter(|d| dot(*d, b) < 1.0 - 1e-9) {
            let turned = standing(d);
            let n = faults(&turned);
            if n < best.as_ref().map_or(as_placed, |b| b.0) {
                best = Some((n, turned, d));
            }
            if n == [0, 0] {
                break;
            }
        }
        if let Some((left, turned, up)) = best {
            let why = if as_placed[0] > left[0] { "It does not print standing as it is placed." } else { "It prints better turned than standing as it is placed." };
            let foot = samples.iter().min_by(|p, q| dot(p.p, up).total_cmp(&dot(q.p, up))).map_or([0.0; 3], |s| s.p);
            let said = up.map(|v| if (v - v.round()).abs() < 1e-9 { v.round() + 0.0 } else { (v * 1e4).round() / 1e4 });
            found = turned;
            found.push(diag(
                DfmSeverity::Info,
                format!("{pfx}_print_side"),
                &field.name,
                "which way up it prints, of its own six sides",
                dot(up, b).clamp(-1.0, 1.0).acos().to_degrees(),
                0.0,
                "deg",
                foot,
                format!("{why} Judged with {} up instead, on the side at {}. The slicer prints as placed unless told to turn it.", axis_said(said), fmt_pt(foot)),
                format!("Lay it that way on the bed. To judge another way up, give --build-dir (this one is {}).", axis_flag(said)),
            ));
        }
    }
    let pose = match plan.orient {
        Some(o) => format!("printed in its stated pose ({})", o.label()),
        None if found.iter().any(|d| d.code.ends_with("_print_side")) => "printed on the suggested side".to_owned(),
        None if b == [0., 0., 1.] => "printed as it stands here".to_owned(),
        None => format!("printed with {} up", axis_said(b)),
    };
    if pfx == "fdm" && plan.supports == Some(true) {
        // The geometry still describes every unsupported start. A
        // support request proves neither a tree nor an island reachable.
        for d in &mut found {
            if matches!(d.code.as_str(), "fdm_unsupported_overhang" | "fdm_floating_island") {
                d.severity = DfmSeverity::Warning;
                d.message = format!("Without supports, {pose}: {}", d.message);
            }
        }
        found.push(diag(
            DfmSeverity::Warning,
            "fdm_supports_unchecked",
            &field.name,
            "check support contact in the slice",
            0.,
            0.,
            "count",
            field.aabb.center(),
            format!("Supports requested for {} ({pose}). Whether they reach each unsupported start is open.", field.name),
            format!("Run ink print slice FILE --target {} --supports --verify --json and inspect the support and bridge checks.", field.name),
        ));
    } else {
        for d in &mut found {
            if d.code.ends_with("_unsupported_overhang") || d.code.ends_with("_floating_island") {
                d.message = format!("When {pose}, without supports: {}", d.message);
                if plan.orient.is_none() {
                    d.fix_hint.push_str(" State the print pose with (attr orient \"rot-x 180\") or another slicer orientation.");
                }
            }
        }
    }
    found
}

/// A direction as it is said: "-Y", or its numbers.
fn axis_said(d: V3) -> String {
    match d.iter().filter(|v| **v != 0.0).count() {
        1 => {
            let k = d.iter().position(|v| *v != 0.0).unwrap_or(2);
            format!("{}{}", if d[k] < 0.0 { "-" } else { "+" }, ["X", "Y", "Z"][k])
        }
        _ => format!("[{}, {}, {}]", d[0], d[1], d[2]),
    }
}

/// The same, as `--build-dir` takes it.
fn axis_flag(d: V3) -> String {
    let said = axis_said(d);
    format!("--build-dir={}", said.trim_matches(['[', ']']).replace(", ", ",").to_ascii_lowercase())
}

#[inline]
fn in_aabb(a: &Aabb, p: V3) -> bool {
    p[0] >= a.lo[0] && p[0] <= a.hi[0] && p[1] >= a.lo[1] && p[1] <= a.hi[1] && p[2] >= a.lo[2] && p[2] <= a.hi[2]
}

/// Overhang angle from vertical (degrees) of a downward-facing normal; 0 for vertical walls.
fn overhang_deg(n: V3, b: V3) -> f64 {
    (-dot(n, b)).clamp(-1.0, 1.0).asin().to_degrees()
}

/// Measure the horizontal bridge span across a curved concave arch crown at the height where
/// both arch walls reach `<= max_overhang_deg` from vertical.
fn arch_bridge_span(field: &PartField, roof: &Sample, b: V3, reach: f64, max_overhang_deg: f64, slots: &mut Vec<I>) -> Option<f64> {
    let (u, v) = basis(b);
    let axes: [V3; 8] = std::array::from_fn(|k| {
        let a = k as f64 * std::f64::consts::PI / 8.0;
        axpy(scale(u, a.cos()), a.sin(), v)
    });
    let wall_ok = |hit: V3| field.normal(hit).is_some_and(|nh| overhang_deg(nh, b) <= max_overhang_deg + 1.0);
    // The width along `d` at `dz` below the roof, and whether both walls there hold themselves up.
    let mut width_at = |d: V3, dz: f64| -> Option<(f64, bool)> {
        let q = axpy(roof.p, -dz, b);
        if field.f(q) <= 0.0 {
            return None;
        }
        let mut wall = |d: V3| field.march(q, d, 0.0, reach, false, slots).map(|t| field.refine_crossing(q, d, t));
        let (ta, tc) = (wall(d)?, wall(scale(d, -1.0))?);
        Some((ta + tc, wall_ok(axpy(q, ta, d)) && wall_ok(axpy(q, -tc, d))))
    };
    // Each way across on its own, down to the first depth where both shoulders hold themselves up: the walls at a
    // tunnel's ends do so at once, and its width is still the arch's. A width that shrinks is a neck below, not a shoulder.
    let mut across = |d: V3| -> Option<f64> {
        let (mut prev, mut dz) = ((1e-4, 0.0), 0.05);
        while dz <= reach {
            let (sp, ok) = width_at(d, dz)?;
            if sp < prev.1 {
                return None;
            }
            if ok {
                let (mut lo, mut hi, mut best) = (prev.0, dz, sp);
                for _ in 0..10 {
                    let mid = 0.5 * (lo + hi);
                    match width_at(d, mid) {
                        Some((sp, true)) => (hi, best) = (mid, sp),
                        _ => lo = mid,
                    }
                }
                return Some(best);
            }
            (prev, dz) = ((dz, sp), dz * 1.4);
        }
        None
    };
    axes.into_iter().filter_map(&mut across).reduce(f64::min)
}

/// Follow a near-flat underside onto both supports. Measure its span in
/// the build plane, even when the underside is slightly pitched or smoothly arched.
fn bridge_span(field: &PartField, roof: &Sample, b: V3, reach: f64, max_overhang_deg: f64) -> Option<f64> {
    let (u, v) = basis(b);
    let mut slots = Vec::new();
    // Probe to either side of the interface, clear of the ray crossing bracket.
    const STEP: f64 = 1e-4;
    let below = axpy(roof.p, STEP, roof.n);
    let above = axpy(roof.p, -STEP, roof.n);
    if field.f(below) <= 0.0 || field.f(above) >= 0.0 {
        return None;
    }

    const SEEDS: usize = 8;
    let mut axes: Vec<_> = (0..SEEDS)
        .map(|k| {
            let a = k as f64 * std::f64::consts::PI / SEEDS as f64;
            axpy(scale(u, a.cos()), a.sin(), v)
        })
        .collect();
    let mut span: Option<f64> = None;
    let mut curved_grazing = false;
    let mut i = 0;
    while i < axes.len() {
        let horizontal = axes[i];
        let axis = normalize(axpy(horizontal, -dot(horizontal, roof.n) / dot(b, roof.n), b))?;
        let mut support = |dir: V3| {
            // Stop at the first break in the roof. A post beyond that
            // edge cannot support the layer, even if the ray below hits it.
            let edge = field.march(above, dir, 0.0, reach, true, &mut slots).unwrap_or(reach);
            let pier = field.march(below, dir, 0.0, edge, false, &mut slots);
            if i < SEEDS {
                // Re-probe square to a pier, or along the roof edge when
                // a narrow rotated bridge puts both piers between rays.
                let candidate = match pier {
                    Some(t) => field.normal(axpy(below, t, dir)).map(|n| cross(b, cross(roof.n, n))),
                    None if edge < reach => field.normal(axpy(above, edge, dir)).map(|n| {
                        let edge = cross(roof.n, n);
                        axpy(edge, -dot(b, edge), b)
                    }),
                    _ => None,
                };
                if let Some(d) = candidate.and_then(normalize)
                    && !axes.iter().any(|a| dot(*a, d).abs() >= 1.0 - 1e-12)
                {
                    axes.push(d);
                }
            }
            let t = field.refine_crossing(below, dir, pier?);
            if !(t + STEP < edge && field.f(axpy(below, t + STEP, dir)) < 0.0) {
                return None;
            }
            let hit_pt = axpy(below, t, dir);
            let wall_steep = field.normal(hit_pt).is_some_and(|nh| overhang_deg(nh, b) <= max_overhang_deg + 1.0);
            Some((t, wall_steep))
        };
        if let (Some((a, ok_a)), Some((c, ok_c))) = (support(axis), support(scale(axis, -1.0))) {
            if ok_a && ok_c {
                let projected = (a + c) * dot(horizontal, axis);
                span = Some(span.map_or(projected, |s| s.min(projected)));
            } else {
                curved_grazing = true;
            }
        }
        i += 1;
    }
    // Under an arch (a round hole's crown) a straight run may only cross it the long way: it spans the least of the two.
    let arch = if curved_grazing { arch_bridge_span(field, roof, b, reach, max_overhang_deg, &mut slots) } else { None };
    span.into_iter().chain(arch).reduce(f64::min)
}

fn overhangs(ctx: &PartCtx, field: &PartField, samples: &[Sample], b: V3, h_min: f64, island_boxes: &[Aabb], pfx: &str) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.print;
    // Small angular margin (0.001°) prevents exact boundary chamfers (e.g. 45.000°) from
    // false-positiving due to 1-ULP floating-point rounding on `sin(max_overhang_deg)`.
    let sin_max = (o.max_overhang_deg + 1e-3).min(89.999).to_radians().sin();
    let cand: Vec<&Sample> = samples.iter().filter(|s| !s.crease && dot(s.n, b) < -sin_max && dot(s.p, b) > h_min + 0.15).collect();
    let pts: Vec<V3> = cand.iter().map(|s| s.p).collect();
    let mut groups = cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples));
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));

    let reach = (4.0 * o.max_bridge_mm).max(0.5 * field.diag);
    // Classify every group: the verdict must not depend on how many findings are shown, so only
    // the report list below is cut to `max_findings_per_check`.
    let out: Vec<DfmDiagnostic> = groups.par_iter().filter_map(|g| overhang_group(field, &cand, g, b, o, reach, island_boxes, pfx)).collect();
    sort_take(out, ctx.opts.max_findings_per_check)
}

/// True when `s` sits well inside a flat underside (not right on an outer rim/fillet edge).
fn is_interior_flat(field: &PartField, s: &Sample, b: V3) -> bool {
    let (u, v) = basis(b);
    let e = 0.25;
    if field.f(axpy(s.p, 0.1, b)) >= 0.0 {
        return false;
    }
    [u, scale(u, -1.0), v, scale(v, -1.0)].iter().all(|&d| {
        let q = axpy(s.p, e, d);
        field.f(axpy(q, 0.1, b)) < 0.0 && field.f(axpy(q, -0.05, b)) > 0.0
    })
}

/// An underside held on two opposite sides, `sp` apart at `at`: a warning where that is past the longest bridge.
fn bridged(field: &PartField, what: &str, (sp, at): (f64, &Sample), o: &super::PrintOptions, area_note: &str, pfx: &str) -> DfmDiagnostic {
    // Ignore only floating-point roundoff in the world-space coordinates.
    let long = sp - o.max_bridge_mm > 16.0 * f64::EPSILON * (field.diag + dist(at.p, [0.0; 3]));
    diag(
        if long { DfmSeverity::Warning } else { DfmSeverity::Info },
        format!("{pfx}_{}", if long { "long_bridge" } else { "bridge" }),
        &field.name,
        format!("max bridge {} mm", o.max_bridge_mm),
        sp,
        o.max_bridge_mm,
        "mm",
        at.p,
        format!("{what} at {} bridges {sp:.1} mm between supports ({area_note}){}", fmt_pt(at.p), if long { "; it prints, and may sag." } else { "; within the bridge limit." }),
        if long {
            format!("Add a support wall or pillar so no span exceeds {} mm, arch the underside, or reorient the part.", o.max_bridge_mm)
        } else {
            "None needed.".to_string()
        },
    )
}

/// Classify one group of downward-facing samples: a bridge (held on two opposite sides) or an
/// unsupported overhang. Returns `None` if the cluster is already explained by a floating island.
fn overhang_group(field: &PartField, cand: &[&Sample], g: &[usize], b: V3, o: &super::PrintOptions, reach: f64, island_boxes: &[Aabb], pfx: &str) -> Option<DfmDiagnostic> {
    let worst = g.iter().map(|&i| overhang_deg(cand[i].n, b)).fold(f64::NEG_INFINITY, f64::max);
    let centroid = scale(g.iter().fold([0.0; 3], |a, &i| axpy(a, 1.0, cand[i].p)), 1.0 / g.len() as f64);
    let rep = g
        .iter()
        .copied()
        .filter(|&i| overhang_deg(cand[i].n, b) >= worst - 1.0)
        .min_by(|&i, &j| dist(cand[i].p, centroid).total_cmp(&dist(cand[j].p, centroid)))
        .map(|i| cand[i])
        .expect("non-empty cluster");
    if island_boxes.iter().any(|bb| in_aabb(bb, rep.p)) {
        return None;
    }
    let area_note = format!("{} surface samples", g.len());

    if worst >= 80.0 {
        // Test the centroid plus up to 4 well-spaced interior flat samples so a mixed
        // bridge-plus-cantilever ceiling never hides its unsupported wing behind a narrow centroid.
        let (u, v) = basis(b);
        let mut probes: Vec<&Sample> = vec![rep];
        let flat_ids: Vec<usize> = g.iter().copied().filter(|&i| overhang_deg(cand[i].n, b) >= 80.0).collect();
        for dir in [u, scale(u, -1.0), v, scale(v, -1.0)] {
            if let Some(&best_i) = flat_ids.iter().filter(|&&i| is_interior_flat(field, cand[i], b)).max_by(|&&i, &&j| dot(cand[i].p, dir).total_cmp(&dot(cand[j].p, dir))) {
                let s = cand[best_i];
                if probes.iter().all(|p| dist(p.p, s.p) > 0.5) {
                    probes.push(s);
                }
            }
        }
        let mut unbridged: Option<&Sample> = None;
        let mut max_span: Option<(f64, &Sample)> = None;
        for s in probes {
            match bridge_span(field, s, b, reach, o.max_overhang_deg) {
                Some(sp) => {
                    if max_span.is_none_or(|(prev, _)| sp > prev) {
                        max_span = Some((sp, s));
                    }
                }
                None => {
                    if unbridged.is_none() {
                        unbridged = Some(s);
                    }
                }
            }
        }
        if let Some(bad) = unbridged {
            let deg = overhang_deg(bad.n, b);
            return Some(diag(
                DfmSeverity::Error,
                format!("{pfx}_unsupported_overhang"),
                &field.name,
                format!("max overhang {}° from vertical", o.max_overhang_deg),
                deg,
                o.max_overhang_deg,
                "deg",
                bad.p,
                format!("Downward-facing flat surface at {} ({deg:.0}° from vertical, {area_note}) does not reach supports on two opposite sides.", fmt_pt(bad.p)),
                format!(
                    "Add a 45° chamfer or teardrop under this face, support it with a wall or pillar, or reorient the part so this face sits on the bed (rotate so the build direction is along {}).",
                    fmt_pt(scale(bad.n, -1.0))
                ),
            ));
        }
        let (sp, at) = max_span.expect("probes is non-empty");
        Some(bridged(field, "Flat underside", (sp, at), o, &area_note, pfx))
    } else {
        // The side of an arch, its flat crown unsampled: judged as the crown is, so which points were sampled decides nothing.
        let mut slots = Vec::new();
        let arches: Option<Vec<(f64, &Sample)>> = g.iter().map(|&i| Some((arch_bridge_span(field, cand[i], b, reach, o.max_overhang_deg, &mut slots)?, cand[i]))).collect();
        if let Some(widest) = arches.and_then(|a| a.into_iter().max_by(|x, y| x.0.total_cmp(&y.0))) {
            return Some(bridged(field, "Arched underside", widest, o, &area_note, pfx));
        }
        let severe = worst > o.max_overhang_deg + 15.0;
        Some(diag(
            if severe { DfmSeverity::Error } else { DfmSeverity::Warning },
            format!("{pfx}_unsupported_overhang"),
            &field.name,
            format!("max overhang {}° from vertical", o.max_overhang_deg),
            worst,
            o.max_overhang_deg,
            "deg",
            rep.p,
            format!("Surface at {} overhangs {worst:.1}° from vertical ({area_note}), past the {}° limit; it will droop without support.", fmt_pt(rep.p), o.max_overhang_deg),
            format!("Steepen this underside to at most {}° from vertical (e.g. a 45° chamfer), add supports, or reorient the part.", o.max_overhang_deg),
        ))
    }
}

/// Descend from a sloped downward surface sample along the steepest-downward path on/inside the
/// solid. Returns `Some(p_min)` if it converges to a local height minimum strictly above
/// `h_min + BED_MARGIN_MM`, or `None` if it descends down to the bed.
fn descend_to_local_min(field: &PartField, start: &Sample, b: V3, h_min: f64, slots: &mut Vec<I>) -> Option<V3> {
    let mut p = start.p;
    let mut n = start.n;
    let mut h = dot(p, b);
    let down = scale(b, -1.0);
    for _ in 0..64 {
        if h <= h_min + BED_MARGIN_MM {
            return None;
        }
        // First check if solid continues straight downward inside the body.
        let q_in = axpy(p, -0.02, n);
        if field.f(q_in) < 0.0 && field.f(axpy(q_in, 0.05, down)) < 0.0 {
            let max_drop = (h - h_min + 0.1).max(0.1);
            let drop = field.march(q_in, down, 0.0, max_drop, true, slots)?;
            let next_h = dot(q_in, b) - drop;
            if next_h <= h_min + BED_MARGIN_MM {
                return None;
            }
            let bottom = axpy(q_in, drop, down);
            if let Some((pp, nn)) = field.project(bottom, 0.5)
                && dot(pp, b) < h - 1e-3
            {
                p = pp;
                n = nn;
                h = dot(p, b);
                continue;
            }
        }
        // Otherwise follow the steepest-downward surface tangent.
        let Some(t_down) = normalize(axpy(down, dot(b, n), n)) else {
            return Some(p);
        };
        let mut moved = false;
        let mut step = 0.5;
        while step >= 0.005 {
            let cand = axpy(p, step, t_down);
            if let Some((pp, nn)) = field.project(cand, 2.0 * step)
                && dot(pp, b) < h - 1e-4
                && dist(pp, p) <= 2.5 * step
            {
                p = pp;
                n = nn;
                h = dot(p, b);
                moved = true;
                break;
            }
            step *= 0.5;
        }
        if !moved {
            return (h > h_min + BED_MARGIN_MM).then_some(p);
        }
    }
    None
}

/// Prove whether the 2D solid cross-section just above `p_min` (at height `z_low + dz`) is
/// completely disconnected from all material below `z_low` (an unsupported mid-air floating island).
/// Returns `Some(island_aabb)` when proven unsupported, else `None`.
fn prove_floating_island(field: &PartField, p_min: V3, b: V3, h_min: f64, slots: &mut Vec<I>) -> Option<Aabb> {
    let z_low = dot(p_min, b);
    if z_low <= h_min + BED_MARGIN_MM {
        return None;
    }
    let (u, v) = basis(b);
    let z_below = (z_low - 0.05).max(h_min);
    let at_z = |q: V3, z_target: f64| axpy(q, z_target - dot(q, b), b);

    // Locate an interior solid seed `q` slightly above `z_low`.
    let mut seed: Option<V3> = None;
    for &dz in &[0.15, 0.06, 0.025] {
        let q = axpy(p_min, dz, b);
        if field.f(q) < 0.0 {
            seed = Some(q);
            break;
        }
        // For a sharp downward tip where `p_min` is slightly off-center, step slightly inward.
        if let Some(n) = field.normal(p_min) {
            let q2 = axpy(q, -0.05, n);
            if field.f(q2) < 0.0 && dot(q2, b) > z_low {
                seed = Some(q2);
                break;
            }
        }
    }
    let q = seed?;
    if field.f(at_z(q, z_below)) < 0.0 {
        return None;
    }

    // Fast 8-ray horizontal check in the slice plane `z_probe = dot(q, b)`:
    // any cantilever/bridge connected straight to a lower wall exits immediately here.
    let axes: [V3; 8] = std::array::from_fn(|k| {
        let a = k as f64 * std::f64::consts::PI / 8.0;
        axpy(scale(u, a.cos()), a.sin(), v)
    });
    let mut min_chord = f64::INFINITY;
    for &d in &axes {
        let mut check_dir = |dir: V3| -> Option<f64> {
            let exit = field.march(q, dir, 0.0, field.diag, true, slots)?;
            let n_steps = ((exit / 0.4).ceil() as usize).clamp(2, 64);
            for k in 1..=n_steps {
                let s = exit * (k as f64) / (n_steps as f64);
                let pt = axpy(q, s, dir);
                if field.f(at_z(pt, z_below)) < 0.0 {
                    return None;
                }
            }
            Some(exit)
        };
        let fwd = check_dir(d)?;
        let bwd = check_dir(scale(d, -1.0))?;
        min_chord = min_chord.min(fwd + bwd);
    }

    // Full exact 2D slice connectivity BFS inside `f < 0` at `z_probe`.
    // Cap step at <= 0.4 mm (half FDM min wall) so no printable stem can be stepped over.
    let step = (min_chord / 4.0).clamp(0.08, 0.4);
    const MAX_CELLS: usize = 6_000;
    let mut visited: FxHashSet<(i32, i32)> = FxHashSet::default();
    let mut queue: VecDeque<(i32, i32)> = VecDeque::new();
    visited.insert((0, 0));
    queue.push_back((0, 0));
    let mut bb = Aabb::new(p_min, p_min);
    let pt_of = |ix: i32, iy: i32| axpy(axpy(q, ix as f64 * step, u), iy as f64 * step, v);

    while let Some((ix, iy)) = queue.pop_front() {
        let cur = pt_of(ix, iy);
        bb = bb.union(&Aabb::new(cur, cur));
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let nxt = (ix + dx, iy + dy);
            if visited.contains(&nxt) {
                continue;
            }
            let p_nxt = pt_of(nxt.0, nxt.1);
            if field.f(p_nxt) >= 0.0 {
                continue;
            }
            let mid = scale(axpy(cur, 1.0, p_nxt), 0.5);
            if field.f(mid) >= 0.0 {
                continue;
            }
            if field.f(at_z(p_nxt, z_below)) < 0.0 || field.f(at_z(mid, z_below)) < 0.0 {
                return None;
            }
            visited.insert(nxt);
            if visited.len() >= MAX_CELLS {
                // Did not close off a finite island: conservatively assume supported.
                return None;
            }
            queue.push_back(nxt);
        }
    }
    Some(bb.expand(step.max(0.5)))
}

/// Detect unsupported mid-air floating islands and hanging local minima (disconnected floating
/// bodies, downward-pointing cones/stalactites/hooks that start printing in thin air).
fn floating_islands(ctx: &PartCtx, field: &PartField, samples: &[Sample], b: V3, h_min: f64, pfx: &str) -> (Vec<DfmDiagnostic>, Vec<Aabb>) {
    let rad = cluster_radius(field.diag, ctx.opts.n_samples);
    let flat_down: Vec<&Sample> = samples.iter().filter(|s| !s.crease && dot(s.n, b) < -0.95 && dot(s.p, b) > h_min + BED_MARGIN_MM).collect();
    let sloped_down: Vec<&Sample> = samples.iter().filter(|s| !s.crease && dot(s.n, b) < -0.15 && dot(s.n, b) >= -0.95 && dot(s.p, b) > h_min + BED_MARGIN_MM).collect();

    let mut candidates: Vec<V3> = Vec::new();
    // 1. Flat downward faces: take the centroid of each patch in the lowest band of each cluster (two ribs under
    // one web are one cluster, and each hangs on its own).
    let flat_pts: Vec<V3> = flat_down.iter().map(|s| s.p).collect();
    for g in cluster(&flat_pts, rad) {
        let z_min = g.iter().map(|&i| dot(flat_down[i].p, b)).fold(f64::INFINITY, f64::min);
        let band: Vec<V3> = g.iter().filter(|&&i| dot(flat_down[i].p, b) <= z_min + 0.05).map(|&i| flat_down[i].p).collect();
        for patch in cluster(&band, rad) {
            let c = scale(patch.iter().fold([0.0; 3], |a, &i| axpy(a, 1.0, band[i])), 1.0 / patch.len() as f64);
            candidates.extend(patch.iter().map(|&i| band[i]).min_by(|&p, &q| dist(p, c).total_cmp(&dist(q, c))));
        }
    }

    // 2. Sloped downward faces: descend from the lowest samples of each sloped cluster.
    let sloped_pts: Vec<V3> = sloped_down.iter().map(|s| s.p).collect();
    let sloped_seeds: Vec<&Sample> = cluster(&sloped_pts, rad)
        .into_iter()
        .filter_map(|g| g.into_iter().min_by(|&i, &j| dot(sloped_down[i].p, b).total_cmp(&dot(sloped_down[j].p, b))).map(|i| sloped_down[i]))
        .collect();
    let descended: Vec<V3> = sloped_seeds.par_iter().map_init(Vec::new, |slots, s| descend_to_local_min(field, s, b, h_min, slots)).flatten().collect();
    candidates.extend(descended);

    if candidates.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // Deduplicate candidate minima and keep the lowest witness per cluster.
    let dedup: Vec<V3> =
        cluster(&candidates, 2.0).into_iter().map(|g| g.into_iter().map(|i| candidates[i]).min_by(|&p, &q| dot(p, b).total_cmp(&dot(q, b))).expect("non-empty")).collect();

    let proven: Vec<(V3, Aabb)> = dedup.par_iter().map_init(Vec::new, |slots, &p| prove_floating_island(field, p, b, h_min, slots).map(|bb| (p, bb))).flatten().collect();

    let mut boxes = Vec::new();
    let mut diags = Vec::new();
    for (p, bb) in proven {
        if boxes.iter().any(|prev: &Aabb| in_aabb(prev, p)) {
            continue;
        }
        let lift = (dot(p, b) - h_min).max(0.0);
        boxes.push(bb);
        diags.push(diag(
            DfmSeverity::Error,
            format!("{pfx}_floating_island"),
            &field.name,
            "every print layer must overlap material below it or touch the bed",
            lift,
            0.0,
            "mm",
            p,
            format!("Unsupported floating feature starts in mid-air at {} ({lift:.2} mm above the build bed) with no solid support beneath its first layer.", fmt_pt(p)),
            "Extend this feature down to the build plate, connect it to a lower wall with a <=45° ramp/gusset, reorient the part, or enable supports.",
        ));
    }
    (sort_take(diags, ctx.opts.max_findings_per_check), boxes)
}

/// Look for an air path around a post in the section perpendicular to the bore.
/// A coarse grid can miss a path, but each traversed edge must be entirely in air,
/// so it cannot jump through even a very thin wall and suppress a real warning.
fn opens_sideways(field: &PartField, c: V3, u: V3, v: V3, reach: f64, slots: &mut Vec<I>) -> bool {
    const N: i32 = 8;
    let step = reach / f64::from(N);
    let mut visited = FxHashSet::default();
    let mut stack = vec![(0, 0, c)];
    visited.insert((0, 0));
    while let Some((x, y, p)) = stack.pop() {
        for (dx, dy, dir) in [(1, 0, u), (-1, 0, scale(u, -1.0)), (0, 1, v), (0, -1, scale(v, -1.0))] {
            let (i, j) = (x + dx, y + dy);
            let q = axpy(p, step, dir);
            if visited.contains(&(i, j)) || field.f(q) <= 0.0 || field.first_non_air(p, dir, 0.0, step, slots).is_some() {
                continue;
            }
            if i * i + j * j >= N * N {
                return true;
            }
            visited.insert((i, j));
            stack.push((i, j, q));
        }
    }
    false
}

/// Measure from the floor up to both lips. A recess wider than it is
/// deep can lose detail without blocking a passage.
fn stroke_depth(field: &PartField, c: V3, across: V3, width: f64, out: V3, slots: &mut Vec<I>) -> Option<f64> {
    // Both ends must land on the walls. A short diagonal next
    // to a corner cannot stand in for the width.
    if [-0.5, 0.5].into_iter().any(|k| field.f(axpy(c, k * width, across)).abs() > 1e-5) {
        return None;
    }
    let down = scale(out, -1.);
    let foot = axpy(c, field.march(c, down, 0., width, false, slots)?, down);
    let n = field.normal(foot)?;
    if dot(n, out) < 0.85 || dot(n, across).abs() > 1e-5 {
        return None;
    }
    let floor = dot(sub(c, foot), n);
    let along = cross(across, n);
    // Check for room along the stroke that a circular hole lacks.
    if ![-1., 1.].into_iter().any(|sign| field.f(axpy(c, sign * 0.6 * width, along)) > 1e-5) {
        return None;
    }
    let mut depths = [0.; 2];
    for (i, sign) in [-1., 1.].into_iter().enumerate() {
        let stock = axpy(c, sign * 0.55 * width, across);
        if field.f(stock) >= 0. {
            return None;
        }
        let rise = field.march(stock, n, 0., width, true, slots)?;
        if !field.normal(axpy(stock, rise, n)).is_some_and(|v| dot(v, n) > 1. - 1e-6) {
            return None;
        }
        let root = axpy(axpy(c, -floor, n), sign * 0.4 * width, across);
        if field.f(root).abs() > 1e-5 {
            return None;
        }
        depths[i] = floor + rise;
    }
    ((depths[0] - depths[1]).abs() < 1e-5 && depths[0] < width).then_some(depths[0])
}

/// Check closed holes across the narrowest span. Open grooves and
/// slots that lead into exterior air have no enclosing rim.
fn small_holes(ctx: &PartCtx, field: &PartField, samples: &[Sample], min_hole: f64, min_wall: f64, hole_src: &str, pfx: &str) -> Vec<DfmDiagnostic> {
    let hits: Vec<(f64, V3, Option<f64>)> = samples
        .par_iter()
        .filter(|s| !s.crease)
        .map_init(Vec::new, |slots, s| {
            let eps = 1e-4;
            let start = axpy(s.p, eps, s.n);
            if field.f(start) <= 0.0 {
                return None;
            }
            let t_hit = field.march(start, s.n, 0.0, min_hole, false, slots)?;
            let d_air = field.refine_crossing(start, s.n, t_hit) + eps;
            if !(d_air > 0.02 && d_air < min_hole * (1.0 - 1e-3)) {
                return None;
            }
            let hit_pt = axpy(s.p, d_air, s.n);
            if !field.normal(hit_pt).is_some_and(|n2| dot(s.n, n2) < -0.85) {
                return None;
            }
            let c = axpy(s.p, 0.5 * d_air, s.n);
            if field.f(c) <= 0.0 {
                return None;
            }
            // Locate the bore axis: the direction in the plane perpendicular to `s.n` along which
            // air extends furthest.
            let (t1, t2) = basis(s.n);
            let axis_probe = (2.5 * min_hole).max(2.0);
            let mut best_axis = None;
            let mut best_len = 0.0;
            for k in 0..8 {
                let a = k as f64 * std::f64::consts::PI / 8.0;
                let w = axpy(scale(t1, a.cos()), a.sin(), t2);
                let fwd = field.march(c, w, 0.0, axis_probe, false, slots).unwrap_or(f64::INFINITY);
                let bwd = field.march(c, scale(w, -1.0), 0.0, axis_probe, false, slots).unwrap_or(f64::INFINITY);
                let len = fwd + bwd;
                if len > best_len {
                    best_len = len;
                    best_axis = Some(w);
                }
            }
            let axis = best_axis?;
            // Must open to exterior air along at least one side of its axis (a sealed void is
            // handled by `trapped_cavities`, not `small_holes`).
            let opens_fwd = field.march(c, axis, 0.0, field.diag, false, slots).is_none();
            let opens_bwd = field.march(c, scale(axis, -1.0), 0.0, field.diag, false, slots).is_none();
            if !(opens_fwd || opens_bwd) {
                return None;
            }
            // Verify 360° radial enclosure around `c` in the cross-section perpendicular to `axis`,
            // and require the surrounding bore walls to run along `axis` (rejecting diagonal slices
            // across open grooves/slots that hit a floor and back wall).
            let (r1, r2) = basis(axis);
            let rad_cap = 1.75 * min_hole;
            let mut radii = [0.0_f64; 8];
            let mut rim = [[0.0; 3]; 8];
            for k in 0..8 {
                let a = k as f64 * std::f64::consts::FRAC_PI_4;
                let dir = axpy(scale(r1, a.cos()), a.sin(), r2);
                let hit = field.march(c, dir, 0.0, rad_cap, false, slots)?;
                let r = field.refine_crossing(c, dir, hit);
                rim[k] = axpy(c, r, dir);
                if k % 2 == 0 && !field.normal(rim[k]).is_some_and(|nh| dot(nh, axis).abs() < 0.35) {
                    return None;
                }
                radii[k] = r;
            }
            let min_span = (0..4).map(|k| radii[k] + radii[k + 4]).fold(f64::INFINITY, f64::min);
            if !(min_span > 0.02 && min_span < min_hole * (1.0 - 1e-3)) {
                return None;
            }
            // An inward turn can be a rib or the cusp between overlapping bores.
            // Only discard the candidate if air actually connects around the obstruction
            // to a point beyond the radial probes in this cross-section.
            let inward = (0..rim.len()).any(|k| {
                let mid = std::array::from_fn(|j| rim[k][j].midpoint(rim[(k + 1) % rim.len()][j]));
                field.f(mid) < -super::geom::CROSSING_MM
            });
            if inward && opens_sideways(field, c, r1, r2, rad_cap, slots) {
                return None;
            }
            let chord_mid = c;
            // Re-center `c` to the cross-section midpoint so witnesses report the true bore center.
            let c = axpy(axpy(c, 0.5 * (radii[0] - radii[4]), r1), 0.5 * (radii[2] - radii[6]), r2);
            if field.f(c) <= 0.0 {
                return None;
            }
            // Confirm finite bore depth (not a zero-depth pinhole lip) along at least one side of `axis`.
            let depth_step = (0.25 * min_span).max(0.1);
            let has_depth = [depth_step, -depth_step].iter().any(|&ds| {
                let q = axpy(c, ds, axis);
                field.f(q) > 0.0 && [r1, scale(r1, -1.0), r2, scale(r2, -1.0)].iter().all(|&dir| field.march(q, dir, 0.0, rad_cap, false, slots).is_some())
            });
            if !has_depth {
                return None;
            }
            // The sample can be on either end of the stroke. In
            // that case measure across its middle from lip to lip.
            if pfx == "fdm" && opens_fwd != opens_bwd && min_span < min_wall {
                let out = if opens_fwd { axis } else { scale(axis, -1.) };
                let side = cross(s.n, out);
                for (mid, across, width) in [(chord_mid, s.n, d_air), (c, side, min_span)] {
                    if width < min_wall
                        && let Some(depth) = stroke_depth(field, mid, across, width, out, slots)
                    {
                        return Some((width, mid, Some(depth)));
                    }
                }
            }
            Some((min_span, c, None))
        })
        .flatten()
        .collect();
    if hits.is_empty() {
        return Vec::new();
    }
    let pts: Vec<V3> = hits.iter().map(|h| h.1).collect();
    let mut out = Vec::new();
    for g in cluster(&pts, (1.5 * min_hole).max(1.0)) {
        let &(d, c, recess) = g.iter().map(|&i| &hits[i]).min_by(|a, b| (a.2.is_some()).cmp(&b.2.is_some()).then_with(|| a.0.total_cmp(&b.0))).expect("non-empty");
        if let Some(depth) = recess {
            out.push(diag(
                DfmSeverity::Warning,
                "fdm_shallow_recess",
                &field.name,
                format!("check shallow details under {min_hole:.2} mm ({hole_src})"),
                d,
                min_hole,
                "mm",
                c,
                format!("Recess at {} is {d:.2} mm wide and {depth:.2} mm deep. Fine detail may close up.", fmt_pt(c)),
                "Check that the detail survives slicing. Widen it if it must stay clear.",
            ));
            continue;
        }
        let severe = d < min_wall;
        out.push(diag(
            if severe { DfmSeverity::Error } else { DfmSeverity::Warning },
            format!("{pfx}_small_hole"),
            &field.name,
            format!("{pfx} min hole {min_hole:.2} mm ({hole_src})"),
            d,
            min_hole,
            "mm",
            c,
            format!(
                "Hole at {} is only {d:.2} mm across, under the {min_hole:.2} mm minimum{}.",
                fmt_pt(c),
                if severe { ": it will fuse shut during printing" } else { ": it may print undersized or clog" }
            ),
            format!("Enlarge this hole to at least {min_hole:.2} mm (or drill/ream it after printing)."),
        ));
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

pub(super) fn enclosed_air(ctx: &PartCtx, tape: &std::sync::Arc<ink_core::tape::Tape>) -> Option<ink_kernel::voids::Voids> {
    let shape = &ctx.scene.shapes[ctx.scene.parts[ctx.idx].shape_id];
    let bb = shape.local_aabb;
    let extent = bb.extents().into_iter().fold(0.0, f64::max);
    // Match the kernel's components grid. It pads the box into exterior air.
    // Zero accuracy excludes no void on account of its size.
    (shape.bounds_proven && extent.is_finite() && extent > 0.0).then(|| ink_kernel::voids::voids(tape, &ctx.scene.ctx, bb.lo, bb.hi, extent / ink_lang::view::COMPONENT_CELLS, 0.0))
}

pub(super) const RESIN_UNRESOLVED: &str = "sla_cavity_unresolved";
pub(super) const NOT_PLASTIC: &str = "print_not_plastic";

/// A drained SLA part needs a proven upper bound of zero. Sampling the surface can
/// miss a chamber altogether, and a partial flood fill cannot establish an exit.
fn resin_cavities(ctx: &PartCtx) -> Option<DfmDiagnostic> {
    let part = &ctx.scene.parts[ctx.idx];
    let shape = &ctx.scene.shapes[part.shape_id];
    let bb = shape.local_aabb;
    let rule = "SLA hollow cavities require drain/vent holes";
    let result = enclosed_air(ctx, &shape.tape);
    let center = part.pose.apply_point(bb.center());
    if let Some(v) = result {
        if v.count() == Some(0) {
            return None;
        }
        if v.at_least > 0 {
            // With a partial count, the kernel points at an undecided cell, not a cavity.
            let (at, detail) = match (v.count(), v.at) {
                (Some(_), Some(p)) => {
                    let at = part.pose.apply_point(p);
                    (at, format!("One lies at {}.", fmt_pt(at)))
                }
                _ => (center, "The marker locates the part. The exact cavity locations are unresolved.".into()),
            };
            let n = v.at_least;
            let noun = if n == 1 { "cavity" } else { "cavities" };
            return Some(diag(
                DfmSeverity::Error,
                "sla_trapped_cavity",
                &part.name,
                rule,
                n as f64,
                0.0,
                "count",
                at,
                format!("Uncured resin will stay trapped in at least {n} sealed {noun}. {detail}"),
                "Add at least two drain/vent holes (>= 2.5 mm diameter) connecting each cavity to the exterior, or fill the voids solid.",
            ));
        }
    }
    let at = result.and_then(|v| v.at).map_or(center, |p| part.pose.apply_point(p));
    let why = if result.is_none() { "The part bounds are uncertain." } else { "Air connectivity is unresolved." };
    Some(diag(
        DfmSeverity::Warning,
        RESIN_UNRESOLVED,
        &part.name,
        "Unresolved SLA cavity checks",
        1.0,
        0.0,
        "count",
        at,
        format!("Could not rule out trapped resin. {why}"),
        "Check the part bounds and inspect the drain paths before printing. Simplify thin walls or narrow gaps and check again.",
    ))
}

#[derive(Clone, Copy, PartialEq)]
struct AirNode {
    dist_to_exit: f64,
    cell: [i32; 3],
}
impl Eq for AirNode {}
impl Ord for AirNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other.dist_to_exit.total_cmp(&self.dist_to_exit)
    }
}
impl PartialOrd for AirNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

enum AirEscape {
    Open,
    BudgetExhausted,
    Enclosed { centroid: V3, lo: V3, hi: V3 },
}

/// Best-first (A*) search in exterior air space (`f > 0`) from `seed` towards the part's AABB
/// exterior. Open curved channels/elbows escape rapidly; sealed internal cavities exhaust all
/// interior air cells and return `Enclosed`.
fn air_escape_search(field: &PartField, seed: V3, step: f64, max_cells: usize) -> AirEscape {
    let aabb = field.aabb.expand(step);
    let dist_out = |p: V3| -> f64 {
        let mut d = f64::INFINITY;
        for k in 0..3 {
            d = d.min((p[k] - aabb.lo[k]).max(0.0)).min((aabb.hi[k] - p[k]).max(0.0));
        }
        d
    };
    let pt_of = |c: [i32; 3]| -> V3 { [seed[0] + c[0] as f64 * step, seed[1] + c[1] as f64 * step, seed[2] + c[2] as f64 * step] };

    let mut visited: FxHashSet<[i32; 3]> = FxHashSet::default();
    let mut heap: BinaryHeap<AirNode> = BinaryHeap::new();
    visited.insert([0, 0, 0]);
    heap.push(AirNode { dist_to_exit: dist_out(seed), cell: [0, 0, 0] });

    let mut sum = [0.0; 3];
    let mut count = 0usize;
    let mut lo = seed;
    let mut hi = seed;

    while let Some(node) = heap.pop() {
        let cur = pt_of(node.cell);
        for k in 0..3 {
            sum[k] += cur[k];
            lo[k] = lo[k].min(cur[k]);
            hi[k] = hi[k].max(cur[k]);
        }
        count += 1;

        for d in [[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]] {
            let nxt = [node.cell[0] + d[0], node.cell[1] + d[1], node.cell[2] + d[2]];
            if visited.contains(&nxt) {
                continue;
            }
            let p_nxt = pt_of(nxt);
            let mid = scale(axpy(cur, 1.0, p_nxt), 0.5);
            if field.f(mid) <= 0.0 || field.f(p_nxt) <= 0.0 {
                continue;
            }
            if !in_aabb(&field.aabb, p_nxt) {
                return AirEscape::Open;
            }
            visited.insert(nxt);
            if visited.len() >= max_cells {
                return AirEscape::BudgetExhausted;
            }
            heap.push(AirNode { dist_to_exit: dist_out(p_nxt), cell: nxt });
        }
    }
    let centroid = scale(sum, 1.0 / count.max(1) as f64);
    AirEscape::Enclosed { centroid, lo, hi }
}

/// Advisory only. Sample the air space for chambers that could trap filament supports.
fn filament_cavities(ctx: &PartCtx, field: &PartField, samples: &[Sample]) -> Vec<DfmDiagnostic> {
    let offset = (1e-3 * field.diag).clamp(1e-3, 0.05);
    const CARDINALS: [V3; 6] = [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];

    // Stage 1: fast straight-ray escape filter (short-circuits on `+s.n` for >95% of samples).
    let escaped: Vec<bool> = samples
        .par_iter()
        .map_init(Vec::new, |slots, s| {
            if s.crease {
                return true;
            }
            if field.ray_escapes(s.p, s.n, s.n, offset, slots) {
                return true;
            }
            CARDINALS.iter().any(|&d| dot(d, s.n) > 0.05 && field.ray_escapes(s.p, s.n, d, offset, slots))
        })
        .collect();

    let occluded: Vec<&Sample> = samples.iter().zip(&escaped).filter_map(|(s, &ok)| (!ok).then_some(s)).collect();
    if occluded.is_empty() {
        return Vec::new();
    }
    let escaped_pts: Vec<V3> = samples.iter().zip(&escaped).filter_map(|(s, &ok)| (ok && !s.crease).then_some(s.p)).collect();
    let occ_pts: Vec<V3> = occluded.iter().map(|s| s.p).collect();
    let groups = cluster(&occ_pts, cluster_radius(field.diag, ctx.opts.n_samples));

    let coarse_step = (field.diag / 48.0).clamp(0.5, 3.0);
    let mut found_boxes: Vec<Aabb> = Vec::new();
    let mut out = Vec::new();

    for g in groups {
        // Pick an air seed strictly inside the occluded void.
        let seed = g.iter().find_map(|&i| {
            let s = occluded[i];
            [0.5, 0.2, 0.05, 0.01].iter().find_map(|&delta| {
                let q = axpy(s.p, delta, s.n);
                (field.f(q) > 0.0).then_some(q)
            })
        });
        let Some(seed) = seed else { continue };
        if found_boxes.iter().any(|bb| in_aabb(bb, seed)) {
            continue;
        }
        let AirEscape::Enclosed { centroid, lo, hi } = air_escape_search(field, seed, coarse_step, 8_000) else {
            continue;
        };
        let cav_box = Aabb::new(lo, hi).expand(coarse_step);
        // If any surface sample inside this void already saw open sky in Stage 1, a vent exists.
        if escaped_pts.iter().any(|&p| in_aabb(&cav_box, p)) {
            continue;
        }
        let span = dist(lo, hi).max(coarse_step);
        let fine_step = (span / 16.0).clamp(0.2, 1.0);
        let (final_centroid, final_lo, final_hi) = if fine_step < 0.8 * coarse_step {
            match air_escape_search(field, seed, fine_step, 12_000) {
                AirEscape::Enclosed { centroid: c, lo: l, hi: h } => (c, l, h),
                AirEscape::Open | AirEscape::BudgetExhausted => continue,
            }
        } else {
            (centroid, lo, hi)
        };
        let final_span = dist(final_lo, final_hi).max(fine_step);
        found_boxes.push(Aabb::new(final_lo, final_hi).expand(fine_step.max(0.5)));
        out.push(diag(
            DfmSeverity::Warning,
            "fdm_trapped_cavity",
            &field.name,
            "FDM sealed hollow cavities trap supports or air",
            final_span,
            0.0,
            "mm",
            final_centroid,
            format!(
                "Enclosed internal cavity (~{final_span:.1} mm across) centred at {} has no opening to the exterior: internal supports cannot be removed",
                fmt_pt(final_centroid),
            ),
            "Open a vent/escape channel to the exterior if support removal or drainage is needed, or fill the internal void solid.",
        ));
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

/// Cosine of the widest angle (30 degrees) between a pin's opposite face normals and antiparallel.
const OPPOSED_COS: f64 = 0.866;

/// A candidate has a free tip. Only the bed-contact test depends on orientation.
struct Pin {
    size: f64,
    center: V3,
    axis: V3,
    ahead: f64,
    behind: f64,
}

fn pin_candidates(ctx: &PartCtx, field: &PartField, placed: &crate::wall::PlacedWall<'_>, samples: &[Sample]) -> (f64, Vec<Pin>) {
    let o = &ctx.opts.print;
    let slender_cap = (field.diag / o.max_pin_slenderness.max(1e-6)) * 1.1;
    let probe = (3.0 * o.min_pin_mm).max(slender_cap);
    let opposed = |a: V3, b: V3| dot(a, b) < -OPPOSED_COS;
    let check_pin_chord = |p: V3, n: V3, c_u: f64, slots: &mut Vec<I>| -> Option<Pin> {
        let inward = scale(n, -1.0);
        let m = axpy(p, 0.5 * c_u, inward);
        let (e1, e2) = basis(inward);
        // The short chord and its wall normal identify a second pair
        // of sides. Their intersection with the first pair fixes the
        // post axis. A diameter across a drilled plate can be very long
        // but has no such relation to the web beside the drill.
        let mut width = probe;
        let mut axis = None;
        for k in 0..16 {
            let a = k as f64 * std::f64::consts::PI / 16.0;
            let w = axpy(scale(e1, a.cos()), a.sin(), e2);
            // Exact early-out: bk + fw < width requires bk < width AND fw < width - bk.
            let Some(bk) = field.march(m, scale(w, -1.0), 0.0, width, true, slots) else { continue };
            let rem = width - bk;
            if rem <= 0.0 {
                continue;
            }
            let Some(fw) = field.march(m, w, 0.0, rem, true, slots) else { continue };
            if bk + fw < width
                && let (Some(na), Some(nb)) = (field.normal(axpy(m, -bk, w)), field.normal(axpy(m, fw, w)))
                && opposed(na, nb)
                && let Some(d) = normalize(cross(inward, nb))
            {
                width = bk + fw;
                axis = Some(d);
            }
        }
        let axis = axis?;
        let transverse = cross(axis, inward);
        let (left, right) = field.chord(m, transverse, probe, slots);
        let size = c_u.max(left + right);
        if size >= probe {
            return None;
        }

        // A ray down the centre runs through the mounting plate. Rays just outside each of
        // the four sides meet the shoulder where the section grows; with none, the centre
        // ray's exit is a free tip.
        let outsides = [axpy(p, 1e-4, n), axpy(p, c_u + 1e-4, inward), axpy(m, right + 1e-4, transverse), axpy(m, -(left + 1e-4), transverse)];
        let mut free = |dir: V3| {
            let end = field.march(m, dir, 0.0, field.diag, true, slots)?;
            let mut stop = None;
            for &q in &outsides {
                if let Some(shoulder) = field.march(q, dir, 0.0, stop.unwrap_or(end), false, slots) {
                    let at = field.refine_crossing(q, dir, shoulder);
                    if stop.is_none_or(|s| at < s) {
                        stop = Some(at);
                    }
                }
            }
            Some(match stop {
                Some(at) => (at, false),
                None => (field.refine_crossing(m, dir, end), true),
            })
        };
        let (ahead, tip_ahead) = free(axis)?;
        let (behind, tip_behind) = free(scale(axis, -1.0))?;
        if !(tip_ahead || tip_behind) {
            return None;
        }
        Some(Pin { size, center: m, axis, ahead, behind })
    };

    // Reuse wall chords whenever the probe fits inside the X-ray horizon.
    let candidates = if probe <= 1.04 * field.diag {
        let cand: Vec<crate::types::WallSpot> = placed.chords().take_while(|c| c.thickness_mm <= probe).filter(|c| opposed(c.normal_a, c.normal_b)).collect();
        cand.par_iter().map_init(Vec::new, |slots, c| check_pin_chord(c.point_a, c.normal_a, c.thickness_mm, slots)).flatten().collect()
    } else {
        samples
            .par_iter()
            .filter(|s| !s.crease)
            .map_init(Vec::new, |slots, s| {
                let inward = scale(s.n, -1.0);
                let m0 = axpy(s.p, 1e-4, inward);
                let t_exit = field.march(m0, inward, 0.0, probe, true, slots)?;
                if !field.normal(axpy(m0, t_exit, inward)).is_some_and(|ne| opposed(s.n, ne)) {
                    return None;
                }
                check_pin_chord(s.p, s.n, t_exit + 1e-4, slots)
            })
            .flatten()
            .collect()
    };
    (probe, candidates)
}

fn pins(ctx: &PartCtx, field: &PartField, probe: f64, candidates: &[Pin], b: V3, h_min: f64, pfx: &str) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.print;
    let hits: Vec<_> = candidates
        .par_iter()
        .map_init(Vec::new, |slots, &Pin { size, center: m, axis, ahead, behind }| {
            // Lying within 30° of the bed, resting on it at both ends and the middle: a strip
            // printed flat, not a post.
            if dot(axis, b).abs() < 0.5 {
                let down = scale(b, -1.0);
                let on_bed = [-0.9 * behind, 0.0, 0.9 * ahead].iter().all(|&x| {
                    let q = axpy(m, x, axis);
                    field.f(q) < 0.0 && field.march(q, down, 0.0, probe, true, slots).is_some_and(|d| dot(q, b) - d <= h_min + 0.05)
                });
                if on_bed {
                    return None;
                }
            }
            Some((size, m, ahead + behind))
        })
        .flatten()
        .collect();
    if hits.is_empty() {
        return Vec::new();
    }
    let pts: Vec<V3> = hits.iter().map(|h| h.1).collect();
    let mut out = Vec::new();
    for g in cluster(&pts, (2.0 * o.min_pin_mm).max(1.0)) {
        let &(d, m, len) = g.iter().map(|&k| &hits[k]).min_by(|a, b| a.0.total_cmp(&b.0)).expect("non-empty");
        let slender = len / d.max(1e-9);
        if d < o.min_pin_mm {
            out.push(diag(
                DfmSeverity::Warning,
                format!("{pfx}_thin_pin"),
                &field.name,
                format!("min pin {} mm", o.min_pin_mm),
                d,
                o.min_pin_mm,
                "mm",
                m,
                format!("Pin/post about {d:.2} mm across (and {len:.1} mm long) at {}: under the {} mm minimum, it prints weak or not at all.", fmt_pt(m), o.min_pin_mm),
                format!("Thicken this pin to at least {} mm, or replace it with a hole for a metal pin.", o.min_pin_mm),
            ));
        } else if slender > o.max_pin_slenderness {
            out.push(diag(
                DfmSeverity::Warning,
                format!("{pfx}_slender_pin"),
                &field.name,
                format!("max pin length/diameter {}", o.max_pin_slenderness),
                slender,
                o.max_pin_slenderness,
                "ratio",
                m,
                format!("Pin about {d:.2} mm across runs {len:.1} mm (length/diameter {slender:.1}) at {}: it will wobble while printing and snap in use.", fmt_pt(m)),
                format!("Thicken it to at least {:.2} mm, shorten it, add a fillet or gusset at its root, or print it lying down.", len / o.max_pin_slenderness),
            ));
        }
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

fn bed_contact(ctx: &PartCtx, field: &PartField, samples: &[Sample], b: V3, h_min: f64, pfx: &str) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.print;
    let (u, v) = basis(b);
    let lowest = samples.iter().min_by(|a, c| dot(a.p, b).total_cmp(&dot(c.p, b))).map(|s| s.p).unwrap_or(field.aabb.center());
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for k in 0..8 {
        let c = [
            if k & 1 == 0 { field.aabb.lo[0] } else { field.aabb.hi[0] },
            if k & 2 == 0 { field.aabb.lo[1] } else { field.aabb.hi[1] },
            if k & 4 == 0 { field.aabb.lo[2] } else { field.aabb.hi[2] },
        ];
        let f = [dot(c, u), dot(c, v), dot(c, b)];
        for a in 0..3 {
            lo[a] = lo[a].min(f[a]);
            hi[a] = hi[a].max(f[a]);
        }
    }
    const N: usize = 48;
    let (du, dv) = ((hi[0] - lo[0]) / N as f64, (hi[1] - lo[1]) / N as f64);
    let cell_area = du * dv;
    let at = |cu: f64, cv: f64, h: f64| axpy(axpy(scale(u, cu), cv, v), h, b);
    let cells: Vec<(bool, bool, V3)> = (0..N * N)
        .into_par_iter()
        .map_init(Vec::new, |slots, k| {
            let cu = lo[0] + (k % N) as f64 * du + 0.5 * du;
            let cv = lo[1] + (k / N) as f64 * dv + 0.5 * dv;
            let p = at(cu, cv, h_min + 0.05);
            let contact = field.f(p) < 0.0;
            let top = at(cu, cv, hi[2] + 0.01);
            let occupied = contact || field.march(top, scale(b, -1.0), 0.0, hi[2] - h_min + 0.02, false, slots).is_some();
            (contact, occupied, p)
        })
        .collect();
    let n_contact = cells.iter().filter(|c| c.0).count();
    let n_foot = cells.iter().filter(|c| c.1).count().max(1);
    let contact_area = n_contact as f64 * cell_area;
    let foot_area = n_foot as f64 * cell_area;
    let frac = contact_area / foot_area;
    if contact_area >= o.min_bed_contact_mm2 && frac >= o.min_bed_contact_frac {
        return Vec::new();
    }
    let loc = if n_contact > 0 {
        let c = scale(cells.iter().filter(|c| c.0).fold([0.0; 3], |a, c| axpy(a, 1.0, c.2)), 1.0 / n_contact as f64);
        cells.iter().filter(|c| c.0).min_by(|a, d| dist(a.2, c).total_cmp(&dist(d.2, c))).map(|c| c.2).unwrap_or(c)
    } else {
        lowest
    };
    let tiny_abs = contact_area < o.min_bed_contact_mm2;
    vec![diag(
        DfmSeverity::Warning,
        format!("{pfx}_small_bed_contact"),
        &field.name,
        format!("min bed contact {} mm^2 and {:.0}% of footprint", o.min_bed_contact_mm2, 100.0 * o.min_bed_contact_frac),
        if tiny_abs { contact_area } else { frac },
        if tiny_abs { o.min_bed_contact_mm2 } else { o.min_bed_contact_frac },
        if tiny_abs { "mm^2" } else { "ratio" },
        loc,
        format!(
            "Only {contact_area:.1} mm^2 touches the bed ({:.1}% of the {foot_area:.0} mm^2 footprint), around {}: the part may detach or tip mid-print.",
            100.0 * frac,
            fmt_pt(loc)
        ),
        "Reorient so a large flat face sits on the bed, flatten the base locally (a 0.5 mm flat on a round bottom), or add a brim/raft.",
    )]
}
