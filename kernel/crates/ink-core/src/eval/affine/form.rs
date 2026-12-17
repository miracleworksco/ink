//! The outward-rounded first-order affine form `c + g · e + [-r, r]` and its linear operations.

use crate::interval::{I, add_up};

/// Conservative branchless upward-rounding factor for sums of <= 8 non-negative floats:
/// each round-to-nearest op loses at most 0.5 ulp, so 1 + 16 ulp strictly covers the
/// accumulated rounding error while `+ TINY` strictly covers subnormal underflow.
pub(super) const ROUND_UP: f64 = 1.0 + 32.0 * f64::EPSILON;
pub(super) const TINY: f64 = 64.0 * f64::MIN_POSITIVE;

#[derive(Clone, Copy, Debug)]
pub(super) struct A {
    pub(super) c: f64,
    pub(super) g: [f64; 3],
    /// Non-negative error radius; non-finite means no affine bound (fall back to plain `I`).
    pub(super) e: f64,
    /// Cached outward-rounded interval bound (`I::ENTIRE` iff `!ok()`).
    pub(super) b: I,
}

#[inline(always)]
pub(super) fn sub_up(a: f64, b: f64) -> f64 {
    add_up(a, -b)
}

#[inline(always)]
pub(super) fn div_up(a: f64, b: f64) -> f64 {
    if a == 0.0 { 0.0 } else { (a / b).next_up() }
}

impl A {
    pub(super) const ANY: A = A { c: 0.0, g: [0.0; 3], e: f64::INFINITY, b: I::ENTIRE };

    #[inline(always)]
    pub(super) fn ok(self) -> bool {
        debug_assert_eq!(self.e.is_finite(), self.b.is_finite());
        self.e.is_finite()
    }

    #[inline(always)]
    pub(super) fn finish(c: f64, g: [f64; 3], e: f64) -> A {
        if e >= 0.0 {
            let s = g[0].abs() + g[1].abs() + g[2].abs() + e;
            let r = if s == 0.0 { 0.0 } else { s * ROUND_UP + TINY };
            let lo = -add_up(-c, r);
            let hi = add_up(c, r);
            if lo.is_finite() && hi.is_finite() {
                return A { c, g, e, b: I::new(lo, hi) };
            }
        }
        A::ANY
    }

    #[inline(always)]
    pub(super) fn finish_or(c: f64, g: [f64; 3], e: f64, vi: I) -> A {
        let a = A::finish(c, g, e);
        if a.ok() { a } else { A::from_interval(vi) }
    }

    #[inline(always)]
    pub(super) fn checked_or(self, vi: I) -> A {
        if self.ok() { self } else { A::from_interval(vi) }
    }

    #[inline(always)]
    pub(super) fn constant(v: f64) -> A {
        if v.is_finite() { A { c: v, g: [0.0; 3], e: 0.0, b: I::point(v) } } else { A::ANY }
    }

    #[inline(always)]
    pub(super) fn from_interval(v: I) -> A {
        if !v.is_finite() || v.lo > v.hi {
            return A::ANY;
        }
        if v.lo == v.hi {
            return A::constant(v.lo);
        }
        let c = v.mid();
        let e = sub_up(c, v.lo).max(sub_up(v.hi, c));
        A::finish(c, [0.0; 3], e)
    }

    #[inline(always)]
    pub(super) fn coord(v: I, axis: usize) -> A {
        if !v.is_finite() || v.lo > v.hi {
            return A::ANY;
        }
        if v.lo == v.hi {
            return A::constant(v.lo);
        }
        let c = v.mid();
        let r = sub_up(c, v.lo).max(sub_up(v.hi, c));
        let mut g = [0.0; 3];
        g[axis] = r;
        A::finish(c, g, 0.0)
    }

    #[inline(always)]
    pub(super) fn rad(self) -> f64 {
        let s = self.g[0].abs() + self.g[1].abs() + self.g[2].abs() + self.e;
        if s == 0.0 { 0.0 } else { s * ROUND_UP + TINY }
    }

    #[inline(always)]
    pub(super) fn bounds(self) -> I {
        self.b
    }

    #[inline(always)]
    pub(super) fn neg(self) -> A {
        if !self.ok() {
            return A::ANY;
        }
        A { c: -self.c, g: [-self.g[0], -self.g[1], -self.g[2]], e: self.e, b: I::new(-self.b.hi, -self.b.lo) }
    }

