mod builtin;
mod machine;
mod material;

pub use builtin::{BuiltInProfile, ControlQualification, PlateDefinition};
pub use machine::{BambuModel, MachineSpec};
pub use material::MaterialSpec;

use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};

/// Modern G-code dialect for input-shaping, direct-drive machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GcodeFlavor {
    Bambu,
    Klipper,
    Prusa,
}

/// High-level engineering intent that derives print parameters from physics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrintIntent {
    Draft,
    Everyday,
    Fine,
    Strong,
}

/// Pure-math 3D field infill pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InfillPattern {
    Gyroid,
    Cubic,
}

/// Spatial infill density grading rule evaluated directly in 3D space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DensityZone {
    /// Smooth radial density boost around a 3D point in bed coordinates.
    RadialBoost {
        center_mm: [f64; 3],
        radius_mm: f64,
        /// Target local density multiplier (e.g. 2.5 => 2.5x base density at center).
        density_multiplier: f64,
    },
    /// Automatically boost infill density within `radius_mm` of detected internal holes/bores.
    AroundHoles {
        radius_mm: f64,
        density_multiplier: f64,
    },
}

/// Top-level slicer configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SliceConfig {
    pub machine: MachineSpec,
    pub material: MaterialSpec,
    pub intent: PrintIntent,
    pub infill_pattern: InfillPattern,
    pub density_zones: Vec<DensityZone>,
    pub overhang_threshold_deg: f64,
    pub enable_arcs: bool,
    pub layer_height_override_mm: Option<f64>,
    pub wall_count_override: Option<usize>,
    pub infill_density_override: Option<f64>,
    /// Explicit bead widths, skin thicknesses and speeds (an Orca / Bambu process profile)
    /// replacing the ones `intent` derives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_overrides: Option<ProcessOverrides>,
}

/// Bead widths, skin thicknesses and feature speeds taken as given instead of derived from
/// [`PrintIntent`] (see [`crate::orca_profile::ResolvedOrcaBundle::to_slice_config`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessOverrides {
    pub outer_wall_width_mm: f64,
    pub inner_wall_width_mm: f64,
    pub skin_width_mm: f64,
    pub infill_width_mm: f64,
    pub top_skin_thickness_mm: f64,
    pub bottom_skin_thickness_mm: f64,
    pub outer_wall_speed_mm_s: f64,
    pub inner_wall_speed_mm_s: f64,
    pub skin_speed_mm_s: f64,
    pub infill_speed_mm_s: f64,
    pub first_layer_speed_mm_s: f64,
    #[serde(default)]
    pub initial_layer_height_mm: Option<f64>,
    #[serde(default)]
    pub initial_layer_line_width_mm: Option<f64>,
    #[serde(default)]
    pub initial_layer_infill_speed_mm_s: Option<f64>,
    #[serde(default)]
    pub slow_down_min_speed_mm_s: Option<f64>,
    #[serde(default)]
    pub close_fan_first_layers: Option<usize>,
    #[serde(default)]
    pub full_fan_speed_layer: Option<usize>,
    #[serde(default)]
    pub infill_wall_overlap: Option<f64>,
    #[serde(default)]
    pub only_one_wall_top: Option<bool>,
    #[serde(default)]
    pub internal_solid_width_mm: Option<f64>,
    #[serde(default)]
    pub internal_solid_speed_mm_s: Option<f64>,
    #[serde(default)]
    pub xy_contour_compensation_mm: Option<f64>,
}

