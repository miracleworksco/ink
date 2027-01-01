//! Multi-material / AMS slicing driven by Ink paint and multi-body assemblies.
//!
//! Ink paint select trees and body attributes define exact SDF material zones. Each zone is
//! sliced using the same bed placement. Layers carry tools over when possible, and changes
//! purge on a prime tower sized for the planned transitions.

mod emit;
mod plan;
mod targets;
pub(crate) use targets::Targets;
mod tower;
mod verify;
mod zones;

pub(crate) use emit::build_multi_extruder_context as emit_multi_extruder_context;
pub use emit::{
    MmGcode, MmGcodeReport, TOOLCHANGE_BLOCK_END, TOOLCHANGE_BLOCK_START,
    compile_multimaterial_gcode, compile_multimaterial_gcode_with_bundle,
};
pub use plan::{
    DualNozzleSupportConfig, DualNozzleSupportVerification, HeaterAddressing, MmLayer, MmPlan,
    MultiMaterialConfig, PrimeTowerConfig, PrimeTowerSide, PurgeMatrixConfig, SlotMaterialConfig,
    ToolOrdering, TowerGeometry, ZonePlan, plan_color_sublayers,
    plan_dual_nozzle_support_interface, plan_multimaterial, plan_uniform_color_sublayers,
    verify_dual_nozzle_support_interface_gcode,
};
pub use verify::{MmVerification, verify_multimaterial_gcode};
pub use zones::{ColorZone, InterlockConfig, InterlockPhase, MultiMaterialPart};
