//! Directed rounding: every inexact result is widened outward by whole ulps (one
//! for correctly rounded +, -, *, /, sqrt, on the side its exact error lies, so
//! exact results stay exact; more for library transcendentals). Min, max, abs,
//! negation and floor are exact. Bounds hold for the real-number result.

mod grad;
mod ops;
mod round;
#[cfg(test)]
mod tests;

pub use grad::{
    G, NO_GRAM, d_atan2, d_bin, d_grid, d_select, d_un, g_bin, g_bin_into, g_copy, g_frame_into, g_grid, g_grid_into, g_lipschitz_into, g_select, g_select_into, g_set_const_range,
    g_set_plain, g_un, g_un_into, lipschitz,
};
pub use ops::{DEG, RAD, atan2_branch, bin, select, un};
pub(crate) use round::mul_o_inline;
pub use round::{add_dir, add_o, add_up, apart, cross_o, div_o, dot_o, inv_norm_down, mul_dir, mul_o, mul_up, norm, sqrt_up, sub_o, sum_up};

crate::saved! {
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct I {
    pub lo: f64,
    pub hi: f64,
}
}

impl I {
    pub const ENTIRE: I = I { lo: f64::NEG_INFINITY, hi: f64::INFINITY };

    #[inline]
    pub fn new(lo: f64, hi: f64) -> I {
        if lo.is_nan() || hi.is_nan() { I::ENTIRE } else { I { lo, hi } }
    }

    #[inline]
    pub fn point(v: f64) -> I {
        I::new(v, v)
    }

    #[inline]
    pub fn contains(&self, v: f64) -> bool {
        self.lo <= v && v <= self.hi
    }

    #[inline]
    /// Halved before the sum (0.5 (lo + hi) overflows near 1e308) and clamped into
    /// it (the halvings round below 2^-1021). NaN with both ends infinite.
    pub fn mid(&self) -> f64 {
        (0.5 * self.lo + 0.5 * self.hi).clamp(self.lo, self.hi)
    }

    #[inline]
    pub fn is_finite(self) -> bool {
        self.lo.is_finite() && self.hi.is_finite()
    }

    fn contains_zero(&self) -> bool {
        self.lo <= 0.0 && self.hi >= 0.0
    }
}

impl std::ops::Neg for I {
    type Output = I;

    #[inline]
    fn neg(self) -> I {
        I::new(-self.hi, -self.lo)
    }
}

#[inline]
pub fn mag(a: I) -> f64 {
    a.lo.abs().max(a.hi.abs())
}

#[inline]
pub fn hull(a: I, b: I) -> I {
    I::new(a.lo.min(b.lo), a.hi.max(b.hi))
}

#[inline]
/// Both hold the value, so they overlap; where they do not, a rule is broken and
/// which is unknown, so the hull.
pub fn meet(a: I, b: I) -> I {
    let r = I::new(a.lo.max(b.lo), a.hi.min(b.hi));
    if r.lo <= r.hi { r } else { hull(a, b) }
}

/// Eighth `o` of box `b`, split at each axis's mid: bit k of `o` picks axis k's upper half.
#[inline]
pub fn octant(b: [I; 3], o: usize) -> [I; 3] {
    std::array::from_fn(|k| if o >> k & 1 == 0 { I::new(b[k].lo, b[k].mid()) } else { I::new(b[k].mid(), b[k].hi) })
}

pub fn widen(i: I, k: u32) -> I {
    let (mut lo, mut hi) = (i.lo, i.hi);
    for _ in 0..k {
        lo = lo.next_down();
        hi = hi.next_up();
    }
    I::new(lo, hi)
}