impl ProcessOverrides {
    fn validate(&self, nozzle_mm: f64) -> Result<()> {
        let check = |name: &str, v: f64, lo: f64, hi: f64| {
            if v.is_finite() && (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(SlicerError::InvalidConfig(format!(
                    "process {name} must be finite and in [{lo}, {hi}], got {v}"
                )))
            }
        };
        let (w_lo, w_hi) = (0.25 * nozzle_mm, 3.0 * nozzle_mm);
        for (name, v, lo, hi) in [
            ("outer_wall_width_mm", self.outer_wall_width_mm, w_lo, w_hi),
            ("inner_wall_width_mm", self.inner_wall_width_mm, w_lo, w_hi),
            ("skin_width_mm", self.skin_width_mm, w_lo, w_hi),
            ("infill_width_mm", self.infill_width_mm, w_lo, w_hi),
            (
                "top_skin_thickness_mm",
                self.top_skin_thickness_mm,
                0.0,
                100.0,
            ),
            (
                "bottom_skin_thickness_mm",
                self.bottom_skin_thickness_mm,
                0.0,
                100.0,
            ),
            (
                "outer_wall_speed_mm_s",
                self.outer_wall_speed_mm_s,
                1.0,
                2000.0,
            ),
            (
                "inner_wall_speed_mm_s",
                self.inner_wall_speed_mm_s,
                1.0,
                2000.0,
            ),
            ("skin_speed_mm_s", self.skin_speed_mm_s, 1.0, 2000.0),
            ("infill_speed_mm_s", self.infill_speed_mm_s, 1.0, 2000.0),
            (
                "first_layer_speed_mm_s",
                self.first_layer_speed_mm_s,
                1.0,
                2000.0,
            ),
        ] {
            check(name, v, lo, hi)?;
        }
        for (name, opt, lo, hi) in [
            (
                "initial_layer_height_mm",
                self.initial_layer_height_mm,
                0.04,
                nozzle_mm * 1.5,
            ),
            (
                "initial_layer_line_width_mm",
                self.initial_layer_line_width_mm,
                w_lo,
                w_hi,
            ),
            (
                "initial_layer_infill_speed_mm_s",
                self.initial_layer_infill_speed_mm_s,
                1.0,
                2000.0,
            ),
            (
                "slow_down_min_speed_mm_s",
                self.slow_down_min_speed_mm_s,
                0.0,
                2000.0,
            ),
            ("infill_wall_overlap", self.infill_wall_overlap, 0.0, 1.0),
            (
                "internal_solid_width_mm",
                self.internal_solid_width_mm,
                w_lo,
                w_hi,
            ),
            (
                "internal_solid_speed_mm_s",
                self.internal_solid_speed_mm_s,
                1.0,
                2000.0,
            ),
            (
                "xy_contour_compensation_mm",
                self.xy_contour_compensation_mm,
                -0.5,
                0.5,
            ),
        ] {
            if let Some(v) = opt {
                check(name, v, lo, hi)?;
            }
        }
        Ok(())
    }
}

impl Default for SliceConfig {
    fn default() -> Self {
        Self {
            machine: MachineSpec::bambu_x1(),
            material: MaterialSpec::pla(),
            intent: PrintIntent::Everyday,
            infill_pattern: InfillPattern::Gyroid,
            density_zones: Vec::new(),
            overhang_threshold_deg: 45.0,
            enable_arcs: true,
            layer_height_override_mm: None,
            wall_count_override: None,
            infill_density_override: None,
            process_overrides: None,
        }
    }
}

/// Concrete layer, bead, wall, skin, and speed parameters derived from `SliceConfig`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DerivedSettings {
    /// Nominal support width. Designed fins may carry a per-path override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_width_mm: Option<f64>,
    /// Zero-gap supports require a separate interface material before printing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_distinct_interface: bool,
    /// Resolved process setting, including machine arc support.
    #[serde(default)]
    pub enable_arcs: bool,
    pub layer_height_mm: f64,
    pub outer_wall_width_mm: f64,
    pub inner_wall_width_mm: f64,
    pub skin_width_mm: f64,
    pub infill_width_mm: f64,
    pub wall_count: usize,
    pub top_skin_thickness_mm: f64,
    pub bottom_skin_thickness_mm: f64,
    pub infill_density: f64,
    pub outer_wall_speed_mm_s: f64,
    pub inner_wall_speed_mm_s: f64,
    pub skin_speed_mm_s: f64,
    pub infill_speed_mm_s: f64,
    pub first_layer_speed_mm_s: f64,
    pub contour_grid_step_mm: f64,
    /// Optional Layer 0 height override (mm); `None` uses `layer_height_mm`.
    #[serde(default)]
    pub initial_layer_height_mm: Option<f64>,
    /// Optional Layer 0 line width override (mm); `None` uses regular per-role widths.
    #[serde(default)]
    pub initial_layer_line_width_mm: Option<f64>,
    /// Optional Layer 0 infill/skin speed cap (mm/s); `None` uses `first_layer_speed_mm_s`.
    #[serde(default)]
    pub initial_layer_infill_speed_mm_s: Option<f64>,
    /// Optional 1-based layer number where cooling fan reaches full speed (`0` or `None` = immediate).
    #[serde(default)]
    pub full_fan_speed_layer: Option<usize>,
    /// Infill/wall overlap fraction (`0..=1`, default `0.15`).
    #[serde(default = "default_infill_wall_overlap")]
    pub infill_wall_overlap: Option<f64>,
    /// Whether top surfaces use a single wall loop (`only_one_wall_top`).
    #[serde(default)]
    pub only_one_wall_top: Option<bool>,
    /// Optional internal solid infill / bottom skin line width (mm).
    #[serde(default)]
    pub internal_solid_width_mm: Option<f64>,
    /// Optional internal solid infill / bottom skin speed (mm/s).
    #[serde(default)]
    pub internal_solid_speed_mm_s: Option<f64>,
    /// Optional XY outer contour compensation (mm; positive expands outer walls outward).
    #[serde(default)]
    pub xy_contour_compensation_mm: Option<f64>,
}

