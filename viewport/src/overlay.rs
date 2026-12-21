//! Shared plugin-to-viewer visualization contract (`SimOverlay`) and `.inkv` binary codec.
//!
//! See `viewport/SIM_OVERLAY.md` for the full specification.

use crate::CameraPose;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod colormap;
mod inkv;
pub use colormap::{colormap_srgb, format_tick, nice_ticks, normalize_scalar};
pub use inkv::{INKV_MAGIC, INKV_VERSION, decode_inkv, decode_overlay, encode_inkv};

/// Scientific colormap palette for scalar fields and colored polylines.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colormap {
    /// Default sequential: perceptually uniform, colorblind-safe (stress, displacement, speed).
    #[default]
    Viridis,
    /// Perceptually uniform thermal / heat ramp.
    Inferno,
    /// Diverging blue-neutral-red around `center` (signed pressure, clearance, delta-T).
    Coolwarm,
    /// High-contrast engineering diagnostic ramp (non-uniform; opt-in).
    Turbo,
}

impl Colormap {
    pub fn id(self) -> u32 {
        match self {
            Colormap::Viridis => 0,
            Colormap::Inferno => 1,
            Colormap::Coolwarm => 2,
            Colormap::Turbo => 3,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "viridis" => Some(Self::Viridis),
            "inferno" => Some(Self::Inferno),
            "coolwarm" => Some(Self::Coolwarm),
            "turbo" => Some(Self::Turbo),
            _ => None,
        }
    }
}

/// Regular 3D scalar volume in world millimetres (`x + nx * (y + ny * z)` layout).
/// `NaN` marks outside / no-data voxels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScalarVolume {
    pub origin_mm: [f32; 3],
    pub step_mm: [f32; 3],
    pub dims: [u32; 3],
    pub values: Vec<f32>,
}

/// Finite `(min, max)` of `values`, or `None` if empty / all NaN.
pub(crate) fn finite_range(values: &[f32]) -> Option<(f32, f32)> {
    let finite = values.iter().copied().filter(|v| v.is_finite());
    let (lo, hi) = finite.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
    (lo <= hi).then_some((lo, hi))
}

impl ScalarVolume {
    /// Finite `(min, max)` over all valid voxels, or `None` if empty / all NaN.
    pub fn finite_range(&self) -> Option<(f32, f32)> {
        finite_range(&self.values)
    }

    /// Number of voxels expected by `dims`, checked for overflow.
    pub fn expected_len(&self) -> Option<usize> {
        let nx = usize::try_from(self.dims[0]).ok()?;
        let ny = usize::try_from(self.dims[1]).ok()?;
        let nz = usize::try_from(self.dims[2]).ok()?;
        nx.checked_mul(ny)?.checked_mul(nz)
    }

    /// True if dimensions are non-zero, steps are positive finite, and `values` matches `dims`.
    pub fn is_valid(&self) -> bool {
        self.dims.iter().all(|&d| d > 0)
            && self.origin_mm.iter().all(|v| v.is_finite())
            && self.step_mm.iter().all(|&s| s.is_finite() && s > 0.0)
            && self.expected_len() == Some(self.values.len())
    }
}

/// Primitive 1: surface & cut-cap scalar colormap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScalarFieldOverlay {
    #[serde(default)]
    pub units: String,
    pub min: f32,
    pub max: f32,
    /// Diverging midpoint for `Colormap::Coolwarm` (defaults to 0.0 when inside `[min, max]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<f32>,
    #[serde(default)]
    pub colormap: Colormap,
    /// Default 1.0 (calibrated readout without material color shift).
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<ScalarVolume>,
    /// Optional per-part scalar map (matched by exact path or prefix).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub part_values: BTreeMap<String, f32>,
    /// Empty = all parts; non-empty = restrict colormap to matching path prefixes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub part_filter: Vec<String>,
    /// True for fluid/CFD volumes (rendered on open slice cavities rather than solid cut caps).
    #[serde(default, skip_serializing_if = "is_false")]
    pub fluid: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn one() -> f32 {
    1.0
}

impl ScalarFieldOverlay {
    /// Effective diverging center for `Coolwarm`, or midpoint if none applies.
    pub fn effective_center(&self) -> f32 {
        if let Some(c) = self.center.filter(|c| c.is_finite())
            && c > self.min
            && c < self.max
        {
            return c;
        }
        if self.colormap == Colormap::Coolwarm && self.min < 0.0 && self.max > 0.0 {
            return 0.0;
        }
        0.5 * (self.min + self.max)
    }

