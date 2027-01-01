pub(crate) mod layer;
pub(crate) mod timing;
mod window;
pub use crate::program::ProgramAccounting;
mod types;
pub(crate) use types::WallTaper;

pub use types::{LayerPlan, PathRole, PathSegment, PrintPlan, SliceStage1, ToolPath};

use crate::error::{Result, SlicerError};
use crate::motion_quality::{MotionQualityConfig, bridge_paths_by_layer};
use crate::profile::{DerivedSettings, SliceConfig};
use crate::risk::{LayerRiskSample, PrintSummary, assemble_risk_report, filament_mass_g};
use crate::sdf::SdfField;
use layer::{LayerQuality, slice_layer_with};
/// Run Stage 1: direct SDF slicing into a structured `PrintPlan` + `RiskReport`.
pub fn plan_print(sdf: &SdfField, config: &SliceConfig) -> Result<SliceStage1> {
    plan_print_with_quality(sdf, config, &MotionQualityConfig::default())
}

/// [`plan_print`] with Layer 2 motion quality: seam strategy, first-layer elephant-foot
/// compensation, top-surface speed, overhang measurement (speed bands and fan marks) and
/// span-aligned bridge strands spliced in place of the skin under them. The returned plan
/// carries `quality`, so [`compile_gcode`](crate::gcode::compile_gcode) also applies per-feature
/// acceleration, bridge and overhang cooling, Z-hop and the filament flow ratio.
pub fn plan_print_with_quality(
    sdf: &SdfField,
    config: &SliceConfig,
    quality: &MotionQualityConfig,
) -> Result<SliceStage1> {
    let mut stage = plan_geometry(sdf, config, quality)?;
    stage.preview()?;
    Ok(stage)
}

/// Geometry-only entry for composing additional features before scheduling.
pub fn plan_geometry(
    sdf: &SdfField,
    config: &SliceConfig,
    quality: &MotionQualityConfig,
) -> Result<SliceStage1> {
    geometry_for_recipe(sdf, config, quality, &crate::intent::Recipe::default())
}

pub(crate) fn geometry_for_recipe(
    sdf: &SdfField,
    config: &SliceConfig,
    quality: &MotionQualityConfig,
    recipe: &crate::intent::Recipe,
) -> Result<SliceStage1> {
    quality.validate()?;
    let settings = config.derive()?;
    let placed = sdf.placed_on_bed(&config.machine)?;
    let (blo, bhi) = placed.bed_bounds();
    let part_height = bhi[2] - blo[2];
    if part_height < 0.05 {
        return Err(SlicerError::InvalidGeometry(format!(
            "part height ({part_height:.4} mm) is too thin to slice"
        )));
    }

    let lh0 = settings.layer0_height_mm();
    let lh = settings.layer_height_mm;
    let mut layer_count = 0usize;
    if 0.5 * lh0 < part_height - 1e-5 {
        layer_count = 1;
        while lh0 + (layer_count as f64 - 0.5) * lh < part_height - 1e-5 {
            layer_count += 1;
        }
    }
    if layer_count == 0 {
        layer_count = 1;
    }

    let slots: Vec<(f64, f64, f64)> = (0..layer_count).map(|i| settings.layer_z(i)).collect();
    let policies = recipe.layer_policies(&placed, config, &slots)?;
    schedule_with_policies(
        sdf, &placed, config, settings, quality, &slots, 0.0, &policies,
    )
}

/// Stage 1 over an explicit layer schedule: the one per-layer pipeline behind both uniform
/// ([`plan_print_with_quality`]) and adaptive
/// ([`plan_adaptive_print_with_quality`](crate::adaptive_z::plan_adaptive_print_with_quality))
/// planning. `slots` gives every layer's `(z_sample_mm, z_gcode_mm, height_mm)`; each layer is
/// sliced at its own height with the full Layer 2 motion quality (seams, elephant-foot
/// compensation, overhangs measured against the layer actually below, bridges detected on
/// these very layers), then flow-capped, timed and cooled by [`assemble_stage1_with_quality`].
/// Top and bottom skins are kept at least `min_skin_layers` layers thick. Callers validate
/// `quality` first.
pub(crate) fn plan_layer_schedule(
    sdf: &SdfField,
    placed: &SdfField,
    config: &SliceConfig,
    settings: DerivedSettings,
    quality: &MotionQualityConfig,
    slots: &[(f64, f64, f64)],
    min_skin_layers: f64,
) -> Result<SliceStage1> {
    schedule_with_policies(
        sdf,
        placed,
        config,
        settings,
        quality,
        slots,
        min_skin_layers,
        &[],
    )
}

