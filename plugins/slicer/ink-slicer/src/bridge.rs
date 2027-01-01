//! Exact bridge detection and span-aligned bridge toolpaths, straight from the 3D SDF.
//!
//! On layer `i` the unsupported set is where the part is solid on this layer's mid-plane and air
//! on the one below: `f(x, y, z_i) <= 0` and `f(x, y, z_{i-1}) > 0`. Each connected piece of it
//! is one of three things:
//! - a **bridge**: some direction crosses it with both ends resting on material that is solid on
//!   both layers, for at least the anchor overlap. Strands are laid along the direction with
//!   the shortest such span.
//! - a **cantilever**: it touches supported material but no direction anchors both ends.
//! - a **floating island**: it touches no supported material at all.
//!
//! [`verify_bridges`] re-checks every strand against the SDF with its own ray marching, and
//! independently searches for a shorter anchored direction.

mod detect;
mod probe;
mod verify;

pub use detect::{detect_bridges, unsupported_regions};
pub use verify::{BridgeVerificationReport, verify_bridges};

use crate::error::{Result, SlicerError};
use crate::profile::MachineSpec;
use serde::{Deserialize, Serialize};
use std::f64::consts::FRAC_PI_4;

/// Bridging limits and print settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BridgeConfig {
    /// Longest unsupported span a strand may cross (mm).
    pub max_bridge_span_mm: f64,
    /// Length each strand end must rest on supported material (mm).
    pub anchor_overlap_mm: f64,
    /// Strand diameter: a bridge strand hangs as a round thread the size of the nozzle.
    pub line_width_mm: f64,
    pub line_spacing_mm: f64,
    /// Extrusion multiplier on the round strand; slightly under 1 keeps strands taut.
    pub flow_ratio: f64,
    pub speed_mm_s: f64,
    pub fan_percent: f64,
    /// Cell size of the unsupported-region search (mm).
    pub grid_step_mm: f64,
    /// Regions narrower than this are perimeter overhang, left to the risk report (mm).
    pub min_region_width_mm: f64,
    pub min_region_area_mm2: f64,
}

impl BridgeConfig {
    /// Defaults for a modern high-cooling printer with `machine`'s nozzle.
    pub fn for_machine(machine: &MachineSpec) -> Self {
        let d = machine.nozzle_diameter_mm;
        let flow_ratio = 0.92;
        let strand_area = flow_ratio * FRAC_PI_4 * d * d;
        let max_speed = if strand_area > 0.0 && machine.max_volumetric_flow_mm3_s.is_finite() {
            (machine.max_volumetric_flow_mm3_s / strand_area) * 0.99
        } else {
            40.0
        };
        Self {
            max_bridge_span_mm: 25.0,
            anchor_overlap_mm: 0.8,
            line_width_mm: d,
            line_spacing_mm: d,
            flow_ratio,
            speed_mm_s: 40.0_f64.min(max_speed).clamp(1e-3, 500.0),
            fan_percent: 100.0,
            grid_step_mm: 0.5 * d,
            min_region_width_mm: 2.0 * d,
            min_region_area_mm2: 1.0,
        }
    }

    /// Farthest a region that is no bridge may reach over air from supported material, on a
    /// layer `dz` above the one below, and still print without supports (mm): the widest
    /// shoulder strip of a round hole's crown that prints as an arch.
    ///
    /// Above a layer plane, a circular arch of radius `r` widens by at most `sqrt(2 r dz)` per
    /// layer, and an arch prints when its 45 degree chord `2 r sin 45` is a bridge that prints,
    /// so `r <= max_bridge_span_mm / sqrt(2)` and every such shoulder is at most
    /// `sqrt(sqrt(2) max_bridge_span_mm dz)` wide. One grid step covers the detection grid's
    /// quantisation. A 0.2 mm layer under a 25 mm span allows 2.86 mm.
    pub fn arch_reach_limit(&self, dz: f64) -> f64 {
        (std::f64::consts::SQRT_2 * self.max_bridge_span_mm * dz.max(0.0)).sqrt()
            + self.grid_step_mm
    }

    /// Cross-section of one bridge strand (mm^2).
    pub fn strand_area_mm2(&self) -> f64 {
        self.flow_ratio * FRAC_PI_4 * self.line_width_mm * self.line_width_mm
    }

