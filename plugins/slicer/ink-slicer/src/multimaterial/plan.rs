//! Multi-material plan, configuration, and machine envelopes.

mod build;
mod color;
mod materials;
mod support_interface;
mod tower;
mod weave;

use super::zones::{InterlockConfig, InterlockPhase};
use crate::error::{Result, SlicerError};
use crate::motion_quality::MotionQualityConfig;
use crate::plan::SliceStage1;
use crate::profile::{BambuModel, MachineSpec, MaterialSpec, SliceConfig};
use crate::sdf::SdfField;
use crate::seam::ScarfConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use build::plan_multimaterial;
pub use color::{plan_color_sublayers, plan_uniform_color_sublayers};
pub use support_interface::{
    DualNozzleSupportConfig, DualNozzleSupportVerification, plan_dual_nozzle_support_interface,
    verify_dual_nozzle_support_interface_gcode,
};

fn default_hotend_id() -> i32 {
    -1
}

/// Per-slot material, flow, thermal, and physical-nozzle configuration for multi-material and
/// multi-nozzle printing (Bambu Lab X2D dual-nozzle, H3C multi-nozzle Vortek, IDEX, AMS/MMU).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlotMaterialConfig {
    pub material: MaterialSpec,
    /// Optional per-slot volumetric flow limit (mm^3/s), e.g. `3.5` for TPU vs `21.0` for PLA.
    #[serde(default)]
    pub max_volumetric_flow_mm3_s: Option<f64>,
    /// Optional per-slot filament extrusion flow multiplier (e.g. `0.98` for PLA, `1.04` for TPU).
    /// When `None`, inherits `MultiMaterialConfig::quality.filament_flow_ratio`.
    #[serde(default)]
    pub flow_ratio: Option<f64>,
    /// Optional standby nozzle temperature (C) while another physical extruder prints.
    #[serde(default)]
    pub standby_temp_c: Option<f64>,
    /// Optional per-slot retraction length (mm), e.g. `0.8` Direct Drive vs `2.0` Bowden.
    #[serde(default)]
    pub retraction_mm: Option<f64>,
    /// Retraction while parked on an independent hotend, including the travel retract.
    #[serde(default)]
    pub park_retraction_mm: Option<f64>,
    /// Physical nozzle / hotend index on the machine (`0` = left, `1` = right on X2D; `0..8` on H3C).
    #[serde(default)]
    pub nozzle_id: Option<usize>,
    /// Bambu dynamic hotend-remap id (`-1` when unmapped).
    #[serde(default = "default_hotend_id")]
    pub hotend_id: i32,
    /// Optional restricted XY bed bounds `(min_xy, max_xy)` reachable by this nozzle (e.g. X2D
    /// right nozzle `([20.5, 0.0], [256.0, 256.0])`).
    #[serde(default)]
    pub reachable_xy_mm: Option<([f64; 2], [f64; 2])>,
    /// Optional restricted Z height (mm) reachable by this nozzle (e.g. X2D right nozzle `256.0`).
    #[serde(default)]
    pub max_z_mm: Option<f64>,
    /// Optional Bambu tray info id override (e.g. `"GFA00"`, `"GFU01"`).
    #[serde(default)]
    pub tray_info_idx: Option<String>,
    /// Optional Bambu filament preset name override.
    #[serde(default)]
    pub filament_settings_id: Option<String>,
    /// Optional hex color override (e.g. `"#E8590C"`).
    #[serde(default)]
    pub color_hex: Option<String>,
}

/// Preferred side of the part for automatic prime-tower placement when
/// [`PrimeTowerConfig::center_xy_mm`] is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrimeTowerSide {
    /// Automatically choose the clearest valid side inside all active nozzles' reachable bed bounds.
    #[default]
    Auto,
    /// Prefer placing the tower to the right (`+X`) of the part.
    Right,
    /// Prefer placing the tower to the left (`-X`) of the part.
    Left,
    /// Prefer placing the tower behind (`+Y`) the part.
    Back,
    /// Prefer placing the tower in front (`-Y`) of the part.
    Front,
}

fn default_true() -> bool {
    true
}

fn default_one() -> f64 {
    1.0
}

fn default_min_purge_mm3() -> f64 {
    15.0
}

fn default_max_purge_mm3() -> f64 {
    800.0
}

fn default_material_change_multiplier() -> f64 {
    1.35
}

