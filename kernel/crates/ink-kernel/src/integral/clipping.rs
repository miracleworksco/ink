use ink_core::V3;
#[cfg(test)]
use ink_core::interval::mul_o;
use ink_core::interval::{I, add_dir, mul_dir, sub_o};

#[derive(Clone, Copy)]
pub(super) struct BoxGeom {
    pub(super) b: [I; 3],
    pub(super) c: V3,
    above: [I; 3],
    below: [I; 3],
    side: [I; 3],
}

impl BoxGeom {
    #[inline]
    pub(super) fn new(b: [I; 3]) -> BoxGeom {
        let c: V3 = b.map(|x| x.mid());
        BoxGeom {
            b,
            c,
            above: std::array::from_fn(|k| sub_o(I::point(b[k].hi), I::point(c[k]))),
            below: std::array::from_fn(|k| sub_o(I::point(c[k]), I::point(b[k].lo))),
            side: std::array::from_fn(|k| sub_o(I::point(b[k].hi), I::point(b[k].lo))),
        }
    }

    /// The farthest a point of the box is from its centre along each axis, rounded up.
    pub(super) fn reach(&self) -> V3 {
        std::array::from_fn(|k| self.above[k].hi.max(self.below[k].hi))
    }
}

#[inline]
pub(super) fn bounded_slope_volume(fc: I, d: [I; 3], b: [I; 3], vol: I) -> I {
    bounded_slope_volume_geom(fc, d, &BoxGeom::new(b), vol)
}

#[inline]
pub(super) fn bounded_slope_volume_geom(fc: I, d: [I; 3], g: &BoxGeom, vol: I) -> I {
    if d.iter().any(|x| !x.is_finite()) {
        return I::new(0.0, vol.hi);
    }
    let all_span_zero = d.iter().all(|x| x.lo <= 0.0 && x.hi >= 0.0);
    let need_hi = fc.lo.is_finite() && !(fc.lo <= 0.0 && all_span_zero);
    let need_lo = fc.hi.is_finite() && !(fc.hi >= 0.0 && all_span_zero);
    if !need_hi && !need_lo {
        return I::new(0.0, vol.hi);
    }
    let hi = if need_hi { slope_pass::<true>(fc.lo, d, g) } else { vol.hi };
    let lo = if need_lo { slope_pass::<false>(fc.hi, d, g) } else { 0.0 };
    let hi = hi.min(vol.hi);
    I::new(lo.max(0.0).min(hi), hi)
}

/// Exact for a flat face, to rounding.
#[cfg(test)]
pub(super) fn slope_volume(fc: I, d: [I; 3], b: [I; 3]) -> (f64, f64) {
    let g = BoxGeom::new(b);
    (slope_pass::<false>(fc.hi, d, &g), slope_pass::<true>(fc.lo, d, &g))
}

/// A stretch of one axis a bound is linear on: its length, the bound at its low-bound end and its rise across it.
#[derive(Clone, Copy)]
pub(super) struct AxisHalf {
    pub(super) h: f64,
    pub(super) off: f64,
    pub(super) coeff: f64,
}

impl AxisHalf {
    pub(super) const NONE: AxisHalf = AxisHalf { h: 0.0, off: 0.0, coeff: 0.0 };

    /// A stretch of length `h` the bound falls or rises `bk` across.
    #[inline]
    pub(super) fn across(h: f64, bk: f64) -> AxisHalf {
        if bk < 0.0 { AxisHalf { h, off: bk, coeff: -bk } } else { AxisHalf { h, off: 0.0, coeff: bk } }
    }
}

