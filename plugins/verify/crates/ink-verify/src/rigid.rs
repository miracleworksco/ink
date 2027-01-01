//! Double-precision SE(3) rigid transforms with outward-rounded interval & AABB maps.

use crate::types::Aabb;
use ink_core::V3;
use ink_core::interval::{self, I, add_o, mul_o, sub_o};
use serde::{Deserialize, Serialize};

/// Proper rigid body transform `p_world = R * p_local + t` (`R ∈ SO(3)`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RigidTransform {
    pub r: [[f64; 3]; 3],
    pub t: V3,
}

impl Default for RigidTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl RigidTransform {
    pub const IDENTITY: Self = Self { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0, 0.0, 0.0] };

    #[inline]
    pub const fn from_rt(r: [[f64; 3]; 3], t: V3) -> Self {
        Self { r, t }
    }

    #[inline]
    pub const fn from_translation(t: V3) -> Self {
        Self { r: Self::IDENTITY.r, t }
    }

    /// Rodrigues rotation about unit (or non-zero) `axis` by `angle_rad` around `pivot`.
    pub fn from_axis_angle_about(axis: V3, angle_rad: f64, pivot: V3) -> Self {
        let norm = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
        if !(norm > 0.0 && angle_rad.is_finite()) {
            return Self::IDENTITY;
        }
        let [ux, uy, uz] = [axis[0] / norm, axis[1] / norm, axis[2] / norm];
        let (s, c) = angle_rad.sin_cos();
        let omc = 1.0 - c;
        let r = [
            [c + ux * ux * omc, ux * uy * omc - uz * s, ux * uz * omc + uy * s],
            [uy * ux * omc + uz * s, c + uy * uy * omc, uy * uz * omc - ux * s],
            [uz * ux * omc - uy * s, uz * uy * omc + ux * s, c + uz * uz * omc],
        ];
        // p' = R (p - pivot) + pivot = R p + (pivot - R pivot)
        let rp = [
            r[0][0] * pivot[0] + r[0][1] * pivot[1] + r[0][2] * pivot[2],
            r[1][0] * pivot[0] + r[1][1] * pivot[1] + r[1][2] * pivot[2],
            r[2][0] * pivot[0] + r[2][1] * pivot[1] + r[2][2] * pivot[2],
        ];
        Self { r, t: [pivot[0] - rp[0], pivot[1] - rp[1], pivot[2] - rp[2]] }
    }

    #[inline]
    pub fn apply_point(&self, p: V3) -> V3 {
        [
            self.r[0][0] * p[0] + self.r[0][1] * p[1] + self.r[0][2] * p[2] + self.t[0],
            self.r[1][0] * p[0] + self.r[1][1] * p[1] + self.r[1][2] * p[2] + self.t[1],
            self.r[2][0] * p[0] + self.r[2][1] * p[1] + self.r[2][2] * p[2] + self.t[2],
        ]
    }

    #[inline]
    pub fn inv_apply_point(&self, p: V3) -> V3 {
        let d = [p[0] - self.t[0], p[1] - self.t[1], p[2] - self.t[2]];
        [
            self.r[0][0] * d[0] + self.r[1][0] * d[1] + self.r[2][0] * d[2],
            self.r[0][1] * d[0] + self.r[1][1] * d[1] + self.r[2][1] * d[2],
            self.r[0][2] * d[0] + self.r[1][2] * d[1] + self.r[2][2] * d[2],
        ]
    }

    #[inline]
    pub fn apply_vec(&self, v: V3) -> V3 {
        [
            self.r[0][0] * v[0] + self.r[0][1] * v[1] + self.r[0][2] * v[2],
            self.r[1][0] * v[0] + self.r[1][1] * v[1] + self.r[1][2] * v[2],
            self.r[2][0] * v[0] + self.r[2][1] * v[1] + self.r[2][2] * v[2],
        ]
    }

    #[inline]
    pub fn inv_apply_vec(&self, v: V3) -> V3 {
        [
            self.r[0][0] * v[0] + self.r[1][0] * v[1] + self.r[2][0] * v[2],
            self.r[0][1] * v[0] + self.r[1][1] * v[1] + self.r[2][1] * v[2],
            self.r[0][2] * v[0] + self.r[1][2] * v[1] + self.r[2][2] * v[2],
        ]
    }

    /// Compose `self * other` (`p -> self.apply(other.apply(p))`).
    pub fn compose(&self, other: &Self) -> Self {
        let mut r = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = self.r[i][0] * other.r[0][j] + self.r[i][1] * other.r[1][j] + self.r[i][2] * other.r[2][j];
            }
        }
        let t = self.apply_point(other.t);
        Self { r, t }
    }

    /// Exact rigid inverse (`R^T, -R^T t`).
    pub fn inverse(&self) -> Self {
        let rt = [[self.r[0][0], self.r[1][0], self.r[2][0]], [self.r[0][1], self.r[1][1], self.r[2][1]], [self.r[0][2], self.r[1][2], self.r[2][2]]];
        let nt = [
            -(rt[0][0] * self.t[0] + rt[0][1] * self.t[1] + rt[0][2] * self.t[2]),
            -(rt[1][0] * self.t[0] + rt[1][1] * self.t[1] + rt[1][2] * self.t[2]),
            -(rt[2][0] * self.t[0] + rt[2][1] * self.t[1] + rt[2][2] * self.t[2]),
        ];
        Self { r: rt, t: nt }
    }

    /// Outward-rounded world AABB of a local AABB.
    pub fn apply_aabb(&self, local: &Aabb) -> Aabb {
        let bx = local.to_intervals();
        let mut lo = [0.0; 3];
        let mut hi = [0.0; 3];
        for i in 0..3 {
            let mut acc = I::point(self.t[i]);
            for k in 0..3 {
                acc = add_o(acc, mul_o(I::point(self.r[i][k]), bx[k]));
            }
            lo[i] = acc.lo;
            hi[i] = acc.hi;
        }
        Aabb { lo, hi }
    }

    /// Outward-rounded local interval box enclosing `R^T (world_box - t)`.
    pub fn inv_apply_box(&self, world: &[I; 3]) -> [I; 3] {
        let d = [sub_o(world[0], I::point(self.t[0])), sub_o(world[1], I::point(self.t[1])), sub_o(world[2], I::point(self.t[2]))];
        std::array::from_fn(|j| {
            let mut acc = I::point(0.0);
            for i in 0..3 {
                acc = add_o(acc, mul_o(I::point(self.r[i][j]), d[i]));
            }
            acc
        })
    }

    pub const fn to_kernel(&self) -> ink_kernel::rigid::Rigid {
        ink_kernel::rigid::Rigid { r: self.r, t: self.t }
    }

    /// True iff every rotation and translation entry is finite.
    pub fn is_finite(&self) -> bool {
        self.r.iter().flatten().chain(&self.t).all(|v| v.is_finite())
    }

    /// Determinant of the 3x3 rotation matrix.
    pub(crate) fn det(&self) -> f64 {
        let r = &self.r;
        r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0]) + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
    }

    /// Outward-rounded Frobenius orthogonality residual `||R^T R - I||_inf`.
    pub fn orthogonality_error(&self) -> f64 {
        let mut err = 0.0_f64;
        for i in 0..3 {
            for j in 0..3 {
                let dot = self.r[0][i] * self.r[0][j] + self.r[1][i] * self.r[1][j] + self.r[2][i] * self.r[2][j];
                let target = if i == j { 1.0 } else { 0.0 };
                err = err.max((dot - target).abs());
            }
        }
        err
    }

    /// The 12 entries on a 1e-9 grid, to bucket poses that repeat (congruent pairs); `None` for
    /// entries that are not finite or too large to bucket.
    pub fn quantized(&self) -> Option<[i64; 12]> {
        let mut out = [0i64; 12];
        for (o, &v) in out.iter_mut().zip(self.r.iter().flatten().chain(&self.t)) {
            if !v.is_finite() || v.abs() >= 1e9 {
                return None;
            }
            *o = (if v.abs() < 1e-13 { 0.0 } else { v } * 1e9).round() as i64;
        }
        Some(out)
    }
}