fn default_infill_wall_overlap() -> Option<f64> {
    Some(0.15)
}

/// Resolve an exact half-layer tie in favor of the bed-facing section.
/// A membrane ending at the midpoint can otherwise vanish when rotation
/// puts the sampled zero a few ULPs into air. Use a relative floating-point
/// guard on the section only. The height, flow and nozzle Z stay unchanged.
pub(crate) fn bed_section_mm(height: f64) -> f64 {
    (0.5 - f64::EPSILON.sqrt()) * height
}

impl DerivedSettings {
    /// Height (mm) of layer 0.
    pub fn layer0_height_mm(&self) -> f64 {
        self.initial_layer_height_mm.unwrap_or(self.layer_height_mm)
    }

    /// Outer wall width (mm) on layer 0.
    pub fn layer0_outer_wall_width_mm(&self) -> f64 {
        self.initial_layer_line_width_mm
            .unwrap_or(self.outer_wall_width_mm)
    }

    /// Fill/skin speed cap (mm/s) on layer 0.
    pub fn layer0_infill_speed_mm_s(&self) -> f64 {
        self.initial_layer_infill_speed_mm_s
            .unwrap_or(self.first_layer_speed_mm_s)
    }

    /// `(z_sample_mm, z_gcode_mm, layer_height_mm)` for uniform layer `layer_idx`,
    /// honoring `initial_layer_height_mm` on layer 0.
    ///
    /// Computes `z_gcode` quantized to G-code precision (0.1 um) and derives `z_sample` directly
    /// as `z_gcode - 0.5 * lh` so the slice mid-plane agrees bit-for-bit with the independent
    /// verifier's `booked_z - 0.5 * layer_lh` even when a horizontal shelf or pocket floor lies
    /// on an exact half-layer plane (e.g., `z = 3.5 mm` at `lh = 0.2 mm`).
    pub fn layer_z(&self, layer_idx: usize) -> (f64, f64, f64) {
        let lh0 = self.layer0_height_mm();
        if layer_idx == 0 {
            let z_gcode = round4(lh0);
            (z_gcode - lh0 + bed_section_mm(lh0), z_gcode, lh0)
        } else {
            let lh = self.layer_height_mm;
            let z_gcode = round4(lh0 + (layer_idx as f64) * lh);
            (z_gcode - 0.5 * lh, z_gcode, lh)
        }
    }

    /// Signed slice-SDF level (negative, mm) of wall `k`'s centreline (0 = outer wall).
    ///
    /// Wall 0 sits exactly `0.5 * outer_wall_width_mm` inside the surface so the printed
    /// exterior lands on the true dimension. Every inner wall packs against its neighbour at
    /// the fused stadium pitch: wall 1 at [`bead_pair_spacing_mm`] from wall 0, wall `k >= 2`
    /// at [`bead_solid_spacing_mm`] from wall `k - 1`.
    pub fn wall_iso_level_mm(&self, k: usize) -> f64 {
        let w_out = self.outer_wall_width_mm;
        if k == 0 {
            return -0.5 * w_out;
        }
        let (w_in, lh) = (self.inner_wall_width_mm, self.layer_height_mm);
        -0.5 * w_out
            - bead_pair_spacing_mm(w_out, w_in, lh)
            - (k - 1) as f64 * bead_solid_spacing_mm(w_in, lh)
    }

