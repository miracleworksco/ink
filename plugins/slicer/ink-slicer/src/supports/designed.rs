//! First-class AI "Designed Supports": multi-body `.ink` loading, exact SDF breakaway trimming,
//! support-grade thin-fin / cradle slicing, and `Auto` / `Designed` / `Hybrid` orchestration.

mod scene;
mod slice;
mod trim;

pub use scene::{DesignedSupportBody, DesignedSupportRole, SupportBodySpec, SupportScene};

use self::slice::slice_designed_supports;
use super::beads::{ClearanceRule, evaluate_target_coverage};
use super::config::{
    SupportConfig, SupportLayer, SupportMode, SupportPath, SupportPlan, SupportTarget,
};
use super::slice::order_support_paths;
use super::support_geometry;
use super::targets::{find_support_targets_with_bridges, hyp};
use super::tree::{plan_auto_trees, support_layers_volume_mm3};
use super::verify::{SupportVerification, verify_supports_trace};
use crate::error::Result;
use crate::plan::PrintPlan;
use crate::risk::RiskReport;
use crate::sdf::SdfField;
use std::collections::HashMap;

/// A part sliced with supports (auto, designed, or hybrid) and independently verified.
#[derive(Clone, Debug)]
pub struct SupportSceneOutput {
    pub plan: PrintPlan,
    pub report: RiskReport,
    pub supports: SupportPlan,
    pub gcode: String,
    pub planned_volume_mm3: f64,
    pub verification: SupportVerification,
}

