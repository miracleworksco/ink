//! The toolhead envelope: its rigid clearance solids, the gantry beam, presets, validation, JSON import and
//! the exact envelope SDF.

mod head_json;

use super::body::{Body, Prim};
use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};

/// A rigid clearance body of the toolhead in nozzle coordinates (mm).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ClearanceSolid {
    /// Axis-aligned box spanning `center_xy ± half_xy` and `z0..z1`.
    Box {
        center_xy_mm: [f64; 2],
        half_xy_mm: [f64; 2],
        z0_mm: f64,
        z1_mm: f64,
    },
    /// Vertical cylinder of `radius_mm` around `center_xy` spanning `z0..z1`.
    Cylinder {
        center_xy_mm: [f64; 2],
        radius_mm: f64,
        z0_mm: f64,
        z1_mm: f64,
    },
    /// Box of half extents `half_mm` about `center_mm`, turned by `roll_deg` about its own X,
    /// then `pitch_deg` about Y, then `yaw_deg` about Z.
    OrientedBox {
        center_mm: [f64; 3],
        half_mm: [f64; 3],
        yaw_deg: f64,
        pitch_deg: f64,
        roll_deg: f64,
    },
}

/// Rotation taking a body's own axes to nozzle axes: `Rz(yaw) · Ry(pitch) · Rx(roll)`.
pub(super) fn rotation(yaw_deg: f64, pitch_deg: f64, roll_deg: f64) -> [[f64; 3]; 3] {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let (sr, cr) = roll_deg.to_radians().sin_cos();
    [
        [cy * cp, cy * sp * sr - sy * cr, cy * sp * cr + sy * sr],
        [sy * cp, sy * sp * sr + cy * cr, sy * sp * cr - cy * sr],
        [-sp, cp * sr, cp * cr],
    ]
}

impl ClearanceSolid {
    fn z_range(&self) -> (f64, f64) {
        match *self {
            ClearanceSolid::Box { z0_mm, z1_mm, .. }
            | ClearanceSolid::Cylinder { z0_mm, z1_mm, .. } => (z0_mm, z1_mm),
            ClearanceSolid::OrientedBox {
                center_mm,
                half_mm,
                yaw_deg,
                pitch_deg,
                roll_deg,
            } => {
                let r = rotation(yaw_deg, pitch_deg, roll_deg);
                let reach: f64 = (0..3).map(|k| r[2][k].abs() * half_mm[k]).sum();
                (center_mm[2] - reach, center_mm[2] + reach)
            }
        }
    }

    fn validate(&self, what: &str) -> Result<()> {
        let bad = |msg: String| {
            Err(SlicerError::InvalidConfig(format!(
                "toolhead {what}: {msg}"
            )))
        };
        let within = |v: &[f64]| v.iter().all(|v| v.is_finite() && v.abs() <= 500.0);
        let sizes = |v: &[f64]| v.iter().all(|v| v.is_finite() && *v > 0.0 && *v <= 500.0);
        match *self {
            ClearanceSolid::Box {
                center_xy_mm,
                half_xy_mm,
                ..
            } => {
                if !within(&center_xy_mm) || !sizes(&half_xy_mm) {
                    return bad("box centre must be finite and half extents in (0, 500] mm".into());
                }
            }
            ClearanceSolid::Cylinder {
                center_xy_mm,
                radius_mm,
                ..
            } => {
                if !within(&center_xy_mm) || !sizes(&[radius_mm]) {
                    return bad("cylinder centre must be finite and radius in (0, 500] mm".into());
                }
            }
            ClearanceSolid::OrientedBox {
                center_mm,
                half_mm,
                yaw_deg,
                pitch_deg,
                roll_deg,
            } => {
                if !within(&center_mm)
                    || !sizes(&half_mm)
                    || ![yaw_deg, pitch_deg, roll_deg]
                        .iter()
                        .all(|a| a.is_finite() && a.abs() <= 360.0)
                {
                    return bad(
                        "oriented box needs a finite centre, half extents in (0, 500] mm and angles within ±360 deg"
                            .into(),
                    );
                }
            }
        }
        let (z0, z1) = self.z_range();
        if !z0.is_finite() || !z1.is_finite() || z0 <= 0.0 || z1 <= z0 || z1 > 500.0 {
            return bad(format!(
                "z range must satisfy 0 < z0 < z1 <= 500 mm, got {z0}..{z1}"
            ));
        }
        Ok(())
    }
}