    /// Exact fused wall-stack depth (mm): from the exterior surface to the inner face of the
    /// innermost wall's bead (its centreline [`Self::wall_iso_level_mm`] plus half its width).
    pub fn total_wall_depth_mm(&self) -> f64 {
        let n = self.wall_count.max(1);
        let w_innermost = if n == 1 {
            self.outer_wall_width_mm
        } else {
            self.inner_wall_width_mm
        };
        -self.wall_iso_level_mm(n - 1) + 0.5 * w_innermost
    }

    /// Effective settings for `layer_idx`: layer 0 adopts `initial_layer_height_mm` and
    /// `initial_layer_line_width_mm` when set; all other layers return `self.clone()`.
    pub fn for_layer(&self, layer_idx: usize) -> Self {
        let mut s = self.clone();
        if layer_idx == 0 {
            s.layer_height_mm = self.layer0_height_mm();
            if let Some(w0) = self.initial_layer_line_width_mm {
                s.outer_wall_width_mm = w0;
                s.inner_wall_width_mm = w0;
                s.skin_width_mm = w0;
                s.infill_width_mm = w0;
            }
        }
        s
    }
}

impl SliceConfig {
    /// Holds a built-in machine's flow to what the built-in material melts. A profile states its own.
    pub fn cap_flow(&mut self) {
        let q = &mut self.machine.max_volumetric_flow_mm3_s;
        *q = q.min(self.material.melt_limit_mm3_s());
    }

