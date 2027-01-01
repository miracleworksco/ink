//! Core Stage 1 print plan data structures (`PrintPlan`, `LayerPlan`, `ToolPath`, `PathSegment`,
//! `PathRole`, and `SliceStage1`).

use crate::arc_fit::arc_sweep_angle;
use crate::contour::hypot2;
use crate::motion_quality::{MotionQualityConfig, OverhangSpan};
use crate::profile::{DerivedSettings, InfillPattern, MachineSpec, MaterialSpec, PrintIntent};
use crate::risk::RiskReport;
use serde::{Deserialize, Serialize};

/// Semantic role of a toolpath in the Stage 1 `PrintPlan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathRole {
    OuterWall,
    InnerWall,
    HoleOuterWall,
    HoleInnerWall,
    ThinWall,
    BottomSkin,
    /// Sub-top solid backing layers (fast internal solid speed & default accel).
    InternalSolid,
    /// Exposed topmost cosmetic surface (slow top-surface speed & top-surface accel).
    TopSkin,
    Infill,
    Travel,
    Support,
    SupportInterface,
    /// A span-aligned bridge strand from anchor to anchor (see [`crate::bridge`]).
    Bridge,
}

impl PathRole {
    pub fn as_str(self) -> &'static str {
        match self {
            PathRole::OuterWall => "OuterWall",
            PathRole::InnerWall => "InnerWall",
            PathRole::HoleOuterWall => "HoleOuterWall",
            PathRole::HoleInnerWall => "HoleInnerWall",
            PathRole::ThinWall => "ThinWall",
            PathRole::BottomSkin => "BottomSkin",
            PathRole::InternalSolid => "InternalSolid",
            PathRole::TopSkin => "TopSkin",
            PathRole::Infill => "Infill",
            PathRole::Travel => "Travel",
            PathRole::Support => "Support",
            PathRole::SupportInterface => "SupportInterface",
            PathRole::Bridge => "Bridge",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        match s {
            "OuterWall" => Some(PathRole::OuterWall),
            "InnerWall" => Some(PathRole::InnerWall),
            "HoleOuterWall" => Some(PathRole::HoleOuterWall),
            "HoleInnerWall" => Some(PathRole::HoleInnerWall),
            "ThinWall" => Some(PathRole::ThinWall),
            "BottomSkin" => Some(PathRole::BottomSkin),
            "InternalSolid" => Some(PathRole::InternalSolid),
            "TopSkin" => Some(PathRole::TopSkin),
            "Infill" => Some(PathRole::Infill),
            "Travel" => Some(PathRole::Travel),
            "Support" => Some(PathRole::Support),
            "SupportInterface" => Some(PathRole::SupportInterface),
            "Bridge" => Some(PathRole::Bridge),
            _ => None,
        }
    }
}

/// Individual motion segment inside a `ToolPath`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PathSegment {
    Line {
        start: [f64; 2],
        end: [f64; 2],
        width_mm: f64,
        feed_mm_s: f64,
    },
    Arc {
        start: [f64; 2],
        end: [f64; 2],
        center: [f64; 2],
        radius_mm: f64,
        ccw: bool,
        width_mm: f64,
        feed_mm_s: f64,
    },
    Travel {
        start: [f64; 2],
        end: [f64; 2],
        feed_mm_s: f64,
        retract: bool,
        crosses_air: bool,
    },
}

impl PathSegment {
    pub fn start(&self) -> [f64; 2] {
        match *self {
            PathSegment::Line { start, .. }
            | PathSegment::Arc { start, .. }
            | PathSegment::Travel { start, .. } => start,
        }
    }

    pub fn end(&self) -> [f64; 2] {
        match *self {
            PathSegment::Line { end, .. }
            | PathSegment::Arc { end, .. }
            | PathSegment::Travel { end, .. } => end,
        }
    }

    pub fn length_mm(&self) -> f64 {
        match *self {
            PathSegment::Line { start, end, .. } | PathSegment::Travel { start, end, .. } => {
                hypot2(start, end)
            }
            PathSegment::Arc {
                start,
                end,
                center,
                radius_mm,
                ccw,
                ..
            } => {
                let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
                let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                let sweep = arc_sweep_angle(a0, a1, ccw);
                radius_mm * sweep
            }
        }
    }

    /// Exact point at arc-length offset `t` (clamped to the segment) from the segment start.
    pub fn point_along(&self, t: f64) -> [f64; 2] {
        match *self {
            PathSegment::Line { start, end, .. } | PathSegment::Travel { start, end, .. } => {
                let len = hypot2(start, end);
                if len < 1e-12 {
                    return start;
                }
                let u = (t / len).clamp(0.0, 1.0);
                [
                    start[0] + u * (end[0] - start[0]),
                    start[1] + u * (end[1] - start[1]),
                ]
            }
            PathSegment::Arc {
                start,
                end,
                center,
                radius_mm,
                ccw,
                ..
            } => {
                let a0 = (start[1] - center[1]).atan2(start[0] - center[0]);
                let a1 = (end[1] - center[1]).atan2(end[0] - center[0]);
                let sweep = arc_sweep_angle(a0, a1, ccw);
                let r = radius_mm.max(1e-9);
                let dth = (t / r).clamp(0.0, sweep);
                let a = if ccw { a0 + dth } else { a0 - dth };
                [center[0] + r * a.cos(), center[1] + r * a.sin()]
            }
        }
    }

