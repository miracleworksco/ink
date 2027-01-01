//! 3D print-head collision envelope and exact clearance checking against the Ink SDF.
//!
//! The envelope lives in nozzle coordinates: the centre of the nozzle orifice is `(0, 0, 0)`,
//! `+Z` points up into the toolhead. It is the union of rigid bodies:
//!
//! 1. the nozzle: a flat tip of radius `tip_flat_radius_mm`, a cone flank opening at
//!    `cone_half_angle_deg` from the nozzle axis, then a straight shank up to the heater block;
//! 2. the heater block / silicone sock;
//! 3. the fan duct / toolhead shroud, plus any `extra_solids` (ducts, probes, tilted covers),
//!    each an upright box, an upright cylinder or a box turned to any orientation;
//! 4. the gantry beam the carriage rides on. It follows the nozzle in Y and Z but spans the
//!    machine in X, so it can hit a tall feature far outside the carriage's own footprint.
//!
//! **Moves, not poses.** A check covers everything the toolhead sweeps while the nozzle runs
//! along a straight segment ([`ClearanceChecker::check_sweep`]); a pose is a segment of zero
//! length. The search bounds the part SDF with Ink's interval evaluator over the swept volume of
//! every piece of every body and refines both the piece and the stretch of the move until the
//! closest approach is resolved, so a crash between two clear end poses cannot be missed.
//!
//! **What counts as a crash.** On a [`Motion::Travel`] every body, the nozzle down to its tip
//! included, must keep strictly positive clearance. While laying a bead ([`Motion::Extrude`])
//! the lowest `ironing_allowance_mm` of the nozzle is the wetted zone: it irons the bead it is
//! laying and the fresh beads beside it. That zone, and only that zone, may touch plastic, and
//! only plastic that is the surface being printed: nothing more than [`SURFACE_BAND_MM`] above
//! the plane through the tip that lies along that surface. A wall beside the bead or a plateau
//! standing higher than the bead is a crash like any other. Everything above the wetted zone
//! is rigid crash geometry on every move, which is what limits the non-planar tilt angle.
//!
//! **What counts as plastic.** The part SDF cut off above `max_printed_z`: everything at or
//! below that height is assumed already deposited, nothing above it exists yet.
//!
//! The preset dimensions are approximate clearance envelopes read off public drawings, not
//! measured hardware.

mod accel;
mod bead;
mod body;
mod checker;
mod envelope;
mod sweep;

pub use bead::{DepositedBead, Motion};
pub use checker::{ClearanceChecker, check_toolhead_clearance};
pub(crate) use checker::{solids_clear, solids_clearance};
pub use envelope::{
    ClearanceSolid, EnvelopePart, GantryBeam, NONPLANAR_HEAD_SCHEMA, ToolheadEnvelope,
};
pub use sweep::{SURFACE_BAND_MM, ToolheadClearance};