    pub fn derive(&self) -> Result<DerivedSettings> {
        self.machine.validate()?;
        self.material.validate()?;

        if let Some(max_nozzle) = self.machine.max_nozzle_temp_c {
            let req = self
                .material
                .nozzle_temp_c
                .max(self.material.effective_initial_layer_nozzle_temp_c());
            if req > max_nozzle + 1e-6 {
                return Err(SlicerError::InvalidConfig(format!(
                    "material '{}' requires {:.0} C nozzle temperature, exceeding {} maximum ({:.0} C)",
                    self.material.name, req, self.machine.name, max_nozzle
                )));
            }
        }
        if let Some(max_bed) = self.machine.max_bed_temp_c {
            let req = self
                .material
                .bed_temp_c
                .max(self.material.effective_initial_layer_bed_temp_c());
            if req > max_bed + 1e-6 {
                return Err(SlicerError::InvalidConfig(format!(
                    "material '{}' requires {:.0} C bed temperature, exceeding {} maximum ({:.0} C)",
                    self.material.name, req, self.machine.name, max_bed
                )));
            }
        }

        if !self.overhang_threshold_deg.is_finite()
            || self.overhang_threshold_deg <= 0.0
            || self.overhang_threshold_deg >= 90.0
        {
            return Err(SlicerError::InvalidConfig(format!(
                "overhang_threshold_deg must be finite and in (0, 90), got {}",
                self.overhang_threshold_deg
            )));
        }

        for zone in &self.density_zones {
            match zone {
                DensityZone::RadialBoost {
                    center_mm,
                    radius_mm,
                    density_multiplier,
                } if !center_mm.iter().all(|v| v.is_finite())
                    || !radius_mm.is_finite()
                    || *radius_mm <= 0.0
                    || !density_multiplier.is_finite()
                    || !(1.0..=5.0).contains(density_multiplier) =>
                {
                    return Err(SlicerError::InvalidConfig(
                        "invalid RadialBoost density zone parameters".into(),
                    ));
                }
                DensityZone::AroundHoles {
                    radius_mm,
                    density_multiplier,
                } if !radius_mm.is_finite()
                    || *radius_mm <= 0.0
                    || !density_multiplier.is_finite()
                    || !(1.0..=5.0).contains(density_multiplier) =>
                {
                    return Err(SlicerError::InvalidConfig(
                        "invalid AroundHoles density zone parameters".into(),
                    ));
                }
                _ => {}
            }
        }

        let d = self.machine.nozzle_diameter_mm;
        let (base_lh, base_walls, base_density, base_skin_mm, speed_factor): (
            f64,
            usize,
            f64,
            f64,
            f64,
        ) = match self.intent {
            PrintIntent::Draft => (d * 0.70, 2usize, 0.15, 0.84, 1.00),
            PrintIntent::Everyday => (d * 0.50, 3usize, 0.20, 0.80, 0.85),
            PrintIntent::Fine => (d * 0.30, 3usize, 0.20, 0.72, 0.65),
            PrintIntent::Strong => (d * 0.50, 4usize, 0.35, 1.20, 0.75),
        };

        let layer_height_mm = self.layer_height_override_mm.unwrap_or(base_lh);
        if !layer_height_mm.is_finite() || layer_height_mm < 0.04 || layer_height_mm > d * 0.85 {
            return Err(SlicerError::InvalidConfig(format!(
                "layer_height_mm ({layer_height_mm}) must be in [0.04, {:.3}] for nozzle {d} mm",
                d * 0.85
            )));
        }

        let wall_count = self.wall_count_override.unwrap_or(base_walls);
        if wall_count == 0 || wall_count > 20 {
            return Err(SlicerError::InvalidConfig(format!(
                "wall_count must be in 1..=20, got {wall_count}"
            )));
        }

        let infill_density = self.infill_density_override.unwrap_or(base_density);
        if !infill_density.is_finite() || !(0.0..=1.0).contains(&infill_density) {
            return Err(SlicerError::InvalidConfig(format!(
                "infill_density must be in [0.0, 1.0], got {infill_density}"
            )));
        }

        let vmax = self.machine.max_print_speed_mm_s;
        let mut settings = DerivedSettings {
            support_width_mm: None,
            requires_distinct_interface: false,
            enable_arcs: self.enable_arcs && self.machine.arc_support,
            layer_height_mm: round4(layer_height_mm),
            outer_wall_width_mm: round4(d * 1.05),
            inner_wall_width_mm: round4(d * 1.10),
            skin_width_mm: round4(d * 1.05),
            infill_width_mm: round4(d * 1.12),
            wall_count,
            top_skin_thickness_mm: base_skin_mm.max(layer_height_mm * 3.0),
            bottom_skin_thickness_mm: base_skin_mm.max(layer_height_mm * 3.0),
            infill_density,
            outer_wall_speed_mm_s: (vmax * 0.60 * speed_factor).max(20.0),
            inner_wall_speed_mm_s: (vmax * 0.85 * speed_factor).max(25.0),
            skin_speed_mm_s: (vmax * 0.75 * speed_factor).max(25.0),
            infill_speed_mm_s: (vmax * 1.00 * speed_factor).max(30.0),
            first_layer_speed_mm_s: (vmax * 0.25).clamp(20.0, 60.0),
            // Quarter-nozzle Nyquist sampling resolves R = w/2 concave offsets and sub-nozzle ribs.
            contour_grid_step_mm: (d * 0.25).clamp(0.08, 0.15),
            initial_layer_height_mm: None,
            initial_layer_line_width_mm: None,
            initial_layer_infill_speed_mm_s: None,
            full_fan_speed_layer: None,
            infill_wall_overlap: Some(0.15),
            only_one_wall_top: None,
            internal_solid_width_mm: None,
            internal_solid_speed_mm_s: None,
            xy_contour_compensation_mm: None,
        };
        if let Some(p) = &self.process_overrides {
            p.validate(d)?;
            settings.outer_wall_width_mm = p.outer_wall_width_mm;
            settings.inner_wall_width_mm = p.inner_wall_width_mm;
            settings.skin_width_mm = p.skin_width_mm;
            settings.infill_width_mm = p.infill_width_mm;
            settings.top_skin_thickness_mm = p.top_skin_thickness_mm;
            settings.bottom_skin_thickness_mm = p.bottom_skin_thickness_mm;
            settings.outer_wall_speed_mm_s = p.outer_wall_speed_mm_s;
            settings.inner_wall_speed_mm_s = p.inner_wall_speed_mm_s;
            settings.skin_speed_mm_s = p.skin_speed_mm_s;
            settings.infill_speed_mm_s = p.infill_speed_mm_s;
            settings.first_layer_speed_mm_s = p.first_layer_speed_mm_s;
            settings.initial_layer_height_mm = p.initial_layer_height_mm.map(round4);
            settings.initial_layer_line_width_mm = p.initial_layer_line_width_mm;
            settings.initial_layer_infill_speed_mm_s = p.initial_layer_infill_speed_mm_s;
            settings.full_fan_speed_layer = p.full_fan_speed_layer;
            if let Some(v) = p.infill_wall_overlap {
                settings.infill_wall_overlap = Some(v);
            }
            settings.only_one_wall_top = p.only_one_wall_top;
            settings.internal_solid_width_mm = p.internal_solid_width_mm;
            settings.internal_solid_speed_mm_s = p.internal_solid_speed_mm_s;
            settings.xy_contour_compensation_mm = p.xy_contour_compensation_mm;
        }
        Ok(settings)
    }
}