/// Color-pair and material-pair purge volume matrix configuration.
///
/// For shared-nozzle filament changers (AMS / MMU / ERCF, or multiple slots sharing one physical
/// nozzle), transitioning from a dark filament to a light filament requires significantly more
/// flush volume than light-to-dark, and switching between dissimilar polymer families (e.g.
/// PLA <-> PETG/TPU) requires additional flush volume to prevent weak layer bonding. Explicit
/// `(from_slot, to_slot)` entries in [`Self::overrides`] always take precedence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PurgeMatrixConfig {
    /// When `true` (the default), automatically compute asymmetric color-pair and material-pair
    /// purge volumes around `PrimeTowerConfig::purge_volume_mm3` for transitions sharing one
    /// physical nozzle. When `false`, every non-overridden pair uses flat `purge_volume_mm3`.
    #[serde(default = "default_true")]
    pub auto_color_material: bool,
    /// Global flush-volume multiplier applied to auto-computed pair volumes (e.g. `0.8` or `1.2`).
    #[serde(default = "default_one")]
    pub multiplier: f64,
    /// Lower clamp (mm^3) for auto-computed pair volumes (bounded by `purge_volume_mm3`).
    #[serde(default = "default_min_purge_mm3")]
    pub min_volume_mm3: f64,
    /// Upper clamp (mm^3) for auto-computed pair volumes.
    #[serde(default = "default_max_purge_mm3")]
    pub max_volume_mm3: f64,
    /// Extra flush multiplier applied when two slots sharing a physical nozzle have different
    /// polymer families (e.g. PLA -> PETG).
    #[serde(default = "default_material_change_multiplier")]
    pub material_change_multiplier: f64,
    /// Explicit user overrides `(from_slot, to_slot) -> volume_mm3` (always win over auto values).
    #[serde(default)]
    pub overrides: BTreeMap<(usize, usize), f64>,
}

impl Default for PurgeMatrixConfig {
    fn default() -> Self {
        Self {
            auto_color_material: true,
            multiplier: 1.0,
            min_volume_mm3: 15.0,
            max_volume_mm3: 800.0,
            material_change_multiplier: 1.35,
            overrides: BTreeMap::new(),
        }
    }
}

impl PurgeMatrixConfig {
    /// Use a flat purge volume (`PrimeTowerConfig::purge_volume_mm3`) for every tool change
    /// unless explicitly overridden.
    pub fn flat() -> Self {
        Self {
            auto_color_material: false,
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !self.multiplier.is_finite() || !(0.1..=5.0).contains(&self.multiplier) {
            return Err(SlicerError::InvalidConfig(format!(
                "purge_matrix multiplier must be in [0.1, 5.0], got {}",
                self.multiplier
            )));
        }
        if !self.min_volume_mm3.is_finite() || !(1.0..=2000.0).contains(&self.min_volume_mm3) {
            return Err(SlicerError::InvalidConfig(format!(
                "purge_matrix min_volume_mm3 must be in [1, 2000], got {}",
                self.min_volume_mm3
            )));
        }
        if !self.max_volume_mm3.is_finite()
            || !(self.min_volume_mm3..=2000.0).contains(&self.max_volume_mm3)
        {
            return Err(SlicerError::InvalidConfig(format!(
                "purge_matrix max_volume_mm3 must be in [min_volume_mm3, 2000], got {}",
                self.max_volume_mm3
            )));
        }
        if !self.material_change_multiplier.is_finite()
            || !(1.0..=5.0).contains(&self.material_change_multiplier)
        {
            return Err(SlicerError::InvalidConfig(format!(
                "purge_matrix material_change_multiplier must be in [1.0, 5.0], got {}",
                self.material_change_multiplier
            )));
        }
        for (&(from, to), &vol) in &self.overrides {
            if from > 15 || to > 15 {
                return Err(SlicerError::InvalidConfig(format!(
                    "purge_matrix override ({from} -> {to}) slot out of range (0..=15)"
                )));
            }
            if from != to && (!vol.is_finite() || !(1.0..=2000.0).contains(&vol)) {
                return Err(SlicerError::InvalidConfig(format!(
                    "purge_matrix override ({from} -> {to}) volume must be in [1, 2000] mm^3, got {vol}"
                )));
            }
        }
        Ok(())
    }
}

/// Prime / wipe tower parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrimeTowerConfig {
    /// Tower centre on the bed; `None` places it beside the part automatically.
    pub center_xy_mm: Option<[f64; 2]>,
    /// Preferred side for automatic tower placement when `center_xy_mm` is `None`.
    #[serde(default)]
    pub preferred_side: PrimeTowerSide,
    /// Base filament volume purged into the tower per tool change (mm^3).
    pub purge_volume_mm3: f64,
    /// Color-pair / material-pair purge volume matrix & user overrides.
    #[serde(default)]
    pub purge_matrix: PurgeMatrixConfig,
    /// Minimum tower side (mm); grows to fit the busiest layer's purges.
    pub min_width_mm: f64,
    /// Clearance between tower and part footprint (mm).
    pub margin_mm: f64,
    /// Tower line width as a multiple of the nozzle diameter.
    pub line_width_factor: f64,
    /// Z lift for travels to and from the tower (mm).
    pub z_hop_mm: f64,
    /// Corner rounding radius for the stabilizing outer shell (mm). `0.0` emits a crisp rectangle;
    /// `> 0.0` emits smooth `G3` rounded corners strictly inside `[lo, hi]`.
    #[serde(default)]
    pub corner_radius_mm: f64,
    /// When `true`, layers without a toolchange print a lightweight hollow 2-wall stabilizing
    /// shell instead of dense interior support rows (ideal for dual/multi-nozzle pressure priming).
    #[serde(default)]
    pub hollow_stabilizing_shell: bool,
    /// H3C Palette tower with transverse support ribs above a dense foundation.
    #[serde(default)]
    pub sparse_ribs: bool,
}