    pub fn feed_mm_s(&self) -> f64 {
        match *self {
            PathSegment::Line { feed_mm_s, .. }
            | PathSegment::Arc { feed_mm_s, .. }
            | PathSegment::Travel { feed_mm_s, .. } => feed_mm_s,
        }
    }
}

/// Ordered sequence of connected motion primitives sharing a semantic role.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolPath {
    pub role: PathRole,
    pub closed: bool,
    pub target_iso_level_mm: Option<f64>,
    pub segments: Vec<PathSegment>,
}

/// Exterior section endpoints, in bed XY. The segment mean alone loses
/// the target radius at a taper, especially when a scarf revisits it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct WallTaper {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub widths: [f64; 2],
    pub role: PathRole,
}

impl ToolPath {
    pub(crate) fn volume_mm3(&self, height: f64, bridge_ratio: f64) -> f64 {
        self.segments
            .iter()
            .map(|seg| match *seg {
                PathSegment::Line { width_mm, .. } | PathSegment::Arc { width_mm, .. } => {
                    seg.length_mm()
                        * crate::ops::planar_area(self.role, width_mm, height, bridge_ratio)
                }
                PathSegment::Travel { .. } => 0.,
            })
            .sum()
    }
}

/// Complete slice plan for a single layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct LayerPlan {
    pub index: usize,
    /// Nozzle print height written to G-code (top of deposited layer, mm).
    pub z_gcode_mm: f64,
    /// Exact SDF slice plane Z (mid-layer height, mm).
    pub z_sample_mm: f64,
    pub layer_height_mm: f64,
    pub paths: Vec<ToolPath>,
    pub estimated_time_s: f64,
    pub speed_scale: f64,
    /// The public planning API projects scheduled speeds back onto geometry.
    /// Preserve design requests for recompilation, without undoing caller edits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) preview_feeds: Vec<Vec<(f64, f64)>>,
    pub fan_percent: f64,
    /// Outer-wall stretches hanging past the layer below (filled when a
    /// [`MotionQualityConfig`] asks for overhang speed or cooling).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overhangs: Vec<OverhangSpan>,
    /// True when [`crate::nonplanar::trim_planar_plan`] clipped beads on this layer under a
    /// conformal non-planar skin: open outer-wall arcs on trimmed layers terminate flush under
    /// the skin and use plain wipe-retracts instead of 180-degree fold-back open scarfs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nonplanar_trimmed: bool,
    /// Samples of original wall centerlines removed by the conformal trim, in bed XY.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trimmed_wall_samples: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) wall_tapers: Vec<WallTaper>,
}

impl LayerPlan {
    pub(crate) fn volume_mm3(&self, bridge_ratio: f64) -> f64 {
        self.paths
            .iter()
            .map(|p| p.volume_mm3(self.layer_height_mm, bridge_ratio))
            .sum()
    }

    pub(crate) fn nominal_feed(&self, i: usize, j: usize, feed: f64) -> f64 {
        self.preview_feeds
            .get(i)
            .and_then(|v| v.get(j))
            .filter(|(_, shown)| *shown == feed)
            .map_or(feed, |(requested, _)| *requested)
    }
    pub(crate) fn restore_feeds(&mut self) {
        for (path, feeds) in self
            .paths
            .iter_mut()
            .zip(std::mem::take(&mut self.preview_feeds))
        {
            for (s, (request, shown)) in path.segments.iter_mut().zip(feeds) {
                if let PathSegment::Line { feed_mm_s, .. } | PathSegment::Arc { feed_mm_s, .. } = s
                    && *feed_mm_s == shown
                {
                    *feed_mm_s = request
                }
            }
        }
        self.speed_scale = 1.;
    }

    /// True when this layer contains at least one non-travel depositing segment.
    /// Shared by G-code compilation, `.gcode.3mf` packaging, and template layer counting so
    /// trimmed empty layers under a non-planar skin are counted consistently everywhere.
    pub fn has_deposition(&self) -> bool {
        self.paths.iter().any(|p| {
            p.role != PathRole::Travel
                && p.segments
                    .iter()
                    .any(|s| !matches!(s, PathSegment::Travel { .. }))
        })
    }
}

/// Stage 1 inspectable, JSON-serializable print plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintPlan {
    pub part_name: String,
    pub bed_bounds_mm: ([f64; 3], [f64; 3]),
    pub bed_offset_mm: [f64; 3],
    pub machine: MachineSpec,
    pub material: MaterialSpec,
    pub intent: PrintIntent,
    pub infill_pattern: InfillPattern,
    pub settings: DerivedSettings,
    /// How the G-code compilers move the nozzle (Layer 2); the default changes nothing.
    #[serde(default)]
    pub motion_quality: MotionQualityConfig,
    pub layers: Vec<LayerPlan>,
}

impl PrintPlan {
    /// Count of layers that actually deposit plastic (excludes layers completely shaved away
    /// under a non-planar conformal skin).
    pub fn depositing_layer_count(&self) -> usize {
        self.layers.iter().filter(|l| l.has_deposition()).count()
    }
}

/// Combined Stage 1 output: inspectable `PrintPlan` + AI-readable `RiskReport`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SliceStage1 {
    pub plan: PrintPlan,
    pub report: RiskReport,
}
