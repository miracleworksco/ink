//! Skin tuning, the parameters it resolves to against a planar plan, and the planar layers a
//! skin bead can land on.

use crate::error::{Result, SlicerError};
use crate::plan::PrintPlan;
use serde::{Deserialize, Serialize};

/// G-code role label of the conformal skin (the finishing shell in two passes).
pub const NONPLANAR_ROLE: &str = "NonPlanarSkin";
/// G-code role label of the leveling pass laid under the finishing shell.
pub const LEVELING_ROLE: &str = "NonPlanarLeveling";

/// Tuning for the conformal skin. `Default` suits a 0.4 mm nozzle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NonPlanarConfig {
    /// Extruded bead width; defaults to the plan's skin width. Raster pitch is derived from
    /// this width and the nominal skin thickness using stadium bead overlap.
    pub line_width_mm: Option<f64>,
    /// Thinnest bead of the pass that fills down to the planar layers (the leveling pass in two
    /// passes). Defaults to `max(0.5 * layer_height, 0.08)`, limited by nozzle capacity.
    pub min_skin_thickness_mm: Option<f64>,
    /// Target speed along the 3D path; defaults to half the plan's skin speed.
    pub feed_mm_s: Option<f64>,
    /// Fastest the Z axis may move while extruding.
    pub max_z_speed_mm_s: f64,
    /// Spacing of surface samples along each line.
    pub sample_step_mm: f64,
    /// Connected regions flatter than this everywhere gain nothing and stay planar.
    pub min_slope_deg: f64,
    /// Clearance the planner certifies over the whole of every move, above the strict zero the
    /// verifier checks.
    pub planning_clearance_mm: f64,
    /// Shorter runs are dropped.
    pub min_path_length_mm: f64,
    /// Travel height above the top of the part.
    pub travel_hop_mm: f64,
    /// Direction of the raster lines; `None` runs them along the dominant slope direction so the
    /// flat nozzle face leaves the smallest scallop across each bead.
    pub raster_angle_deg: Option<f64>,
    /// Bed-space finish region.
    #[serde(default)]
    pub surface: Option<crate::intent::Volume>,
    /// Exact region for a directed finish, resolved from the recipe at print placement.
    #[serde(skip)]
    pub surface_mask: Option<crate::intent::Mask>,
    /// Last planar layer present before a directed surface finish.
    #[serde(default)]
    pub after_layer: Option<usize>,
    /// Conformal passes over the footprint. `1` lays a single variable-thickness pass straight on
    /// the planar staircase, so a bead's height and flow jump by a layer wherever the staircase
    /// under it steps. `2` first lays a variable-thickness leveling pass that fills the staircase
    /// up to `finish_thickness_mm` under the true surface, then a finishing shell of that one
    /// thickness whose top is the true surface, at that thickness's stadium pitch: the visible
    /// beads never change height or flow. A part too thin for two passes, or whose leveling pass
    /// the toolhead cannot lay clear of the planar print around it, gets one.
    #[serde(default = "default_conformal_passes")]
    pub conformal_passes: usize,
    /// Thickness of every bead of the finishing shell in two passes; defaults to
    /// `0.35 * nozzle_diameter` (0.14 mm on a 0.4 mm nozzle).
    #[serde(default)]
    pub finish_thickness_mm: Option<f64>,
}

fn default_conformal_passes() -> usize {
    1
}

impl Default for NonPlanarConfig {
    fn default() -> Self {
        Self {
            line_width_mm: None,
            min_skin_thickness_mm: None,
            feed_mm_s: None,
            max_z_speed_mm_s: 10.0,
            sample_step_mm: 0.4,
            min_slope_deg: 0.5,
            planning_clearance_mm: 0.02,
            min_path_length_mm: 2.0,
            travel_hop_mm: 0.6,
            raster_angle_deg: None,
            surface: None,
            surface_mask: None,
            after_layer: None,
            conformal_passes: default_conformal_passes(),
            finish_thickness_mm: None,
        }
    }
}