    #[inline(always)]
    pub(super) fn add(self, b: A) -> A {
        if !self.ok() || !b.ok() {
            return A::ANY;
        }
        let c = self.c + b.c;
        let g = [self.g[0] + b.g[0], self.g[1] + b.g[1], self.g[2] + b.g[2]];
        let m = c.abs() + g[0].abs() + g[1].abs() + g[2].abs();
        let e = (self.e + b.e + m * f64::EPSILON) * ROUND_UP + TINY;
        A::finish(c, g, e)
    }

    #[inline(always)]
    pub(super) fn sub(self, b: A) -> A {
        if !self.ok() || !b.ok() {
            return A::ANY;
        }
        let c = self.c - b.c;
        let g = [self.g[0] - b.g[0], self.g[1] - b.g[1], self.g[2] - b.g[2]];
        let m = c.abs() + g[0].abs() + g[1].abs() + g[2].abs();
        let e = (self.e + b.e + m * f64::EPSILON) * ROUND_UP + TINY;
        A::finish(c, g, e)
    }

    /// Cached-free bound of `self - b`, bit-identical to `self.sub(b).bounds()`, when both are `ok()`.
    #[inline(always)]
    pub(super) fn sub_bounds(self, b: A) -> I {
        debug_assert!(self.ok() && b.ok());
        let c = self.c - b.c;
        let g0 = self.g[0] - b.g[0];
        let g1 = self.g[1] - b.g[1];
        let g2 = self.g[2] - b.g[2];
        let m = c.abs() + g0.abs() + g1.abs() + g2.abs();
        let e = (self.e + b.e + m * f64::EPSILON) * ROUND_UP + TINY;
        if !(e >= 0.0) {
            return I::ENTIRE;
        }
        let s = g0.abs() + g1.abs() + g2.abs() + e;
        let r = if s == 0.0 { 0.0 } else { s * ROUND_UP + TINY };
        let lo = -add_up(-c, r);
        let hi = add_up(c, r);
        if lo.is_finite() && hi.is_finite() { I::new(lo, hi) } else { I::ENTIRE }
    }

    #[inline(always)]
    pub(super) fn scale(self, k: f64) -> A {
        if !self.ok() || !k.is_finite() {
            return A::ANY;
        }
        if k == 0.0 {
            return A::constant(0.0);
        }
        let c = self.c * k;
        let g = [self.g[0] * k, self.g[1] * k, self.g[2] * k];
        let m = c.abs() + g[0].abs() + g[1].abs() + g[2].abs();
        let e = (self.e * k.abs() + m * f64::EPSILON) * ROUND_UP + TINY;
        A::finish(c, g, e)
    }

    #[inline(always)]
    fn is_point(self) -> bool {
        self.e == 0.0 && self.g[0] == 0.0 && self.g[1] == 0.0 && self.g[2] == 0.0 && self.c.is_finite()
    }

    #[inline(always)]
    pub(super) fn mul(self, b: A, vi: I) -> A {
        if !self.ok() || !b.ok() {
            return A::from_interval(vi);
        }
        if b.is_point() {
            return self.scale(b.c).checked_or(vi);
        }
        if self.is_point() {
            return b.scale(self.c).checked_or(vi);
        }
        let ra = self.rad();
        let rb = b.rad();
        let c = self.c * b.c;
        let p0 = self.c * b.g[0];
        let q0 = b.c * self.g[0];
        let p1 = self.c * b.g[1];
        let q1 = b.c * self.g[1];
        let p2 = self.c * b.g[2];
        let q2 = b.c * self.g[2];
        let g = [p0 + q0, p1 + q1, p2 + q2];
        let m = c.abs() + p0.abs() + q0.abs() + p1.abs() + q1.abs() + p2.abs() + q2.abs() + g[0].abs() + g[1].abs() + g[2].abs();
        let e = (self.c.abs() * b.e + b.c.abs() * self.e + ra * rb + m * f64::EPSILON) * ROUND_UP + TINY;
        A::finish_or(c, g, e, vi)
    }

    #[inline(always)]
    pub(super) fn div(self, b: A, vi: I) -> A {
        if !self.ok() || !b.is_point() || b.c == 0.0 {
            return A::from_interval(vi);
        }
        let d = b.c;
        let c = self.c / d;
        let g = [self.g[0] / d, self.g[1] / d, self.g[2] / d];
        let m = c.abs() + g[0].abs() + g[1].abs() + g[2].abs();
        let e = (self.e / d.abs() + m * f64::EPSILON) * ROUND_UP + TINY;
        A::finish_or(c, g, e, vi)
    }
}