/// The X-gantry beam (or rods) the carriage rides on. Whether the gantry or the bed moves in
/// Y, the beam keeps a fixed Y and Z offset from the nozzle as seen from the part, and it spans
/// the machine in X wherever the carriage is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GantryBeam {
    /// Extent along X in bed coordinates.
    pub x_span_mm: [f64; 2],
    /// Extent along Y, relative to the nozzle.
    pub y_offset_mm: [f64; 2],
    /// Extent along Z, above the nozzle tip.
    pub z_offset_mm: [f64; 2],
}

impl GantryBeam {
    /// A beam overhanging a bed `bed_width_mm` wide by 30 mm at either end.
    pub fn spanning(bed_width_mm: f64, y_offset_mm: [f64; 2], z_offset_mm: [f64; 2]) -> Self {
        Self {
            x_span_mm: [-30.0, bed_width_mm + 30.0],
            y_offset_mm,
            z_offset_mm,
        }
    }

    fn validate(&self) -> Result<()> {
        for (name, span, lo, hi) in [
            ("x_span_mm", self.x_span_mm, -5000.0, 5000.0),
            ("y_offset_mm", self.y_offset_mm, -500.0, 500.0),
            ("z_offset_mm", self.z_offset_mm, 0.0, 500.0),
        ] {
            if !span.iter().all(|v| v.is_finite() && *v >= lo && *v <= hi)
                || span[1] <= span[0]
                || (lo == 0.0 && span[0] <= 0.0)
            {
                return Err(SlicerError::InvalidConfig(format!(
                    "toolhead gantry: {name} must be an increasing range within {lo}..{hi} mm (above the tip in Z), got {span:?}"
                )));
            }
        }
        Ok(())
    }
}

/// Which rigid body of the toolhead a clearance result refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvelopePart {
    Nozzle,
    HeaterBlock,
    Shroud,
    /// One of `extra_solids`.
    Extra,
    Gantry,
}

/// Analytical 3D print-head clearance envelope centred on the nozzle tip `(0, 0, 0)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolheadEnvelope {
    pub name: String,
    /// Radius of the flat annulus around the orifice (the ironing face).
    pub tip_flat_radius_mm: f64,
    /// Angle of the nozzle cone flank measured from the nozzle axis.
    pub cone_half_angle_deg: f64,
    /// Height of the cone; above it the nozzle continues as a straight shank of the cone's top
    /// radius until it meets the heater block.
    pub cone_height_mm: f64,
    pub heater_block: ClearanceSolid,
    pub shroud: ClearanceSolid,
    /// Further rigid bodies carried by the toolhead, in nozzle coordinates.
    #[serde(default)]
    pub extra_solids: Vec<ClearanceSolid>,
    /// The beam the carriage rides on; `None` for a machine whose gantry can never reach the
    /// part (a delta, say).
    #[serde(default)]
    pub gantry: Option<GantryBeam>,
    /// Height of the wetted tip zone that may touch the surface being printed while extruding
    /// (see module docs).
    pub ironing_allowance_mm: f64,
}