fn schedule_with_policies(
    sdf: &SdfField,
    placed: &SdfField,
    config: &SliceConfig,
    settings: DerivedSettings,
    quality: &MotionQualityConfig,
    slots: &[(f64, f64, f64)],
    min_skin_layers: f64,
    policies: &[(SliceConfig, DerivedSettings)],
) -> Result<SliceStage1> {
    let per_layer = slice_schedule(
        sdf,
        placed,
        config,
        &settings,
        quality,
        slots,
        min_skin_layers,
        policies,
    )?;
    let bridge_cfg = quality.bridge_config(&config.machine);
    let mut stage1 = assemble_stage1_with_quality(placed, config, settings, per_layer, quality)?;
    stage1.report.unsupported_ledges = crate::bridge::unsupported_regions(
        placed,
        &stage1.plan,
        &bridge_cfg,
        &stage1.report.overhangs,
    )?
    .into_iter()
    .map(|(r, reach_mm, limit_mm)| crate::risk::UnsupportedLedge {
        layer_index: r.layer_index,
        z_mm: r.z_mm,
        xy_mm: r.worst_xy_mm(),
        area_mm2: r.area_mm2,
        bridge: r.exceeds_span,
        reach_mm,
        limit_mm,
    })
    .collect();
    Ok(stage1)
}

pub(crate) type PlannedLayer = (LayerPlan, LayerRiskSample, usize, usize);

/// Keep paths and risk observations together when a multi-material job
/// assigns local layers to spools before assembling each spool's report.
pub(crate) fn slice_schedule(
    sdf: &SdfField,
    placed: &SdfField,
    config: &SliceConfig,
    settings: &DerivedSettings,
    quality: &MotionQualityConfig,
    slots: &[(f64, f64, f64)],
    min_skin_layers: f64,
    policies: &[(SliceConfig, DerivedSettings)],
) -> Result<Vec<PlannedLayer>> {
    let variable = quality
        .variable_walls
        .as_ref()
        .map(|cfg| crate::arachne::BeadParams::new(config, cfg))
        .transpose()?;
    let use_arcs = settings.enable_arcs;
    let bed_cx = config.machine.bed_origin_mm[0] + 0.5 * config.machine.bed_size_mm[0];

    let bridge_cfg = quality.bridge_config(&config.machine);
    let bridges = if quality.enable_bridge_paths {
        bridge_paths_by_layer(sdf, config, settings, slots, &bridge_cfg)?
    } else {
        vec![Vec::new(); slots.len()]
    };

    // Slice the layers across the pool; order each one's features from where the layer below
    // ended, in layer order; then route it over that layer's beads. The window bounds the live
    // slice fields, which a layer holds from slicing until it is routed.
    let mut previous = None;
    let mut prev_layer_end: Option<[f64; 2]> = None;
    let per_layer = window::in_order_window(
        slots.len(),
        2 * rayon::current_num_threads(),
        |idx| {
            let (z_sample, z_gcode, h) = slots[idx];
            let z_below = if idx > 0 { slots[idx - 1].0 } else { 0.0 };
            let (config, settings) = policies
                .get(idx)
                .map_or((config, settings), |(c, s)| (c, s));
            let mut s = settings.for_layer(idx);
            s.layer_height_mm = h;
            s.top_skin_thickness_mm = s.top_skin_thickness_mm.max(min_skin_layers * h);
            s.bottom_skin_thickness_mm = s.bottom_skin_thickness_mm.max(min_skin_layers * h);
            let lq = LayerQuality {
                variable,
                q: quality,
                bridges: crate::motion_quality::LayerBridges {
                    paths: bridges[idx].iter().collect(),
                    pitch_mm: bridge_cfg.line_spacing_mm.max(bridge_cfg.line_width_mm),
                },
            };
            slice_layer_with(
                placed, config, &s, idx, z_sample, z_gcode, z_below, use_arcs, bed_cx, &lq,
            )
        },
        |_, (footprint, features, route)| {
            let (extrude_paths, exit) = features.order(prev_layer_end);
            if exit.is_some() {
                prev_layer_end = exit;
            }
            let below = previous.replace(footprint);
            move || route(extrude_paths, below)
        },
    );

    Ok(per_layer)
}

