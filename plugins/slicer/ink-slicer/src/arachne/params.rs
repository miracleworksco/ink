//! Arachne tuning, bead parameters, local thickness sampling and the variable-width bead type.

use crate::contour::{SliceField2D, hypot2};
use crate::error::{Result, SlicerError};
use crate::profile::{DerivedSettings, SliceConfig};
use serde::{Deserialize, Serialize};

/// Arachne tuning, in units of the nozzle diameter where noted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArachneConfig {
    /// Narrowest bead, as a multiple of the nozzle diameter (default 0.60).
    pub min_width_factor: f64,
    /// Widest bead, as a multiple of the nozzle diameter (default 1.85).
    pub max_width_factor: f64,
    /// A ridge is central (a real thin feature) when its two boundary feet subtend at least
    /// this angle (default 140°, i.e. tapers and spikes sharper than 40°).
    pub central_min_opening_deg: f64,
    /// Maximum generator step on interacting boundary sites (mm); `None` derives it from
    /// the nozzle (`0.2 * d`, clamped to 0.05..0.1 mm).
    pub sample_step_mm: Option<f64>,
}

impl Default for ArachneConfig {
    fn default() -> Self {
        Self {
            min_width_factor: 0.60,
            max_width_factor: 1.85,
            central_min_opening_deg: 140.0,
            sample_step_mm: None,
        }
    }
}

/// Resolved Arachne parameters for one layer's walls.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BeadParams {
    pub height_mm: f64,
    pub outer_width_mm: f64,
    pub inner_width_mm: f64,
    pub wall_count: usize,
    pub min_width_mm: f64,
    pub max_width_mm: f64,
    /// Exact fused wall-stack depth from one side
    /// ([`DerivedSettings::total_wall_depth_mm`]).
    pub wall_depth_mm: f64,
    /// Average bead pitch used to choose bead counts (`wall_depth / walls`), so a strip exactly
    /// two wall stacks thick gets exactly `2 * walls` beads.
    pub avg_width_mm: f64,
    /// Fused stadium pitch from the outer wall to wall 1, and between inner walls
    /// ([`DerivedSettings::wall_iso_level_mm`]).
    pub outer_pitch_mm: f64,
    pub inner_pitch_mm: f64,
    pub central_cos: f64,
    pub step_mm: f64,
}

impl BeadParams {
    pub fn new(config: &SliceConfig, acfg: &ArachneConfig) -> Result<Self> {
        let s = config.derive()?;
        let d = config.machine.nozzle_diameter_mm;
        if !acfg.min_width_factor.is_finite()
            || !acfg.max_width_factor.is_finite()
            || acfg.min_width_factor < 0.2
            || acfg.max_width_factor > 3.0
            || acfg.min_width_factor >= acfg.max_width_factor
        {
            return Err(SlicerError::InvalidConfig(format!(
                "arachne width factors must satisfy 0.2 <= min < max <= 3.0, got {}..{}",
                acfg.min_width_factor, acfg.max_width_factor
            )));
        }
        if !acfg.central_min_opening_deg.is_finite()
            || !(90.0..=179.0).contains(&acfg.central_min_opening_deg)
        {
            return Err(SlicerError::InvalidConfig(format!(
                "arachne central_min_opening_deg must be in [90, 179], got {}",
                acfg.central_min_opening_deg
            )));
        }
        let step = match acfg.sample_step_mm {
            Some(v) if v.is_finite() && (0.01..=0.5).contains(&v) => v,
            Some(v) => {
                return Err(SlicerError::InvalidConfig(format!(
                    "arachne sample_step_mm must be in [0.01, 0.5], got {v}"
                )));
            }
            None => (0.2 * d).clamp(0.05, 0.1),
        };
        let base = Self {
            height_mm: s.layer_height_mm,
            outer_width_mm: 0.0,
            inner_width_mm: 0.0,
            wall_count: 0,
            min_width_mm: acfg.min_width_factor * d,
            max_width_mm: acfg.max_width_factor * d,
            wall_depth_mm: 0.0,
            avg_width_mm: 0.0,
            outer_pitch_mm: 0.0,
            inner_pitch_mm: 0.0,
            central_cos: (180.0 - acfg.central_min_opening_deg).to_radians().cos(),
            step_mm: step,
        };
        Ok(base.with_walls(&s))
    }