    /// Normalize a scalar value into `[0, 1]` matching the GPU shader exactly.
    pub fn normalize(&self, value: f32) -> f32 {
        normalize_scalar(value, self.min, self.max, self.colormap, self.effective_center())
    }
}

/// Primitive 2a: 3D vector arrow (structural loads, reactions, heat flux, drag).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorOverlay {
    pub origin_mm: [f32; 3],
    pub vector_mm: [f32; 3],
    pub color: [f32; 3],
}

/// Primitive 2b: 3D streamline, ribbon, swept path, or toolpath.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolylineOverlay {
    pub points_mm: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<f32>,
    #[serde(default)]
    pub colormap: Colormap,
    #[serde(default)]
    pub min: f32,
    #[serde(default = "one")]
    pub max: f32,
    #[serde(default = "default_poly_color")]
    pub color: [f32; 3],
    #[serde(default = "default_poly_radius")]
    pub radius_mm: f32,
    /// Static directional chevrons/ticks along the path.
    #[serde(default)]
    pub directed: bool,
    /// Explicit live-playback pulse only (off by default).
    #[serde(default)]
    pub animated: bool,
}

fn default_poly_color() -> [f32; 3] {
    [0.106, 0.478, 0.620]
}

fn default_poly_radius() -> f32 {
    0.4
}

/// Witness severity — encoded by both color and ring dash pattern for colorblind clarity.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WitnessSeverity {
    /// Clash, gouge, failing requirement — crimson `#C92A2A`, solid ring.
    #[default]
    Error,
    /// Near clearance, thin wall, overhang — ochre `#C47B14`, dashed ring.
    Warning,
    /// Measurement witness, peak probe — steel-cyan `#26A6C8`, dotted ring.
    Info,
}

impl WitnessSeverity {
    pub fn id(self) -> u32 {
        match self {
            WitnessSeverity::Error => 0,
            WitnessSeverity::Warning => 1,
            WitnessSeverity::Info => 2,
        }
    }

    /// Deliberate product-calibrated sRGB color (non-Tailwind).
    pub fn srgb(self) -> [f32; 3] {
        match self {
            WitnessSeverity::Error => [0.788, 0.165, 0.165],   // #C92A2A
            WitnessSeverity::Warning => [0.769, 0.482, 0.078], // #C47B14
            WitnessSeverity::Info => [0.149, 0.651, 0.784],    // #26A6C8
        }
    }
}

/// Exact witness geometry: single point or paired caliper segment.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WitnessGeometry {
    Point { at_mm: [f32; 3] },
    Segment { a_mm: [f32; 3], b_mm: [f32; 3] },
}

impl WitnessGeometry {
    pub fn endpoints(self) -> ([f32; 3], [f32; 3], bool) {
        match self {
            WitnessGeometry::Point { at_mm } => (at_mm, at_mm, false),
            WitnessGeometry::Segment { a_mm, b_mm } => (a_mm, b_mm, true),
        }
    }

    pub fn center(self) -> [f32; 3] {
        match self {
            WitnessGeometry::Point { at_mm } => at_mm,
            WitnessGeometry::Segment { a_mm, b_mm } => [0.5 * (a_mm[0] + b_mm[0]), 0.5 * (a_mm[1] + b_mm[1]), 0.5 * (a_mm[2] + b_mm[2])],
        }
    }
}

/// Camera focus target for flying cleanly to a witness or check region.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusTarget {
    pub target_mm: [f32; 3],
    pub radius_mm: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<[f32; 3]>,
}

/// Primitive 3: exact verification / simulation witness highlight + camera focus.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WitnessOverlay {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub severity: WitnessSeverity,
    pub geometry: WitnessGeometry,
    pub radius_mm: f32,
    /// Involved part prefixes; when non-empty, surface tinting stays scoped to these parts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_focus: Option<FocusTarget>,
}

/// Unified visualization overlay emitted by any Ink simulation or verification plugin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimOverlay {
    pub id: String,
    pub title: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scalar: Option<ScalarFieldOverlay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vectors: Vec<VectorOverlay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub polylines: Vec<PolylineOverlay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub witnesses: Vec<WitnessOverlay>,
}

fn default_true() -> bool {
    true
}

impl SimOverlay {
    pub fn is_empty(&self) -> bool {
        self.scalar.is_none() && self.vectors.is_empty() && self.polylines.is_empty() && self.witnesses.is_empty()
    }