fn slope_pass<const UPPER: bool>(r: f64, d: [I; 3], g: &BoxGeom) -> f64 {
    let (above, below, side) = (&g.above, &g.below, &g.side);
    let mut halves = [[AxisHalf::NONE; 2]; 3];
    let mut counts = [0usize; 3];
    for k in 0..3 {
        if d[k].lo == 0.0 && d[k].hi == 0.0 {
            counts[k] = 1;
            let h = if UPPER { side[k].hi } else { side[k].lo.max(0.0) };
            halves[k][0] = AxisHalf { h, off: 0.0, coeff: 0.0 };
        } else {
            counts[k] = 2;
            let make = |a: f64, span: I| {
                let h = if UPPER { span.hi } else { span.lo.max(0.0) };
                AxisHalf::across(h, mul_dir(a, h, !UPPER))
            };
            let (a_dn, a_up) = if UPPER { (-d[k].hi, d[k].lo) } else { (-d[k].lo, d[k].hi) };
            halves[k][0] = make(a_dn, below[k]);
            halves[k][1] = make(a_up, above[k]);
        }
    }
    stretches_volume::<UPPER>(r, &halves, counts)
}

/// The volume where a bound of value `r` plus each axis's stretch is below 0, summed over every choice of stretches.
pub(super) fn stretches_volume<const UPPER: bool>(r: f64, halves: &[[AxisHalf; 2]; 3], counts: [usize; 3]) -> f64 {
    let mut acc = 0.0;
    for i0 in 0..counts[0] {
        let a0 = halves[0][i0];
        let s0 = add_dir(-r, -a0.off, UPPER);
        let ok0 = a0.off.is_finite() && a0.coeff.is_finite();
        for i1 in 0..counts[1] {
            let a1 = halves[1][i1];
            let h01 = mul_dir(a0.h, a1.h, UPPER);
            let s1 = add_dir(s0, -a1.off, UPPER);
            let ok01 = ok0 && a1.off.is_finite() && a1.coeff.is_finite();
            for i2 in 0..counts[2] {
                let a2 = halves[2][i2];
                let full = mul_dir(h01, a2.h, UPPER);
                if !(full > 0.0) {
                    continue;
                }
                let term = if !(ok01 && a2.off.is_finite() && a2.coeff.is_finite()) {
                    if UPPER { full } else { 0.0 }
                } else {
                    let s = add_dir(s1, -a2.off, UPPER);
                    let p = uniform_sum_below::<UPPER>([a0.coeff, a1.coeff, a2.coeff], s);
                    if p == 0.0 {
                        0.0
                    } else if p == 1.0 {
                        full
                    } else {
                        mul_dir(p, full, UPPER)
                    }
                };
                if term != 0.0 {
                    acc = add_dir(acc, term, UPPER);
                }
            }
        }
    }
    acc
}

/// The formula's rounding grows as the inverse square of the smallest term's share.
const TAU: f64 = 1e-3;

/// At most 200 eps / TAU^2 of a probability, rounded up.
pub(super) const ROUNDING: f64 = 1e-7;

#[cfg(test)]
pub(super) fn cut(r: f64, a: [f64; 3], h: [I; 3], upper: bool) -> f64 {
    let h: [f64; 3] = h.map(|x| if upper { x.hi } else { x.lo.max(0.0) });
    let (pick, nudge) = if upper { ((|x: I| x.hi) as fn(I) -> f64, 1.0 + 4.0 * f64::EPSILON) } else { ((|x: I| x.lo) as fn(I) -> f64, 1.0 - 4.0 * f64::EPSILON) };
    let full = h[0] * h[1] * h[2] * nudge;
    if !(full > 0.0) {
        return 0.0;
    }
    if !r.is_finite() || a.iter().any(|x| !x.is_finite()) {
        return if upper { full } else { 0.0 };
    }
    // An upper bound takes r and b_k = a_k h_k low; Y_k -> 1 - Y_k where b_k < 0 makes every term nonnegative.
    let low = |x: I| if upper { x.lo } else { x.hi };
    let b: [f64; 3] = std::array::from_fn(|k| low(mul_o(I::point(a[k]), I::point(h[k]))));
    let mut s = I::point(-r);
    for &bk in b.iter().filter(|&&x| x < 0.0) {
        s = sub_o(s, I::point(bk));
    }
    let p = if upper { uniform_sum_below::<true>(b.map(f64::abs), pick(s)) } else { uniform_sum_below::<false>(b.map(f64::abs), pick(s)) };
    pick(mul_o(I::point(p), I::point(full)))
}

