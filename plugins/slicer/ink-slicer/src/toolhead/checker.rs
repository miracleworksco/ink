//! Clearance queries: bare solids against the part, and the reusable whole-toolhead checker.

use super::accel::{BodyBvh, SdfAccel};
use super::bead::{BeadBvh, DepositedBead, Motion};
use super::body::Body;
use super::envelope::{ClearanceSolid, EnvelopePart, ToolheadEnvelope};
use super::sweep::{Closest, PRUNE_TOL_MM, SweepAccel, TipPlane, ToolheadClearance, sweep_min};
use crate::error::{Result, SlicerError};
use crate::sdf::SdfField;
use rayon::prelude::*;
use std::sync::Arc;

/// Smallest value of `sdf` over the union of `solids`, given in bed coordinates: the distance
/// those solids keep from the part, or how deep they reach into it when negative. Returns the
/// value, its interval-certified lower bound and where it was measured. The search stops
/// refining once the solids are certified at least `threshold` clear.
pub(crate) fn solids_clearance(
    sdf: &SdfField,
    solids: &[ClearanceSolid],
    threshold: f64,
    tolerance: f64,
) -> (f64, f64, [f64; 3]) {
    let bodies: Vec<Body> = solids
        .iter()
        .map(|s| Body::from_solid(EnvelopePart::Extra, s))
        .collect();
    let [found, _] = sweep_min(
        sdf,
        None,
        &bodies,
        None,
        [0.0; 3],
        [0.0; 3],
        None,
        f64::INFINITY,
        [threshold.max(0.0), f64::INFINITY],
        [f64::NEG_INFINITY; 2],
        tolerance,
    );
    (found.value, found.bound, found.point)
}

/// True when the union of `solids`, given in bed coordinates, is certified to stay at least
/// `need` from the part. Stops at the first point found closer.
pub(crate) fn solids_clear(sdf: &SdfField, solids: &[ClearanceSolid], need: f64) -> bool {
    let bodies: Vec<Body> = solids
        .iter()
        .map(|s| Body::from_solid(EnvelopePart::Extra, s))
        .collect();
    // A flat bead top exactly `need` under a flat surface is as clear as asked.
    let floor = need - 1e-6;
    let [found, _] = sweep_min(
        sdf,
        None,
        &bodies,
        None,
        [0.0; 3],
        [0.0; 3],
        None,
        f64::INFINITY,
        [floor, f64::INFINITY],
        [floor, f64::NEG_INFINITY],
        PRUNE_TOL_MM,
    );
    found.bound >= floor
}

/// Reusable clearance checker for one toolhead, part, and printed height.
#[derive(Clone)]
pub struct ClearanceChecker<'a> {
    sdf: &'a SdfField,
    beads: Option<Arc<BeadBvh>>,
    bodies: Arc<[Body]>,
    sdf_accel: Arc<SdfAccel>,
    body_bvh: Arc<BodyBvh>,
    max_printed_z: f64,
    tolerance_mm: f64,
    max_tilt_rad: f64,
}

impl<'a> ClearanceChecker<'a> {
    /// `sdf` must already be placed in bed coordinates. `max_printed_z` may be
    /// `f64::INFINITY` to treat the whole part as printed.
    pub fn new(toolhead: &ToolheadEnvelope, sdf: &'a SdfField, max_printed_z: f64) -> Result<Self> {
        toolhead.validate()?;
        if max_printed_z.is_nan() {
            return Err(SlicerError::InvalidConfig(
                "max_printed_z must not be NaN".into(),
            ));
        }
        let bodies = toolhead.bodies(true);
        let sdf_accel = Arc::new(SdfAccel::build(sdf, &bodies, max_printed_z));
        let body_bvh = Arc::new(BodyBvh::build(&bodies));
        Ok(Self {
            sdf,
            beads: None,
            bodies: Arc::from(bodies),
            sdf_accel,
            body_bvh,
            max_printed_z,
            tolerance_mm: PRUNE_TOL_MM,
            max_tilt_rad: toolhead.max_safe_tilt_deg().to_radians(),
        })
    }

