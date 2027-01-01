//! Support tuning and the planned skeleton: targets, nodes, paths, layers.

use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use serde::{Deserialize, Serialize};

/// How supports are sourced for a print.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SupportMode {
    /// SDF-native organic tree supports only.
    #[default]
    Auto,
    /// Only agent-designed support bodies authored in `.ink` (or mapped via CLI/API).
    /// No automatic trees are generated; the verifier reports any uncovered overhangs.
    Designed,
    /// Agent-designed supports satisfy every overhang they physically support, and SDF-native
    /// auto-supports fill in only the remaining uncovered overhangs.
    Hybrid,
}

impl SupportMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "tree" => Some(Self::Auto),
            "designed" | "custom" | "manual" => Some(Self::Designed),
            "hybrid" | "mixed" => Some(Self::Hybrid),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Designed => "designed",
            Self::Hybrid => "hybrid",
        }
    }
}

/// Whether a support toolpath came from the auto tree planner or a designed support body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SupportSource {
    #[default]
    Auto,
    Designed,
}

/// Tuning for SDF-native tree supports and agent-designed supports. `Default` suits a 0.4 mm nozzle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SupportConfig {
    /// Support generation mode: `Auto`, `Designed`, or `Hybrid`.
    pub mode: SupportMode,
    /// Overhang angle from vertical above which a surface needs support; defaults to the
    /// `RiskReport`'s threshold.
    pub overhang_threshold_deg: Option<f64>,
    /// Exclude real printable bridges (detected via [`crate::bridge::detect_bridges`]) from
    /// overhang support targets so bridges are not needlessly supported.
    pub exclude_bridges: bool,
    /// Restrict auto tree roots strictly to the build plate (`z = 0`). When `false`, branches
    /// still strongly prefer the build plate, and land cleanly on an upward-facing part deck
    /// (with a bottom support interface) only when no bed route exists.
    pub build_plate_only: bool,
    /// Least distance between any auto support trunk bead and the part outside the interface zone
    /// under an overhang (XY trunk clearance).
    pub min_part_clearance_mm: f64,
    /// Vertical gap between a top support interface and the overhang surface above it
    /// (`top_z_distance_mm`). Set to `0.0` for dissimilar-material (soluble / breakaway
    /// dual-nozzle) zero-gap interfaces.
    pub z_contact_gap_mm: f64,
    /// Vertical gap between a bottom support interface and an upward-facing part surface it
    /// rests on (`bottom_z_distance_mm`). Set to `0.0` for dissimilar-material interfaces.
    pub bottom_z_distance_mm: f64,
    /// Explicit opt-in for dissimilar-material (dual-nozzle soluble / breakaway) support
    /// interfaces. Required whenever `z_contact_gap_mm == 0.0` or `bottom_z_distance_mm == 0.0`
    /// so single-material prints can never accidentally weld at 0 mm.
    pub dissimilar_interface_material: bool,
    /// Horizontal XY separation kept from vertical / side part walls by support interfaces
    /// (including in zero-gap mode) and by agent-designed support bodies (`xy_distance_mm`).
    pub interface_xy_clearance_mm: f64,
    /// Number of dense support interface layers immediately below an overhang (and above a
    /// part-resting foot).
    pub interface_layers: usize,
    /// Furthest any target may be from its nearest tip.
    pub tip_spacing_mm: f64,
    pub tip_radius_mm: f64,
    pub branch_radius_mm: f64,
    pub max_trunk_radius_mm: f64,
    /// Steepest lean of a branch from vertical.
    pub max_branch_angle_deg: f64,
    /// Steepest upward-facing part surface slope (degrees from horizontal, `0` = flat deck) on
    /// which a tree support foot is allowed to land when `build_plate_only = false`.
    pub max_part_landing_angle_deg: f64,
    /// Depth below a tip over which it widens to a branch and its clearance ramps up.
    pub interface_height_mm: f64,
    /// Height above the bed over which a trunk flares, and by how much at the bed.
    pub flare_height_mm: f64,
    pub flare_factor: f64,
    /// Extra outward first-layer brim width (mm) around each bed-anchored support foot for
    /// rock-solid bed adhesion; clipped to keep `min_part_clearance_mm` from the part.
    pub brim_width_mm: f64,
    /// Branches closer than this steer toward each other.
    pub merge_radius_mm: f64,
    pub line_width_mm: Option<f64>,
    /// Print speed (mm/s) for support trunks; `None` uses fast trunk speed (`0.75 * inner_wall`).
    pub speed_mm_s: Option<f64>,
    /// Print speed (mm/s) for support interface layers; `None` prints slower than trunks for crisp
    /// breakaway roofs (respecting `speed_mm_s` when explicitly capped).
    pub interface_speed_mm_s: Option<f64>,
    /// Sparse rectilinear infill spacing (mm) inside thick agent-designed support bodies.
    pub designed_infill_spacing_mm: f64,
    /// Line spacing (mm) inside dense support interface pads / designed interface bodies;
    /// `None` uses the support bead width (100% solid roof).
    pub interface_line_spacing_mm: Option<f64>,
    /// Spacing of the columns scanned for overhanging surface.
    pub target_sample_mm: f64,
}