impl PrimeTowerConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.purge_volume_mm3.is_finite() || !(1.0..=2000.0).contains(&self.purge_volume_mm3) {
            return Err(SlicerError::InvalidConfig(format!(
                "purge_volume_mm3 must be in [1, 2000], got {}",
                self.purge_volume_mm3
            )));
        }
        for (what, v, lo, hi) in [
            ("min_width_mm", self.min_width_mm, 3.0, 100.0),
            ("margin_mm", self.margin_mm, 1.0, 100.0),
            ("line_width_factor", self.line_width_factor, 0.8, 2.0),
            ("z_hop_mm", self.z_hop_mm, 0.0, 5.0),
            ("corner_radius_mm", self.corner_radius_mm, 0.0, 20.0),
        ] {
            if !v.is_finite() || !(lo..=hi).contains(&v) {
                return Err(SlicerError::InvalidConfig(format!(
                    "prime tower {what} must be in [{lo}, {hi}], got {v}"
                )));
            }
        }
        self.purge_matrix.validate()
    }
}

impl Default for PrimeTowerConfig {
    fn default() -> Self {
        Self {
            center_xy_mm: None,
            preferred_side: PrimeTowerSide::Auto,
            purge_volume_mm3: 60.0,
            purge_matrix: PurgeMatrixConfig::default(),
            min_width_mm: 12.0,
            margin_mm: 6.0,
            line_width_factor: 1.125,
            z_hop_mm: 0.4,
            corner_radius_mm: 0.0,
            hollow_stabilizing_shell: false,
            sparse_ribs: false,
        }
    }
}

/// Tool sequencing strategy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolOrdering {
    /// Slots in ascending order on every layer.
    Fixed,
    /// Start each layer with the tool the previous layer ended on (and with 3+ tools, end on a
    /// tool also present on the next layer to minimize total changes).
    CarryOver,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MultiMaterialConfig {
    /// Experimental row-wise mixing of adjacent, fully backed mixed paints.
    #[serde(default)]
    pub spectrum_weave: bool,
    /// Also weave isolated patches when comparing explicit calibration recipes.
    #[serde(default)]
    pub weave_isolated: bool,
    /// Opt-in source region indices for evenly spaced color rows.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub balanced_regions: std::collections::BTreeSet<usize>,
    /// Per source region, one local component index per occupied plane.
    /// None keeps the mixed raster under a continuous finishing layer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub optical_stacks: BTreeMap<usize, Vec<Option<usize>>>,
    /// Fixed thickness for each programmed optical pass. The tallest
    /// program ends at the part top and the backing absorbs the transition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical_pass_mm: Option<f64>,
    /// Run the raised optical strokes along Y, perpendicular to X terraces.
    /// Base layers and purge tower keep their independently planned directions.
    #[serde(default)]
    pub optical_raster_y: bool,
    pub slice: SliceConfig,
    pub tower: PrimeTowerConfig,
    pub ordering: ToolOrdering,
    pub scarf: Option<ScarfConfig>,
    /// True for multi-extruder toolchangers (X2D / H3C / IDEX / StealthChanger) where each slot
    /// keeps its own physical retraction state; false for single-nozzle filament changers
    /// (AMS / MMU / ERCF) whose load macro leaves the nozzle primed.
    pub independent_extruders: bool,
    /// Layer 2 motion quality every zone is planned and compiled with (per-feature acceleration
    /// and jerk, Z-hop, flow ratio, overhang cooling); the default changes nothing.
    #[serde(default)]
    pub quality: MotionQualityConfig,
    /// Exact SDF-native alternating-layer mechanical interlock across dissimilar-polymer seams.
    #[serde(default)]
    pub interlock: InterlockConfig,
    /// Optional per-slot material, flow, thermal, and physical-nozzle overrides.
    #[serde(default)]
    pub slot_materials: BTreeMap<usize, SlotMaterialConfig>,
    /// Automatically resolve standard polymer profiles (`pla`, `tpu`, `petg`, `abs`) from `.ink`
    /// `(attr material "...")` attributes when `slot_materials` does not explicitly override a slot.
    #[serde(default)]
    pub auto_material_profiles: bool,
    /// Emit active/standby nozzle temperature management (`M104`/`M109`) on toolchanges.
    #[serde(default)]
    pub thermal_management: bool,
    /// Maximum allowed build-plate temperature spread (C) across slots sharing one bed (`None`
    /// uses the default 40 C safety limit).
    #[serde(default)]
    pub max_bed_temp_spread_c: Option<f64>,
}