    /// Filter `beads` in parallel, keeping only those that could protrude above `max_printed_z` or
    /// outside `sdf`.
    pub(crate) fn filter_protruding_beads(
        sdf: &SdfField,
        max_printed_z: f64,
        beads: Vec<DepositedBead>,
    ) -> Vec<DepositedBead> {
        beads
            .into_par_iter()
            .filter(|b| {
                let (lo, hi) = b.aabb();
                hi[2] > max_printed_z || sdf.eval_interval_box(lo, hi).hi > 0.0
            })
            .collect()
    }

    /// Attach already-filtered protruding beads without re-filtering against `sdf`.
    pub(crate) fn with_protruding_beads(mut self, protruding: Vec<DepositedBead>) -> Self {
        self.beads = (!protruding.is_empty()).then(|| Arc::new(BeadBvh::build(protruding)));
        self
    }

    /// Include deposited beads as additional collision geometry alongside `sdf`. Any bead whose
    /// whole bounding box is already certified inside `sdf` up to `max_printed_z` is dropped
    /// because `sdf` already covers it.
    pub fn with_deposited_beads(self, beads: Vec<DepositedBead>) -> Self {
        let protruding = Self::filter_protruding_beads(self.sdf, self.max_printed_z, beads);
        self.with_protruding_beads(protruding)
    }

    /// Resolve minima only to within `tolerance_mm` (default 0.001 mm). A looser tolerance is
    /// much faster when many moves sit at nearly the same clearance; `lower_bound_mm` stays a
    /// certified bound either way.
    pub fn with_tolerance(mut self, tolerance_mm: f64) -> Result<Self> {
        if !tolerance_mm.is_finite() || tolerance_mm <= 0.0 || tolerance_mm > 1.0 {
            return Err(SlicerError::InvalidConfig(format!(
                "clearance tolerance must be finite and in (0, 1] mm, got {tolerance_mm}"
            )));
        }
        self.tolerance_mm = tolerance_mm;
        Ok(self)
    }

    /// Exact minimum clearance of the whole toolhead, tip included, with the nozzle parked at
    /// `nozzle_pos_bed`.
    pub fn check(&self, nozzle_pos_bed: [f64; 3]) -> Result<ToolheadClearance> {
        self.check_below(nozzle_pos_bed, f64::INFINITY)
    }

    /// Like [`Self::check`], but stops refining once the pose is certified to keep at least
    /// `threshold_mm` of clearance. Poses closer than the threshold are still resolved exactly.
    pub fn check_below(
        &self,
        nozzle_pos_bed: [f64; 3],
        threshold_mm: f64,
    ) -> Result<ToolheadClearance> {
        self.check_sweep(nozzle_pos_bed, nozzle_pos_bed, Motion::Travel, threshold_mm)
    }

    /// Minimum clearance of the toolhead over the whole straight move of the nozzle tip from
    /// `from_bed` to `to_bed`. Refinement stops once the move is certified to keep at least
    /// `threshold_mm`; closer moves are resolved exactly.
    pub fn check_sweep(
        &self,
        from_bed: [f64; 3],
        to_bed: [f64; 3],
        motion: Motion,
        threshold_mm: f64,
    ) -> Result<ToolheadClearance> {
        if threshold_mm.is_nan() {
            return Err(SlicerError::InvalidConfig(
                "clearance threshold must not be NaN".into(),
            ));
        }
        // The tip only has to be shown clear of what it must not touch, not measured.
        let [rigid, tip] = self.search(
            from_bed,
            to_bed,
            motion,
            [threshold_mm.max(0.0), 0.003],
            [f64::NEG_INFINITY; 2],
        )?;
        Ok(ToolheadClearance {
            clearance_mm: rigid.value,
            lower_bound_mm: rigid.bound,
            point_bed_mm: rigid.point,
            nozzle_bed_mm: rigid.nozzle,
            part: rigid.part,
            tip_margin_mm: tip.value,
            tip_lower_bound_mm: tip.bound,
            collides: rigid.value < 0.0 || tip.value < 0.0,
            exact: rigid.value < threshold_mm,
        })
    }

