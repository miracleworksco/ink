//! Envelope bodies as rigid primitives in their own frames, with exact SDFs and swept bounds.

use super::envelope::{ClearanceSolid, EnvelopePart, rotation};

/// A rigid primitive in its own frame, placed in nozzle coordinates.
#[derive(Clone, Copy, Debug)]
pub(super) struct Body {
    pub(super) part: EnvelopePart,
    pub(super) prim: Prim,
    /// Rotation from the primitive's axes to nozzle axes; `None` when they coincide.
    pub(super) rot: Option<[[f64; 3]; 3]>,
    /// The primitive's origin in nozzle coordinates.
    pub(super) origin: [f64; 3],
    /// Per axis: true when the body is carried with the nozzle, false when the primitive is
    /// given in bed coordinates along that axis.
    pub(super) follows: [bool; 3],
    /// The wetted tip of the nozzle.
    pub(super) wetted: bool,
}

impl Body {
    pub(super) fn carried(part: EnvelopePart, prim: Prim) -> Self {
        Self {
            part,
            prim,
            rot: None,
            origin: [0.0; 3],
            follows: [true; 3],
            wetted: false,
        }
    }

    pub(super) fn from_solid(part: EnvelopePart, solid: &ClearanceSolid) -> Self {
        match *solid {
            ClearanceSolid::Box {
                center_xy_mm: c,
                half_xy_mm: h,
                z0_mm,
                z1_mm,
            } => Self::carried(
                part,
                Prim::Block {
                    lo: [c[0] - h[0], c[1] - h[1], z0_mm],
                    hi: [c[0] + h[0], c[1] + h[1], z1_mm],
                },
            ),
            ClearanceSolid::Cylinder {
                center_xy_mm: c,
                radius_mm,
                z0_mm,
                z1_mm,
            } => Self::carried(
                part,
                Prim::Round {
                    cx: c[0],
                    cy: c[1],
                    z0: z0_mm,
                    z1: z1_mm,
                    r0: radius_mm,
                    r1: radius_mm,
                },
            ),
            ClearanceSolid::OrientedBox {
                center_mm,
                half_mm: h,
                yaw_deg,
                pitch_deg,
                roll_deg,
            } => Self {
                rot: Some(rotation(yaw_deg, pitch_deg, roll_deg)),
                origin: center_mm,
                ..Self::carried(
                    part,
                    Prim::Block {
                        lo: [-h[0], -h[1], -h[2]],
                        hi: h,
                    },
                )
            },
        }
    }

    /// A point of the primitive's frame in nozzle coordinates.
    pub(super) fn in_nozzle(&self, u: [f64; 3]) -> [f64; 3] {
        let o = self.origin;
        match self.rot {
            None => [u[0] + o[0], u[1] + o[1], u[2] + o[2]],
            Some(r) => {
                std::array::from_fn(|a| r[a][0] * u[0] + r[a][1] * u[1] + r[a][2] * u[2] + o[a])
            }
        }
    }

    /// A direction in nozzle coordinates seen from the primitive's frame.
    pub(super) fn in_frame(&self, g: [f64; 3]) -> [f64; 3] {
        match self.rot {
            None => g,
            Some(r) => std::array::from_fn(|k| r[0][k] * g[0] + r[1][k] * g[1] + r[2][k] * g[2]),
        }
    }

    /// Centre and half extents of the nozzle-axis box enclosing the frame cell `[lo, hi]`.
    pub(super) fn enclose(&self, lo: [f64; 3], hi: [f64; 3]) -> ([f64; 3], [f64; 3]) {
        let c = [
            0.5 * (lo[0] + hi[0]),
            0.5 * (lo[1] + hi[1]),
            0.5 * (lo[2] + hi[2]),
        ];
        let h = [
            0.5 * (hi[0] - lo[0]),
            0.5 * (hi[1] - lo[1]),
            0.5 * (hi[2] - lo[2]),
        ];
        match self.rot {
            None => (self.in_nozzle(c), h),
            Some(r) => (
                self.in_nozzle(c),
                std::array::from_fn(|a| {
                    r[a][0].abs() * h[0] + r[a][1].abs() * h[1] + r[a][2].abs() * h[2]
                }),
            ),
        }
    }

    /// Exact signed distance from a point in nozzle coordinates.
    pub(super) fn sdf(&self, p: [f64; 3]) -> f64 {
        let o = self.origin;
        self.prim
            .sdf(self.in_frame([p[0] - o[0], p[1] - o[1], p[2] - o[2]]))
    }
}

