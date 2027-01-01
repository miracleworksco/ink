//! Sloped scarf-joint seams.
//!
//! A plain closed wall loop starts and ends at the same point, so every layer leaves a small
//! vertical blob or notch (the Z-seam). A scarf joint hides it the way a carpenter joins two
//! boards: the loop *starts* with a sloped ramp — the nozzle climbs from just above the layer
//! below up to the layer height while the flow rises `0 -> 1` — and *ends* by running over the
//! same stretch again at full height with the flow falling `1 -> 0`. The two wedges are
//! complementary, so across the overlap the deposited cross-section sums to exactly one nominal
//! bead and the loop's total volume is unchanged.

use crate::error::{Result, SlicerError};

use crate::plan::{PathRole, PrintPlan, ToolPath};

use serde::{Deserialize, Serialize};

mod ramp_guard;
mod scarf_loop;
mod verify;

pub(crate) use ramp_guard::ScarfRampGuard;
pub(crate) use scarf_loop::scarf_path;
pub use verify::{
    ScarfVerification, verify_scarf_gcode, verify_scarf_gcode_with_config, verify_scarf_trace,
    verify_scarf_trace_with_config,
};

/// Scarf-seam parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScarfConfig {
    /// Length of the sloped ramp along the loop (mm). Typical 8–12 mm.
    pub scarf_length_mm: f64,
    /// Nozzle height above the layer below at the start of the ramp, as a fraction of the layer
    /// height (`0.15` => the ramp starts at `z - 0.85 * lh`).
    pub start_height_frac: f64,
    /// Cap the ramp to this fraction of the loop perimeter so short loops still close cleanly.
    pub max_loop_fraction: f64,
    /// Loops whose clamped ramp would be shorter than this keep a plain seam (mm).
    pub min_scarf_length_mm: f64,
    /// Maximum length of one ramp sub-move (mm); the Z/flow staircase step.
    pub step_mm: f64,
    /// Maximum chord sagitta when an arc inside the ramp is split into `G1` moves (mm).
    pub arc_chord_tol_mm: f64,
    /// Also scarf the outer wall of holes (`HoleOuterWall`), not only the part's outer wall.
    /// On by default: a round hole has no corner to hide its seam in, so a plain seam stacks
    /// into a vertical groove at the same angle on every layer.
    pub include_hole_walls: bool,
    /// Speed multiplier applied inside the scarf ramp zones (`SCARF_UP` / `SCARF_DOWN`) relative
    /// to the segment's normal feed (`0.5` => half outer-wall speed, matching Bambu/Orca scarf
    /// physics so low-flow Z-ramps prime cleanly without starving). Never exceeds the segment's
    /// own feed (e.g. overhang slowdown).
    #[serde(default = "default_scarf_speed_frac")]
    pub scarf_speed_frac: f64,
}

fn default_scarf_speed_frac() -> f64 {
    0.5
}

impl Default for ScarfConfig {
    fn default() -> Self {
        Self {
            scarf_length_mm: 10.0,
            start_height_frac: 0.15,
            max_loop_fraction: 0.5,
            min_scarf_length_mm: 1.0,
            step_mm: 0.25,
            arc_chord_tol_mm: 0.002,
            include_hole_walls: true,
            scarf_speed_frac: default_scarf_speed_frac(),
        }
    }
}

impl ScarfConfig {
    pub fn validate(&self) -> Result<()> {
        let bad = |what: &str, v: f64| {
            Err(SlicerError::InvalidConfig(format!(
                "scarf {what} is out of range: {v}"
            )))
        };
        if !self.scarf_length_mm.is_finite() || !(0.5..=100.0).contains(&self.scarf_length_mm) {
            return bad("scarf_length_mm (0.5..=100)", self.scarf_length_mm);
        }
        if !self.start_height_frac.is_finite() || !(0.0..1.0).contains(&self.start_height_frac) {
            return bad("start_height_frac [0, 1)", self.start_height_frac);
        }
        if !self.max_loop_fraction.is_finite()
            || self.max_loop_fraction <= 0.0
            || self.max_loop_fraction > 1.0
        {
            return bad("max_loop_fraction (0, 1]", self.max_loop_fraction);
        }
        if !self.min_scarf_length_mm.is_finite() || self.min_scarf_length_mm < 0.0 {
            return bad("min_scarf_length_mm (>= 0)", self.min_scarf_length_mm);
        }
        if !self.step_mm.is_finite() || !(0.02..=5.0).contains(&self.step_mm) {
            return bad("step_mm (0.02..=5)", self.step_mm);
        }
        if !self.arc_chord_tol_mm.is_finite() || !(1e-5..=0.1).contains(&self.arc_chord_tol_mm) {
            return bad("arc_chord_tol_mm (1e-5..=0.1)", self.arc_chord_tol_mm);
        }
        if !self.scarf_speed_frac.is_finite() || !(0.05..=1.0).contains(&self.scarf_speed_frac) {
            return bad("scarf_speed_frac (0.05..=1.0)", self.scarf_speed_frac);
        }
        Ok(())
    }

    pub(crate) fn applies_to(&self, path: &ToolPath, layer_index: usize) -> bool {
        layer_index > 0
            && (path.role == PathRole::OuterWall
                || (self.include_hole_walls && path.role == PathRole::HoleOuterWall))
    }
}

/// Planned (not parsed) accounting for every scarfed loop or open wall run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScarfReport {
    pub scarfed_loops: usize,
    /// Open `OuterWall` / `HoleOuterWall` runs (e.g. Arachne-opened walls) that were scarfed;
    /// included in `scarfed_loops` so total scarf counts stay consistent across all reports.
    #[serde(default)]
    pub scarfed_open_runs: usize,
    pub plain_loops: usize,
    pub ramp_moves: usize,
    /// Largest `|E_up + E_down - E_nominal| / E_nominal` over all scarf zones (from emitted E).
    pub max_volume_rel_error: f64,
    /// Sum over all scarfs of nominal single-pass filament length (mm) in the ramp zone.
    pub nominal_scarf_e_mm: f64,
    pub emitted_scarf_e_mm: f64,
}

/// Output of [`compile_gcode_with_scarf`].
#[derive(Clone, Debug)]
pub struct ScarfGcode {
    pub gcode: String,
    pub report: ScarfReport,
}

/// Stage 2 with scarf seams: compiles `plan` exactly like
/// [`compile_gcode`](crate::gcode::compile_gcode) but replaces the plain seam of every eligible
/// closed outer-wall loop and hole wall loop (layers above the first) with a sloped scarf joint.
pub fn compile_gcode_with_scarf(plan: &PrintPlan, cfg: &ScarfConfig) -> Result<ScarfGcode> {
    let (program, report) = crate::program::MachineProgram::compile(plan, Some(cfg), None)?;
    Ok(ScarfGcode {
        gcode: program.gcode(),
        report,
    })
}