/// Conservative nozzle-frame boxes for continuous sweeps against the dynamic
/// scene. Split the cone in height so a wide shank cannot shadow the tip.
pub(crate) fn sweep_boxes(
    head: &ToolheadEnvelope,
    split_tip: bool,
) -> Vec<(crate::intent::Volume, bool, bool)> {
    use crate::intent::Volume;
    let mut out = Vec::new();
    for body in head.bodies(split_tip) {
        if let body::Prim::Round {
            cx,
            cy,
            z0,
            z1,
            r0,
            r1,
        } = body.prim
        {
            let n = if !split_tip || r0 == r1 { 1 } else { 16 };
            let step = (z1 - z0) / f64::from(n);
            for i in 0..n {
                let z = z0 + step * f64::from(i);
                let r = body::Prim::radius_at(z0, z1, r0, r1, z + step).max(r0);
                out.push((
                    Volume {
                        min: [cx - r, cy - r, z],
                        max: [cx + r, cy + r, z + step],
                    },
                    true,
                    body.wetted,
                ));
            }
        } else {
            let (a, b) = body.prim.aabb();
            let (c, h) = body.enclose(a, b);
            out.push((
                Volume {
                    min: std::array::from_fn(|i| c[i] - h[i]),
                    max: std::array::from_fn(|i| c[i] + h[i]),
                },
                body.follows[0],
                false,
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SlicerError;

    #[test]
    fn presets_validate_and_tilt_matches_cone_geometry() {
        for th in [
            ToolheadEnvelope::bambu_x1(),
            ToolheadEnvelope::bambu_x2d(),
            ToolheadEnvelope::voron_stealthburner(),
            ToolheadEnvelope::prusa_nextruder(),
            ToolheadEnvelope::prusa_mini(),
        ] {
            th.validate().expect("preset must validate");
            let theta = th.max_safe_tilt_deg();
            assert!(theta > 5.0 && theta < 20.0, "{}: tilt {theta}", th.name);
            // At the limit angle the lowest crash point of the flank sits exactly on the slope.
            let a = th.ironing_allowance_mm;
            let r = th.tip_flat_radius_mm + a * th.cone_half_angle_deg.to_radians().tan();
            assert!((r * theta.to_radians().tan() - a).abs() < 1e-12);
        }
        // A needle tip recovers the classic cone-angle limit.
        let needle = ToolheadEnvelope {
            tip_flat_radius_mm: 0.0,
            cone_half_angle_deg: 30.0,
            ..ToolheadEnvelope::bambu_x1()
        };
        assert!((needle.max_safe_tilt_deg() - 60.0).abs() < 1e-9);
    }

    #[test]
    fn envelope_sdf_is_exact_on_known_points() {
        let mut th = ToolheadEnvelope::bambu_x1();
        // Directly below the tip: distance to the flat face.
        assert!((th.sdf([0.0, 0.0, -1.0]) - 1.0).abs() < 1e-12);
        // On the axis just inside the tip, and right at the ironing seam (no internal cap).
        assert!(th.sdf([0.0, 0.0, 0.05]) < 0.0 && th.sdf([0.0, 0.0, 0.5]) < 0.0);
        assert!(
            (th.sdf([0.0, 0.0, th.ironing_allowance_mm]) + th.ironing_allowance_mm).abs() < 1e-12
        );
        // Beside the flat tip at tip height: distance to the rim.
        assert!((th.sdf([2.5, 0.0, 0.0]) - 2.0 * std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-9);
        // Far below the shroud corner the distance is to the shroud's bottom face.
        assert!((th.sdf([20.0, 15.0, 0.0]) - 3.2).abs() < 1e-12);
        // A box turned 45 degrees about Z reaches its corner along X, not its half width: 1 mm
        // out from the corner is 1 mm away, 0.1 mm in from it is 0.1 / sqrt(2) inside both faces.
        th.extra_solids.push(ClearanceSolid::OrientedBox {
            center_mm: [60.0, 0.0, 10.0],
            half_mm: [4.0, 4.0, 2.0],
            yaw_deg: 45.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
        });
        th.validate().expect("oriented box");
        let corner = 60.0 - 4.0 * std::f64::consts::SQRT_2;
        assert!((th.sdf([corner - 1.0, 0.0, 10.0]) - 1.0).abs() < 1e-9);
        assert!(
            (th.sdf([corner + 0.1, 0.0, 10.0]) + 0.1 * std::f64::consts::FRAC_1_SQRT_2).abs()
                < 1e-9
        );
    }

    #[test]
    fn hostile_envelopes_are_refused() {
        let refused =
            |th: &ToolheadEnvelope| matches!(th.validate(), Err(SlicerError::InvalidConfig(_)));
        let mut th = ToolheadEnvelope::bambu_x1();
        th.cone_half_angle_deg = f64::NAN;
        assert!(refused(&th));
        let mut th = ToolheadEnvelope::bambu_x1();
        th.ironing_allowance_mm = 0.0;
        assert!(refused(&th));
        let mut th = ToolheadEnvelope::bambu_x1();
        th.shroud = ClearanceSolid::Box {
            center_xy_mm: [0.0, 0.0],
            half_xy_mm: [-1.0, 5.0],
            z0_mm: 3.0,
            z1_mm: 10.0,
        };
        assert!(refused(&th));
        // An oriented box tipped until it reaches below the nozzle tip.
        let mut th = ToolheadEnvelope::bambu_x1();
        th.extra_solids.push(ClearanceSolid::OrientedBox {
            center_mm: [30.0, 0.0, 5.0],
            half_mm: [20.0, 2.0, 2.0],
            yaw_deg: 0.0,
            pitch_deg: 40.0,
            roll_deg: f64::NAN,
        });
        assert!(refused(&th));
        if let Some(ClearanceSolid::OrientedBox { roll_deg, .. }) = th.extra_solids.last_mut() {
            *roll_deg = 0.0;
        }
        assert!(refused(&th));
        let mut th = ToolheadEnvelope::bambu_x1();
        th.gantry = Some(GantryBeam::spanning(256.0, [10.0, 5.0], [30.0, 50.0]));
        assert!(refused(&th));
        th.gantry = Some(GantryBeam::spanning(256.0, [5.0, 10.0], [0.0, 50.0]));
        assert!(refused(&th));
    }

    /// Every rigid body of PancakeSlicer's `bambu-x2d` head envelope, grown by its 0.3 mm
    /// margin, lies inside `ToolheadEnvelope::bambu_x2d()` (boxes as min/max corners, nozzle
    /// frame, mm), as do the parked idle nozzles' cones and the X gantry's underside.
    #[test]
    fn x2d_envelope_contains_pancake_head_with_margin() {
        let th = ToolheadEnvelope::bambu_x2d();
        th.validate().expect("x2d preset validates");
        const M: f64 = 0.3;
        let pancake: [([f64; 3], [f64; 3]); 17] = [
            ([-4.5, -4.5, 4.0], [4.5, 4.5, 6.0]),      // silicone_sock_lower
            ([-9.0, -7.0, 6.0], [9.0, 7.0, 24.0]),     // silicone_sock_body
            ([11.5, -7.0, 8.0], [29.5, 7.0, 28.0]),    // idle_right_hotend_sock
            ([-29.5, -7.0, 8.0], [-11.5, 7.0, 28.0]),  // idle_left_hotend_sock
            ([-11.5, -13.0, 5.0], [-8.0, 5.0, 10.0]),  // left_duct_outlet
            ([8.0, -13.0, 5.0], [11.5, 5.0, 10.0]),    // right_duct_outlet
            ([-40.0, -15.0, 5.0], [-29.5, 8.0, 18.0]), // left_duct_outer
            ([29.5, -15.0, 5.0], [40.0, 8.0, 18.0]),   // right_duct_outer
            ([-45.0, -20.0, 14.0], [-8.0, 12.0, 30.0]), // left_duct_riser
            ([8.0, -20.0, 14.0], [45.0, 12.0, 30.0]),  // right_duct_riser
            ([-45.5, -25.0, 18.0], [45.5, 0.0, 80.0]), // front_housing
            ([-32.0, -23.0, 22.0], [32.0, -5.0, 63.0]), // part_cooling_fan
            ([-25.0, -8.0, 15.0], [25.0, 8.0, 40.0]),  // hotend_fan
            ([-46.0, 8.0, 24.0], [46.0, 33.0, 100.0]), // carriage
            // Idle nozzles: 35-degree cone from r 0.3 at Z = 4 to r 2 at 6.48, shank to Z = 8.
            ([18.5, -2.0, 6.0], [22.5, 2.0, 8.0]),
            ([-22.5, -2.0, 6.0], [-18.5, 2.0, 8.0]),
            ([20.2, -0.3, 4.0], [20.8, 0.3, 4.05]),
        ];
        for (lo, hi) in pancake {
            // Corners and face centres of the grown box, plus its centre.
            let (lo, hi) = (lo.map(|v| v - M), hi.map(|v| v + M));
            let mid = [0.0, 1.0, 2.0].map(|a: f64| 0.5 * (lo[a as usize] + hi[a as usize]));
            for k in 0..27 {
                let pick = |a: usize, c: usize| [lo[a], mid[a], hi[a]][c];
                let p = [pick(0, k % 3), pick(1, (k / 3) % 3), pick(2, k / 9)];
                // The idle nozzle boxes are the cones' bounding boxes; test only the cone.
                let in_idle_box = (p[0].abs() - 20.5).abs() <= 2.0 + M + 1e-9 && p[2] < 8.0 + M;
                if in_idle_box && hi[2] <= 8.0 + M + 1e-9 {
                    let r = (p[0].abs() - 20.5).hypot(p[1]);
                    if r > 2.0 + M + 1e-9 {
                        continue;
                    }
                }
                let d = th.sdf(p);
                assert!(
                    d <= 1e-9,
                    "Pancake X2D point {p:?} is {d:.4} mm outside the envelope"
                );
            }
        }
        let g = th.gantry.as_ref().expect("x2d gantry");
        assert!(g.y_offset_mm[0] <= -33.0 - M && g.y_offset_mm[1] >= 33.0 + M);
        assert!(g.z_offset_mm[0] <= 32.8 - M + 1e-12);
        // The active nozzle's cone contains Pancake's (flat 0.3 mm tip, 35 degrees, capped at
        // r = 2 mm): same tip and angle, cone top radius >= 2 mm.
        assert_eq!(th.tip_flat_radius_mm, 0.3);
        assert_eq!(th.cone_half_angle_deg, 35.0);
        assert!(th.tip_flat_radius_mm + th.cone_height_mm * 35f64.to_radians().tan() >= 2.0);
    }
}