impl Default for MultiMaterialConfig {
    fn default() -> Self {
        Self {
            spectrum_weave: false,
            weave_isolated: false,
            balanced_regions: Default::default(),
            optical_stacks: BTreeMap::new(),
            optical_pass_mm: None,
            optical_raster_y: false,
            slice: SliceConfig {
                machine: MachineSpec::bambu_x1c(),
                ..SliceConfig::default()
            },
            tower: PrimeTowerConfig::default(),
            ordering: ToolOrdering::CarryOver,
            scarf: None,
            independent_extruders: false,
            quality: MotionQualityConfig::default(),
            interlock: InterlockConfig::default(),
            slot_materials: BTreeMap::new(),
            auto_material_profiles: false,
            thermal_management: false,
            max_bed_temp_spread_c: None,
        }
    }
}

impl MultiMaterialConfig {
    /// Populate per-slot reachable XY envelopes and Z ceilings directly from an Orca/Bambu
    /// profile bundle's `extruder_printable_area` and `extruder_printable_height` JSON arrays.
    pub fn apply_bundle_nozzle_reach(&mut self, bundle: &crate::orca_profile::ResolvedOrcaBundle) {
        let bounds = bundle.extruder_reach_bounds();
        if bounds.is_empty() {
            return;
        }
        for (&slot, sp) in &mut self.slot_materials {
            let nid = sp
                .nozzle_id
                .unwrap_or(if self.independent_extruders { slot } else { 0 });
            if let Some(&(xy, max_z)) = bounds.get(nid).and_then(|e| e.as_ref()) {
                sp.reachable_xy_mm = Some(match sp.reachable_xy_mm {
                    Some(bounds) => intersect_xy(bounds, xy),
                    None => xy,
                });
                sp.max_z_mm = Some(sp.max_z_mm.map_or(max_z, |z| z.min(max_z)));
            }
        }
    }
}

/// Rectangular / rounded-rectangle prime tower footprint.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TowerGeometry {
    pub lo: [f64; 2],
    pub hi: [f64; 2],
    pub line_width_mm: f64,
    #[serde(default)]
    pub corner_radius_mm: f64,
    #[serde(default)]
    pub hollow_shell: bool,
}

/// Geometric tolerance when checking whether a prime-tower deposit stays inside the tower.
pub(crate) const TOWER_MOVE_TOL_MM: f64 = 0.02;

/// How a depositing XY move relates to the prime-tower footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TowerMove {
    /// Wholly inside the tower footprint (both endpoints and, for arcs, all swept cardinal extrema).
    Inside,
    /// Wholly outside the tower footprint (neither endpoint nor any interior point enters the tower).
    Outside,
    /// Crosses the tower boundary (an arc bulging out of the tower, a move starting or ending in
    /// the tower and leaving it, or a move straddling the tower).
    Crossing,
}

impl TowerGeometry {
    pub fn contains(&self, p: [f64; 2], tol: f64) -> bool {
        p[0] >= self.lo[0] - tol
            && p[0] <= self.hi[0] + tol
            && p[1] >= self.lo[1] - tol
            && p[1] <= self.hi[1] + tol
    }

    /// Classify a depositing XY line or circular arc (`Some((center, ccw))`) against this tower
    /// footprint expanded by `tol`.
    pub(crate) fn classify_move(
        &self,
        from: [f64; 2],
        to: [f64; 2],
        arc: Option<([f64; 2], bool)>,
        tol: f64,
    ) -> TowerMove {
        classify_box_move(
            from,
            to,
            arc,
            [self.lo[0] - tol, self.lo[1] - tol],
            [self.hi[0] + tol, self.hi[1] + tol],
        )
    }

    pub fn center(&self) -> [f64; 2] {
        [
            0.5 * (self.lo[0] + self.hi[0]),
            0.5 * (self.lo[1] + self.hi[1]),
        ]
    }
}