    /// True when the whole move is certified to keep at least `clearance_mm` on the rigid
    /// toolhead and, while extruding, `tip_margin_mm` between the wetted tip and plastic that
    /// is not the surface it prints on. Much cheaper than [`Self::check_sweep`] for a move
    /// that falls short: the search stops at the first point found too close.
    pub fn sweep_clears(
        &self,
        from_bed: [f64; 3],
        to_bed: [f64; 3],
        motion: Motion,
        clearance_mm: f64,
        tip_margin_mm: f64,
    ) -> Result<bool> {
        if clearance_mm.is_nan() || tip_margin_mm.is_nan() {
            return Err(SlicerError::InvalidConfig(
                "clearance and tip margin must not be NaN".into(),
            ));
        }
        let need = [clearance_mm, tip_margin_mm];
        let [rigid, tip] = self.search(from_bed, to_bed, motion, need, need)?;
        Ok(rigid.bound >= clearance_mm && tip.bound >= tip_margin_mm)
    }

    /// Unaccelerated brute-force reference sweep (bypassing `SdfAccel` and `BodyBvh`) for
    /// soundness verification tests.
    #[doc(hidden)]
    pub fn check_sweep_reference(
        &self,
        from_bed: [f64; 3],
        to_bed: [f64; 3],
        motion: Motion,
        threshold_mm: f64,
    ) -> Result<ToolheadClearance> {
        if threshold_mm.is_nan() {
            return Err(SlicerError::InvalidConfig(
                "clearance threshold must not be NaN".into(),
            ));
        }
        let [rigid, tip] = self.search_with_accel(
            from_bed,
            to_bed,
            motion,
            [threshold_mm.max(0.0), 0.003],
            [f64::NEG_INFINITY; 2],
            false,
        )?;
        Ok(ToolheadClearance {
            clearance_mm: rigid.value,
            lower_bound_mm: rigid.bound,
            point_bed_mm: rigid.point,
            nozzle_bed_mm: rigid.nozzle,
            part: rigid.part,
            tip_margin_mm: tip.value,
            tip_lower_bound_mm: tip.bound,
            collides: rigid.value < 0.0 || tip.value < 0.0,
            exact: rigid.value < threshold_mm,
        })
    }

    fn search(
        &self,
        from_bed: [f64; 3],
        to_bed: [f64; 3],
        motion: Motion,
        limit: [f64; 2],
        floor: [f64; 2],
    ) -> Result<[Closest; 2]> {
        self.search_with_accel(from_bed, to_bed, motion, limit, floor, true)
    }

    fn search_with_accel(
        &self,
        from_bed: [f64; 3],
        to_bed: [f64; 3],
        motion: Motion,
        limit: [f64; 2],
        floor: [f64; 2],
        use_accel: bool,
    ) -> Result<[Closest; 2]> {
        if !from_bed.iter().chain(&to_bed).all(|v| v.is_finite()) {
            return Err(SlicerError::InvalidConfig(format!(
                "nozzle position must be finite, got {from_bed:?} to {to_bed:?}"
            )));
        }
        let tip_plane = match motion {
            Motion::Travel => None,
            Motion::Extrude { surface_normal } => {
                Some(TipPlane::Riding(self.contact_normal(surface_normal)?))
            }
            Motion::Touch {
                surface_normal,
                anchor_bed_mm,
            } => {
                if !anchor_bed_mm.iter().all(|v| v.is_finite()) {
                    return Err(SlicerError::InvalidConfig(format!(
                        "anchor position must be finite, got {anchor_bed_mm:?}"
                    )));
                }
                Some(TipPlane::Fixed {
                    normal: self.contact_normal(surface_normal)?,
                    anchor: anchor_bed_mm,
                })
            }
        };
        let sweep_accel = SweepAccel {
            sdf: &self.sdf_accel,
            body_bvh: &self.body_bvh,
        };
        Ok(sweep_min(
            self.sdf,
            self.beads.as_deref(),
            &self.bodies,
            use_accel.then_some(&sweep_accel),
            from_bed,
            to_bed,
            tip_plane,
            self.max_printed_z,
            limit,
            floor,
            self.tolerance_mm,
        ))
    }