/// Internal rigid primitive in its body's frame.
#[derive(Clone, Copy, Debug)]
pub(super) enum Prim {
    /// Solid of revolution about the vertical line through `(cx, cy)` whose radius runs
    /// linearly from `r0` at `z0` to `r1` at `z1` (a cylinder when `r0 == r1`).
    Round {
        cx: f64,
        cy: f64,
        z0: f64,
        z1: f64,
        r0: f64,
        r1: f64,
    },
    Block {
        lo: [f64; 3],
        hi: [f64; 3],
    },
}

impl Prim {
    pub(super) fn aabb(&self) -> ([f64; 3], [f64; 3]) {
        match *self {
            Prim::Block { lo, hi } => (lo, hi),
            Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } => {
                let r = r0.max(r1);
                ([cx - r, cy - r, z0], [cx + r, cy + r, z1])
            }
        }
    }

    pub(super) fn radius_at(z0: f64, z1: f64, r0: f64, r1: f64, z: f64) -> f64 {
        if z1 - z0 <= 1e-12 {
            return r0.max(r1);
        }
        let t = ((z - z0) / (z1 - z0)).clamp(0.0, 1.0);
        r0 + t * (r1 - r0)
    }

    /// True when the axis-aligned cell `[lo, hi]` shares at least one point with the primitive.
    pub(super) fn overlaps(&self, lo: [f64; 3], hi: [f64; 3]) -> bool {
        match *self {
            Prim::Block { lo: plo, hi: phi } => (0..3).all(|a| lo[a] <= phi[a] && hi[a] >= plo[a]),
            Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } => {
                if hi[2] < z0 || lo[2] > z1 {
                    return false;
                }
                // The widest radius the primitive reaches inside the cell's Z range decides.
                let r = Self::radius_at(z0, z1, r0, r1, lo[2])
                    .max(Self::radius_at(z0, z1, r0, r1, hi[2]));
                let dx = (lo[0] - cx).max(cx - hi[0]).max(0.0);
                let dy = (lo[1] - cy).max(cy - hi[1]).max(0.0);
                dx.hypot(dy) <= r
            }
        }
    }

    /// A point of the primitive inside (or, for round bodies, radially nearest to) the cell.
    pub(super) fn point_in(&self, lo: [f64; 3], hi: [f64; 3]) -> [f64; 3] {
        let c = [
            0.5 * (lo[0] + hi[0]),
            0.5 * (lo[1] + hi[1]),
            0.5 * (lo[2] + hi[2]),
        ];
        match *self {
            Prim::Block { lo: plo, hi: phi } => [
                c[0].clamp(plo[0], phi[0]),
                c[1].clamp(plo[1], phi[1]),
                c[2].clamp(plo[2], phi[2]),
            ],
            Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } => {
                let z = c[2].clamp(z0, z1);
                let r = Self::radius_at(z0, z1, r0, r1, z);
                let (dx, dy) = (c[0] - cx, c[1] - cy);
                let d = dx.hypot(dy);
                if d <= r || d < 1e-12 {
                    [c[0], c[1], z]
                } else {
                    [cx + dx * r / d, cy + dy * r / d, z]
                }
            }
        }
    }

    /// Exact signed distance to the primitive.
    fn sdf(&self, p: [f64; 3]) -> f64 {
        match *self {
            Prim::Block { lo, hi } => {
                let mut outside2 = 0.0;
                let mut inside = f64::NEG_INFINITY;
                for a in 0..3 {
                    let q = (lo[a] - p[a]).max(p[a] - hi[a]);
                    if q > 0.0 {
                        outside2 += q * q;
                    }
                    inside = inside.max(q);
                }
                if outside2 > 0.0 {
                    outside2.sqrt()
                } else {
                    inside
                }
            }
            Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } => {
                // Exact capped-cone distance in the (radius, height) half-plane.
                let h = 0.5 * (z1 - z0);
                let q = [(p[0] - cx).hypot(p[1] - cy), p[2] - 0.5 * (z0 + z1)];
                let k1 = [r1, h];
                let k2 = [r1 - r0, 2.0 * h];
                let cap_r = if q[1] < 0.0 { r0 } else { r1 };
                let ca = [q[0] - q[0].min(cap_r), q[1].abs() - h];
                let k2_len2 = k2[0] * k2[0] + k2[1] * k2[1];
                let t = if k2_len2 > 1e-24 {
                    (((k1[0] - q[0]) * k2[0] + (k1[1] - q[1]) * k2[1]) / k2_len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cb = [q[0] - k1[0] + k2[0] * t, q[1] - k1[1] + k2[1] * t];
                let sign = if cb[0] < 0.0 && ca[1] < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                let d2 = (ca[0] * ca[0] + ca[1] * ca[1]).min(cb[0] * cb[0] + cb[1] * cb[1]);
                sign * d2.sqrt()
            }
        }
    }
}