/// Assemble the nominal geometry and volume reference. Timing and cooling
/// depend on all features that will be present when the job is scheduled.
pub(crate) fn assemble_stage1_with_quality(
    placed: &SdfField,
    config: &SliceConfig,
    settings: DerivedSettings,
    per_layer: Vec<PlannedLayer>,
    quality: &MotionQualityConfig,
) -> Result<SliceStage1> {
    let lh = settings.layer_height_mm;
    let layer_count = per_layer.len();
    let part_height = placed.bed_bounds().1[2];

    let mut layers = Vec::with_capacity(layer_count);
    let mut risk_samples = Vec::with_capacity(layer_count);

    let mut total_volume_mm3 = 0.0;
    let mut total_arcs = 0usize;
    let mut total_lines = 0usize;
    let mut total_travels = 0usize;
    let mut total_retracts = 0usize;
    let mut max_flow = 0.0f64;
    let mut graded_infill_segments = 0usize;
    let mut thin_wall_segments = 0usize;

    let mut motion_quality = quality.clone();
    if let Some(p) = &config.process_overrides {
        motion_quality.close_fan_first_layers =
            quality.close_fan_first_layers.or(p.close_fan_first_layers);
        motion_quality.slow_down_min_speed_mm_s = quality
            .slow_down_min_speed_mm_s
            .or(p.slow_down_min_speed_mm_s);
    }
    for (layer, risk_sample, graded_cnt, thin_seg_cnt) in per_layer {
        graded_infill_segments += graded_cnt;
        thin_wall_segments += thin_seg_cnt;
        // Tally summary metrics from the finalized layer.
        for path in &layer.paths {
            for seg in &path.segments {
                match *seg {
                    PathSegment::Line {
                        width_mm,
                        feed_mm_s,
                        ..
                    }
                    | PathSegment::Arc {
                        width_mm,
                        feed_mm_s,
                        ..
                    } => {
                        let len = seg.length_mm();
                        let area = crate::ops::planar_area(
                            path.role,
                            width_mm,
                            layer.layer_height_mm,
                            quality.bridge_flow_ratio,
                        );
                        total_volume_mm3 += len * area;
                        max_flow = max_flow.max(feed_mm_s * area);
                        if matches!(seg, PathSegment::Line { .. }) {
                            total_lines += 1;
                        } else {
                            total_arcs += 1;
                        }
                    }
                    PathSegment::Travel { retract, .. } => {
                        total_travels += 1;
                        if retract {
                            total_retracts += 1;
                        }
                    }
                }
            }
        }

        layers.push(layer);
        risk_samples.push(risk_sample);
    }

    if total_lines + total_arcs == 0 {
        return Err(SlicerError::InvalidGeometry(format!(
            "selected layer height ({lh:.3} mm) misses part geometry (height {part_height:.3} mm): zero depositing moves generated"
        )));
    }

    let fil_area = config.material.filament_area_mm2();
    let filament_length_mm = if fil_area > 0.0 {
        total_volume_mm3 / fil_area
    } else {
        0.0
    };
    let summary = PrintSummary {
        layer_count: layers.len(),
        estimated_time_s: 0.,
        filament_length_mm,
        filament_volume_mm3: total_volume_mm3,
        filament_mass_g: filament_mass_g(total_volume_mm3, &config.material),
        total_arc_count: total_arcs,
        total_line_count: total_lines,
        total_travel_count: total_travels,
        retract_count: total_retracts,
        max_volumetric_flow_mm3_s: max_flow,
        graded_infill_segments,
        thin_wall_segments,
    };

    let report = assemble_risk_report(
        &risk_samples,
        Vec::new(),
        summary,
        config.machine.nozzle_diameter_mm,
        config.overhang_threshold_deg,
        lh,
    );

    let plan = PrintPlan {
        part_name: placed.name.clone(),
        bed_bounds_mm: placed.bed_bounds(),
        bed_offset_mm: placed.bed_offset(),
        machine: config.machine.clone(),
        material: config.material.clone(),
        intent: config.intent,
        infill_pattern: config.infill_pattern,
        settings,
        motion_quality,
        layers,
    };

    Ok(SliceStage1 { plan, report })
}

