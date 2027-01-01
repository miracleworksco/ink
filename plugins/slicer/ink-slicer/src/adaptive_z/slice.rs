//! Adaptive Stage 1 planning, the slice-and-verify pipeline and the adaptive G-code verifier.

use super::schedule::adaptive_schedule;
use super::surface::{bounds_from_tops, verifier_scan};
use super::{
    AdaptiveSliceOutput, AdaptiveStage1, AdaptiveVerificationReport, MAX_LAYER_HEIGHT_STEP_MM,
    SHELF_Z_TOLERANCE_MM, layer_height_bounds_mm, target_cusp_mm,
};
use crate::error::Result;
use crate::motion_quality::MotionQualityConfig;
use crate::program::{
    MachineProgram,
    reader::{Program, parse_program},
};

use crate::plan::{LayerPlan, PathSegment, PrintPlan, SliceStage1, plan_layer_schedule};
use crate::profile::SliceConfig;
use crate::sdf::SdfField;
use crate::verify::{
    Body, VerificationReport, adaptive_part_lines, source, verify_body, verify_trace,
};
use rayon::prelude::*;

/// Stage 1 with adaptive layers: slice every layer at its own height and mid-plane.
pub fn plan_adaptive_print(sdf: &SdfField, config: &SliceConfig) -> Result<AdaptiveStage1> {
    plan_adaptive_print_with_quality(sdf, config, &MotionQualityConfig::default())
}

/// [`plan_adaptive_print`] with Layer 2 motion quality, through the same per-layer pipeline as
/// [`plan_print_with_quality`](crate::plan::plan_print_with_quality): seams, elephant-foot
/// compensation, overhang slowdown and fan measured against the adaptive layer actually below,
/// bridges detected on the adaptive layers, kinematic timing and the cooling curve. The plan
/// carries `quality`, so the G-code also gets per-feature acceleration and jerk, Z-hop and the
/// filament flow ratio. Every top and bottom skin stays at least three layers thick.
pub fn plan_adaptive_print_with_quality(
    sdf: &SdfField,
    config: &SliceConfig,
    quality: &MotionQualityConfig,
) -> Result<AdaptiveStage1> {
    let mut result = adaptive_geometry(sdf, config, quality)?;
    let mut stage = SliceStage1 {
        plan: result.plan,
        report: result.report,
    };
    stage.preview()?;
    result.plan = stage.plan;
    result.report = stage.report;
    Ok(result)
}

pub fn adaptive_geometry(
    sdf: &SdfField,
    config: &SliceConfig,
    quality: &MotionQualityConfig,
) -> Result<AdaptiveStage1> {
    quality.validate()?;
    let schedule = adaptive_schedule(sdf, config)?;
    let mut settings = config.derive()?;
    let placed = sdf.placed_on_bed(&config.machine)?;
    settings.layer_height_mm = schedule
        .layers
        .iter()
        .map(|l| l.layer_height_mm)
        .fold(0.0, f64::max);
    let slots: Vec<(f64, f64, f64)> = schedule
        .layers
        .iter()
        .map(|l| (l.z_sample, l.z_top, l.layer_height_mm))
        .collect();
    let SliceStage1 { plan, report } =
        plan_layer_schedule(sdf, &placed, config, settings, quality, &slots, 3.0)?;
    Ok(AdaptiveStage1 {
        plan,
        report,
        schedule,
    })
}

/// Plan with adaptive layers, compile G-code and verify it independently.
pub fn adaptive_slice_and_verify(
    sdf: &SdfField,
    config: &SliceConfig,
) -> Result<AdaptiveSliceOutput> {
    let AdaptiveStage1 {
        plan,
        report,
        schedule,
    } = adaptive_geometry(sdf, config, &Default::default())?;
    let mut stage = SliceStage1 { plan, report };
    let (gcode, trace, totals) = MachineProgram::compile_checked(&mut stage, None)?;
    let SliceStage1 {
        mut plan,
        mut report,
    } = stage;
    let verification = verify_adaptive_trace(&trace, sdf, &plan)?;
    totals.apply(&mut plan, &mut report.summary)?;
    Ok(AdaptiveSliceOutput {
        plan,
        report,
        schedule,
        gcode,
        verification,
    })
}