/// Conservative interval enclosure of a rigid transform over a parameter interval (e.g. helical sweep).
#[derive(Clone, Copy, Debug)]
pub struct IntervalRigid {
    pub r: [[I; 3]; 3],
    pub t: [I; 3],
}

impl IntervalRigid {
    pub const IDENTITY: Self = Self {
        r: [
            [I { lo: 1.0, hi: 1.0 }, I { lo: 0.0, hi: 0.0 }, I { lo: 0.0, hi: 0.0 }],
            [I { lo: 0.0, hi: 0.0 }, I { lo: 1.0, hi: 1.0 }, I { lo: 0.0, hi: 0.0 }],
            [I { lo: 0.0, hi: 0.0 }, I { lo: 0.0, hi: 0.0 }, I { lo: 1.0, hi: 1.0 }],
        ],
        t: [I { lo: 0.0, hi: 0.0 }, I { lo: 0.0, hi: 0.0 }, I { lo: 0.0, hi: 0.0 }],
    };

    /// Exact point enclosure of a `RigidTransform`.
    pub fn from_rigid(base: &RigidTransform) -> Self {
        Self { r: std::array::from_fn(|i| std::array::from_fn(|j| I::point(base.r[i][j]))), t: std::array::from_fn(|i| I::point(base.t[i])) }
    }