    /// These parameters with the wall widths, count and fused stadium spacing of `s` (one
    /// layer's settings: its own height and, on layer 0, its initial line width).
    pub fn with_walls(&self, s: &DerivedSettings) -> Self {
        let wall_depth = s.total_wall_depth_mm();
        Self {
            height_mm: s.layer_height_mm,
            outer_width_mm: s.outer_wall_width_mm,
            inner_width_mm: s.inner_wall_width_mm,
            wall_count: s.wall_count,
            wall_depth_mm: wall_depth,
            avg_width_mm: wall_depth / s.wall_count.max(1) as f64,
            outer_pitch_mm: s.wall_iso_level_mm(0) - s.wall_iso_level_mm(1),
            inner_pitch_mm: s.wall_iso_level_mm(1) - s.wall_iso_level_mm(2),
            ..*self
        }
    }

    /// Bead parameters for layer `layer_index` of height `layer_height_mm` (layer 0 adopts
    /// `initial_layer_line_width_mm` when set).
    pub fn for_layer(
        &self,
        settings: &DerivedSettings,
        layer_index: usize,
        layer_height_mm: f64,
    ) -> Self {
        let mut s = settings.for_layer(layer_index);
        s.layer_height_mm = layer_height_mm;
        self.with_walls(&s)
    }

    /// Count in volume-equivalent pitch, reserving the two free outer
    /// flanks. The last two complete stacks meet at their fused pitch.
    pub fn bead_count(&self, t: f64) -> usize {
        let limit = 2 * self.wall_count;
        let mut n = ((t / self.avg_width_mm).round() as usize).clamp(1, limit);
        // Prefer another interior lane to a brief bulge of the two
        // finish walls when the central lane reaches the flow limit.
        if n >= 3 && n < limit {
            let pitch = |w| crate::profile::bead_solid_spacing_mm(w, self.height_mm);
            let interior = t - self.outer_width_mm - pitch(self.outer_width_mm);
            if interior > (n - 2) as f64 * pitch(self.max_width_mm)
                && interior >= (n - 1) as f64 * pitch(self.min_width_mm)
            {
                n += 1;
            }
        }
        while n < limit && self.span(self.max_width_mm, n) < t {
            n += 1;
        }
        while n > 1 && self.span(self.min_width_mm, n) > t {
            n -= 1;
        }
        n
    }

    fn span(&self, w: f64, n: usize) -> f64 {
        w + (n - 1) as f64 * crate::profile::bead_solid_spacing_mm(w, self.height_mm)
    }

    /// Solve w + (n-1) A(w,h)/h = t, including the elliptical branch.
    pub fn bead_width(&self, t: f64, n: usize) -> f64 {
        let h = self.height_mm;
        let n = n.max(1);
        let w = if t < self.span(h, n) {
            t / (1. + (n - 1) as f64 * std::f64::consts::FRAC_PI_4)
        } else {
            h + (t - self.span(h, n)) / n as f64
        };
        w.clamp(self.min_width_mm, self.max_width_mm)
    }

    /// Nominal centre depth of wall `j` (0 = outer): exactly `-wall_iso_level_mm(j)`, the fused
    /// stadium stack the planner lays walls at.
    pub fn nominal_depth(&self, j: usize) -> f64 {
        let half_outer = 0.5 * self.outer_width_mm;
        if j == 0 {
            half_outer
        } else {
            half_outer + self.outer_pitch_mm + (j - 1) as f64 * self.inner_pitch_mm
        }
    }

    /// Wall whose nominal centre depth is nearest `depth` (the inverse of
    /// [`Self::nominal_depth`]).
    pub fn nearest_wall(&self, depth: f64) -> usize {
        let d1 = self.nominal_depth(1);
        if depth < 0.5 * (self.nominal_depth(0) + d1) {
            0
        } else {
            1 + ((depth - d1) / self.inner_pitch_mm).round().max(0.0) as usize
        }
    }

    /// Preserve the outside finish whenever the remaining lanes can take
    /// up the difference. The two free flanks belong to the outside pair,
    /// so every interior lane receives exactly its volume-equivalent pitch.
    pub fn bead_layout(&self, t: f64, n: usize, j: usize) -> (f64, f64) {
        self.projected_layout(t, n, j, 1.)
    }

