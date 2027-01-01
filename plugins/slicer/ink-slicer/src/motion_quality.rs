//! Layer 2: print-quality motion and process settings.
//!
//! Layer 1 (`plan`, `contour`, `arc_fit`, ...) decides *where* material goes, straight from the
//! SDF. This module decides *how* the nozzle moves while laying it: per-feature acceleration,
//! overhang slowdown and cooling, span-aligned bridge strands, travel Z-hop, seam placement,
//! first-layer elephant-foot compensation, filament flow ratio and the auxiliary part fan.
//! Profile data (Layer 3) only fills in a [`MotionQualityConfig`]; nothing here reads a profile.
//!
//! [`MotionQualityConfig::default`] changes nothing: a plan made with it is bit-for-bit the plan
//! [`plan_print`](crate::plan::plan_print) has always made, and its G-code is identical.
//! [`MotionQualityConfig::bambu_pla_standard`] is Bambu Studio's "0.20mm Standard" process with
//! Bambu PLA Basic on the X2D.
//!
//! Every feature stays inside what the independent verifiers check strictly:
//! - elephant-foot compensation moves layer 0's walls to a deeper SDF iso-level, and
//!   [`verify_gcode`](crate::verify::verify_gcode) checks layer 0 against that level (to the
//!   same 0.02 mm) and every other layer against the plain one;
//! - the filament flow ratio scales commanded `E`; the verifier expects exactly that much
//!   filament, while its volumetric-flow cap stays on the commanded `E`;
//! - a Z-hop is only legal while retracted, must land back on the layer before any extrusion,
//!   and may never exceed `z_hop_mm` or dip below the layer: extruding layer Z stays strictly
//!   monotonic in both the plain and the `.gcode.3mf` verifier.

mod bridge_splice;
mod emit;
mod overhang;

pub(crate) use bridge_splice::{LayerBridges, bridge_paths_by_layer, splice_layer_bridges};
pub(crate) use emit::MotionEmitter;
pub(crate) use overhang::mark_overhangs;

use crate::bridge::BridgeConfig;
use crate::error::{Result, SlicerError};
use crate::nonplanar::NonPlanarConfig;
use crate::plan::PathRole;
use crate::profile::MachineSpec;
use serde::{Deserialize, Serialize};

/// Where a closed wall loop starts and ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeamPosition {
    /// The planner's original per-vertex heuristic (any concave turn first, then any sharp
    /// turn, then the rear). The default, so plans made before this setting are unchanged.
    #[default]
    Classic,
    /// Tuck the seam into the sharpest corner of the loop, measured over a short window of the
    /// contour and confirmed by the contour's own corner flags; concave (hidden) corners first,
    /// then convex, and among equally sharp corners the one nearest the back (+Y). A loop with
    /// no corner (a circle) falls back to its rearmost point.
    Aligned,
    /// Always the rearmost point (+Y), centred in X: one straight seam line up the back.
    FixedBack,
    /// Start each loop where the nozzle already is (shortest travel), at a segment boundary.
    Nearest,
}

/// Print order of concentric wall rings within each island.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WallOrder {
    /// Innermost inner wall out to wall 1, then hole outer walls, then the outer wall.
    /// Default, matching the legacy planner bit-for-bit.
    #[default]
    InnerFirst,
    /// Wall 1 (right behind the outer wall to support it), then hole outer walls and the outer
    /// wall, then deeper inner walls `2..N-1` (on `<= 2` walls, identical to [`Self::InnerFirst`]).
    InnerOuterInner,
    /// Outer wall first, then hole outer walls, then inner walls `1..N-1` (outward-to-inward).
    OuterFirst,
}

/// One wall or bottom-skin stretch that hangs past the layer below, recorded for fan control.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverhangSpan {
    /// Index in the final geometry, assigned after seam placement and clipping.
    #[serde(default)]
    pub path_index: usize,
    #[serde(default)]
    pub segment_index: usize,
    /// The feature that overhangs: an outer or hole wall, an inner wall more than half over air,
    /// or bottom skin over air.
    #[serde(default = "outer_wall_role")]
    pub role: PathRole,
    pub start: [f64; 2],
    pub end: [f64; 2],
    /// Share of the bead width with no material of the layer below under it (0..=1).
    pub overhang_fraction: f64,
    /// The same overhang as a surface angle from vertical: `atan(unsupported width / layer
    /// height)`, so a 45-degree slope reads 45 whatever the bead width.
    pub overhang_deg: f64,
    /// 0..=3: which of the four overhang speed bands applied.
    pub band: u8,
}