impl ToolheadEnvelope {
    /// Bambu Lab X1 / P1 toolhead: short stock hotend with the silicone sock close above the
    /// tip, a wide front housing carrying the part-cooling duct, and the two carbon X rods
    /// behind it.
    pub fn bambu_x1() -> Self {
        Self {
            name: "BambuX1".into(),
            tip_flat_radius_mm: 0.5,
            cone_half_angle_deg: 45.0,
            cone_height_mm: 2.0,
            heater_block: ClearanceSolid::Box {
                center_xy_mm: [0.0, 2.0],
                half_xy_mm: [6.5, 9.0],
                z0_mm: 2.6,
                z1_mm: 14.0,
            },
            shroud: ClearanceSolid::Box {
                center_xy_mm: [0.0, 4.0],
                half_xy_mm: [22.0, 16.0],
                z0_mm: 3.2,
                z1_mm: 40.0,
            },
            extra_solids: Vec::new(),
            gantry: Some(GantryBeam::spanning(256.0, [8.0, 34.0], [32.0, 58.0])),
            ironing_allowance_mm: 0.12,
        }
    }

    /// Bambu Lab X2D dual-nozzle switching toolhead: quick-swap 0.4 mm nozzle (0.3 mm flat
    /// tip, 35-degree cone to 2.48 mm), silicone sock above Z = 4 mm, parked idle second
    /// hotend modelled symmetrically at X = +/-20.5 mm with its tip at Z = 4 mm, twin cooling
    /// ducts and risers, hotend fan, front housing and carriage, and X gantry rod at Z = 32.8 mm.
    ///
    /// Every rigid body is the union of this preset's original boxes and PancakeSlicer's
    /// `bambu-x2d` head envelope (`resources/nonplanar/heads/bambu-x2d.json`, from BambuStudio's
    /// X2D clearances and toolhead photos, uncalibrated), grown by that file's 0.3 mm axial and
    /// lateral margin. The nozzle itself is not grown: its cone already contains Pancake's.
    /// Neither model is measured on the printer (`slicer-toolhead-presets-approximate`), so
    /// where they differ the larger wins.
    pub fn bambu_x2d() -> Self {
        const M: f64 = 0.3;
        // Axis-aligned box from its min/max corners, grown by the margin on every side.
        let grown = |lo: [f64; 3], hi: [f64; 3]| ClearanceSolid::Box {
            center_xy_mm: [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])],
            half_xy_mm: [0.5 * (hi[0] - lo[0]) + M, 0.5 * (hi[1] - lo[1]) + M],
            z0_mm: lo[2] - M,
            z1_mm: hi[2] + M,
        };
        let mut extra_solids = Vec::new();
        for side in [1.0f64, -1.0] {
            let x = |a: f64, b: f64| (side * a).min(side * b);
            let xx = |a: f64, b: f64| (side * a).max(side * b);
            extra_solids.extend([
                // Parked idle hotend: nozzle (tip at Z = 4, shank radius 2 to Z = 8) and sock.
                ClearanceSolid::Cylinder {
                    center_xy_mm: [side * 20.5, 0.0],
                    radius_mm: 2.0 + M,
                    z0_mm: 4.0 - M,
                    z1_mm: 8.0 + M,
                },
                grown([x(11.5, 29.5), -7.0, 8.0], [xx(11.5, 29.5), 7.0, 28.0]),
                // Cooling duct outlets, outer ducts and the risers above them.
                grown([x(8.0, 11.5), -13.0, 5.0], [xx(8.0, 11.5), 5.0, 10.0]),
                grown([x(29.5, 40.0), -15.0, 5.0], [xx(29.5, 40.0), 8.0, 18.0]),
                grown([x(8.0, 45.0), -20.0, 14.0], [xx(8.0, 45.0), 12.0, 30.0]),
            ]);
        }
        // Hotend fan behind the sock.
        extra_solids.push(grown([-25.0, -8.0, 15.0], [25.0, 8.0, 40.0]));
        Self {
            name: "BambuX2D".into(),
            tip_flat_radius_mm: 0.30,
            cone_half_angle_deg: 35.0,
            cone_height_mm: 2.48,
            // Silicone sock (Pancake: a 9 x 9 mm collar from Z = 4 to 6 under an 18 x 14 mm
            // body to Z = 24; the full body width from Z = 4 contains both).
            heater_block: grown([-9.0, -7.0, 4.0], [9.0, 7.0, 24.0]),
            // Front housing, part-cooling fan and carriage (Pancake: carriage to Z = 100).
            shroud: grown([-46.0, -25.0, 18.0], [46.0, 33.0, 100.0]),
            extra_solids,
            gantry: Some(GantryBeam::spanning(
                256.0,
                [-33.0 - M, 33.0 + M],
                [32.8 - M, 120.0 + M],
            )),
            ironing_allowance_mm: 0.12,
        }
    }

    /// Voron Stealthburner with a V6-style nozzle: 5 mm of exposed nozzle below the heater
    /// block, twin cooling ducts either side of it, and the X extrusion behind the carriage.
    pub fn voron_stealthburner() -> Self {
        Self {
            name: "VoronStealthBurner".into(),
            tip_flat_radius_mm: 0.5,
            cone_half_angle_deg: 48.0,
            cone_height_mm: 2.0,
            heater_block: ClearanceSolid::Box {
                center_xy_mm: [0.0, 0.0],
                half_xy_mm: [9.0, 10.0],
                z0_mm: 5.0,
                z1_mm: 17.0,
            },
            shroud: ClearanceSolid::Box {
                center_xy_mm: [0.0, 2.0],
                half_xy_mm: [26.0, 19.0],
                z0_mm: 3.0,
                z1_mm: 45.0,
            },
            extra_solids: Vec::new(),
            gantry: Some(GantryBeam::spanning(300.0, [14.0, 36.0], [30.0, 52.0])),
            ironing_allowance_mm: 0.12,
        }
    }

    /// Prusa Nextruder (MK4 / Core One): long Prusa nozzle, round heater sleeve, a fan shroud
    /// wrapped around the front, and the X rods behind.
    pub fn prusa_nextruder() -> Self {
        Self {
            name: "PrusaNextruder".into(),
            tip_flat_radius_mm: 0.45,
            cone_half_angle_deg: 40.0,
            cone_height_mm: 2.5,
            heater_block: ClearanceSolid::Cylinder {
                center_xy_mm: [0.0, 0.0],
                radius_mm: 8.0,
                z0_mm: 6.0,
                z1_mm: 20.0,
            },
            shroud: ClearanceSolid::Box {
                center_xy_mm: [0.0, -3.0],
                half_xy_mm: [20.0, 17.0],
                z0_mm: 3.5,
                z1_mm: 45.0,
            },
            extra_solids: Vec::new(),
            gantry: Some(GantryBeam::spanning(250.0, [12.0, 40.0], [36.0, 76.0])),
            ironing_allowance_mm: 0.12,
        }
    }

    /// Prusa MINI / MINI+: V6-style nozzle under a compact block, a small shroud with side fans,
    /// and the SuperPINDA probe, whose tip hangs about 1 mm above the nozzle tip 29 mm to its left
    /// (`NOZZLE_TO_PROBE_OFFSET` in Prusa's firmware). The probe reaches lowest, so it limits a
    /// non-planar pass first. The bodies fill PrusaSlicer's 35 mm clearance radius, and the X rods
    /// start at its 20 mm clearance height.
    pub fn prusa_mini() -> Self {
        Self {
            name: "PrusaMini".into(),
            tip_flat_radius_mm: 0.5,
            cone_half_angle_deg: 45.0,
            cone_height_mm: 2.0,
            heater_block: ClearanceSolid::Box {
                center_xy_mm: [0.0, 0.0],
                half_xy_mm: [12.0, 12.0],
                z0_mm: 3.0,
                z1_mm: 18.0,
            },
            shroud: ClearanceSolid::Box {
                center_xy_mm: [-5.0, 0.0],
                half_xy_mm: [30.0, 25.0],
                z0_mm: 3.5,
                z1_mm: 60.0,
            },
            extra_solids: vec![ClearanceSolid::Cylinder {
                center_xy_mm: [-29.0, -3.0],
                radius_mm: 5.0,
                z0_mm: 0.7,
                z1_mm: 45.0,
            }],
            gantry: Some(GantryBeam::spanning(180.0, [-35.0, 35.0], [20.0, 70.0])),
            ironing_allowance_mm: 0.12,
        }
    }

    /// Radius of the nozzle where the cone ends and the straight shank begins.
    pub fn cone_top_radius_mm(&self) -> f64 {
        self.tip_flat_radius_mm + self.cone_height_mm * self.cone_half_angle_deg.to_radians().tan()
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |msg: String| Err(SlicerError::InvalidConfig(format!("toolhead: {msg}")));
        if !self.tip_flat_radius_mm.is_finite()
            || self.tip_flat_radius_mm < 0.0
            || self.tip_flat_radius_mm > 10.0
        {
            return bad(format!(
                "tip_flat_radius_mm must be finite and in [0, 10] mm, got {}",
                self.tip_flat_radius_mm
            ));
        }
        if !self.cone_half_angle_deg.is_finite()
            || self.cone_half_angle_deg < 1.0
            || self.cone_half_angle_deg > 85.0
        {
            return bad(format!(
                "cone_half_angle_deg must be finite and in [1, 85] deg, got {}",
                self.cone_half_angle_deg
            ));
        }
        if !self.cone_height_mm.is_finite()
            || self.cone_height_mm <= 0.0
            || self.cone_height_mm > 50.0
        {
            return bad(format!(
                "cone_height_mm must be finite and in (0, 50] mm, got {}",
                self.cone_height_mm
            ));
        }
        if !self.ironing_allowance_mm.is_finite()
            || self.ironing_allowance_mm <= 0.0
            || self.ironing_allowance_mm >= self.cone_height_mm
        {
            return bad(format!(
                "ironing_allowance_mm must be finite and in (0, cone_height_mm), got {}",
                self.ironing_allowance_mm
            ));
        }
        self.heater_block.validate("heater_block")?;
        self.shroud.validate("shroud")?;
        if self.extra_solids.len() > 64 {
            return bad("at most 64 extra_solids".into());
        }
        for solid in &self.extra_solids {
            solid.validate("extra_solids")?;
        }
        let mut lowest = self
            .extra_solids
            .iter()
            .chain([&self.heater_block, &self.shroud])
            .map(|s| s.z_range().0)
            .fold(f64::INFINITY, f64::min);
        if let Some(gantry) = &self.gantry {
            gantry.validate()?;
            lowest = lowest.min(gantry.z_offset_mm[0]);
        }
        if lowest < self.ironing_allowance_mm {
            return bad("every body but the nozzle must sit above the ironing allowance".into());
        }
        Ok(())
    }

    /// Steepest surface slope the nozzle can follow before its cone flank, above the ironing
    /// allowance, reaches the surface it is printing on.
    ///
    /// For a surface through the tip rising at `θ`, the flank at height `z` sits at radius
    /// `r_flat + z·tan(α)` while the surface there is `r·tan(θ)` high, so the flank clears when
    /// `tan(θ) < z / (r_flat + z·tan(α))`. That ratio grows with `z`, so the lowest crash point
    /// (`z = ironing_allowance`) decides. A needle tip (`r_flat = 0`) recovers the classic limit
    /// `θ_max = 90° − α`.
    pub fn max_safe_tilt_deg(&self) -> f64 {
        let a = self.ironing_allowance_mm;
        let reach = self.tip_flat_radius_mm + a * self.cone_half_angle_deg.to_radians().tan();
        if !(reach > 0.0) || !(a > 0.0) {
            return 0.0;
        }
        (a / reach).atan().to_degrees()
    }

    /// Exact signed distance (mm) from a point in nozzle coordinates to everything the carriage
    /// carries (negative inside), wetted tip included. The gantry beam is left out: it has no
    /// fixed place in nozzle coordinates.
    pub fn sdf(&self, p_local: [f64; 3]) -> f64 {
        let mut d = self.nozzle_sdf(p_local);
        for b in self.bodies(false) {
            if b.part != EnvelopePart::Gantry && b.part != EnvelopePart::Nozzle {
                d = d.min(b.sdf(p_local));
            }
        }
        d
    }

    /// Exact signed distance to the joined revolved nozzle body (cone + shank as one solid, with
    /// no internal cap seam where the cone meets the shank).
    fn nozzle_sdf(&self, p_local: [f64; 3]) -> f64 {
        let rho = p_local[0].hypot(p_local[1]);
        let z = p_local[2];
        let r0 = self.tip_flat_radius_mm;
        let r1 = self.cone_top_radius_mm();
        let h = self.cone_height_mm;
        let top_z = self.heater_block.z_range().0.max(h);

        let inside =
            z >= 0.0 && z <= top_z && rho <= if z <= h { r0 + (r1 - r0) * (z / h) } else { r1 };

        let seg_dist = |a: [f64; 2], b: [f64; 2]| -> f64 {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l2 = dx * dx + dy * dy;
            let t = if l2 > 1e-18 {
                (((rho - a[0]) * dx + (z - a[1]) * dy) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (rho - (a[0] + t * dx)).hypot(z - (a[1] + t * dy))
        };

        let mut d = seg_dist([0.0, 0.0], [r0, 0.0])
            .min(seg_dist([r0, 0.0], [r1, h]))
            .min(seg_dist([r1, top_z], [0.0, top_z]));
        if top_z > h {
            d = d.min(seg_dist([r1, h], [r1, top_z]));
        }
        if inside { -d } else { d }
    }

    /// Every rigid body of the envelope. When `split_wetted` is true, the nozzle cone is cut at
    /// the ironing allowance so the piece below it can be classified as the wetted tip; when
    /// false, the cone stays whole so the public SDF has no internal cap seam.
    pub(super) fn bodies(&self, split_wetted: bool) -> Vec<Body> {
        let tan_a = self.cone_half_angle_deg.to_radians().tan();
        let r_top = self.cone_top_radius_mm();
        let a = self.ironing_allowance_mm.clamp(0.0, self.cone_height_mm);
        let r_a = self.tip_flat_radius_mm + a * tan_a;
        let round = |z0: f64, z1: f64, r0: f64, r1: f64| Prim::Round {
            cx: 0.0,
            cy: 0.0,
            z0,
            z1,
            r0,
            r1,
        };
        let mut out = Vec::with_capacity(6 + self.extra_solids.len());
        if split_wetted {
            out.push(Body {
                wetted: true,
                ..Body::carried(
                    EnvelopePart::Nozzle,
                    round(0.0, a, self.tip_flat_radius_mm, r_a),
                )
            });
            if a < self.cone_height_mm {
                out.push(Body::carried(
                    EnvelopePart::Nozzle,
                    round(a, self.cone_height_mm, r_a, r_top),
                ));
            }
        } else {
            out.push(Body::carried(
                EnvelopePart::Nozzle,
                round(0.0, self.cone_height_mm, self.tip_flat_radius_mm, r_top),
            ));
        }
        let shank_top = self.heater_block.z_range().0;
        if shank_top > self.cone_height_mm {
            out.push(Body::carried(
                EnvelopePart::Nozzle,
                round(self.cone_height_mm, shank_top, r_top, r_top),
            ));
        }
        out.push(Body::from_solid(
            EnvelopePart::HeaterBlock,
            &self.heater_block,
        ));
        out.push(Body::from_solid(EnvelopePart::Shroud, &self.shroud));
        for solid in &self.extra_solids {
            out.push(Body::from_solid(EnvelopePart::Extra, solid));
        }
        if let Some(g) = &self.gantry {
            out.push(Body {
                follows: [false, true, true],
                ..Body::carried(
                    EnvelopePart::Gantry,
                    Prim::Block {
                        lo: [g.x_span_mm[0], g.y_offset_mm[0], g.z_offset_mm[0]],
                        hi: [g.x_span_mm[1], g.y_offset_mm[1], g.z_offset_mm[1]],
                    },
                )
            });
        }
        out
    }
}

/// Schema tag of PancakeSlicer's toolhead envelope files (`resources/nonplanar/heads/*.json`).
pub const NONPLANAR_HEAD_SCHEMA: &str = "orca.head_envelope.v1";