    pub(super) fn projected_layout(
        &self,
        t: f64,
        n: usize,
        j: usize,
        projection: f64,
    ) -> (f64, f64) {
        use crate::profile::{bead_solid_spacing_mm, bead_width_from_area};
        let h = self.height_mm;
        let outer = self.outer_width_mm;
        let pitch = bead_solid_spacing_mm(outer, h);
        let free = outer - pitch;
        if n >= 3 {
            let mut inside = (t - free - 2. * pitch) / (n - 2) as f64;
            // Once the last two free flanks separate the nominal stacks
            // fit independently. Never widen them past their nominal edge.
            if n == 2 * self.wall_count {
                inside = inside.min(self.inner_pitch_mm)
            }
            let inner = bead_width_from_area(h, h * inside);
            if (self.min_width_mm..=self.max_width_mm).contains(&inner) {
                if j == 0 {
                    return (outer * 0.5, outer);
                }
                return (0.5 * free + pitch + (j as f64 - 0.5) * inside, inner);
            }
        }
        // At a fork the two normals are not antiparallel. Project the
        // centre separation onto the transverse axis before equating it
        // to the fused pitch: (t-w) cos(theta/2) = A(w,h)/h.
        let w = if n == 2 {
            let a = projection;
            let w = if a * (t - h) >= std::f64::consts::FRAC_PI_4 * h {
                (a * t + free) / (1. + a)
            } else {
                a * t / (a + std::f64::consts::FRAC_PI_4)
            };
            w.clamp(self.min_width_mm, self.max_width_mm)
        } else {
            self.bead_width(t, n)
        };
        (0.5 * w + j as f64 * bead_solid_spacing_mm(w, h), w)
    }

    pub fn nominal_width(&self, j: usize) -> f64 {
        if j == 0 {
            self.outer_width_mm
        } else {
            self.inner_width_mm
        }
    }
}

/// Exact local thickness at a point, measured to the medial ridge of its closest boundary point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThicknessSample {
    /// Closest boundary point (the foot).
    pub foot: [f64; 2],
    /// Outward unit normal at the foot.
    pub normal: [f64; 2],
    /// Inscribed radius at the ridge (`T = 2R`); `None` when deeper than the probe cap.
    pub ridge_radius: Option<f64>,
    /// Ridge point (valid when `ridge_radius` is `Some`).
    pub ridge: [f64; 2],
    /// Whether the two boundary feet at the ridge face each other (a strip/taper, not a corner).
    pub central: bool,
    pub projection: f64,
    /// Directly usable radius. Corner spokes inherit the terminal graph node during allocation.
    pub effective_radius: Option<f64>,
    /// Boundary point across the ridge from the foot (valid when `ridge_radius` is `Some`).
    pub opposite: [f64; 2],
}

/// Probe the local thickness at `p` (inside the solid). Radii at or beyond `cap` report `None`.
pub fn local_thickness(
    field: &SliceField2D,
    p: [f64; 2],
    cap: f64,
    central_cos: f64,
) -> Option<ThicknessSample> {
    let (d, n) = field.eval_grad(p);
    if !d.is_finite() || d > 0.0 {
        return None;
    }
    let depth = -d;
    let foot = [p[0] + depth * n[0], p[1] + depth * n[1]];
    let at = |t: f64| [foot[0] - t * n[0], foot[1] - t * n[1]];
    let mut out = ThicknessSample {
        foot,
        normal: n,
        ridge_radius: None,
        ridge: at(cap),
        central: false,
        projection: 1.,
        effective_radius: None,
        opposite: foot,
    };
    let Some(hit) = field.contact(foot, [-n[0], -n[1]], cap) else {
        return Some(out);
    };
    let r = hit.r;
    let ridge = hit.p;
    let central = field.central_contact(foot, hit, central_cos);
    out.ridge_radius = Some(r);
    out.ridge = ridge;
    out.opposite = hit.opposite;
    out.central = central;
    if central {
        out.projection = ((1. + hit.cos) * 0.5).sqrt();
    }
    out.effective_radius = central.then_some(r);
    Some(out)
}

/// One variable-width extrusion polyline produced by Arachne.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VariableBead {
    pub pts: Vec<[f64; 2]>,
    /// Width at each vertex (mm); segment width is the mean of its endpoints.
    pub widths: Vec<f64>,
    pub closed: bool,
    /// Wall index from the boundary (0 = outer), or `None` for a medial (shared) bead.
    pub wall_index: Option<usize>,
}

impl VariableBead {
    pub fn length_mm(&self) -> f64 {
        let mut l: f64 = self.pts.windows(2).map(|w| hypot2(w[0], w[1])).sum();
        if self.closed && self.pts.len() > 2 {
            l += hypot2(self.pts[self.pts.len() - 1], self.pts[0]);
        }
        l
    }
}