#[inline]
pub(super) fn uniform_sum_below<const UPPER: bool>(c: [f64; 3], mut s: f64) -> f64 {
    if !(s > 0.0) {
        return 0.0;
    }
    let sum_all = c[0] + c[1] + c[2];
    if sum_all == 0.0 || s >= sum_all * (1.0 + 32.0 * f64::EPSILON) {
        return 1.0;
    }
    let top = c[0].max(c[1]).max(c[2]);
    let thresh = TAU * top;
    let (mut kept, mut m) = ([0.0; 3], 0);
    for &x in &c {
        if x > thresh {
            kept[m] = x;
            m += 1;
        } else if !UPPER && x != 0.0 {
            s = add_dir(s, -x, false);
        }
    }
    if !(s > 0.0) {
        return 0.0;
    }
    if m == 0 {
        return 1.0;
    }
    let total = match m {
        1 => kept[0],
        2 => kept[0] + kept[1],
        _ => kept[0] + kept[1] + kept[2],
    };
    if s >= total * (1.0 + 8.0 * f64::EPSILON) {
        return 1.0;
    }
    // In units of the largest term so the powers neither underflow nor overflow; each quotient rounded to widen.
    let unit = top;
    let p = match m {
        1 => {
            let (c0, s) = if UPPER { ((kept[0] / unit).next_down(), (s / unit).next_up()) } else { ((kept[0] / unit).next_up(), (s / unit).next_down()) };
            if s > 0.5 * c0 { 1.0 - (c0 - s).max(0.0) / c0 } else { s / c0 }
        }
        2 => {
            let (c0, c1, s) = if UPPER {
                ((kept[0] / unit).next_down(), (kept[1] / unit).next_down(), (s / unit).next_up())
            } else {
                ((kept[0] / unit).next_up(), (kept[1] / unit).next_up(), (s / unit).next_down())
            };
            let total = c0 + c1;
            let cdf = |u: f64| {
                if !(u > 0.0) {
                    return 0.0;
                }
                let mut acc = u * u;
                let x0 = u - c0;
                if x0 > 0.0 {
                    acc -= x0 * x0;
                }
                let x1 = u - c1;
                if x1 > 0.0 {
                    acc -= x1 * x1;
                }
                acc / (2.0 * (c0 * c1))
            };
            if s > 0.5 * total { 1.0 - cdf(total - s) } else { cdf(s) }
        }
        _ => {
            let (c0, c1, c2, s) = if UPPER {
                ((kept[0] / unit).next_down(), (kept[1] / unit).next_down(), (kept[2] / unit).next_down(), (s / unit).next_up())
            } else {
                ((kept[0] / unit).next_up(), (kept[1] / unit).next_up(), (kept[2] / unit).next_up(), (s / unit).next_down())
            };
            let total = c0 + c1 + c2;
            let cdf = |u: f64| {
                if !(u > 0.0) {
                    return 0.0;
                }
                let mut acc = u * u * u;
                let x0 = u - c0;
                if x0 > 0.0 {
                    acc -= x0 * x0 * x0;
                }
                let x1 = u - c1;
                if x1 > 0.0 {
                    acc -= x1 * x1 * x1;
                }
                let x01 = u - (c0 + c1);
                if x01 > 0.0 {
                    acc += x01 * x01 * x01;
                }
                let x2 = u - c2;
                if x2 > 0.0 {
                    acc -= x2 * x2 * x2;
                }
                let x02 = u - (c0 + c2);
                if x02 > 0.0 {
                    acc += x02 * x02 * x02;
                }
                let x12 = u - (c1 + c2);
                if x12 > 0.0 {
                    acc += x12 * x12 * x12;
                }
                acc / (6.0 * (c0 * c1 * c2))
            };
            if s > 0.5 * total { 1.0 - cdf(total - s) } else { cdf(s) }
        }
    };
    if UPPER { (p + ROUNDING).min(1.0) } else { (p - ROUNDING).max(0.0) }
}