    /// Lightweight metadata summary for SSE / state sync (never embeds raw float grids).
    pub fn summary(&self) -> OverlaySummary {
        OverlaySummary {
            id: self.id.clone(),
            title: self.title.clone(),
            visible: self.visible,
            scalar: self.scalar.as_ref().map(|s| ScalarSummary { units: s.units.clone(), min: s.min, max: s.max, center: s.center, colormap: s.colormap, opacity: s.opacity }),
            vector_count: self.vectors.len(),
            polyline_count: self.polylines.len(),
            witnesses: self.witnesses.clone(),
        }
    }
}

/// Lightweight overlay metadata carried over SSE / state JSON without bulky grids.
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlaySummary {
    pub id: String,
    pub title: String,
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scalar: Option<ScalarSummary>,
    pub vector_count: usize,
    pub polyline_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub witnesses: Vec<WitnessOverlay>,
}

#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScalarSummary {
    pub units: String,
    pub min: f32,
    pub max: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<f32>,
    pub colormap: Colormap,
    pub opacity: f32,
}

/// Compute a clean FOV-aware camera pose framing a witness `FocusTarget`.
///
/// When `focus.direction` is `None`, preserves the current camera's viewing direction (or falls
/// back to canonical iso `(-55°, 30°)`).
pub fn focus_camera_pose(focus: &FocusTarget, current: Option<CameraPose>, model_radius: f64) -> CameraPose {
    let fov = current.map(|c| c.fov).filter(|f| (CameraPose::FOV_MIN..=CameraPose::FOV_MAX).contains(f)).unwrap_or(35.0);
    let half_tan = (0.5 * fov).to_radians().tan().max(1e-3);
    let r = if focus.radius_mm.is_finite() { f64::from(focus.radius_mm).abs().max(0.5) } else { 0.5 };
    let mr = if model_radius.is_finite() && model_radius > 0.0 { model_radius } else { 50.0 };
    let min_focus = (mr * 0.04).max(2.0);
    let distance = (r / (0.28 * half_tan)).max(min_focus);
    let target = if focus.target_mm.iter().all(|v| v.is_finite()) {
        focus.target_mm.map(f64::from)
    } else {
        current.filter(|c| c.target.iter().all(|v| v.is_finite())).map_or([0.0; 3], |c| c.target)
    };
    let fallback_angles = current.filter(|c| c.yaw.is_finite() && c.pitch.is_finite()).map_or((-55.0, 30.0), |c| (c.yaw, c.pitch));

    let (yaw, pitch) = if let Some(dir) = focus.direction {
        let d = dir.map(f64::from);
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len > 1e-9 && len.is_finite() {
            let u = [d[0] / len, d[1] / len, d[2] / len];
            let flat = u[0].hypot(u[1]);
            let yaw = if flat > 1e-6 { u[1].atan2(u[0]).to_degrees() } else { -90.0 };
            let pitch = u[2].atan2(flat).to_degrees().clamp(-89.5, 89.5);
            (yaw, pitch)
        } else {
            fallback_angles
        }
    } else {
        fallback_angles
    };

    CameraPose { target, yaw, pitch, distance, fov }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_camera_pose_respects_fov_and_fallback_direction() {
        let focus = FocusTarget { target_mm: [10.0, 20.0, 30.0], radius_mm: 5.0, direction: None };
        let pose = focus_camera_pose(&focus, None, 100.0);
        assert_eq!(pose.target, [10.0, 20.0, 30.0]);
        assert!(pose.distance > 20.0 && pose.distance < 100.0);
        assert_eq!((pose.yaw, pose.pitch), (-55.0, 30.0));
    }

    #[test]
    fn focus_camera_pose_sanitizes_non_finite_inputs() {
        let focus = FocusTarget { target_mm: [f32::NAN, 1.0, f32::INFINITY], radius_mm: f32::NAN, direction: Some([f32::NAN, 0.0, 0.0]) };
        let bad_current = CameraPose { target: [f64::NAN; 3], yaw: f64::INFINITY, pitch: f64::NAN, distance: f64::INFINITY, fov: f64::NAN };
        let pose = focus_camera_pose(&focus, Some(bad_current), f64::NAN);
        assert!(pose.target.iter().all(|v| v.is_finite()));
        assert!(pose.yaw.is_finite() && pose.pitch.is_finite());
        assert!(pose.distance.is_finite() && pose.distance > 0.0);
        assert!(pose.fov.is_finite() && pose.fov > 0.0);
    }
}
