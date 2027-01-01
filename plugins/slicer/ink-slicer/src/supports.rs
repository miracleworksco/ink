//! Collision-free SDF-native organic tree supports + First-Class AI "Designed Supports".
//!
//! Two complementary paradigms unified on the exact Ink SDF:
//! - **Auto (`SupportMode::Auto`)**: exact SDF overhang target detection (excluding real printable
//!   bridges), collision-free organic tree routing to the build plate (or flat upward-facing part
//!   decks with bottom interfaces when bed routes are blocked), dense stepped-in top interfaces
//!   (including geometry studies for zero-gap dissimilar-material contacts), and flared bed feet
//!   with outward brim.
//! - **Designed (`SupportMode::Designed`)**: AI-authored breakaway supports (Slant-3D fins,
//!   cradles, snap-off tabs, sacrificial stabilizers) declared right in `.ink` via
//!   `(attr role "support")` / `(attr role "support-interface")` or `--support-body` /
//!   `--support-interface-body`, automatically trimmed with exact XY/Z breakaway clearances so
//!   they never weld into the part's outer walls.
//! - **Hybrid (`SupportMode::Hybrid`)**: designed supports satisfy every overhang they physically
//!   support, and SDF-native auto trees fill in only the remaining uncovered overhangs while
//!   routing around both the part and the designed supports.
//!
//! [`verify_supports`] and [`verify_supports_with_scene`] re-read emitted G-code independently
//! from text and check contact, clearance, zero illegal penetration, anchoring, and stability
//! against the exact SDF.

pub(crate) mod beads;
pub(crate) use beads::{ANCHOR_PLAN_MARGIN_MM, segment_capsule_interval};
mod config;
mod designed;
mod guide;
mod slice;
mod targets;
mod tree;
mod verify;

use crate::error::Result;
use crate::plan::PrintPlan;
use crate::risk::RiskReport;
use crate::sdf::SdfField;
pub use config::{
    SupportConfig, SupportLayer, SupportMode, SupportNode, SupportPath, SupportPlan, SupportSource,
    SupportTarget, TargetKind,
};
pub use designed::{
    DesignedSupportBody, DesignedSupportRole, SupportBodySpec, SupportScene, SupportSceneOutput,
    plan_supports_for_scene, slice_scene_with_supports_and_verify,
};
pub use targets::{find_support_targets, find_support_targets_checked};
pub use tree::plan_supports;
pub use verify::verify_supports_trace;
pub use verify::{
    SupportVerification, UncoveredRegion, verify_supports, verify_supports_with_scene,
};

/// Keep the material requirement on the plan, even after the support configuration
/// is gone. Bare geometry can still be compiled for support clearance measurements.
pub fn add_supports_to_plan(
    plan: &PrintPlan,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> PrintPlan {
    let mut out = support_geometry(plan, supports, cfg);
    if let Ok((program, _)) = crate::program::MachineProgram::compile(&out, None, None) {
        program.project_layers(&mut out);
    }
    out
}

pub fn support_geometry(
    plan: &PrintPlan,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> PrintPlan {
    let mut out = slice::add_supports_to_plan(plan, supports, cfg);
    out.settings.support_width_mm = Some(supports.line_width_mm);
    out.settings.requires_distinct_interface |= cfg.is_zero_gap_top() || cfg.is_zero_gap_bottom();
    out
}

/// Neither the single-material writer nor the zone scheduler assigns a separate
/// tool to support interfaces. A dual-nozzle machine alone cannot satisfy this.
pub fn check_interface_schedule(requires_distinct_interface: bool) -> Result<()> {
    if requires_distinct_interface {
        return Err(crate::SlicerError::InvalidConfig(
            "zero-gap supports require a multi-material tool schedule depositing a distinct interface material. Use a positive support gap for single-material output.".into(),
        ));
    }
    Ok(())
}

/// A part sliced with tree supports and verified.
#[derive(Clone, Debug)]
pub struct SupportOutput {
    /// The print plan with support toolpaths in their layers.
    pub plan: PrintPlan,
    pub report: RiskReport,
    pub supports: SupportPlan,
    pub gcode: String,
    /// Planned volume of the part plus its supports.
    pub planned_volume_mm3: f64,
    pub verification: SupportVerification,
}

/// Slice the part, grow tree supports under what its `RiskReport` and SDF say needs them,
/// compile part and supports together, and verify the supports from the G-code.
pub fn slice_with_supports_and_verify(
    sdf: &SdfField,
    config: &crate::profile::SliceConfig,
    cfg: &SupportConfig,
) -> Result<SupportOutput> {
    let mut stage1 = crate::plan::plan_geometry(sdf, config, &Default::default())?;
    let supports = plan_supports(sdf, &stage1.plan, &stage1.report, cfg)?;
    stage1.plan = support_geometry(&stage1.plan, &supports, cfg);
    let (gcode, trace, totals) =
        crate::program::MachineProgram::compile_checked(&mut stage1, None)?;
    let mut plan = stage1.plan;
    let verification =
        verify::verify_supports_inner(&trace, sdf, &[], &plan, &stage1.report, &supports, cfg)?;
    totals.apply(&mut plan, &mut stage1.report.summary)?;
    Ok(SupportOutput {
        planned_volume_mm3: crate::nonplanar::plan_volume_mm3(&plan),
        plan,
        report: stage1.report,
        supports,
        gcode,
        verification,
    })
}