/// The G-code of one layer: everything after the previous layer's last deposit up to its own.
struct LayerChunk {
    z: f64,
    moves: std::ops::Range<usize>,
    deposits: bool,
}

/// Derive layers from motion alone. A lift that lands before deposition is a hop.
/// Keep the wipe/retract after the previous layer's last bead with its reprime.
fn split_layers(trace: &Program) -> Vec<LayerChunk> {
    let moves = &trace.moves;
    let mut low = f64::INFINITY;
    let mut starts = Vec::new();
    for (i, m) in moves.iter().enumerate().rev() {
        if m.z_word && !m.x_word && !m.y_word && low >= m.to[2] - 1e-6 {
            starts.push((i, m.to[2]));
        }
        low = if m.extrudes() {
            f64::INFINITY
        } else {
            low.min(m.to[2])
        };
    }
    let mut chunks: Vec<LayerChunk> = Vec::new();
    for (i, z) in starts.into_iter().rev() {
        let mut cut = i;
        if let Some(prev) = chunks.last_mut() {
            if z <= prev.z + 1e-6 {
                continue;
            }
            let a = prev.moves.start;
            if let Some(d) = moves[a..i].iter().rposition(|m| m.extrudes()) {
                cut = a + d + 1;
            }
            prev.moves.end = cut;
        }
        chunks.push(LayerChunk {
            z,
            moves: cut..moves.len(),
            deposits: false,
        });
    }
    for c in &mut chunks {
        c.deposits = moves[c.moves.clone()].iter().any(|m| m.extrudes());
    }
    while chunks.last().is_some_and(|c| !c.deposits) {
        chunks.pop();
    }
    chunks
}

/// Verify adaptive G-code from its text alone. Layer heights are read back from the Z moves
/// (never from comments or the plan) and checked against the nozzle bounds and the step limit.
/// Each layer is then held to the fixed-height verifier at its own parsed height: walls, holes
/// and corners against the exact SDF on that layer's mid-plane, the flow cap on every move, and
/// extruded volume against what the planned paths need at that height. Finally the surface is
/// re-sampled on a different grid than the planner used, for cusp error and shelf landing.
pub fn verify_adaptive_gcode(
    gcode: &str,
    sdf: &SdfField,
    plan: &PrintPlan,
) -> Result<AdaptiveVerificationReport> {
    verify_adaptive_trace(&parse_program(gcode), sdf, plan)
}
pub fn verify_adaptive_trace(
    trace: &Program,
    sdf: &SdfField,
    plan: &PrintPlan,
) -> Result<AdaptiveVerificationReport> {
    verify_layers(trace, sdf, plan, None)
}

/// Both reports for the variable-width gate, sharing the whole-job connectivity check.
pub fn verify_adaptive_with_physical(
    trace: &Program,
    sdf: &SdfField,
    plan: &PrintPlan,
) -> Result<(AdaptiveVerificationReport, VerificationReport)> {
    let physical = verify_trace(trace, sdf, plan, crate::nonplanar::plan_volume_mm3(plan))?;
    let adaptive = verify_layers(trace, sdf, plan, Some(&physical))?;
    Ok((adaptive, physical))
}