    /// True iff every rotation and translation bound is finite.
    pub fn is_finite(&self) -> bool {
        self.r.iter().flatten().chain(self.t.iter()).all(|v| v.lo.is_finite() && v.hi.is_finite())
    }

    /// Approximate midpoint rigid transform (for heuristic witness searches only; never proofs).
    pub fn mid_rigid(&self) -> RigidTransform {
        RigidTransform::from_rt(std::array::from_fn(|i| std::array::from_fn(|j| self.r[i][j].mid())), std::array::from_fn(|i| self.t[i].mid()))
    }

    /// Outward-rounded map from `from`'s frame to `to`'s (`to^-1 * from`), with the translations
    /// subtracted before anything is rotated, so two poses far from the origin and close to
    /// each other keep their offset exactly instead of cancelling it away.
    pub fn relative(from: &RigidTransform, to: &RigidTransform) -> Self {
        let dt: [I; 3] = std::array::from_fn(|k| sub_o(I::point(from.t[k]), I::point(to.t[k])));
        let r = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).fold(I::point(0.0), |acc, k| add_o(acc, mul_o(I::point(to.r[k][i]), I::point(from.r[k][j]))))));
        let t = std::array::from_fn(|i| (0..3).fold(I::point(0.0), |acc, k| add_o(acc, mul_o(I::point(to.r[k][i]), dt[k]))));
        Self { r, t }
    }

    /// Outward-rounded composition `self * other` (`p -> self.apply(other.apply(p))`).
    pub fn compose(&self, other: &Self) -> Self {
        let r = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let mut acc = I::point(0.0);
                for k in 0..3 {
                    acc = add_o(acc, mul_o(self.r[i][k], other.r[k][j]));
                }
                acc
            })
        });
        let t = std::array::from_fn(|i| {
            let mut acc = self.t[i];
            for k in 0..3 {
                acc = add_o(acc, mul_o(self.r[i][k], other.t[k]));
            }
            acc
        });
        Self { r, t }
    }

    /// Exact interval enclosure of pure translation along interval direction `dir` over
    /// `s ∈ [s_lo, s_hi]`, composed on the left of an interval `base` pose.
    pub fn linear_sweep_interval(base: &Self, dir: [I; 3], s_range: I) -> Self {
        let t = std::array::from_fn(|i| add_o(base.t[i], mul_o(s_range, dir[i])));
        Self { r: base.r, t }
    }

    /// Rodrigues rotation interval about `(axis_origin, unit_axis)` by `theta_rad`, composed on
    /// the left of `base`, with `origin_out` as the post-rotation anchor point.
    fn rotate_about(base: &Self, axis_origin: [I; 3], unit_axis: [I; 3], theta_rad: I, origin_out: [I; 3]) -> Self {
        let [iux, iuy, iuz] = unit_axis;
        let c = interval::un(ink_core::graph::UnOp::Cos, theta_rad);
        let s = interval::un(ink_core::graph::UnOp::Sin, theta_rad);
        let omc = sub_o(I::point(1.0), c);

        let r_rot = [
            [add_o(c, mul_o(mul_o(iux, iux), omc)), sub_o(mul_o(mul_o(iux, iuy), omc), mul_o(iuz, s)), add_o(mul_o(mul_o(iux, iuz), omc), mul_o(iuy, s))],
            [add_o(mul_o(mul_o(iuy, iux), omc), mul_o(iuz, s)), add_o(c, mul_o(mul_o(iuy, iuy), omc)), sub_o(mul_o(mul_o(iuy, iuz), omc), mul_o(iux, s))],
            [sub_o(mul_o(mul_o(iuz, iux), omc), mul_o(iuy, s)), add_o(mul_o(mul_o(iuz, iuy), omc), mul_o(iux, s)), add_o(c, mul_o(mul_o(iuz, iuz), omc))],
        ];

        let r = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).fold(I::point(0.0), |acc, k| add_o(acc, mul_o(r_rot[i][k], base.r[k][j])))));
        let dt = [sub_o(base.t[0], axis_origin[0]), sub_o(base.t[1], axis_origin[1]), sub_o(base.t[2], axis_origin[2])];
        let t = std::array::from_fn(|i| (0..3).fold(origin_out[i], |acc, k| add_o(acc, mul_o(r_rot[i][k], dt[k]))));
        Self { r, t }
    }

    /// Exact interval enclosure of a helical motion about `(axis_origin, unit_axis)` with
    /// lead `pitch_mm` over `s ∈ [s_lo, s_hi]`, composed on the left of an interval `base` pose.
    pub fn helical_sweep_interval(base: &Self, axis_origin: [I; 3], unit_axis: [I; 3], pitch_mm: f64, s_range: I) -> Self {
        // Divide by `pitch_mm` before multiplying by `TAU` so tiny pitches (e.g. 1e-309 mm)
        // with proportional travel do not overflow `TAU / pitch_mm`.
        let turns = interval::bin(ink_core::graph::BinOp::Div, s_range, I::point(pitch_mm)).0;
        let tau = I::new(std::f64::consts::TAU.next_down(), std::f64::consts::TAU.next_up());
        let theta = mul_o(turns, tau);
        let shifted = std::array::from_fn(|i| add_o(axis_origin[i], mul_o(s_range, unit_axis[i])));
        Self::rotate_about(base, axis_origin, unit_axis, theta, shifted)
    }

    /// Exact interval enclosure of pure rotation about `(axis_origin, unit_axis)` over angle
    /// interval `theta_rad` (radians), composed on the left of an interval `base` pose.
    pub fn rotation_sweep_interval(base: &Self, axis_origin: [I; 3], unit_axis: [I; 3], theta_rad: I) -> Self {
        Self::rotate_about(base, axis_origin, unit_axis, theta_rad, axis_origin)
    }

    /// Outward-rounded world AABB enclosing the swept local AABB over the interval.
    pub fn apply_aabb(&self, local: &Aabb) -> Aabb {
        let bx = local.to_intervals();
        let mut lo = [0.0; 3];
        let mut hi = [0.0; 3];
        for i in 0..3 {
            let mut acc = self.t[i];
            for k in 0..3 {
                acc = add_o(acc, mul_o(self.r[i][k], bx[k]));
            }
            lo[i] = acc.lo;
            hi[i] = acc.hi;
        }
        Aabb { lo, hi }
    }

    /// Outward-rounded local box enclosing `R^T (world_box - t)` over the interval.
    pub fn inv_apply_box(&self, world: &[I; 3]) -> [I; 3] {
        let d = [sub_o(world[0], self.t[0]), sub_o(world[1], self.t[1]), sub_o(world[2], self.t[2])];
        std::array::from_fn(|j| {
            let mut acc = I::point(0.0);
            for i in 0..3 {
                acc = add_o(acc, mul_o(self.r[i][j], d[i]));
            }
            acc
        })
    }
}
