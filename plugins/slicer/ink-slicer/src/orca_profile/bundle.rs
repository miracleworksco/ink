//! A resolved machine + filament + process triple, as typed slicer data.

mod build;
mod convert;

pub(super) use build::{Context, build, default_bed_type};

use super::values::PrintableArea;
use crate::profile::{MachineSpec, MaterialSpec};
use crate::toolhead::ToolheadEnvelope;
use serde::Serialize;
use serde_json::{Map, Value};

/// Bead widths in mm, resolved like Orca's `Flow::extrusion_width` (percentages of the nozzle,
/// `0` falling back to `line_width`, then to Orca's automatic width).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LineWidths {
    pub default: f64,
    pub initial_layer: f64,
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub top_surface: f64,
    pub internal_solid_infill: f64,
    pub sparse_infill: f64,
}

/// Feature speeds in mm/s.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoleSpeeds {
    pub initial_layer: f64,
    pub initial_layer_infill: f64,
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub top_surface: f64,
    pub internal_solid_infill: f64,
    pub sparse_infill: f64,
    pub bridge: f64,
    pub gap_infill: f64,
    pub travel: f64,
}

/// Feature accelerations in mm/s^2 (a role left at `0` takes `default`; `default` itself `0`
/// leaves acceleration to the firmware).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoleAccelerations {
    pub default: f64,
    pub initial_layer: f64,
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub top_surface: f64,
    /// `0` when the profile leaves `bridge_acceleration` unset/0 (falling back to half outer wall).
    pub bridge: f64,
    pub travel: f64,
}

/// Feature jerk limits in mm/s, like Orca: a role left at `0` takes `default`, and `default`
/// itself `0` leaves jerk to the firmware (no `M205` at all). Each is capped at the machine's
/// `machine_max_jerk_x` / `_y` when it states one.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoleJerks {
    pub default: f64,
    pub initial_layer: f64,
    pub outer_wall: f64,
    pub inner_wall: f64,
    pub top_surface: f64,
    pub infill: f64,
    pub travel: f64,
}

/// Overhang slowdown: the wall speed for overhangs of 1/4..4/4 of a line width (`None` = no
/// slowdown for that band), and the part-fan override on overhangs.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OverhangSlowdown {
    pub enabled: bool,
    pub speeds_mm_s: [Option<f64>; 4],
    pub fan_speed_percent: f64,
    /// Overhang share (percent of line width) above which the overhang fan runs; `None` for
    /// Orca's "bridge" threshold.
    pub fan_threshold_percent: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Cooling {
    pub fan_min_percent: f64,
    pub fan_max_percent: f64,
    pub close_fan_first_layers: usize,
    pub full_fan_speed_layer: usize,
    /// Auxiliary (side) fan.
    pub aux_fan_percent: f64,
    pub slow_down_layer_time_s: f64,
    pub slow_down_min_speed_mm_s: f64,
    /// Upper layer-time threshold (s) for smooth fan interpolation (`fan_cooling_layer_time`).
    pub fan_cooling_layer_time_s: Option<f64>,
}

/// Retraction, wipe and lift after the filament's overrides of the machine values.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Retraction {
    pub length_mm: f64,
    pub speed_mm_s: f64,
    pub deretraction_speed_mm_s: f64,
    /// `0` when wiping is off.
    pub wipe_distance_mm: f64,
    pub z_hop_mm: f64,
    /// Minimum travel distance (mm) that triggers retraction (`retraction_minimum_travel`).
    pub minimum_travel_mm: f64,
    /// Percentage (`0..=100`) of retraction performed before wiping (`retract_before_wipe`).
    pub retract_before_wipe_pct: Option<f64>,
    /// Whether to retract before layer-change Z lifts (`retract_when_changing_layer`).
    pub retract_when_changing_layer: bool,
    /// Orca's `z_hop_types` (`"Auto Lift"`, `"Slope Lift"`, `"Spiral Lift"`, `"Normal Lift"`).
    pub z_hop_type: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScarfSeam {
    /// Orca's `seam_slope_type`: `external` or `all`.
    pub applies_to: String,
    pub length_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Seam {
    /// Orca's `seam_position`: `aligned`, `nearest`, `back`, `random`, ...
    pub position: String,
    pub scarf: Option<ScarfSeam>,
}

/// Flow and dimensional compensation.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Accuracy {
    pub flow_ratio: f64,
    pub elephant_foot_mm: f64,
    pub xy_hole_mm: f64,
    pub xy_contour_mm: f64,
}

