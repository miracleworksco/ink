//! Direct-SDF Modern 3D Printer Slicer for `ink` implicit geometry.
//!
//! [`plan_print`] slices the exact [`SdfField`] into inspectable geometry and risks.
//! [`ops`] describes the physical deposits and schedules travel, flow and cooling
//! across the complete job. [`program::MachineProgram`] holds the quantized moves.
//! [`verify_gcode`] checks the independently decoded motion against the SDF
//! and machine limits.

pub mod adaptive_z;
pub mod arachne;
pub mod arc_fit;
pub mod bambu_3mf;
pub mod bridge;
pub mod cli;
pub mod contour;
pub mod error;
pub mod gcode;
pub mod infill;
pub mod intent;
pub mod motion_quality;
pub mod multimaterial;
pub mod nesting;
pub mod nonplanar;
pub mod ops;
pub mod orca_profile;
pub mod orient;
pub mod plan;
pub mod preview;
pub mod print_server;
pub mod profile;
pub mod program;
pub mod risk;
pub mod sdf;
pub mod seam;
pub mod spectrum;
pub mod supports;
pub mod thin_wall;
pub mod toolhead;
pub mod verify;

pub use adaptive_z::{
    AdaptiveLayer, AdaptiveSchedule, AdaptiveSliceOutput, AdaptiveStage1,
    AdaptiveVerificationReport, ShelfLanding, SurfaceQuality, adaptive_schedule,
    adaptive_slice_and_verify, measure_surface_quality, plan_adaptive_print,
    plan_adaptive_print_with_quality, verify_adaptive_gcode,
};
pub use bambu_3mf::{
    Bambu3mfOptions, Bambu3mfPackage, Bambu3mfVerification, BuildPlateType, X2dNozzleSlot,
    build_bambu_gcode_3mf, build_x2d_gcode_3mf, verify_bambu_3mf_against_core,
    verify_bambu_3mf_bytes, verify_bambu_3mf_bytes_for_bundle, verify_bambu_3mf_for_bundle,
    write_verified_bambu_gcode_3mf, write_verified_x2d_gcode_3mf,
};
pub use bridge::{
    BridgeAnalysis, BridgeConfig, BridgePath, BridgeRegionReport, BridgeStrand,
    BridgeVerificationReport, UnsupportedKind, detect_bridges, verify_bridges,
};
pub use error::{Result, SlicerError};
pub use gcode::compile_gcode;
pub use motion_quality::{MotionQualityConfig, OverhangSpan, SeamPosition};
pub use nesting::{
    NestConfig, NestLayout, NestPartInput, NestScene, NestSelection, NestedPlate, OverflowPart,
    PlacedPart, PlateLayout, SkippedPart, pack_parts, verify_plate_layout,
};
pub use orca_profile::{
    OrcaProfileLibrary, ProcessSpec, ProfileKind, ProfileSelection, ResolvedOrcaBundle,
};
pub use plan::{
    LayerPlan, PathRole, PathSegment, PrintPlan, SliceStage1, ToolPath, plan_print,
    plan_print_with_quality,
};
pub use profile::{
    BambuModel, BuiltInProfile, ControlQualification, DensityZone, DerivedSettings, GcodeFlavor,
    InfillPattern, MachineSpec, MaterialSpec, PlateDefinition, PrintIntent, ProcessOverrides,
    SliceConfig, bead_cross_section_area_mm2,
};
pub use risk::{
    FloatingIsland, OverhangZone, PrintSummary, RiskReport, ThermalHotspot, ThinWallWarning,
};
pub use sdf::SdfField;
pub use verify::{VerificationReport, verify_gcode};

/// Full two-stage slicing output combining Stage 1 plan/report, Stage 2 G-code,
/// and optional independent verification report.
#[derive(Clone, Debug)]
pub struct SliceOutput {
    pub plan: PrintPlan,
    pub report: RiskReport,
    pub gcode: String,
    pub verification: VerificationReport,
}

/// Convenience end-to-end helper: run Stage 1 planning, Stage 2 G-code compilation,
/// and independent G-code verification against the exact SDF.
pub fn slice_and_verify(sdf: &SdfField, config: &SliceConfig) -> Result<SliceOutput> {
    slice_and_verify_with_quality(sdf, config, &MotionQualityConfig::default())
}

/// [`slice_and_verify`] with Layer 2 motion quality ([`plan_print_with_quality`]).
pub fn slice_and_verify_with_quality(
    sdf: &SdfField,
    config: &SliceConfig,
    quality: &MotionQualityConfig,
) -> Result<SliceOutput> {
    let mut stage1 = plan::plan_geometry(sdf, config, quality)?;
    let (gcode, trace, totals) =
        crate::program::MachineProgram::compile_checked(&mut stage1, None)?;
    let verification = verify::verify_trace(
        &trace,
        sdf,
        &stage1.plan,
        stage1.report.summary.filament_volume_mm3,
    )?;
    totals.apply(&mut stage1.plan, &mut stage1.report.summary)?;
    Ok(SliceOutput {
        plan: stage1.plan,
        report: stage1.report,
        gcode,
        verification,
    })
}
