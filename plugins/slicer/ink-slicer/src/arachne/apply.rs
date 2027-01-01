//! Public compatibility entry and geometry statistics.
use super::params::{ArachneConfig, BeadParams};
use crate::error::Result;
use crate::plan::{PathRole, PathSegment, SliceStage1};
use crate::profile::SliceConfig;
use crate::sdf::SdfField;
use serde::{Deserialize, Serialize};

/// Per-layer Arachne statistics.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArachneLayerStats {
    pub layer_index: usize,
    pub relaid_loops: usize,
    pub replaced_thin_paths: usize,
    pub medial_samples: usize,
    pub medial_beads: usize,
    pub medial_length_mm: f64,
    pub min_width_mm: f64,
    pub max_width_mm: f64,
    /// Compatibility counter. Fill is now allocated after walls and never clipped.
    pub clipped_fill_segments: usize,
}

impl ArachneLayerStats {
    pub(super) fn note_widths(&mut self, ws: &[f64]) {
        for &w in ws {
            if self.min_width_mm == 0.0 || w < self.min_width_mm {
                self.min_width_mm = w;
            }
            self.max_width_mm = self.max_width_mm.max(w);
        }
    }
}

/// Whole-print Arachne summary.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArachneReport {
    pub params: Option<BeadParams>,
    pub layers_changed: usize,
    pub relaid_loops: usize,
    pub medial_beads: usize,
    pub medial_length_mm: f64,
    pub min_width_mm: f64,
    pub max_width_mm: f64,
    pub max_flow_mm3_s: f64,
    pub flow_violations: usize,
    pub layers: Vec<ArachneLayerStats>,
}

/// Compatibility for callers with a standalone planar stage. Re-plan its
/// schedule through the same entry as the CLI, before composing other features.
pub fn apply_arachne(
    sdf: &SdfField,
    config: &SliceConfig,
    stage1: &mut SliceStage1,
    acfg: &ArachneConfig,
) -> Result<ArachneReport> {
    if stage1.plan.layers.iter().any(|l| {
        l.nonplanar_trimmed
            || l.paths
                .iter()
                .any(|p| matches!(p.role, PathRole::Support | PathRole::SupportInterface))
    }) {
        return Err(crate::SlicerError::InvalidConfig(
            "select variable walls before adding supports or trimming for conformal finishing"
                .into(),
        ));
    }
    let bp = BeadParams::new(config, acfg)?;
    let placed = sdf.placed_on_bed(&config.machine)?;
    let mut quality = stage1.plan.motion_quality.clone();
    quality.variable_walls = Some(acfg.clone());
    let slots: Vec<_> = stage1
        .plan
        .layers
        .iter()
        .map(|l| (l.z_sample_mm, l.z_gcode_mm, l.layer_height_mm))
        .collect();
    let adaptive = slots
        .iter()
        .skip(1)
        .any(|l| (l.2 - stage1.plan.settings.layer_height_mm).abs() > 1e-8);
    let mut stage = crate::plan::plan_layer_schedule(
        sdf,
        &placed,
        config,
        stage1.plan.settings.clone(),
        &quality,
        &slots,
        if adaptive { 3. } else { 0. },
    )?;
    let mut report = wall_report(&stage, bp);
    if stage1.report.summary.estimated_time_s > 0. {
        report.flow_violations = stage.preview()?;
        report.max_flow_mm3_s = stage.report.summary.max_volumetric_flow_mm3_s;
    }
    *stage1 = stage;
    Ok(report)
}

pub fn wall_report(stage: &SliceStage1, bp: BeadParams) -> ArachneReport {
    let mut report = ArachneReport {
        params: Some(bp),
        ..Default::default()
    };
    for layer in &stage.plan.layers {
        let mut stats = ArachneLayerStats {
            layer_index: layer.index,
            ..Default::default()
        };
        for path in &layer.paths {
            match path.role {
                PathRole::ThinWall => {
                    stats.medial_beads += 1;
                    stats.medial_samples += path.segments.len();
                    stats.medial_length_mm += path
                        .segments
                        .iter()
                        .map(PathSegment::length_mm)
                        .sum::<f64>();
                }
                PathRole::OuterWall
                | PathRole::HoleOuterWall
                | PathRole::InnerWall
                | PathRole::HoleInnerWall
                    if path.target_iso_level_mm.is_none() =>
                {
                    stats.relaid_loops += 1
                }
                _ => continue,
            }
            for s in &path.segments {
                if let PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } = s {
                    stats.note_widths(&[*width_mm])
                }
            }
        }
        report.layers_changed += usize::from(stats.relaid_loops + stats.medial_beads > 0);
        report.relaid_loops += stats.relaid_loops;
        report.medial_beads += stats.medial_beads;
        report.medial_length_mm += stats.medial_length_mm;
        if stats.max_width_mm > 0.0 {
            if report.min_width_mm == 0.0 || stats.min_width_mm < report.min_width_mm {
                report.min_width_mm = stats.min_width_mm;
            }
            report.max_width_mm = report.max_width_mm.max(stats.max_width_mm);
        }
        report.layers.push(stats);
    }
    report
}