fn verify_layers(
    trace: &Program,
    sdf: &SdfField,
    plan: &PrintPlan,
    physical: Option<&VerificationReport>,
) -> Result<AdaptiveVerificationReport> {
    let trace = &*trace.on(&plan.machine);
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let (h_min, h_max) = layer_height_bounds_mm(plan.machine.nozzle_diameter_mm)?;
    let target = target_cusp_mm(plan.intent);
    let mut failures: Vec<_> = trace.rejection().into_iter().collect();
    // Source regions are obligations of the whole job, never of each layer.
    let coverage = match physical {
        Some(report) => source::Coverage {
            missing: report.missing_regions.clone(),
            undecided: report.undecided_source_boxes,
            attached_edge_mm: report.attached_edge_mm,
        },
        None => source::check(trace, sdf, plan),
    };
    for label in coverage.missing {
        failures.push(source::diagnosis(&label));
    }
    let chunks = split_layers(trace);
    let tops: Vec<f64> = chunks.iter().map(|c| c.z).collect();
    let bounds = bounds_from_tops(&tops);
    let heights: Vec<f64> = bounds.windows(2).map(|w| w[1] - w[0]).collect();
    // Z words carry four decimals, so a parsed height is good to 1e-4 mm.
    let tol = 1.5e-4;
    if chunks.is_empty() {
        failures.push("parsed zero depositing layers from G-code".into());
    }
    if chunks.len() > plan.layers.len()
        || plan.layers[chunks.len().min(plan.layers.len())..]
            .iter()
            .any(layer_deposits)
    {
        failures.push(format!(
            "parsed {} layers but the plan has {}",
            chunks.len(),
            plan.layers.len()
        ));
    }
    for (k, &h) in heights.iter().enumerate() {
        if h < h_min - tol || h > h_max + tol {
            failures.push(format!(
                "layer {k} height {h:.4} mm is outside the nozzle range {h_min:.3}..{h_max:.3} mm"
            ));
        }
    }
    let max_step = heights
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f64::max);
    if max_step > MAX_LAYER_HEIGHT_STEP_MM + 2.0 * tol {
        failures.push(format!("layer height changes by {max_step:.4} mm between neighbours (limit {MAX_LAYER_HEIGHT_STEP_MM} mm)"));
    }

    let per_layer: Vec<_> = chunks
        .par_iter()
        .zip(&heights)
        .zip(&plan.layers)
        .filter(|((chunk, _), layer)| chunk.deposits || layer_deposits(layer))
        .map(|((chunk, &h), layer)| {
            let mut one = PrintPlan {
                part_name: plan.part_name.clone(),
                bed_bounds_mm: plan.bed_bounds_mm,
                bed_offset_mm: plan.bed_offset_mm,
                machine: plan.machine.clone(),
                material: plan.material.clone(),
                intent: plan.intent,
                infill_pattern: plan.infill_pattern,
                settings: plan.settings.clone(),
                motion_quality: plan.motion_quality.clone(),
                layers: vec![layer.clone()],
            };
            // Held at its own parsed height, as the only layer of `one`: first-layer rules
            // (initial line width, elephant-foot compensation) apply to it only if it is the
            // print's layer 0.
            one.settings.layer_height_mm = h;
            one.settings.initial_layer_height_mm = None;
            if layer.index > 0 {
                one.settings.initial_layer_line_width_mm = None;
                one.motion_quality.elephant_foot_compensation_mm = 0.0;
            }
            let expected: f64 = layer
                .paths
                .iter()
                .flat_map(|p| p.segments.iter().map(move |s| (p.role, s)))
                .map(|(role, seg)| match *seg {
                    PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => {
                        seg.length_mm()
                            * crate::ops::planar_area(
                                role,
                                width_mm,
                                h,
                                plan.motion_quality.bridge_flow_ratio,
                            )
                    }
                    PathSegment::Travel { .. } => 0.0,
                })
                .sum();
            let moves = &trace.moves[chunk.moves.clone()];
            let start = chunk
                .moves
                .start
                .checked_sub(1)
                .map_or(0, |i| trace.moves[i].line + 1);
            let end = moves.last().map_or(start, |m| m.line + 1);
            let controls = &trace.controls[trace.controls.partition_point(|(i, _)| *i < start)
                ..trace.controls.partition_point(|(i, _)| *i < end)];
            let layer_trace = Program {
                moves: moves.to_vec(),
                controls: controls.to_vec(),
                line_count: end - start,
                ..Default::default()
            };
            verify_body(&layer_trace, sdf, &one, expected, Body::Layer)
                .map(|rep| (layer.index, rep))
        })
        .collect::<Result<_>>()?;

    let mut report = AdaptiveVerificationReport {
        passed: false,
        failure_reasons: Vec::new(),
        separate_part_lines: match physical {
            Some(report) => report.separate_part_lines,
            None => adaptive_part_lines(trace, &placed, plan),
        },
        fill_mismatches: Vec::new(),
        attached_edge_mm: coverage.attached_edge_mm,
        undecided_source_boxes: coverage.undecided,
        parsed_layer_count: chunks.len(),
        min_layer_height_mm: heights.iter().copied().fold(f64::INFINITY, f64::min),
        max_layer_height_mm: heights.iter().copied().fold(0.0, f64::max),
        max_height_step_mm: max_step,
        flow_violations: 0,
        max_observed_flow_mm3_s: 0.0,
        max_allowed_flow_mm3_s: plan.machine.max_volumetric_flow_mm3_s,
        parsed_volume_mm3: 0.0,
        expected_volume_mm3: 0.0,
        volume_rel_error: 0.0,
        max_layer_volume_rel_error: 0.0,
        outer_wall_max_error_mm: 0.0,
        outer_wall_worst_xy_z: None,
        sharp_corner_max_error_mm: 0.0,
        hole_max_error_mm: 0.0,
        constrained_hole_max_error_mm: 0.0,
        hole_worst_xy_z: None,
        target_cusp_mm: target,
        quality: verifier_scan(&placed, &plan.machine).quality(&bounds, h_min, target),
    };
    let mut failed_layers = 0usize;
    for (index, rep) in &per_layer {
        report.flow_violations += rep.flow_violations;
        report.max_observed_flow_mm3_s = report
            .max_observed_flow_mm3_s
            .max(rep.max_observed_flow_mm3_s);
        report.parsed_volume_mm3 += rep.parsed_volume_mm3;
        report.expected_volume_mm3 +=
            rep.planned_volume_mm3 * plan.motion_quality.filament_flow_ratio;
        report.max_layer_volume_rel_error =
            report.max_layer_volume_rel_error.max(rep.volume_rel_error);
        if rep.outer_wall_worst_xy_z.is_some()
            && (report.outer_wall_worst_xy_z.is_none()
                || rep.outer_wall_max_error_mm > report.outer_wall_max_error_mm)
        {
            report.outer_wall_worst_xy_z = rep.outer_wall_worst_xy_z;
        }
        report.outer_wall_max_error_mm = report
            .outer_wall_max_error_mm
            .max(rep.outer_wall_max_error_mm);
        report.sharp_corner_max_error_mm = report
            .sharp_corner_max_error_mm
            .max(rep.sharp_corner_max_error_mm);
        if rep.hole_worst_xy_z.is_some()
            && (report.hole_worst_xy_z.is_none()
                || rep.hole_max_error_mm > report.hole_max_error_mm)
        {
            report.hole_worst_xy_z = rep.hole_worst_xy_z;
        }
        report.hole_max_error_mm = report.hole_max_error_mm.max(rep.hole_max_error_mm);
        report.constrained_hole_max_error_mm = report
            .constrained_hole_max_error_mm
            .max(rep.constrained_hole_max_error_mm);
        if report.fill_mismatches.is_empty() && !rep.fill_mismatches.is_empty() {
            report.fill_mismatches.clone_from(&rep.fill_mismatches);
        }
        if !rep.passed {
            failed_layers += 1;
            if failed_layers <= 5 {
                failures.push(format!("layer {index}: {}", rep.failure_reasons.join("; ")));
            }
        }
    }
    if failed_layers > 5 {
        failures.push(format!("{} more layers failed", failed_layers - 5));
    }
    if report.expected_volume_mm3 > 1e-6 {
        report.volume_rel_error = (report.parsed_volume_mm3 - report.expected_volume_mm3).abs()
            / report.expected_volume_mm3;
    }

    let q = &report.quality;
    if q.cusp_target_violations > 0 {
        failures.push(format!("{} surface samples exceed the {target:.3} mm cusp target on layers that could have been thinner", q.cusp_target_violations));
    }
    for shelf in q
        .shelves
        .iter()
        .filter(|s| s.reachable && s.z_error_mm > SHELF_Z_TOLERANCE_MM)
    {
        failures.push(format!(
            "flat face at z = {:.4} mm is missed by {:.4} mm (nearest layer top {:.4} mm)",
            shelf.z_mm, shelf.z_error_mm, shelf.nearest_layer_z_mm
        ));
    }

    report.passed = failures.is_empty();
    report.failure_reasons = failures;
    Ok(report)
}

fn layer_deposits(layer: &LayerPlan) -> bool {
    layer
        .paths
        .iter()
        .flat_map(|p| &p.segments)
        .any(|s| !matches!(s, PathSegment::Travel { .. }))
}
