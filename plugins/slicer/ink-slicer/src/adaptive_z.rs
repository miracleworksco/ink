//! SDF-driven adaptive variable layer height.
//!
//! The surface is sampled directly from the exact 3D SDF along vertical columns: every
//! solid/air crossing gives a surface point and its unit normal `∇f / |∇f|`. From those:
//! - **Shelves**: clusters of crossings with an exactly vertical normal at one Z are horizontal
//!   planar faces. Layer boundaries are forced onto them, so flat tops, steps and ceilings print
//!   at their CAD height instead of up to half a layer off.
//! - **Cusp**: a layer of height `h` stair-steps a surface whose normal has vertical component
//!   `n_z` by the perpendicular cusp height `h * |n_z|` (zero on vertical walls, `h` on a nearly
//!   flat slope). This bounds `h * |cos θ| * sin θ` from above for every θ.
//!
//! [`adaptive_schedule`] then solves for the layer heights exactly: a shortest-path search over
//! candidate layer boundaries that lands on every shelf, keeps every height inside the nozzle
//! bounds, limits the change between neighbours, and among those picks the schedule with the
//! least avoidable cusp excess, then the fewest layers.

mod schedule;
mod slice;
mod surface;

pub use schedule::{adaptive_schedule, measure_surface_quality};
pub use slice::{
    adaptive_geometry, adaptive_slice_and_verify, plan_adaptive_print,
    plan_adaptive_print_with_quality, verify_adaptive_gcode, verify_adaptive_trace,
    verify_adaptive_with_physical,
};

use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use crate::profile::PrintIntent;
use crate::risk::RiskReport;
use serde::{Deserialize, Serialize};

/// Largest allowed change in layer height between consecutive layers (mm).
pub const MAX_LAYER_HEIGHT_STEP_MM: f64 = 0.06;
/// A shelf counts as landed when a layer boundary sits within this distance of it (mm).
pub const SHELF_Z_TOLERANCE_MM: f64 = 0.01;

/// Candidate layer boundaries sit on this lattice, measured from both ends of each shelf-to-shelf
/// span, so a run of minimum-height layers can start exactly at either end.
const LATTICE_MM: f64 = 0.01;
/// Columns are subdivided in Z down to this length before looking for a crossing.
const COLUMN_LEAF_MM: f64 = 0.02;
/// `|n_z|` at or above this is a horizontal planar face (within 0.026 degrees).
const FLAT_NZ: f64 = 1.0 - 1e-7;
/// Flat crossings within this Z range are one shelf.
const SHELF_CLUSTER_MM: f64 = 1e-3;
/// A shelf needs this many columns (about three nozzle-width cells of area).
const MIN_SHELF_COLUMNS: usize = 3;
/// Crossings below this height are the face resting on the bed, not part of the surface finish.
const BED_FACE_MM: f64 = 0.01;
const MAX_COLUMNS: f64 = 400_000.0;
/// Largest height gap left between neighbouring samples of one surface sheet. A layer also
/// looks this far above and below itself for steep surface, so every gap is bracketed.
const SHEET_GAP_MM: f64 = 0.08;
/// Halvings of the column spacing allowed between two base columns: enough to resolve every
/// slope that could matter (beyond 85 degrees the thickest layer already meets any target).
const REFINE_DEPTH: u32 = 6;
/// Two column grids see slightly different steepest points; the cusp target counts as met
/// within this fraction (2.5 microns on a 0.05 mm target).
const CUSP_SAMPLING_TOLERANCE: f64 = 0.05;
const EPS: f64 = 1e-9;

/// One layer of an adaptive schedule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdaptiveLayer {
    pub z_bottom: f64,
    pub z_top: f64,
    /// Mid-layer plane the SDF is sliced on.
    pub z_sample: f64,
    pub layer_height_mm: f64,
    /// Largest stair-step cusp `h * |n_z|` over the surface inside this layer.
    pub max_surface_cusp_mm: f64,
}

/// A horizontal planar face found on the SDF and how close a layer boundary lands to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShelfLanding {
    pub z_mm: f64,
    /// Plan-view area of the face (mm^2).
    pub area_mm2: f64,
    pub nearest_layer_z_mm: f64,
    pub z_error_mm: f64,
    /// False when the shelf is closer than the minimum layer height to the bed, the top, or a
    /// larger shelf, so no legal layer can end on it.
    pub reachable: bool,
}