/// Volume-conserving centre-to-centre pitch of adjacent stadium beads (`width >= height`):
/// delegates to [`crate::profile::bead_solid_spacing_mm`], clamped to `[0.5 * w, w]`.
pub(super) fn stadium_spacing_mm(w: f64, h: f64) -> f64 {
    crate::profile::bead_solid_spacing_mm(w, h.clamp(0.0, w)).clamp(0.5 * w, w)
}

/// Concrete skin parameters resolved from a config and the planar plan it finishes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Resolved {
    pub(super) width: f64,
    /// Raster pitch: the stadium pitch of the finishing shell in two passes, of the nominal
    /// skin thickness in one.
    pub(super) spacing: f64,
    pub(super) t_min: f64,
    pub(super) lh: f64,
    pub(super) feed: f64,
    /// Thickness of the constant finishing shell when the skin is laid in two passes.
    pub(super) finish: Option<f64>,
}

impl Resolved {
    /// The same skin laid in one variable-thickness pass.
    pub(super) fn single_pass(self) -> Self {
        Self {
            spacing: stadium_spacing_mm(self.width, self.nominal_thickness()),
            finish: None,
            ..self
        }
    }

    /// Thickness of the variable bead halfway between its thinnest and thickest.
    fn nominal_thickness(&self) -> f64 {
        (self.t_min + 0.5 * self.lh).min(self.width)
    }

    /// Depth of the leveling surface under the true surface: the finishing shell's thickness,
    /// or zero in one pass.
    pub(super) fn level_offset(&self) -> f64 {
        self.finish.unwrap_or(0.0)
    }

    /// Lowest surface a skin can finish: one planar layer, the thinnest variable bead and the
    /// finishing shell.
    pub(super) fn min_surface_z(&self) -> f64 {
        self.lh + self.t_min + self.level_offset()
    }
}

impl NonPlanarConfig {
    pub(super) fn obstacle_height(&self, plan: &PrintPlan) -> f64 {
        self.after_layer
            .and_then(|i| plan.layers.get(i))
            .map_or(f64::INFINITY, |l| l.z_gcode_mm)
    }

    pub(super) fn resolve(&self, plan: &PrintPlan) -> Result<Resolved> {
        let bad = |msg: String| Err(SlicerError::InvalidConfig(format!("non-planar: {msg}")));
        if let Some(i) = self.after_layer
            && (self.surface.is_none() || i >= plan.layers.len())
        {
            return bad("invalid finish layer or missing surface".into());
        }
        let d = plan.machine.nozzle_diameter_mm;
        let lh = plan.settings.layer_height_mm;
        let width = self.line_width_mm.unwrap_or(plan.settings.skin_width_mm);
        if !width.is_finite() || width < 0.6 * d || width > 2.5 * d {
            return bad(format!(
                "line_width_mm {width} must be within 0.6..2.5 nozzle diameters"
            ));
        }
        // The bead that fills down to the planar layers is between t_min and t_min +
        // layer_height thick; the thick end must still be a bead this nozzle can lay.
        let t_room = 0.85 * d - lh;
        // Centre the variable bead's range on one layer. A direct single pass and
        // a clearance fallback must pick the same planar steps and raster pitch.
        let t_default = (0.5 * lh).max(0.08);
        let t_min = self.min_skin_thickness_mm.unwrap_or(t_default.min(t_room));
        if !t_min.is_finite() || t_min < 0.05 || t_min > t_room + 1e-9 {
            return bad(format!(
                "min_skin_thickness_mm {t_min:.3} must be in [0.05, {t_room:.3}] for a {lh} mm layer on a {d} mm nozzle"
            ));
        }
        let feed = self
            .feed_mm_s
            .unwrap_or(0.5 * plan.settings.skin_speed_mm_s);
        for (name, v, lo, hi) in [
            ("feed_mm_s", feed, 1.0, 1000.0),
            ("max_z_speed_mm_s", self.max_z_speed_mm_s, 0.1, 1000.0),
            ("sample_step_mm", self.sample_step_mm, 0.05, 2.0),
            ("min_slope_deg", self.min_slope_deg, 0.0, 89.0),
            (
                "planning_clearance_mm",
                self.planning_clearance_mm,
                0.01,
                5.0,
            ),
            ("min_path_length_mm", self.min_path_length_mm, 0.0, 1000.0),
            ("travel_hop_mm", self.travel_hop_mm, 0.1, 50.0),
        ] {
            if !v.is_finite() || v < lo || v > hi {
                return bad(format!(
                    "{name} must be finite and in [{lo}, {hi}], got {v}"
                ));
            }
        }
        if let Some(a) = self.raster_angle_deg
            && !a.is_finite()
        {
            return bad("raster_angle_deg must be finite".into());
        }
        let single = Resolved {
            width,
            spacing: 0.0,
            t_min,
            lh,
            feed,
            finish: None,
        }
        .single_pass();
        match self.conformal_passes {
            1 => Ok(single),
            2 => {
                let h = self.finish_thickness_mm.unwrap_or(0.35 * d);
                if !h.is_finite() || h < 0.05 || h > (0.85 * d).min(width) + 1e-9 {
                    return bad(format!(
                        "finish_thickness_mm {h:.3} must be in [0.05, {:.3}] for a {width} mm bead on a {d} mm nozzle",
                        (0.85 * d).min(width)
                    ));
                }
                Ok(Resolved {
                    spacing: stadium_spacing_mm(width, h),
                    finish: Some(h),
                    ..single
                })
            }
            n => bad(format!("conformal_passes must be 1 or 2, got {n}")),
        }
    }
}