    /// Unit normal of the surface the tip may touch: `n` itself, brought back to the tilt
    /// limit when it leans further, and straight up when it does not face up at all.
    fn contact_normal(&self, n: [f64; 3]) -> Result<[f64; 3]> {
        if !n.iter().all(|v| v.is_finite()) {
            return Err(SlicerError::InvalidConfig(format!(
                "surface normal must be finite, got {n:?}"
            )));
        }
        let flat = n[0].hypot(n[1]);
        if !(n[2] > 0.0) || flat < 1e-12 {
            return Ok([0.0, 0.0, 1.0]);
        }
        let tilt = flat.atan2(n[2]).min(self.max_tilt_rad);
        let (s, c) = tilt.sin_cos();
        Ok([s * n[0] / flat, s * n[1] / flat, c])
    }
}

/// Check the whole toolhead, parked with its nozzle tip at `nozzle_pos_bed`, against the part
/// SDF truncated above `max_printed_z` (the plastic already deposited). Returns the minimum
/// clearance in mm and where it occurs; a negative clearance is a collision and the point is
/// the deepest penetration found.
pub fn check_toolhead_clearance(
    toolhead: &ToolheadEnvelope,
    sdf: &SdfField,
    nozzle_pos_bed: [f64; 3],
    max_printed_z: f64,
) -> Result<ToolheadClearance> {
    // One-shot single-pose check: run direct swept branch-and-bound without paying the upfront
    // spatial-index build cost of a reusable `ClearanceChecker`.
    toolhead.validate()?;
    if max_printed_z.is_nan() {
        return Err(SlicerError::InvalidConfig(
            "max_printed_z must not be NaN".into(),
        ));
    }
    if !nozzle_pos_bed.iter().all(|v| v.is_finite()) {
        return Err(SlicerError::InvalidConfig(format!(
            "nozzle position must be finite, got {nozzle_pos_bed:?}"
        )));
    }
    let bodies = toolhead.bodies(true);
    let [rigid, tip] = sweep_min(
        sdf,
        None,
        &bodies,
        None,
        nozzle_pos_bed,
        nozzle_pos_bed,
        None,
        max_printed_z,
        [f64::INFINITY, f64::INFINITY],
        [f64::NEG_INFINITY, f64::NEG_INFINITY],
        PRUNE_TOL_MM,
    );
    Ok(ToolheadClearance {
        clearance_mm: rigid.value,
        lower_bound_mm: rigid.bound,
        point_bed_mm: rigid.point,
        nozzle_bed_mm: rigid.nozzle,
        part: rigid.part,
        tip_margin_mm: tip.value,
        tip_lower_bound_mm: tip.bound,
        collides: rigid.value < 0.0 || rigid.bound < 0.0,
        exact: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A bead over a deck that stands a hair too high falls short by the same hair across its
    /// whole underside, too little for a sampled point to show. The first cell that cannot be
    /// cleared settles it. Tiling the rest ran out of nodes on every bead (a bound of -inf),
    /// and a gimbal's cable arm did not slice in 15 minutes.
    #[test]
    fn a_bead_a_hair_too_close_to_a_deck_is_refused_without_tiling_it() {
        let deck = |top: &str| {
            let src =
                format!("(import \"std\") (body deck (shape (box-bounds -5 5 -5 5 0 {top})))");
            SdfField::from_ink_str(&src, "deck.ink", Path::new("."), None).unwrap()
        };
        let bead = Body::from_solid(
            EnvelopePart::Extra,
            &ClearanceSolid::OrientedBox {
                center_mm: [0.0, 0.0, 10.3],
                half_mm: [0.2, 0.22, 0.1],
                yaw_deg: 15.0,
                pitch_deg: 0.0,
                roll_deg: 0.0,
            },
        );
        let need = 0.2 - 1e-6;
        let bound = |top: &str| {
            let [found, _] = sweep_min(
                &deck(top),
                None,
                std::slice::from_ref(&bead),
                None,
                [0.0; 3],
                [0.0; 3],
                None,
                f64::INFINITY,
                [need, f64::INFINITY],
                [need, f64::NEG_INFINITY],
                PRUNE_TOL_MM,
            );
            found.bound
        };
        assert!(bound("10") >= need);
        let short = bound("10.0000133");
        assert!(short < need && short.is_finite(), "{short}");
    }
}