fn outer_wall_role() -> PathRole {
    PathRole::OuterWall
}

/// Profile-driven motion and process quality settings (see the module docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionQualityConfig {
    /// Joint shell allocation before fill. None keeps the fixed-offset policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable_walls: Option<crate::arachne::ArachneConfig>,
    /// Accelerations (mm/s^2). `None` falls back to `default_accel_mm_s2`, then to the
    /// machine's `max_accel_mm_s2`; every value is capped at the machine's maximum.
    pub default_accel_mm_s2: Option<f64>,
    /// Every move of layer 0.
    pub initial_layer_accel_mm_s2: Option<f64>,
    pub outer_wall_accel_mm_s2: Option<f64>,
    pub inner_wall_accel_mm_s2: Option<f64>,
    pub top_surface_accel_mm_s2: Option<f64>,
    pub bridge_accel_mm_s2: Option<f64>,
    pub travel_accel_mm_s2: Option<f64>,

    /// Bridge strand speed (mm/s), still capped by volumetric flow.
    pub bridge_speed_mm_s: f64,
    /// Top-surface skin speed (mm/s); `None` keeps the derived skin speed.
    pub top_surface_speed_mm_s: Option<f64>,
    /// Conformal (non-planar) skin speed, applied with [`Self::apply_to_nonplanar`].
    pub nonplanar_skin_speed_mm_s: Option<f64>,

    /// Slow walls that hang past the layer below (outer and hole walls by their own overhang,
    /// inner walls by theirs or by the overhanging bead outside them) and bottom skin over air
    /// (to `bridge_speed_mm_s`).
    pub enable_overhang_speed: bool,
    /// Speed caps (mm/s) for overhangs of up to 25%, 50%, 75% and 100% of the bead width
    /// (overhangs of 10% or less are not slowed); `0` leaves that band unslowed.
    pub overhang_speeds_mm_s: [f64; 4],
    /// Part-fan duty (%) on overhanging outer-wall stretches; `0` disables the boost.
    pub overhang_fan_pct: f64,
    /// Overhang surface angle from vertical (degrees) from which the fan boost applies.
    pub overhang_fan_threshold_deg: f64,

    /// Print detected bridges as span-aligned strands instead of 45-degree bottom skin.
    pub enable_bridge_paths: bool,
    /// Multiplier on the round strand cross-section (pi/4 * nozzle^2).
    pub bridge_flow_ratio: f64,
    pub bridge_fan_pct: f64,
    /// Part-fan duty (%) boost on `SupportInterface` beads so support roofs harden crisply
    /// before the part prints on top of them; `None` keeps the layer's base fan duty.
    #[serde(default)]
    pub support_interface_fan_pct: Option<f64>,

    /// Lift (mm) on every retracting travel above layer 0; `0` disables.
    pub z_hop_mm: f64,
    /// Optional slope angle (degrees from horizontal, e.g. `45.0`) for sloped Z-hop lifts;
    /// `None` uses a pure vertical Z-hop.
    #[serde(default)]
    pub z_hop_slope_deg: Option<f64>,
    /// Wipe and retract before the layer-change `G0 Z` lift so the nozzle never pulls a
    /// pressurized molten pillar off the end of a layer.
    #[serde(default)]
    pub retract_when_changing_layer: bool,
    /// Skip retractions for interior infill-to-infill travels (`Infill -> Infill`).
    #[serde(default)]
    pub reduce_infill_retraction: bool,
    /// Retract (and Z-hop if configured) on interior travels longer than
    /// `retraction_minimum_travel_mm` that enter/leave solid skins, walls, or bridges —
    /// independent of `z_hop_mm` so ooze control stays active even when Z-hop is disabled.
    #[serde(default)]
    pub retract_interior_solids: bool,
    /// Attempt fast SDF-interior combing detours (`<= 2.5x` direct distance) instead of
    /// crossing exterior walls and retracting.
    #[serde(default)]
    pub avoid_crossing_walls: bool,

    pub seam_position: SeamPosition,
    /// Print order of concentric wall rings within each island (`InnerFirst` by default).
    #[serde(default)]
    pub wall_order: WallOrder,
    /// Emit only 1 outer wall (`k == 0`) on exposed top-surface regions (where no solid sits
    /// directly above at `z_sample + lh`), letting `TopSkin` expand cleanly to the outer wall.
    /// An explicit `DerivedSettings::only_one_wall_top` overrides this when set.
    #[serde(default)]
    pub only_one_wall_top: bool,
    /// When minimum-layer-time cooling throttles a layer, slow internal roles (`Infill`,
    /// `InternalSolid`, `BottomSkin`, `InnerWall`, `HoleInnerWall`, `ThinWall`, `Bridge`) down to
    /// `slow_down_min_speed_mm_s` first so `OuterWall` / `HoleOuterWall` / `TopSkin` keep uniform
    /// nominal speed (eliminating shiny/matte gloss banding); only slow outer walls if internal
    /// throttling alone cannot meet `min_layer_time_s`.
    #[serde(default)]
    pub preserve_outer_wall_speed: bool,

    /// Layer 0 walls move this far (mm) into the material, so the squashed first layer does
    /// not flare past the part's true outline (holes open by the same amount).
    pub elephant_foot_compensation_mm: f64,
    /// Multiplier on commanded filament (`E`), in [0.4, 1.5] (supporting foaming LW-PLA down to
    /// ~0.55 as well as dense profiles).
    pub filament_flow_ratio: f64,

    /// Auxiliary part-cooling fan duty (%) for Bambu `.gcode.3mf` (`M106 P2`); `None` keeps the
    /// packager's per-material default, `Some(0.0)` turns it explicitly OFF even on PLA.
    pub aux_fan_pct: Option<f64>,
    /// First layer index (0-based, at least 1) with the auxiliary fan on; layers before it,
    /// and always layer 0, run it at 0.
    pub aux_fan_start_layer: usize,

    /// Minimum print speed (mm/s) when minimum-layer-time cooling throttles a small layer.
    /// `None` keeps the planner's legacy `0.15` speed-scale floor (5 mm/s hard minimum).
    #[serde(default)]
    pub slow_down_min_speed_mm_s: Option<f64>,
    /// Number of initial layers (`0..N`) that keep the main part cooling fan off (0%).
    /// `None` keeps the default behavior (layer 0 only = 1 layer).
    #[serde(default)]
    pub close_fan_first_layers: Option<usize>,

    /// Jerk limits (mm/s, written as `M205 X.. Y..` on Bambu and Prusa flavors; Klipper uses its
    /// square-corner velocity instead). `None` falls back to `default_jerk_mm_s`; with that
    /// `None` too, the firmware's jerk stays in force and no `M205` is written.
    pub default_jerk_mm_s: Option<f64>,
    /// Every move of layer 0.
    pub initial_layer_jerk_mm_s: Option<f64>,
    pub outer_wall_jerk_mm_s: Option<f64>,
    pub inner_wall_jerk_mm_s: Option<f64>,
    pub top_surface_jerk_mm_s: Option<f64>,
    /// Sparse infill and the internal / bottom solid skin.
    pub infill_jerk_mm_s: Option<f64>,
    pub travel_jerk_mm_s: Option<f64>,
}