impl Default for SupportConfig {
    fn default() -> Self {
        Self {
            mode: SupportMode::Auto,
            overhang_threshold_deg: None,
            exclude_bridges: true,
            build_plate_only: false,
            min_part_clearance_mm: 0.8,
            z_contact_gap_mm: 0.20,
            bottom_z_distance_mm: 0.20,
            dissimilar_interface_material: false,
            interface_xy_clearance_mm: 0.35,
            interface_layers: 3,
            tip_spacing_mm: 2.0,
            tip_radius_mm: 0.6,
            branch_radius_mm: 1.0,
            max_trunk_radius_mm: 2.5,
            max_branch_angle_deg: 40.0,
            max_part_landing_angle_deg: 45.0,
            interface_height_mm: 1.2,
            flare_height_mm: 3.0,
            flare_factor: 1.8,
            brim_width_mm: 1.2,
            merge_radius_mm: 10.0,
            line_width_mm: None,
            speed_mm_s: None,
            interface_speed_mm_s: None,
            designed_infill_spacing_mm: 2.4,
            interface_line_spacing_mm: None,
            target_sample_mm: 0.5,
        }
    }
}

impl SupportConfig {
    /// Model zero-gap contact for geometry studies. This preset does not assign
    /// a second material or authorize manufacturing output.
    pub fn dissimilar_interface() -> Self {
        Self {
            z_contact_gap_mm: 0.0,
            bottom_z_distance_mm: 0.0,
            dissimilar_interface_material: true,
            interface_layers: 2,
            interface_xy_clearance_mm: 0.35,
            ..Self::default()
        }
    }

    /// Agent-designed supports only (`SupportMode::Designed`).
    pub fn designed_only() -> Self {
        Self {
            mode: SupportMode::Designed,
            ..Self::default()
        }
    }

    /// Hybrid mode (`SupportMode::Hybrid`): designed supports first, auto trees for any remaining
    /// uncovered overhangs.
    pub fn hybrid() -> Self {
        Self {
            mode: SupportMode::Hybrid,
            ..Self::default()
        }
    }

    /// True when zero-gap dissimilar-material top interface mode is active.
    #[inline]
    pub fn is_zero_gap_top(&self) -> bool {
        self.z_contact_gap_mm <= 1e-9
    }