/// Stadium / rounded-rectangle bead cross-sectional area in mm^2.
/// Matches standard modern FDM bead physics: `(w - h) * h + pi * (h / 2)^2`.
pub fn bead_cross_section_area_mm2(width_mm: f64, height_mm: f64) -> f64 {
    if width_mm >= height_mm {
        let r = 0.5 * height_mm;
        (width_mm - height_mm) * height_mm + std::f64::consts::PI * r * r
    } else {
        std::f64::consts::FRAC_PI_4 * width_mm * height_mm
    }
}

/// Invert [`bead_cross_section_area_mm2`] for bead width given `height_mm` and `area_mm2`,
/// matching both the stadium (`width >= height`) and elliptical (`width < height`) branches.
pub(crate) fn bead_width_from_area(height_mm: f64, area_mm2: f64) -> f64 {
    if !(height_mm > 0.0) || !(area_mm2 > 0.0) {
        return 0.0;
    }
    let crit = std::f64::consts::FRAC_PI_4 * height_mm * height_mm;
    if area_mm2 >= crit {
        (area_mm2 - crit) / height_mm + height_mm
    } else {
        area_mm2 / (std::f64::consts::FRAC_PI_4 * height_mm)
    }
}

/// Centre-to-centre pitch at which parallel stadium beads of `width_mm` x `height_mm` fuse into
/// a solid layer with no voids and no overfill: the exact dual of
/// [`bead_cross_section_area_mm2`], so `spacing * height == area`. Equals
/// `w - h * (1 - pi/4)` when `w >= h` (each bead's rounded flanks nest into its neighbour's)
/// and `pi/4 * w` for a bead narrower than it is tall.
pub fn bead_solid_spacing_mm(width_mm: f64, height_mm: f64) -> f64 {
    bead_cross_section_area_mm2(width_mm, height_mm) / height_mm
}

/// Exact centre-to-centre distance between adjacent fused stadium beads of widths `w1` and
/// `w2` at layer height `height_mm`: half of each width, less the nested overlap of their
/// rounded flanks (`r * (1 - pi/4)` per flank, with `r` capped by the narrower bead). Reduces
/// to [`bead_solid_spacing_mm`] when `w1 == w2 >= height_mm`.
pub fn bead_pair_spacing_mm(w1: f64, w2: f64, height_mm: f64) -> f64 {
    0.5 * (w1 + w2) - height_mm.min(w1.min(w2)) * (1.0 - std::f64::consts::FRAC_PI_4)
}

#[inline]
fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

pub(super) fn check_pos(name: &str, v: f64) -> Result<()> {
    if v.is_finite() && v > 0.0 {
        Ok(())
    } else {
        Err(SlicerError::InvalidConfig(format!(
            "{name} must be finite and > 0, got {v}"
        )))
    }
}

pub(super) fn check_nonneg(name: &str, v: f64) -> Result<()> {
    if v.is_finite() && v >= 0.0 {
        Ok(())
    } else {
        Err(SlicerError::InvalidConfig(format!(
            "{name} must be finite and >= 0, got {v}"
        )))
    }
}

pub(super) fn check_range(name: &str, v: f64, lo: f64, hi: f64, range_label: &str) -> Result<()> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(SlicerError::InvalidConfig(format!(
            "{name} must be finite and in {range_label}, got {v}"
        )))
    }
}