impl Default for MotionQualityConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl MotionQualityConfig {
    /// Changes nothing: plans and G-code are identical to those made without it.
    pub const DEFAULT: Self = Self {
        variable_walls: None,
        default_accel_mm_s2: None,
        initial_layer_accel_mm_s2: None,
        outer_wall_accel_mm_s2: None,
        inner_wall_accel_mm_s2: None,
        top_surface_accel_mm_s2: None,
        bridge_accel_mm_s2: None,
        travel_accel_mm_s2: None,
        bridge_speed_mm_s: 40.0,
        top_surface_speed_mm_s: None,
        nonplanar_skin_speed_mm_s: None,
        enable_overhang_speed: false,
        overhang_speeds_mm_s: [0.0, 50.0, 30.0, 10.0],
        overhang_fan_pct: 0.0,
        overhang_fan_threshold_deg: 45.0,
        enable_bridge_paths: false,
        bridge_flow_ratio: 0.92,
        bridge_fan_pct: 100.0,
        support_interface_fan_pct: None,
        z_hop_mm: 0.0,
        z_hop_slope_deg: None,
        retract_when_changing_layer: false,
        reduce_infill_retraction: false,
        retract_interior_solids: false,
        avoid_crossing_walls: false,
        seam_position: SeamPosition::Classic,
        wall_order: WallOrder::InnerFirst,
        only_one_wall_top: false,
        preserve_outer_wall_speed: false,
        elephant_foot_compensation_mm: 0.0,
        filament_flow_ratio: 1.0,
        aux_fan_pct: None,
        aux_fan_start_layer: 1,
        slow_down_min_speed_mm_s: None,
        close_fan_first_layers: None,
        default_jerk_mm_s: None,
        initial_layer_jerk_mm_s: None,
        outer_wall_jerk_mm_s: None,
        inner_wall_jerk_mm_s: None,
        top_surface_jerk_mm_s: None,
        infill_jerk_mm_s: None,
        travel_jerk_mm_s: None,
    };