    /// True when zero-gap dissimilar-material bottom interface mode is active.
    #[inline]
    pub fn is_zero_gap_bottom(&self) -> bool {
        self.bottom_z_distance_mm <= 1e-9
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for (name, v, lo, hi) in [
            (
                "min_part_clearance_mm",
                self.min_part_clearance_mm,
                0.4,
                10.0,
            ),
            ("z_contact_gap_mm", self.z_contact_gap_mm, 0.0, 1.0),
            ("bottom_z_distance_mm", self.bottom_z_distance_mm, 0.0, 1.0),
            (
                "interface_xy_clearance_mm",
                self.interface_xy_clearance_mm,
                0.15,
                10.0,
            ),
            ("tip_spacing_mm", self.tip_spacing_mm, 0.5, 20.0),
            ("tip_radius_mm", self.tip_radius_mm, 0.3, 5.0),
            (
                "branch_radius_mm",
                self.branch_radius_mm,
                self.tip_radius_mm,
                10.0,
            ),
            (
                "max_trunk_radius_mm",
                self.max_trunk_radius_mm,
                self.branch_radius_mm,
                20.0,
            ),
            ("max_branch_angle_deg", self.max_branch_angle_deg, 5.0, 60.0),
            (
                "max_part_landing_angle_deg",
                self.max_part_landing_angle_deg,
                5.0,
                60.0,
            ),
            ("interface_height_mm", self.interface_height_mm, 0.2, 10.0),
            ("flare_height_mm", self.flare_height_mm, 0.2, 20.0),
            ("flare_factor", self.flare_factor, 1.0, 4.0),
            ("brim_width_mm", self.brim_width_mm, 0.0, 15.0),
            ("merge_radius_mm", self.merge_radius_mm, 0.0, 100.0),
            (
                "designed_infill_spacing_mm",
                self.designed_infill_spacing_mm,
                0.3,
                20.0,
            ),
            ("target_sample_mm", self.target_sample_mm, 0.1, 5.0),
        ] {
            if !v.is_finite() || !lo.is_finite() || v < lo || v > hi {
                return Err(SlicerError::InvalidConfig(format!(
                    "supports: {name} must be finite and in [{lo}, {hi}], got {v}"
                )));
            }
        }
        // Contact gaps must be either exactly 0.0 (dissimilar-material zero-gap mode) or in
        // [0.05, 1.0] mm; tiny positive gaps in (0, 0.05) are refused.
        for (name, g) in [
            ("z_contact_gap_mm", self.z_contact_gap_mm),
            ("bottom_z_distance_mm", self.bottom_z_distance_mm),
        ] {
            if g != 0.0 && !(0.05..=1.0).contains(&g) {
                return Err(SlicerError::InvalidConfig(format!(
                    "supports: {name} must be 0.0 (dissimilar interface) or in [0.05, 1.0], got {g}"
                )));
            }
            if g == 0.0 && !self.dissimilar_interface_material {
                return Err(SlicerError::InvalidConfig(format!(
                    "supports: {name} == 0.0 requires dissimilar_interface_material = true (dual-nozzle breakaway/soluble interface); same-material prints must use >= 0.05 mm"
                )));
            }
        }
        if self.interface_layers == 0 || self.interface_layers > 10 {
            return Err(SlicerError::InvalidConfig(format!(
                "supports: interface_layers must be in [1, 10], got {}",
                self.interface_layers
            )));
        }
        for (name, v) in [
            ("overhang_threshold_deg", self.overhang_threshold_deg),
            ("line_width_mm", self.line_width_mm),
            ("speed_mm_s", self.speed_mm_s),
            ("interface_speed_mm_s", self.interface_speed_mm_s),
            ("interface_line_spacing_mm", self.interface_line_spacing_mm),
        ] {
            if let Some(v) = v
                && (!v.is_finite() || v <= 0.0)
            {
                return Err(SlicerError::InvalidConfig(format!(
                    "supports: {name} must be finite and > 0, got {v}"
                )));
            }
        }
        if let Some(t) = self.overhang_threshold_deg
            && t >= 90.0
        {
            return Err(SlicerError::InvalidConfig(format!(
                "supports: overhang_threshold_deg must be below 90, got {t}"
            )));
        }
        Ok(())
    }

    /// Minimum upward normal Z component `g_z / |g| = cos(max_part_landing_angle_deg)` for a
    /// part surface to accept a tree-support bottom landing.
    #[inline]
    pub(super) fn min_part_landing_nz(&self) -> f64 {
        self.max_part_landing_angle_deg.to_radians().cos()
    }

    pub(super) fn width(&self, plan: &PrintPlan) -> f64 {
        self.line_width_mm
            .unwrap_or(plan.settings.inner_wall_width_mm)
    }