/// Surface finish of a set of layer boundaries, measured against the exact SDF.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceQuality {
    pub surface_sample_count: usize,
    pub max_surface_cusp_mm: f64,
    /// Mean cusp over the sloped surface, weighted by plan-view area.
    pub mean_surface_cusp_mm: f64,
    /// Samples more than 5% over the cusp target on a layer that could have been thinner: not
    /// the first layer, not at the nozzle's minimum height, and not still stepping down from
    /// the first layer.
    pub cusp_target_violations: usize,
    pub shelves: Vec<ShelfLanding>,
    /// Largest Z error over reachable shelves.
    pub max_shelf_z_error_mm: f64,
    pub unreachable_shelf_count: usize,
}

/// Variable layer-height schedule for one part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdaptiveSchedule {
    pub layers: Vec<AdaptiveLayer>,
    pub h_min_mm: f64,
    pub h_max_mm: f64,
    pub first_layer_height_mm: f64,
    pub target_cusp_mm: f64,
    pub max_height_step_mm: f64,
    pub quality: SurfaceQuality,
}

/// Stage 1 output of the adaptive slicer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdaptiveStage1 {
    /// `plan.settings.layer_height_mm` is the thickest layer; each layer carries its own height.
    pub plan: PrintPlan,
    pub report: RiskReport,
    pub schedule: AdaptiveSchedule,
}

/// Independent check of adaptive G-code, parsed back from text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdaptiveVerificationReport {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    /// Witnesses across the whole job, as in the fixed-height verification.
    #[serde(default)]
    pub separate_part_lines: Option<[usize; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fill_mismatches: Vec<crate::verify::FillMismatch>,
    /// First sub-bead edge outside the projection with a certified solid
    /// connection to a nearby model stroke. This is not a fill guarantee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_edge_mm: Option<[f64; 3]>,
    /// Source boxes where the bounded search could establish neither air nor solid.
    #[serde(default)]
    pub undecided_source_boxes: usize,
    pub parsed_layer_count: usize,
    pub min_layer_height_mm: f64,
    pub max_layer_height_mm: f64,
    pub max_height_step_mm: f64,
    pub flow_violations: usize,
    pub max_observed_flow_mm3_s: f64,
    pub max_allowed_flow_mm3_s: f64,
    /// Volume extruded according to the parsed `E` words.
    pub parsed_volume_mm3: f64,
    /// Volume the planned paths need at the layer heights read back from the parsed Z moves.
    pub expected_volume_mm3: f64,
    pub volume_rel_error: f64,
    /// Worst single layer's volume error; thick and thin layers cannot cancel here.
    pub max_layer_volume_rel_error: f64,
    pub outer_wall_max_error_mm: f64,
    #[serde(default)]
    pub outer_wall_worst_xy_z: Option<[f64; 3]>,
    pub sharp_corner_max_error_mm: f64,
    /// Worst deviation across both the requested contour and the clearance constraint.
    pub hole_max_error_mm: f64,
    /// Only the clearance-constrained contour decides fixed-width acceptance.
    #[serde(default)]
    pub constrained_hole_max_error_mm: f64,
    #[serde(default)]
    pub hole_worst_xy_z: Option<[f64; 3]>,
    pub target_cusp_mm: f64,
    pub quality: SurfaceQuality,
}

impl AdaptiveVerificationReport {
    pub fn into_result(self) -> Result<Self> {
        if self.passed {
            Ok(self)
        } else {
            Err(SlicerError::VerificationFailed(
                self.failure_reasons.join("; "),
            ))
        }
    }
}

/// Plan, G-code and verification of one adaptive slice.
#[derive(Clone, Debug)]
pub struct AdaptiveSliceOutput {
    pub plan: PrintPlan,
    pub report: RiskReport,
    pub schedule: AdaptiveSchedule,
    pub gcode: String,
    pub verification: AdaptiveVerificationReport,
}

/// `(h_min, h_max)` a nozzle of diameter `d` can print: 20% to 70% of the nozzle, never below
/// 0.06 mm or above 0.32 mm.
pub fn layer_height_bounds_mm(nozzle_diameter_mm: f64) -> Result<(f64, f64)> {
    let h_min = (0.20 * nozzle_diameter_mm).max(0.06);
    let h_max = (0.70 * nozzle_diameter_mm).min(0.32);
    if !(h_min.is_finite() && h_max.is_finite()) || h_min > h_max {
        return Err(SlicerError::InvalidConfig(format!(
            "nozzle {nozzle_diameter_mm} mm has no adaptive layer-height range ({h_min:.3}..{h_max:.3} mm)"
        )));
    }
    Ok((h_min, h_max))
}

/// Stair-step cusp height the surface may show for a print intent (mm).
pub fn target_cusp_mm(intent: PrintIntent) -> f64 {
    match intent {
        PrintIntent::Fine => 0.025,
        PrintIntent::Everyday | PrintIntent::Strong => 0.05,
        PrintIntent::Draft => 0.09,
    }
}