    /// Bambu Studio "0.20mm Standard @BBL X2D" with Bambu PLA Basic: initial-layer 500,
    /// outer wall 5000, inner wall 10000, top surface 2000 and travel/default 10000 mm/s^2;
    /// bridges at 50 mm/s with flow 1.0 and full fan; overhang speeds 0/50/30/10 mm/s with the
    /// fan at 100% from a 50% overhang; 0.4 mm Z-hop; aligned seams; 0.15 mm elephant-foot
    /// compensation; filament flow ratio 0.98; auxiliary fan 70% from layer 2; jerk 9 mm/s on
    /// every feature and layer 0, 12 mm/s on travel.
    ///
    /// Bambu has no bridge acceleration; this uses OrcaSlicer's default of half the outer-wall
    /// acceleration. Bambu's overhang fan threshold is 50% of the bead width; for a 0.42 mm
    /// wall at 0.2 mm layers that is `atan(0.21 / 0.2)` = 46.4 degrees.
    pub fn bambu_pla_standard() -> Self {
        Self {
            variable_walls: None,
            default_accel_mm_s2: Some(10_000.0),
            initial_layer_accel_mm_s2: Some(500.0),
            outer_wall_accel_mm_s2: Some(5_000.0),
            inner_wall_accel_mm_s2: Some(10_000.0),
            top_surface_accel_mm_s2: Some(2_000.0),
            bridge_accel_mm_s2: Some(2_500.0),
            travel_accel_mm_s2: Some(10_000.0),
            bridge_speed_mm_s: 50.0,
            top_surface_speed_mm_s: Some(200.0),
            nonplanar_skin_speed_mm_s: None,
            enable_overhang_speed: true,
            overhang_speeds_mm_s: [0.0, 50.0, 30.0, 10.0],
            overhang_fan_pct: 100.0,
            overhang_fan_threshold_deg: (0.5_f64 * 0.42 / 0.20).atan().to_degrees(),
            enable_bridge_paths: true,
            bridge_flow_ratio: 1.0,
            bridge_fan_pct: 100.0,
            support_interface_fan_pct: Some(100.0),
            z_hop_mm: 0.4,
            z_hop_slope_deg: Some(45.0),
            retract_when_changing_layer: true,
            reduce_infill_retraction: true,
            retract_interior_solids: true,
            avoid_crossing_walls: true,
            seam_position: SeamPosition::Aligned,
            wall_order: WallOrder::InnerFirst,
            only_one_wall_top: true,
            preserve_outer_wall_speed: true,
            elephant_foot_compensation_mm: 0.15,
            filament_flow_ratio: 0.98,
            aux_fan_pct: Some(70.0),
            aux_fan_start_layer: 1,
            slow_down_min_speed_mm_s: Some(20.0),
            close_fan_first_layers: Some(1),
            // Stock Bambu Studio profiles leave default_jerk = 0 (relying on firmware defaults
            // rather than emitting live M205 commands). Profiles that explicitly set default_jerk
            // > 0 still emit live per-feature M205.
            default_jerk_mm_s: None,
            initial_layer_jerk_mm_s: None,
            outer_wall_jerk_mm_s: None,
            inner_wall_jerk_mm_s: None,
            top_surface_jerk_mm_s: None,
            infill_jerk_mm_s: None,
            travel_jerk_mm_s: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |what: &str, v: f64| {
            Err(SlicerError::InvalidConfig(format!(
                "motion quality {what} is out of range: {v}"
            )))
        };
        let in_range = |v: f64, lo: f64, hi: f64| v.is_finite() && v >= lo && v <= hi;
        for (name, a) in [
            ("default_accel_mm_s2", self.default_accel_mm_s2),
            ("initial_layer_accel_mm_s2", self.initial_layer_accel_mm_s2),
            ("outer_wall_accel_mm_s2", self.outer_wall_accel_mm_s2),
            ("inner_wall_accel_mm_s2", self.inner_wall_accel_mm_s2),
            ("top_surface_accel_mm_s2", self.top_surface_accel_mm_s2),
            ("bridge_accel_mm_s2", self.bridge_accel_mm_s2),
            ("travel_accel_mm_s2", self.travel_accel_mm_s2),
        ] {
            if let Some(a) = a
                && !in_range(a, 1.0, 100_000.0)
            {
                return bad(&format!("{name} (1..=100000)"), a);
            }
        }
        for (name, j) in [
            ("default_jerk_mm_s", self.default_jerk_mm_s),
            ("initial_layer_jerk_mm_s", self.initial_layer_jerk_mm_s),
            ("outer_wall_jerk_mm_s", self.outer_wall_jerk_mm_s),
            ("inner_wall_jerk_mm_s", self.inner_wall_jerk_mm_s),
            ("top_surface_jerk_mm_s", self.top_surface_jerk_mm_s),
            ("infill_jerk_mm_s", self.infill_jerk_mm_s),
            ("travel_jerk_mm_s", self.travel_jerk_mm_s),
        ] {
            if let Some(j) = j
                && !in_range(j, 0.5, 100.0)
            {
                return bad(&format!("{name} (0.5..=100)"), j);
            }
        }
        for (name, v) in [
            ("bridge_speed_mm_s", Some(self.bridge_speed_mm_s)),
            ("top_surface_speed_mm_s", self.top_surface_speed_mm_s),
            ("nonplanar_skin_speed_mm_s", self.nonplanar_skin_speed_mm_s),
            ("slow_down_min_speed_mm_s", self.slow_down_min_speed_mm_s),
        ] {
            if let Some(v) = v
                && !in_range(v, 1.0, 1_000.0)
            {
                return bad(&format!("{name} (1..=1000)"), v);
            }
        }
        for v in self.overhang_speeds_mm_s {
            if !in_range(v, 0.0, 1_000.0) {
                return bad("overhang_speeds_mm_s (0..=1000)", v);
            }
        }
        for (name, v) in [
            ("overhang_fan_pct", self.overhang_fan_pct),
            ("bridge_fan_pct", self.bridge_fan_pct),
        ] {
            if !in_range(v, 0.0, 100.0) {
                return bad(&format!("{name} (0..=100)"), v);
            }
        }
        if let Some(v) = self.aux_fan_pct
            && !in_range(v, 0.0, 100.0)
        {
            return bad("aux_fan_pct (0..=100)", v);
        }
        if let Some(v) = self.support_interface_fan_pct
            && !in_range(v, 0.0, 100.0)
        {
            return bad("support_interface_fan_pct (0..=100)", v);
        }
        if !in_range(self.overhang_fan_threshold_deg, 0.0, 90.0) {
            return bad(
                "overhang_fan_threshold_deg (0..=90)",
                self.overhang_fan_threshold_deg,
            );
        }
        if !in_range(self.bridge_flow_ratio, 0.5, 1.5) {
            return bad("bridge_flow_ratio (0.5..=1.5)", self.bridge_flow_ratio);
        }
        if !in_range(self.z_hop_mm, 0.0, 5.0) {
            return bad("z_hop_mm (0..=5)", self.z_hop_mm);
        }
        if let Some(deg) = self.z_hop_slope_deg
            && !in_range(deg, 1.0, 89.9)
        {
            return bad("z_hop_slope_deg (1..=89.9)", deg);
        }
        if !in_range(self.elephant_foot_compensation_mm, 0.0, 0.5) {
            return bad(
                "elephant_foot_compensation_mm (0..=0.5)",
                self.elephant_foot_compensation_mm,
            );
        }
        if !in_range(self.filament_flow_ratio, 0.4, 1.5) {
            return bad("filament_flow_ratio (0.4..=1.5)", self.filament_flow_ratio);
        }
        Ok(())
    }

    /// Whether the planner must measure overhangs (for speed or fan).
    pub(crate) fn wants_overhangs(&self) -> bool {
        (self.enable_overhang_speed && self.overhang_speeds_mm_s.iter().any(|&v| v > 0.0))
            || self.overhang_fan_pct > 0.0
    }

    /// Overhang band (0..=3) for an unsupported share `fraction` of the bead width, or `None`
    /// at 10% or less.
    pub fn overhang_band(fraction: f64) -> Option<u8> {
        if !(fraction > 0.10) {
            return None;
        }
        Some(((fraction.min(1.0) * 4.0).ceil() as u8).clamp(1, 4) - 1)
    }

    /// Whether any per-feature or default acceleration is configured.
    pub(crate) fn has_custom_accel(&self) -> bool {
        self.default_accel_mm_s2.is_some()
            || self.initial_layer_accel_mm_s2.is_some()
            || self.outer_wall_accel_mm_s2.is_some()
            || self.inner_wall_accel_mm_s2.is_some()
            || self.top_surface_accel_mm_s2.is_some()
            || self.bridge_accel_mm_s2.is_some()
            || self.travel_accel_mm_s2.is_some()
    }

    /// Acceleration (mm/s^2) for `role` on layer `layer_index`, capped at the machine's.
    pub fn accel_for(&self, role: PathRole, layer_index: usize, machine: &MachineSpec) -> f64 {
        let first = if layer_index == 0 {
            self.initial_layer_accel_mm_s2
        } else {
            None
        };
        let by_role = match role {
            PathRole::Travel => self.travel_accel_mm_s2,
            PathRole::OuterWall | PathRole::HoleOuterWall => self.outer_wall_accel_mm_s2,
            PathRole::InnerWall | PathRole::HoleInnerWall => self.inner_wall_accel_mm_s2,
            PathRole::TopSkin => self.top_surface_accel_mm_s2,
            PathRole::Bridge => self.bridge_accel_mm_s2,
            _ => None,
        };
        first
            .or(by_role)
            .or(self.default_accel_mm_s2)
            .unwrap_or(machine.max_accel_mm_s2)
            .min(machine.max_accel_mm_s2)
    }

    /// Jerk (mm/s) for `role` on layer `layer_index`, like Orca: layer 0 takes the initial-layer
    /// jerk, other layers the feature's own, then the default. `None` leaves the jerk alone.
    pub fn jerk_for(&self, role: PathRole, layer_index: usize) -> Option<f64> {
        let first = if layer_index == 0 {
            self.initial_layer_jerk_mm_s
        } else {
            None
        };
        let by_role = match role {
            PathRole::Travel => self.travel_jerk_mm_s,
            PathRole::OuterWall | PathRole::HoleOuterWall => self.outer_wall_jerk_mm_s,
            PathRole::InnerWall | PathRole::HoleInnerWall => self.inner_wall_jerk_mm_s,
            PathRole::TopSkin => self.top_surface_jerk_mm_s,
            PathRole::Infill | PathRole::BottomSkin => self.infill_jerk_mm_s,
            _ => None,
        };
        first.or(by_role).or(self.default_jerk_mm_s)
    }

    /// Bridge detection settings for `machine` with this config's strand speed, flow and fan.
    pub fn bridge_config(&self, machine: &MachineSpec) -> BridgeConfig {
        let mut cfg = BridgeConfig::for_machine(machine);
        cfg.flow_ratio = self.bridge_flow_ratio;
        cfg.fan_percent = self.bridge_fan_pct;
        let strand_area = cfg.strand_area_mm2();
        let flow_cap = if strand_area > 0.0 && machine.max_volumetric_flow_mm3_s.is_finite() {
            (machine.max_volumetric_flow_mm3_s / strand_area) * 0.99
        } else {
            self.bridge_speed_mm_s
        };
        cfg.speed_mm_s = self.bridge_speed_mm_s.min(flow_cap).clamp(1e-3, 500.0);
        cfg
    }

    /// Apply the conformal-skin speed to a non-planar configuration.
    pub fn apply_to_nonplanar(&self, cfg: &mut NonPlanarConfig) {
        if let Some(v) = self.nonplanar_skin_speed_mm_s {
            cfg.feed_mm_s = Some(v);
        }
    }
}

/// PWM duty (0..=255) for a fan percentage.
pub(crate) fn fan_pwm(pct: f64) -> u8 {
    ((pct.clamp(0.0, 100.0) / 100.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_split_the_bead_width_in_quarters_above_ten_percent() {
        let b = MotionQualityConfig::overhang_band;
        assert_eq!(
            [0.0, 0.1, 0.11, 0.25, 0.26, 0.5, 0.74, 0.76, 1.0, 3.0].map(b),
            [
                None,
                None,
                Some(0),
                Some(0),
                Some(1),
                Some(1),
                Some(2),
                Some(3),
                Some(3),
                Some(3)
            ]
        );
    }

    #[test]
    fn defaults_change_nothing_and_presets_validate() {
        let d = MotionQualityConfig::default();
        d.validate().unwrap();
        assert!(!d.wants_overhangs() && !d.enable_bridge_paths && d.z_hop_mm == 0.0);
        let m = MachineSpec::bambu_x2d();
        for role in [PathRole::OuterWall, PathRole::Travel, PathRole::Bridge] {
            assert_eq!(d.accel_for(role, 0, &m), m.max_accel_mm_s2);
        }
        let b = MotionQualityConfig::bambu_pla_standard();
        b.validate().unwrap();
        assert_eq!(b.accel_for(PathRole::OuterWall, 0, &m), 500.0);
        assert_eq!(b.accel_for(PathRole::OuterWall, 3, &m), 5_000.0);
        assert_eq!(b.accel_for(PathRole::InnerWall, 3, &m), 10_000.0);
        assert_eq!(b.accel_for(PathRole::Infill, 3, &m), 10_000.0);
        let mut lw_pla = b.clone();
        lw_pla.filament_flow_ratio = 0.55;
        lw_pla.validate().unwrap();
        let mut bad = b.clone();
        bad.filament_flow_ratio = 1.6;
        assert!(bad.validate().is_err());
        bad.filament_flow_ratio = 0.3;
        assert!(bad.validate().is_err());
        bad.filament_flow_ratio = f64::NAN;
        assert!(bad.validate().is_err());

        // Jerk: none by default and in stock Bambu preset (matches Bambu Studio's default_jerk=0);
        // explicit per-feature jerks resolve cleanly and validate to 0.5..=100 mm/s.
        assert_eq!(d.jerk_for(PathRole::OuterWall, 3), None);
        assert_eq!(d.jerk_for(PathRole::Travel, 0), None);
        assert_eq!(b.jerk_for(PathRole::OuterWall, 3), None);
        assert_eq!(b.jerk_for(PathRole::Travel, 3), None);
        let mut j = MotionQualityConfig {
            default_jerk_mm_s: Some(7.0),
            initial_layer_jerk_mm_s: Some(5.0),
            travel_jerk_mm_s: Some(15.0),
            ..d.clone()
        };
        j.validate().unwrap();
        assert_eq!(j.jerk_for(PathRole::InnerWall, 2), Some(7.0));
        assert_eq!(j.jerk_for(PathRole::Travel, 2), Some(15.0));
        assert_eq!(j.jerk_for(PathRole::Travel, 0), Some(5.0));
        assert_eq!(j.jerk_for(PathRole::Bridge, 3), Some(7.0));
        for v in [0.4, 100.5, f64::NAN, f64::INFINITY] {
            j.outer_wall_jerk_mm_s = Some(v);
            assert!(j.validate().is_err(), "{v}");
        }
    }
}