impl SliceStage1 {
    /// Compatibility for callers asking for a standalone planar plan. The CLI
    /// composes geometry first and projects only the finished job.
    pub(crate) fn preview(&mut self) -> Result<usize> {
        let (program, _) = crate::program::MachineProgram::compile(&self.plan, None, None)?;
        program.project(self);
        let totals = program.accounting(&self.plan, &self.report.summary);
        self.report.summary.estimated_time_s = totals.summary.estimated_time_s;
        self.report.summary.max_volumetric_flow_mm3_s = totals.summary.max_volumetric_flow_mm3_s;
        Ok(totals.flow_violations)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_island_checks_the_actual_previous_slice() {
        // The island begins between the previous mid-plane (0.10) and
        // the plane inferred by subtracting the new thickness (0.13).
        let sdf = SdfField::from_ink_str(
            r#"(import "std")
            (body coupon (shape (min (move (box 5 5 0.34) 0 0 0.17)
                                    (move (box 4 4 0.225) 10 0 0.2275))))
            (assembly root (instance coupon coupon))"#,
            "coupon",
            std::path::Path::new("."),
            None,
        )
        .unwrap();
        let config = SliceConfig::default();
        let stage = plan_layer_schedule(
            &sdf,
            &sdf.placed_on_bed(&config.machine).unwrap(),
            &config,
            config.derive().unwrap(),
            &MotionQualityConfig::default(),
            &[(0.10, 0.20, 0.20), (0.27, 0.34, 0.14)],
            0.,
        )
        .unwrap();
        assert_eq!(stage.report.floating_islands.len(), 1);
        assert_eq!(stage.report.floating_islands[0].layer_index, 1);
        assert_eq!(stage.report.overhangs.len(), 1);
    }

    #[test]
    fn small_bores_and_straight_fins_use_long_moves() {
        let sdf = SdfField::from_ink_str(
            r#"(import "std")
            (body coupon (shape (min (subtract (box 12 12 1) (cylinder-z 0.5 2))
                                    (move (box 12 0.35 1) 0 9 0))))
            (assembly root (instance coupon coupon))"#,
            "coupon",
            std::path::Path::new("."),
            None,
        )
        .unwrap();
        let stage = crate::slice_and_verify(&sdf, &SliceConfig::default()).unwrap();
        assert!(
            stage.verification.passed,
            "{:?}",
            stage.verification.failure_reasons
        );
        let paths = &stage.plan.layers[2].paths;
        let segments = |role| {
            paths
                .iter()
                .filter(|p| p.role == role)
                .flat_map(|p| &p.segments)
                .collect::<Vec<_>>()
        };
        let fin = segments(PathRole::ThinWall);
        assert_eq!(fin.len(), 1);
        assert!((fin[0].length_mm() - 11.65).abs() < 0.001);
        let bore = segments(PathRole::HoleOuterWall);
        assert_eq!(bore.len(), 2);
        assert!(
            bore.iter()
                .all(|s| matches!(s, PathSegment::Arc { ccw: false, .. }))
        );
    }
}