    pub fn validate(&self) -> Result<()> {
        let checks = [
            ("max_bridge_span_mm", self.max_bridge_span_mm, 0.5, 500.0),
            ("anchor_overlap_mm", self.anchor_overlap_mm, 0.1, 10.0),
            ("line_width_mm", self.line_width_mm, 0.1, 2.0),
            ("line_spacing_mm", self.line_spacing_mm, 0.05, 5.0),
            ("flow_ratio", self.flow_ratio, 0.5, 1.5),
            ("speed_mm_s", self.speed_mm_s, 1e-3, 500.0),
            ("fan_percent", self.fan_percent, 0.0, 100.0),
            ("grid_step_mm", self.grid_step_mm, 0.02, 2.0),
            ("min_region_width_mm", self.min_region_width_mm, 0.0, 50.0),
            ("min_region_area_mm2", self.min_region_area_mm2, 0.0, 1e4),
        ];
        for (name, v, lo, hi) in checks {
            if !v.is_finite() || v < lo || v > hi {
                return Err(SlicerError::InvalidConfig(format!(
                    "bridge {name} must be finite and in [{lo}, {hi}], got {v}"
                )));
            }
        }
        Ok(())
    }
}

/// What an unsupported region on one layer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnsupportedKind {
    /// Anchored on supported material at both ends of some direction.
    Bridge,
    /// Attached to supported material, but never at both ends: an overhang.
    Cantilever,
    /// Attached to no supported material.
    FloatingIsland,
}

/// One connected unsupported region on one layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BridgeRegionReport {
    pub layer_index: usize,
    /// Nozzle Z of the layer.
    pub z_mm: f64,
    /// Mid-plane of this layer and of the layer below, where the SDF is read.
    pub z_sample_mm: f64,
    pub z_below_mm: f64,
    pub kind: UnsupportedKind,
    /// A bridge whose span fits `max_bridge_span_mm`; bridge paths are emitted for it.
    pub printable: bool,
    /// A bridge whose shortest anchored span is still too long to print.
    pub exceeds_span: bool,
    pub centroid_xy_mm: [f64; 2],
    /// A point well inside the region.
    pub probe_xy_mm: [f64; 2],
    pub area_mm2: f64,
    /// Direction of the shortest anchored span, in [0, 180) degrees from +X. Bridges only.
    pub span_direction_deg: Option<f64>,
    pub min_span_mm: f64,
    pub max_span_mm: f64,
    /// Shortest length of supported material found past a strand end, measured up to twice
    /// the required overlap (mm).
    pub anchor_overlap_mm: f64,
    /// Share of the region on strands anchored at both ends, in its best direction.
    pub anchored_coverage: f64,
    /// Farthest the region reaches from material supported on the layer below, along paths
    /// through it on the detection grid (mm); `None` when no supported material is beside it.
    /// For a bridge, how far its cells no anchored strand crosses reach from those strands and
    /// that material; `None` when strands cross all of it.
    #[serde(default)]
    pub reach_mm: Option<f64>,
    /// Where it reaches `reach_mm`, in bed coordinates.
    #[serde(default)]
    pub reach_xy_mm: Option<[f64; 2]>,
}

impl BridgeRegionReport {
    /// Why this region cannot print without supports, as `(reach, limit)` in mm: a bridge longer
    /// than `cfg.max_bridge_span_mm`, or a region reaching farther from supported material than
    /// [`BridgeConfig::arch_reach_limit`] (for a bridge, the part no anchored strand crosses,
    /// reaching from the strands: a finger off a bridge hangs as it would off a wall). `None`
    /// when it prints; a region with no supported material beside it is a floating island, the
    /// risk report's.
    pub fn needs_support(&self, cfg: &BridgeConfig) -> Option<(f64, f64)> {
        if self.kind == UnsupportedKind::Bridge && self.exceeds_span {
            return Some((self.max_span_mm, cfg.max_bridge_span_mm));
        }
        let limit = cfg.arch_reach_limit(self.z_sample_mm - self.z_below_mm);
        self.reach_mm.filter(|&r| r > limit).map(|r| (r, limit))
    }

    /// Where it most needs support: the point reaching farthest over air, or for a bridge too
    /// long to string, a point well inside it.
    pub fn worst_xy_mm(&self) -> [f64; 2] {
        match self.reach_xy_mm {
            Some(at) if !self.exceeds_span => at,
            _ => self.probe_xy_mm,
        }
    }
}

/// One straight bridge strand, from anchor to anchor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BridgeStrand {
    pub start: [f64; 2],
    pub end: [f64; 2],
    /// Unsupported length it crosses (mm); the rest is anchor overlap.
    pub span_mm: f64,
}

/// Parallel strands bridging one region, in print order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BridgePath {
    pub layer_index: usize,
    pub z_mm: f64,
    pub z_sample_mm: f64,
    pub z_below_mm: f64,
    pub direction_deg: f64,
    pub strands: Vec<BridgeStrand>,
    pub anchor_overlap_mm: f64,
    pub line_width_mm: f64,
    pub flow_ratio: f64,
    pub speed_mm_s: f64,
    pub fan_percent: f64,
}

/// Every unsupported region of a plan and the bridge paths for the printable ones.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BridgeAnalysis {
    pub regions: Vec<BridgeRegionReport>,
    pub paths: Vec<BridgePath>,
}