/// Whether an XY line or circular arc (`Some((center, ccw))`) lies in, crosses or misses a box.
/// Exact, edges included, and as quick for a long move as for a short one.
pub(super) fn classify_box_move(
    from: [f64; 2],
    to: [f64; 2],
    arc: Option<([f64; 2], bool)>,
    lo: [f64; 2],
    hi: [f64; 2],
) -> TowerMove {
    let inside = |p: [f64; 2]| p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1];
    let a_in = inside(from);
    let b_in = inside(to);
    let Some((center, ccw)) = arc else {
        return if a_in && b_in {
            TowerMove::Inside
        } else if a_in || b_in || segment_intersects_aabb(from, to, lo, hi) {
            TowerMove::Crossing
        } else {
            TowerMove::Outside
        };
    };
    let r = (from[0] - center[0]).hypot(from[1] - center[1]);
    if !r.is_finite() || r <= 1e-9 {
        return if a_in && b_in {
            TowerMove::Inside
        } else if a_in || b_in || segment_intersects_aabb(from, to, lo, hi) {
            TowerMove::Crossing
        } else {
            TowerMove::Outside
        };
    }
    let mut all_extrema_in = true;
    let mut any_extremum_in = false;
    for pt in crate::arc_fit::arc_cardinal_extrema(from, to, center, r, ccw) {
        if inside(pt) {
            any_extremum_in = true;
        } else {
            all_extrema_in = false;
        }
    }
    if a_in && b_in && all_extrema_in {
        return TowerMove::Inside;
    }
    if a_in || b_in || any_extremum_in {
        return TowerMove::Crossing;
    }
    let a0 = (from[1] - center[1]).atan2(from[0] - center[0]);
    let a1 = (to[1] - center[1]).atan2(to[0] - center[0]);
    let sweep = crate::arc_fit::arc_sweep_angle(a0, a1, ccw);
    let sweeps = |pt: [f64; 2]| {
        let th = (pt[1] - center[1]).atan2(pt[0] - center[0]);
        let d = if ccw {
            (th - a0).rem_euclid(std::f64::consts::TAU)
        } else {
            (a0 - th).rem_euclid(std::f64::consts::TAU)
        };
        d <= sweep + 1e-9
    };
    for ex in [lo[0], hi[0]] {
        let dx = ex - center[0];
        if dx.abs() <= r {
            let dy = (r * r - dx * dx).max(0.0).sqrt();
            for ey in [center[1] - dy, center[1] + dy] {
                if ey >= lo[1] && ey <= hi[1] && sweeps([ex, ey]) {
                    return TowerMove::Crossing;
                }
            }
        }
    }
    for ey in [lo[1], hi[1]] {
        let dy = ey - center[1];
        if dy.abs() <= r {
            let dx = (r * r - dy * dy).max(0.0).sqrt();
            for ex in [center[0] - dx, center[0] + dx] {
                if ex >= lo[0] && ex <= hi[0] && sweeps([ex, ey]) {
                    return TowerMove::Crossing;
                }
            }
        }
    }
    TowerMove::Outside
}