/// The process (quality) settings of a resolved Orca profile triple.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProcessSpec {
    pub layer_height_mm: f64,
    pub initial_layer_height_mm: f64,
    pub line_widths: LineWidths,
    pub wall_loops: usize,
    pub top_shell_layers: usize,
    pub bottom_shell_layers: usize,
    /// Minimum top / bottom skin thickness: the larger of layers x height and Orca's
    /// `*_shell_thickness`.
    pub top_skin_thickness_mm: f64,
    pub bottom_skin_thickness_mm: f64,
    /// Fraction in `[0, 1]`.
    pub sparse_infill_density: f64,
    pub sparse_infill_pattern: String,
    pub speeds: RoleSpeeds,
    pub accelerations: RoleAccelerations,
    pub jerks: RoleJerks,
    pub overhang: OverhangSlowdown,
    pub cooling: Cooling,
    pub retraction: Retraction,
    pub seam: Seam,
    pub accuracy: Accuracy,
    /// Bridge extrusion flow multiplier (`bridge_flow`, defaulting to `1.0`).
    pub bridge_flow: f64,
    /// Infill/wall overlap fraction (`infill_wall_overlap`, default `0.15`).
    pub infill_wall_overlap: f64,
    /// Single wall loop on top surfaces (`only_one_wall_top`).
    pub only_one_wall_top: bool,
    /// Concentric wall printing order (`wall_sequence`, default `"inner wall/outer wall"`).
    pub wall_sequence: String,
    /// Skip retractions inside sparse infill (`reduce_infill_retraction`).
    pub reduce_infill_retraction: bool,
    /// Attempt interior combing detours to avoid crossing outer walls (`reduce_crossing_wall`).
    pub reduce_crossing_wall: bool,
    pub arc_fitting: bool,
}

/// A machine, filament and process profile resolved for one extruder.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResolvedOrcaBundle {
    pub vendor: String,
    pub machine_profile: String,
    pub filament_profile: String,
    pub process_profile: String,
    pub extruder_idx: usize,
    /// The extruder variant whose columns were read (`"Direct Drive Standard"`).
    pub extruder_variant: String,
    pub printer_model: Option<String>,
    /// Machine model identifier from the vendor's `machine_model` JSON (e.g. `"N1"` for A1 mini,
    /// `"N6"` for X2D, `"N10"` for H3C, `"BL-P001"` for X1 Carbon).
    pub printer_model_id: Option<String>,
    /// Orca's raw `gcode_flavor` (`marlin`, `marlin2`, `klipper`, ...).
    pub gcode_flavor: String,
    pub bed_type: String,
    pub printable_area: PrintableArea,
    /// The selected extruder's own reach, when the machine limits it (X2D right nozzle).
    pub extruder_printable_area: Option<PrintableArea>,
    pub machine: MachineSpec,
    pub material: MaterialSpec,
    pub process: ProcessSpec,
    pub nonplanar_head: Option<String>,
    pub toolhead: Option<ToolheadEnvelope>,
    /// Orca G-code templates, unexpanded (placeholders such as `[bed_temperature_initial_layer]`).
    pub machine_start_gcode: Option<String>,
    pub machine_end_gcode: Option<String>,
    pub filament_start_gcode: Option<String>,
    pub filament_end_gcode: Option<String>,
    pub layer_change_gcode: Option<String>,
    pub before_layer_change_gcode: Option<String>,
    pub change_filament_gcode: Option<String>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub(crate) raw_machine: Map<String, Value>,
    #[serde(skip)]
    pub(crate) raw_filament: Map<String, Value>,
    #[serde(skip)]
    pub(crate) raw_process: Map<String, Value>,
}