/// The planar layers a skin bead can be laid on, and the rule that picks one.
#[derive(Clone, Debug)]
pub(super) struct Substrate {
    /// Tops of the planar layers, ascending.
    tops: Vec<f64>,
    t_min: f64,
}

/// The planner does not cut a bead closer than this to one of its ends (mm of height).
pub(super) const STEP_MARGIN_MM: f64 = 2e-4;
/// The verifier lets a bead reach this far past a substrate step, which covers the planner's
/// margin and the rounding of the written coordinates (mm of height).
pub(super) const STEP_SLACK_MM: f64 = 3e-4;

impl Substrate {
    pub(super) fn new(mut tops: Vec<f64>, t_min: f64) -> Self {
        tops.retain(|z| z.is_finite());
        tops.sort_by(f64::total_cmp);
        tops.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        Self { tops, t_min }
    }

    pub(super) fn of_plan(plan: &PrintPlan, t_min: f64) -> Self {
        Self::new(plan.layers.iter().map(|l| l.z_gcode_mm).collect(), t_min)
    }

    /// Top of the last whole planar layer that fits under a skin at least `t_min` thick whose
    /// surface is at `z_surf`; the bed when there is none.
    pub(super) fn level(&self, z_surf: f64) -> f64 {
        let fit = self
            .tops
            .partition_point(|&top| top <= z_surf - self.t_min + 1e-9);
        if fit == 0 { 0.0 } else { self.tops[fit - 1] }
    }

    /// Surface heights more than `margin` inside `z_a..z_b` at which the layer under the skin
    /// changes, in order from `z_a` to `z_b`.
    pub(super) fn steps_between(&self, z_a: f64, z_b: f64, margin: f64) -> Vec<f64> {
        let (lo, hi) = (z_a.min(z_b) + margin, z_a.max(z_b) - margin);
        let mut steps: Vec<f64> = self
            .tops
            .iter()
            .map(|top| top + self.t_min)
            .filter(|&z| z > lo && z < hi)
            .collect();
        if z_b < z_a {
            steps.reverse();
        }
        steps
    }

    /// Distance in Z to the nearest substrate step (`top + t_min`), or infinity when there are
    /// no planar layers.
    pub(super) fn step_clearance(&self, z_surf: f64) -> f64 {
        self.tops
            .iter()
            .map(|&top| (z_surf - (top + self.t_min)).abs())
            .fold(f64::INFINITY, f64::min)
    }
}