fn segment_intersects_aabb(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> bool {
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for k in 0..2 {
        let d = b[k] - a[k];
        if d.abs() <= 1e-15 {
            if a[k] < lo[k] || a[k] > hi[k] {
                return false;
            }
        } else {
            let inv = 1.0 / d;
            let mut u0 = (lo[k] - a[k]) * inv;
            let mut u1 = (hi[k] - a[k]) * inv;
            if u0 > u1 {
                std::mem::swap(&mut u0, &mut u1);
            }
            t0 = t0.max(u0);
            t1 = t1.min(u1);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// One layer of the interleaved multi-material plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MmLayer {
    pub index: usize,
    pub z_gcode_mm: f64,
    pub layer_height_mm: f64,
    /// Slots in print order.
    pub order: Vec<usize>,
    /// Tool changes on this layer (including one at the layer start).
    pub tool_changes: usize,
    /// Whether the tower is printed on this layer.
    pub tower: bool,
    /// Active SDF mechanical interlock phase on this layer (`None` if disabled or single-zone layer).
    #[serde(default)]
    pub interlock_phase: Option<InterlockPhase>,
}

/// One zone's Stage 1 output plus its resolved material/nozzle profile and optional interlock fields.
#[derive(Clone)]
pub struct ZonePlan {
    pub(super) woven: bool,
    /// For Palette jobs, index of the source region in the original part.
    /// Each logical spool used by a region owns a disjoint subset of its paths.
    pub color_region: Option<usize>,
    pub name: String,
    pub slot: usize,
    pub color_rgb: Option<[f64; 3]>,
    pub material_name: Option<String>,
    pub slot_profile: SlotMaterialConfig,
    pub stage1: SliceStage1,
    pub(super) even_field: Option<SdfField>,
    pub(super) odd_field: Option<SdfField>,
}

impl std::fmt::Debug for ZonePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZonePlan")
            .field("name", &self.name)
            .field("slot", &self.slot)
            .field("color_rgb", &self.color_rgb)
            .field("material_name", &self.material_name)
            .field("slot_profile", &self.slot_profile)
            .field("has_interlock_fields", &self.even_field.is_some())
            .finish()
    }
}

/// Interleaved multi-material print plan.
#[derive(Clone, Debug)]
pub struct MmPlan {
    pub part_name: String,
    pub config: MultiMaterialConfig,
    pub zones: Vec<ZonePlan>,
    pub layers: Vec<MmLayer>,
    pub tower: TowerGeometry,
    pub initial_slot: usize,
    pub tool_changes: usize,
    /// Tool changes the fixed ascending order would need for the same layers.
    pub fixed_order_tool_changes: usize,
    /// Zone index pairs `(i, j)` that physically touch and participate in mechanical interlocking.
    pub interlocked_pairs: Vec<(usize, usize)>,
    /// Resolved `(from_slot, to_slot) -> purge_volume_mm3` matrix for all slot transitions.
    pub purge_volumes: BTreeMap<(usize, usize), f64>,
    /// Unified compatible nominal build-plate temperature across all slots (C).
    pub bed_temp_c: f64,
    /// Unified compatible first-layer build-plate temperature across all slots (C).
    pub initial_layer_bed_temp_c: f64,
    /// Unified compatible active chamber temperature across all slots (C), if any slot requests one.
    pub chamber_temp_c: Option<f64>,
    /// Slot index dedicated to distinct-material `SupportInterface` deposition (e.g. `Some(1)` on
    /// dual-nozzle Bambu Lab X2D zero-gap support interface jobs), or `None` for standard jobs.
    pub support_interface_slot: Option<usize>,
}

impl MmPlan {
    pub(crate) fn check_interface_schedule(&self) -> crate::Result<()> {
        let needs = self
            .zones
            .iter()
            .any(|zone| zone.stage1.plan.settings.requires_distinct_interface);
        if !needs {
            return Ok(());
        }
        let Some(iface_slot) = self.support_interface_slot else {
            return crate::supports::check_interface_schedule(true);
        };
        let Some(primary) = self.zones.iter().find(|z| z.slot != iface_slot) else {
            return crate::supports::check_interface_schedule(true);
        };
        let Some(iface) = self.zones.iter().find(|z| z.slot == iface_slot) else {
            return crate::supports::check_interface_schedule(true);
        };
        if materials::polymer_family(&primary.slot_profile.material.name)
            == materials::polymer_family(&iface.slot_profile.material.name)
        {
            return Err(SlicerError::InvalidConfig("zero-gap support interface requires a distinct polymer family from the part material".into()));
        }
        let primary_has_iface = self.zones.iter().filter(|z| z.slot != iface_slot).any(|z| {
            z.stage1.plan.layers.iter().any(|l| {
                l.paths.iter().any(|p| {
                    p.role == crate::plan::PathRole::SupportInterface && !p.segments.is_empty()
                })
            })
        });
        if primary_has_iface {
            return Err(SlicerError::InvalidConfig(
                "zero-gap support interface paths leaked onto the primary material slot".into(),
            ));
        }
        if primary.stage1.plan.machine.bambu_model().is_some()
            && self.nozzle_id_for_slot(primary.slot) == self.nozzle_id_for_slot(iface_slot)
        {
            return Err(SlicerError::InvalidConfig(
                "Bambu zero-gap support interface requires distinct physical nozzles".into(),
            ));
        }
        Ok(())
    }

    /// Resolve the active [`SlotMaterialConfig`] for `slot` (falling back to the first zone).
    pub fn slot_profile(&self, slot: usize) -> &SlotMaterialConfig {
        self.zones
            .iter()
            .find(|z| z.slot == slot)
            .map(|z| &z.slot_profile)
            .unwrap_or(&self.zones[0].slot_profile)
    }

    /// Physical nozzle index (`0` = left, `1` = right on X2D; `0..8` on H3C) assigned to `slot`.
    pub fn nozzle_id_for_slot(&self, slot: usize) -> usize {
        self.slot_profile(slot)
            .nozzle_id
            .unwrap_or(if self.config.independent_extruders {
                slot
            } else {
                0
            })
    }

    /// Bambu filament_map addresses extruders (one-based). H3C swaps nozzle
    /// groups on the same extruder, so this is independent of filament_nozzle_map.
    pub(crate) fn filament_map_id(&self, slot: usize) -> u32 {
        if self.config.slice.machine.name.contains("H3C") {
            1
        } else {
            self.nozzle_id_for_slot(slot) as u32 + 1
        }
    }

    /// Ordered tool activations including the initial load, without layer carry-overs.
    pub(crate) fn tool_sequence(&self) -> Vec<usize> {
        let mut tools = vec![self.initial_slot];
        tools.extend(self.layers.iter().flat_map(|l| l.order.iter().copied()));
        tools.dedup();
        tools
    }

    /// Effective volumetric flow limit (mm^3/s) for `slot`.
    pub fn max_flow_for_slot(&self, slot: usize) -> f64 {
        self.slot_profile(slot)
            .max_volumetric_flow_mm3_s
            .unwrap_or(self.config.slice.machine.max_volumetric_flow_mm3_s)
    }

    /// Effective filament extrusion flow ratio multiplier for `slot`.
    pub fn flow_ratio_for_slot(&self, slot: usize) -> f64 {
        self.slot_profile(slot)
            .flow_ratio
            .unwrap_or(self.config.quality.filament_flow_ratio)
    }

    /// Resolved purge volume (mm^3) when switching from `from_slot` to `to_slot`.
    pub fn purge_volume_mm3(&self, from_slot: usize, to_slot: usize) -> f64 {
        tower::purge_volume_mm3(&self.config, &self.purge_volumes, from_slot, to_slot)
    }

    /// Row-major `N x N` flush volume matrix (mm^3) for slots `0..N` (diagonal entries `0.0`),
    /// matching Bambu Studio / OrcaSlicer `flush_volumes_matrix` layout.
    pub fn purge_matrix_flat(&self) -> Vec<f64> {
        let n = self.zones.iter().map(|z| z.slot + 1).max().unwrap_or(0);
        let mut out = Vec::with_capacity(n * n);
        for from in 0..n {
            for to in 0..n {
                out.push(self.purge_volume_mm3(from, to));
            }
        }
        out
    }

    /// Physical nozzle count supported by this plan's machine.
    pub fn machine_nozzle_count(&self) -> usize {
        machine_nozzle_count(
            &self.config.slice.machine,
            self.config.independent_extruders,
        )
    }

    /// How `M104`/`M109` address nozzle heaters on this plan's machine.
    ///
    /// - Bambu Lab X2D / H2D dual-nozzle firmware maps left/main (`nozzle_id = 0`,
    ///   `filament_map = 1`) to `T1` and right/aux (`nozzle_id = 1`, `filament_map = 2`) to
    ///   `T0` (`T{(nozzle_id + 1) % 2}`).
    /// - H3C uses the current nozzle or a filament index `I` for scheduled rack heating.
    ///   The absence of a `T` index does not imply a shared heater.
    /// - Non-Bambu IDEX / multi-toolhead printers (Klipper, Prusa) use direct `T{nozzle_id}`.
    pub fn heater_addressing(&self) -> HeaterAddressing {
        if !self.config.independent_extruders {
            return HeaterAddressing::ActiveOnly;
        }
        let m = &self.config.slice.machine;
        if m.flavor == crate::profile::GcodeFlavor::Bambu {
            if m.bambu_model().is_some_and(BambuModel::dual_nozzle) {
                HeaterAddressing::BambuDualSwapped
            } else {
                // No direct T address here. A rack can still target parked
                // heaters by filament I and needs a vendor timing pass.
                HeaterAddressing::ActiveOnly
            }
        } else {
            HeaterAddressing::DirectToolIndex
        }
    }

    /// The `M104`/`M109` `T{n}` heater index for `slot`, or `None` when the machine uses
    /// no direct T index. This says nothing about shared physical heater state.
    pub fn heater_t_for_slot(&self, slot: usize) -> Option<usize> {
        let nid = self.nozzle_id_for_slot(slot);
        match self.heater_addressing() {
            HeaterAddressing::ActiveOnly => None,
            HeaterAddressing::BambuDualSwapped => Some((nid + 1) % 2),
            HeaterAddressing::DirectToolIndex => Some(nid),
        }
    }

    /// Effective `(reachable_xy_mm, max_z_mm)` for `slot`, combining explicit slot overrides with
    /// machine-enforced physical nozzle reach (e.g. X2D right nozzle `X >= 20.5`, `Z <= 256`).
    pub fn effective_reach_for_slot(&self, slot: usize) -> (([f64; 2], [f64; 2]), f64) {
        let m = &self.config.slice.machine;
        let mut reach = m.bed_xy_bounds();
        let mut max_z = m.bed_size_mm[2];
        let nid = self.nozzle_id_for_slot(slot);
        if let Some((bounds, mz)) = machine_nozzle_reach(m, nid) {
            reach = intersect_xy(reach, bounds);
            max_z = max_z.min(mz);
        }
        let sp = self.slot_profile(slot);
        if let Some(bounds) = sp.reachable_xy_mm {
            reach = intersect_xy(reach, bounds);
        }
        if let Some(sz) = sp.max_z_mm {
            max_z = max_z.min(sz);
        }
        (reach, max_z)
    }

    /// Active nozzle temperature (C) for `slot` on `layer_idx`.
    pub fn active_temp_for_slot(&self, slot: usize, layer_idx: usize) -> f64 {
        let mat = &self.slot_profile(slot).material;
        if layer_idx == 0 {
            mat.effective_initial_layer_nozzle_temp_c()
        } else {
            mat.nozzle_temp_c
        }
    }

    /// Standby nozzle temperature (C) for `slot` when parked idle on a multi-nozzle machine.
    pub fn standby_temp_for_slot(&self, slot: usize) -> f64 {
        let sp = self.slot_profile(slot);
        sp.standby_temp_c
            .unwrap_or_else(|| (sp.material.nozzle_temp_c - 40.0).max(140.0))
    }

    /// Last layer index that requires a toolchange (and therefore the final prime tower layer).
    pub fn last_toolchange_layer(&self) -> Option<usize> {
        self.layers.iter().rposition(|l| l.tool_changes > 0)
    }

    /// Whether a prime tower is scheduled on the layer at print height `z`.
    pub(crate) fn tower_scheduled_at_z(&self, z: f64) -> bool {
        self.layers
            .iter()
            .any(|l| l.tower && (l.z_gcode_mm - z).abs() <= 1e-3)
    }

    /// Classify a depositing XY move against the prime tower using the shared tolerance.
    pub(crate) fn classify_tower_move(
        &self,
        from: [f64; 2],
        to: [f64; 2],
        arc: Option<([f64; 2], bool)>,
    ) -> TowerMove {
        self.tower.classify_move(from, to, arc, TOWER_MOVE_TOL_MM)
    }

    /// Shared classification across motion, tool ownership, and part verification: true iff the
    /// entire depositing move (endpoints and swept arc extrema) fits inside the prime tower on a
    /// layer where the tower is scheduled.
    pub(crate) fn is_scheduled_tower_move(&self, m: &crate::program::reader::Move) -> bool {
        self.classify_tower_move(
            [m.from[0], m.from[1]],
            [m.to[0], m.to[1]],
            m.arc.map(|ccw| (m.center, ccw)),
        ) == TowerMove::Inside
            && self.tower_scheduled_at_z(m.from[2])
            && self.tower_scheduled_at_z(m.to[2])
    }
}

/// Machine-derived physical nozzle count (enforces hardware limits so X2D never silently gets
/// nozzle 2, single-nozzle X1C/A1 never gets nozzle 1, and H3C supports up to 9 Vortek nozzles).
pub(crate) fn machine_nozzle_count(machine: &MachineSpec, independent_extruders: bool) -> usize {
    match machine.bambu_model() {
        Some(BambuModel::X2D | BambuModel::H2D) => 2,
        Some(BambuModel::H3C) => 9,
        Some(BambuModel::H2C) => 7,
        Some(_) => 1,
        None if independent_extruders => 16,
        None => 1,
    }
}

/// How a machine addresses nozzle heaters in `M104` / `M109` commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaterAddressing {
    /// No direct T index. Several physical nozzles may share a carriage.
    /// `M104 S{temp}` / `M109 S{temp}` targets the active nozzle without a `T` index.
    ActiveOnly,
    /// Bambu Lab dual-nozzle X2D / H2D firmware convention: `T{(nozzle_id + 1) % 2}`
    /// (`nozzle_id 0` left/main -> `T1`; `nozzle_id 1` right/aux -> `T0`).
    BambuDualSwapped,
    /// Standard Klipper / Marlin / Prusa multi-extruder convention: `T{nozzle_id}`.
    DirectToolIndex,
}