/// Plan supports for a [`SupportScene`] according to `cfg.mode` (`Auto`, `Designed`, or `Hybrid`).
pub fn plan_supports_for_scene(
    scene: &SupportScene,
    plan: &PrintPlan,
    report: &RiskReport,
    cfg: &SupportConfig,
) -> Result<SupportPlan> {
    cfg.validate()?;
    scene.validate_alignment(&plan.machine)?;
    let placed_part = scene.part.placed_on_bed(&plan.machine)?;
    let lh = plan.settings.layer_height_mm;
    let width = cfg.width(plan);
    let threshold = cfg
        .overhang_threshold_deg
        .unwrap_or(report.overhang_threshold_deg);

    if cfg.mode == SupportMode::Auto || scene.supports.is_empty() {
        return super::tree::plan_supports(&scene.part, plan, report, cfg);
    }

    let (all_targets, _unresolved, excluded_bridge_pts) = find_support_targets_with_bridges(
        &placed_part,
        plan,
        report,
        threshold,
        cfg.target_sample_mm,
        lh,
        cfg.exclude_bridges,
    );
    let excluded_bridge_targets = excluded_bridge_pts.len();

    let placed_supports: Vec<(String, DesignedSupportRole, SdfField)> = scene
        .supports
        .iter()
        .map(|b| {
            Ok((
                b.name.clone(),
                b.role,
                b.field.placed_on_bed(&plan.machine)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;

    let rule = ClearanceRule::new(&all_targets, cfg, lh, 1e-3);
    let (designed_layers, designed_grids) =
        slice_designed_supports(&placed_part, &placed_supports, plan, cfg, width, &rule);
    let designed_volume_mm3 = support_layers_volume_mm3(&designed_layers, plan, width);

    // Measure which overhang/island targets are physically supported by the designed supports.
    let covered_by_designed =
        targets_covered_by_layers(&placed_part, &all_targets, &designed_layers, cfg, lh);
    let designed_covered_targets = covered_by_designed.iter().filter(|&&c| c).count();

    if cfg.mode == SupportMode::Designed {
        let mut out = SupportPlan::empty(
            SupportMode::Designed,
            all_targets,
            excluded_bridge_targets,
            width,
            threshold,
        );
        out.designed_covered_targets = designed_covered_targets;
        out.layers = designed_layers;
        out.volume_mm3 = designed_volume_mm3;
        out.designed_volume_mm3 = designed_volume_mm3;
        return Ok(out);
    }

    // Hybrid mode: grow SDF-native auto trees ONLY for the targets not yet covered by designed
    // supports, routing around both the part and the designed support bodies.
    let remaining_targets: Vec<SupportTarget> = all_targets
        .iter()
        .zip(&covered_by_designed)
        .filter(|(_, c)| !**c)
        .map(|(t, _)| t.clone())
        .collect();
    let obs_refs: Vec<&SdfField> = placed_supports.iter().map(|(_, _, f)| f).collect();
    let auto = plan_auto_trees(
        &placed_part,
        plan,
        &all_targets,
        &remaining_targets,
        &obs_refs,
        Some(&designed_grids),
        cfg,
        width,
    )?;

    let auto_covered_flags =
        targets_covered_by_layers(&placed_part, &remaining_targets, &auto.layers, cfg, lh);
    let auto_covered_targets = auto_covered_flags.iter().filter(|&&c| c).count();
    let merged_layers = merge_support_layers(designed_layers, auto.layers);
    let total_volume = designed_volume_mm3 + auto.volume_mm3;

    Ok(SupportPlan {
        mode: SupportMode::Hybrid,
        targets: all_targets,
        excluded_bridge_targets,
        designed_covered_targets,
        auto_covered_targets,
        tips_mm: auto.tips_mm,
        unsupported_tips_mm: auto.unsupported_tips_mm,
        nodes: auto.nodes,
        roots: auto.roots,
        part_resting_roots: auto.part_resting_roots,
        branch_count: auto.branch_count,
        layers: merged_layers,
        line_width_mm: width,
        volume_mm3: total_volume,
        designed_volume_mm3,
        auto_volume_mm3: auto.volume_mm3,
        overhang_threshold_deg: threshold,
    })
}

/// Slice a [`SupportScene`] with supports (auto, designed, or hybrid), compile G-code, and run
/// independent support verification.
pub fn slice_scene_with_supports_and_verify(
    scene: &SupportScene,
    config: &crate::profile::SliceConfig,
    quality: &crate::motion_quality::MotionQualityConfig,
    cfg: &SupportConfig,
) -> Result<SupportSceneOutput> {
    let mut stage1 = crate::plan::plan_geometry(&scene.part, config, quality)?;
    let supports = plan_supports_for_scene(scene, &stage1.plan, &stage1.report, cfg)?;
    stage1.plan = support_geometry(&stage1.plan, &supports, cfg);
    let (gcode, trace, totals) =
        crate::program::MachineProgram::compile_checked(&mut stage1, None)?;
    let mut plan = stage1.plan;
    let verification = verify_supports_trace(&trace, scene, &plan, &stage1.report, &supports, cfg)?;
    totals.apply(&mut plan, &mut stage1.report.summary)?;
    Ok(SupportSceneOutput {
        planned_volume_mm3: crate::nonplanar::plan_volume_mm3(&plan),
        plan,
        report: stage1.report,
        supports,
        gcode,
        verification,
    })
}

/// Check which targets on `part_placed` are physically supported by `layers` (using the exact same
/// region-aware underside contact geometry as `verify/contact.rs`).
fn targets_covered_by_layers(
    part_placed: &SdfField,
    targets: &[SupportTarget],
    layers: &[SupportLayer],
    cfg: &SupportConfig,
    lh: f64,
) -> Vec<bool> {
    if targets.is_empty() || layers.is_empty() {
        return vec![false; targets.len()];
    }
    let mut samples: Vec<[f64; 3]> = Vec::new();
    for l in layers {
        for p in &l.paths {
            if !p.interface {
                continue;
            }
            let mut pts = p.points.clone();
            if p.closed
                && let Some(&first) = pts.first()
            {
                pts.push(first);
            }
            for w in pts.windows(2) {
                let len = hyp(w[0], w[1]);
                let n = ((len / 0.4).ceil() as usize).clamp(1, 2000);
                for k in 0..=n {
                    let t = k as f64 / n as f64;
                    samples.push([
                        w[0][0] + t * (w[1][0] - w[0][0]),
                        w[0][1] + t * (w[1][1] - w[0][1]),
                        l.z_mm,
                    ]);
                }
            }
        }
    }
    let min_gap = if cfg.is_zero_gap_top() { -0.01 } else { 0.0 };
    evaluate_target_coverage(
        part_placed,
        targets,
        &samples,
        |&p| Some(p),
        cfg,
        lh,
        |z| z - 1e-4,
        min_gap,
    )
}

/// Merge designed support layers and auto tree support layers per layer index, ordering paths
/// nearest-first to keep travel minimal.
fn merge_support_layers(designed: Vec<SupportLayer>, auto: Vec<SupportLayer>) -> Vec<SupportLayer> {
    let mut by_idx: HashMap<usize, (f64, Vec<SupportPath>)> = HashMap::new();
    for l in designed.into_iter().chain(auto) {
        let entry = by_idx.entry(l.layer_index).or_insert((l.z_mm, Vec::new()));
        entry.1.extend(l.paths);
    }
    let mut keys: Vec<usize> = by_idx.keys().copied().collect();
    keys.sort_unstable();
    keys.into_iter()
        .filter_map(|idx| {
            let (z_mm, paths) = by_idx.remove(&idx)?;
            if paths.is_empty() {
                return None;
            }
            Some(SupportLayer {
                layer_index: idx,
                z_mm,
                paths: order_support_paths(paths),
            })
        })
        .collect()
}