    /// Trunk radius at height `z` above its anchor (`z_base = 0` on the bed), flared toward its foot.
    pub(super) fn flared(&self, radius: f64, z: f64) -> f64 {
        let t = (1.0 - z / self.flare_height_mm).clamp(0.0, 1.0);
        radius * (1.0 + (self.flare_factor - 1.0) * t * t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetKind {
    Overhang,
    FloatingIsland,
}

/// A point of the part's underside that needs support.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportTarget {
    pub point_mm: [f64; 3],
    /// Overhang angle from vertical (90 = flat underside).
    pub angle_deg: f64,
    pub kind: TargetKind,
    /// The connected patch of underside this target lies on. Targets of one overhang or one
    /// island share it; two separate features do not, even side by side at the same height.
    pub region: usize,
}

/// One node of a support skeleton. Branches run from each node down to its `parent`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportNode {
    pub pos_mm: [f64; 3],
    pub radius_mm: f64,
    /// The next node toward the bed or part deck; `None` for a root anchor.
    pub parent: Option<usize>,
    /// Contact tips carried by this node.
    pub tips: usize,
    /// True for the contact tip at the top of a branch.
    pub is_tip: bool,
    /// True for a root anchor resting on an upward-facing part surface instead of the build plate.
    #[serde(default)]
    pub on_part: bool,
    /// Height of the lowest contact above this node, for the interface zone.
    pub(super) tip_z_mm: f64,
    /// Top Z of the sloped/curved part-landing footprint for a part-resting root (`0.0` otherwise).
    #[serde(default)]
    pub(super) landing_top_z_mm: f64,
}

/// A sliced support toolpath on one layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportPath {
    pub interface: bool,
    pub closed: bool,
    pub points: Vec<[f64; 2]>,
    /// Whether this path came from auto tree generation or an agent-designed support body.
    #[serde(default)]
    pub source: SupportSource,
    /// Optional per-path bead width (mm), used for thin single-wall designed fins; `None` uses
    /// `SupportPlan::line_width_mm`.
    #[serde(default)]
    pub width_mm: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportLayer {
    pub layer_index: usize,
    pub z_mm: f64,
    pub paths: Vec<SupportPath>,
}

/// Planned supports (auto tree, agent-designed, or hybrid): targets, skeleton and sliced toolpaths.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupportPlan {
    #[serde(default)]
    pub mode: SupportMode,
    pub targets: Vec<SupportTarget>,
    /// Overhang targets excluded because they lie on a real printable bridge.
    #[serde(default)]
    pub excluded_bridge_targets: usize,
    /// Targets covered by agent-designed supports.
    #[serde(default)]
    pub designed_covered_targets: usize,
    /// Targets assigned to / covered by SDF-native auto tree supports.
    #[serde(default)]
    pub auto_covered_targets: usize,
    /// Contact points of the auto tips that reached the bed or a part deck.
    pub tips_mm: Vec<[f64; 3]>,
    /// Tips with no collision-free route to the build plate (or part deck when enabled).
    pub unsupported_tips_mm: Vec<[f64; 3]>,
    pub nodes: Vec<SupportNode>,
    /// Indices of the root anchors in `nodes` (build plate or part deck).
    pub roots: Vec<usize>,
    /// Number of root anchors resting on the part rather than the build plate.
    #[serde(default)]
    pub part_resting_roots: usize,
    /// Unbranched runs of the skeleton (tip to junction, junction to junction, junction to root).
    pub branch_count: usize,
    pub layers: Vec<SupportLayer>,
    pub line_width_mm: f64,
    pub volume_mm3: f64,
    #[serde(default)]
    pub designed_volume_mm3: f64,
    #[serde(default)]
    pub auto_volume_mm3: f64,
    pub overhang_threshold_deg: f64,
}

impl SupportPlan {
    pub(super) fn empty(
        mode: SupportMode,
        targets: Vec<SupportTarget>,
        excluded_bridge_targets: usize,
        line_width_mm: f64,
        overhang_threshold_deg: f64,
    ) -> Self {
        Self {
            mode,
            targets,
            excluded_bridge_targets,
            designed_covered_targets: 0,
            auto_covered_targets: 0,
            tips_mm: Vec::new(),
            unsupported_tips_mm: Vec::new(),
            nodes: Vec::new(),
            roots: Vec::new(),
            part_resting_roots: 0,
            branch_count: 0,
            layers: Vec::new(),
            line_width_mm,
            volume_mm3: 0.0,
            designed_volume_mm3: 0.0,
            auto_volume_mm3: 0.0,
            overhang_threshold_deg,
        }
    }
}