/// Machine-derived physical reach `((min_xy, max_xy), max_z)` for physical nozzle `nozzle_id`.
/// Automatically enforces official X2D, H2D, H2C, and H3C per-nozzle envelopes without opt-in helpers.
pub(crate) fn machine_nozzle_reach(
    machine: &MachineSpec,
    nozzle_id: usize,
) -> Option<(([f64; 2], [f64; 2]), f64)> {
    let model = machine.bambu_model();
    if model == Some(BambuModel::X2D) {
        if nozzle_id == 0 {
            Some((([0.0, 0.0], [256.0, 256.0]), 261.0))
        } else if nozzle_id == 1 {
            Some((([20.5, 0.0], [256.0, 256.0]), 256.0))
        } else {
            None
        }
    } else if model == Some(BambuModel::H2D) {
        // Official Bambu Lab H2D: nozzle 0 X=[0,325] Z<=320, nozzle 1 X=[25,350] Z<=325.
        if nozzle_id == 0 {
            Some((([0.0, 0.0], [325.0, 320.0]), 320.0))
        } else if nozzle_id == 1 {
            Some((([25.0, 0.0], [350.0, 320.0]), 325.0))
        } else {
            None
        }
    } else if model == Some(BambuModel::H2C) {
        // Official Bambu Lab H2C: left nozzle 0 X=[0,325] Z<=320, right Vortek hotends 1..6 X=[25,330] Z<=325.
        if nozzle_id == 0 {
            Some((([0.0, 0.0], [325.0, 320.0]), 320.0))
        } else {
            Some((([25.0, 0.0], [330.0, 320.0]), 325.0))
        }
    } else if model == Some(BambuModel::H3C) {
        Some((([0.0, 0.0], [330.0, 320.0]), 325.0))
    } else {
        None
    }
}

fn intersect_xy(
    (lo, hi): ([f64; 2], [f64; 2]),
    (other_lo, other_hi): ([f64; 2], [f64; 2]),
) -> ([f64; 2], [f64; 2]) {
    (
        [lo[0].max(other_lo[0]), lo[1].max(other_lo[1])],
        [hi[0].min(other_hi[0]), hi[1].min(other_hi[1])],
    )
}
