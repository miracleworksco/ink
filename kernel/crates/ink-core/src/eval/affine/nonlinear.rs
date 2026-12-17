//! Nonlinear affine operations: `square`, `sqrt`, `sin`/`cos`, and the `min`/`max` dominance blend.

use super::form::{A, ROUND_UP, TINY, div_up, sub_up};
use crate::graph::{BinOp, UnOp};
use crate::interval::{self, I, add_up, mul_up, sqrt_up};
use crate::tape::{BOTH, FIRST, SECOND};

impl A {
    #[inline(always)]
    pub(super) fn square(self, vi: I) -> A {
        if !self.ok() {
            return A::from_interval(vi);
        }
        let r = self.rad();
        let half_r2 = 0.5 * (r * r) * ROUND_UP + TINY;
        let two_c = 2.0 * self.c;
        let c0 = self.c * self.c;
        let c = c0 + half_r2;
        let g = [two_c * self.g[0], two_c * self.g[1], two_c * self.g[2]];
        let m = c0.abs() + c.abs() + g[0].abs() + g[1].abs() + g[2].abs();
        let e = (two_c.abs() * self.e + half_r2 + m * f64::EPSILON) * ROUND_UP + TINY;
        A::finish_or(c, g, e, vi)
    }

    /// Concave linearization of `sqrt(t)` on `[lo, hi]` with `lo > 0`:
    /// for any `alpha > 0`, `sqrt(t) - alpha*t <= 1 / (4*alpha)` for all `t >= 0`,
    /// and by concavity its minimum on `[lo, hi]` is at `lo` or `hi`.
    #[inline(always)]
    pub(super) fn sqrt(self, a_i: I, out_i: I) -> A {
        if !self.ok() {
            return A::from_interval(out_i);
        }
        let dom = interval::meet(self.bounds(), a_i);
        if !(dom.lo > 0.0 && dom.hi.is_finite()) {
            return A::from_interval(out_i);
        }
        let s0 = interval::un(UnOp::Sqrt, I::point(dom.lo)).lo;
        let s1 = sqrt_up(dom.hi);
        let alpha = 1.0 / (s0 + s1);
        if !(alpha > 0.0 && alpha.is_finite()) {
            return A::from_interval(out_i);
        }
        let s1_lo = interval::un(UnOp::Sqrt, I::point(dom.hi)).lo;
        let h_lo = -add_up(-s0, mul_up(alpha, dom.lo));
        let h_hi = -add_up(-s1_lo, mul_up(alpha, dom.hi));
        let min_h = h_lo.min(h_hi);
        let max_h = div_up(0.25, alpha);
        if !(min_h.is_finite() && max_h.is_finite() && min_h <= max_h) {
            return A::from_interval(out_i);
        }
        let zeta = 0.5 * min_h + 0.5 * max_h;
        let delta = sub_up(max_h, zeta).max(sub_up(zeta, min_h));
        let scaled = self.scale(alpha);
        if !scaled.ok() {
            return A::from_interval(out_i);
        }
        let c = scaled.c + zeta;
        let e = (scaled.e + delta + (c.abs() + s1) * f64::EPSILON) * ROUND_UP + TINY;
        A::finish_or(c, scaled.g, e, out_i)
    }

    pub(super) fn un_trig(self, op: UnOp, a_i: I, out_i: I) -> A {
        if !self.ok() {
            return A::from_interval(out_i);
        }
        let dom = interval::meet(self.bounds(), a_i);
        if !dom.is_finite() || !dom.contains(self.c) {
            return A::from_interval(out_i);
        }
        let df = match op {
            UnOp::Sin => interval::un(UnOp::Cos, dom),
            UnOp::Cos => -interval::un(UnOp::Sin, dom),
            _ => return A::from_interval(out_i),
        };
        let alpha = df.mid();
        let dd = sub_up(alpha, df.lo).max(sub_up(df.hi, alpha));
        let f0 = interval::un(op, I::point(self.c));
        let c0 = f0.mid();
        let e0 = sub_up(c0, f0.lo).max(sub_up(f0.hi, c0));
        let rem = dd * self.rad();
        let g = [alpha * self.g[0], alpha * self.g[1], alpha * self.g[2]];
        let m = g[0].abs() + g[1].abs() + g[2].abs();
        let e = (e0 + rem + alpha.abs() * self.e + 5.0 * (c0.abs() + m) * f64::EPSILON) * ROUND_UP + TINY;
        A::finish_or(c0, g, e, out_i)
    }

    #[inline(always)]
    fn blend(self, b: A, vi: I, combine: impl FnOnce(I, I) -> I) -> A {
        if !self.ok() || !b.ok() {
            return A::from_interval(vi);
        }
        let gm = [0.5 * self.g[0] + 0.5 * b.g[0], 0.5 * self.g[1] + 0.5 * b.g[1], 0.5 * self.g[2] + 0.5 * b.g[2]];
        let da = ((self.g[0] - gm[0]).abs() + (self.g[1] - gm[1]).abs() + (self.g[2] - gm[2]).abs() + self.e) * ROUND_UP + TINY;
        let db = ((b.g[0] - gm[0]).abs() + (b.g[1] - gm[1]).abs() + (b.g[2] - gm[2]).abs() + b.e) * ROUND_UP + TINY;
        if !da.is_finite() || !db.is_finite() {
            return A::from_interval(vi);
        }
        let ra = I::new(-add_up(-self.c, da), add_up(self.c, da));
        let rb = I::new(-add_up(-b.c, db), add_up(b.c, db));
        let r = combine(ra, rb);
        if !r.is_finite() {
            return A::from_interval(vi);
        }
        let c = r.mid();
        let e = sub_up(c, r.lo).max(sub_up(r.hi, c));
        A::finish_or(c, gm, e, vi)
    }

    #[inline(always)]
    pub(super) fn hull(self, b: A, vi: I) -> A {
        self.blend(b, vi, |ra, rb| I::new(ra.lo.min(rb.lo), ra.hi.max(rb.hi)))
    }

    #[inline(always)]
    pub(super) fn minmax(op: BinOp, a: A, b: A, vi: I, plain_c: u8) -> (A, u8) {
        if plain_c == FIRST {
            return (a.checked_or(vi), FIRST);
        }
        if plain_c == SECOND {
            return (b.checked_or(vi), SECOND);
        }
        if a.ok() && b.ok() {
            let d = b.sub_bounds(a);
            if d.hi < 0.0 {
                return if op == BinOp::Max { (a, FIRST) } else { (b, SECOND) };
            }
            if d.lo > 0.0 {
                return if op == BinOp::Max { (b, SECOND) } else { (a, FIRST) };
            }
            let out = if op == BinOp::Max {
                a.blend(b, vi, |ra, rb| I::new(ra.lo.max(rb.lo), ra.hi.max(rb.hi)))
            } else {
                a.blend(b, vi, |ra, rb| I::new(ra.lo.min(rb.lo), ra.hi.min(rb.hi)))
            };
            return (out, BOTH);
        }
        (A::from_interval(vi), BOTH)
    }
}
