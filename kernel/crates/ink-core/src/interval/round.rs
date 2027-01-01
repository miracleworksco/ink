//! Error-free transformations, the outward-rounded arithmetic built on them,
//! and upward-rounded bounds of nonnegative quantities.

use super::{I, mag};

// e = exact - r, found exactly by an error-free transformation (two-sum, or
// fma's residual), or NaN where it is not (overflow, near underflow). A bound
// moves one ulp out only on the side the exact result lies (3.175 - 3.175 is 0),
// chosen without a branch, as the error's sign is as good as random.

#[cold]
fn down_special(r: f64, e: f64) -> f64 {
    std::hint::select_unpredictable(e >= 0.0, r, r.next_down())
}

#[cold]
fn up_special(r: f64, e: f64) -> f64 {
    std::hint::select_unpredictable(e <= 0.0, r, r.next_up())
}

#[cold]
fn next_up_special(r: f64) -> f64 {
    r.next_up()
}

#[inline(always)]
fn fast_next_up(r: f64) -> f64 {
    let bits = r.to_bits();
    let abs = bits & 0x7fff_ffff_ffff_ffff;
    if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
        let next = if (bits as i64) >= 0 { bits + 1 } else { bits - 1 };
        f64::from_bits(next)
    } else {
        next_up_special(r)
    }
}

#[inline(always)]
pub(super) fn down(r: f64, e: f64) -> f64 {
    let bits = r.to_bits();
    let abs = bits & 0x7fff_ffff_ffff_ffff;
    if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
        let step = u64::from(!(e >= 0.0));
        let next = if (bits as i64) >= 0 { bits.wrapping_sub(step) } else { bits.wrapping_add(step) };
        f64::from_bits(next)
    } else {
        down_special(r, e)
    }
}

#[inline(always)]
pub(super) fn up(r: f64, e: f64) -> f64 {
    let bits = r.to_bits();
    let abs = bits & 0x7fff_ffff_ffff_ffff;
    if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
        let step = u64::from(!(e <= 0.0));
        let next = if (bits as i64) >= 0 { bits.wrapping_add(step) } else { bits.wrapping_sub(step) };
        f64::from_bits(next)
    } else {
        up_special(r, e)
    }
}

/// Results smaller than this may have lost bits to underflow: their rounding
/// error is not taken as exact.
pub(super) const TINY: f64 = f64::MIN_POSITIVE * (1u64 << 54) as f64;

#[inline(always)]
/// Fast two-sum, the larger magnitude first: exact in round-to-nearest; past
/// overflow an infinite error of the right sign, or NaN.
fn sum_err(x: f64, y: f64) -> (f64, f64) {
    let s = x + y;
    let (big, small) = if x.abs() >= y.abs() { (x, y) } else { (y, x) };
    (s, small - (s - big))
}

/// Exact rounding error `exact(x * y) - fl(x * y)` for finite `p = x * y` with `|p| >= TINY`.
/// Uses hardware FMA when enabled, else Dekker's error-free Veltkamp split (bit-for-bit identical
/// on normal non-overflowing floats, with `mul_add` fallback near overflow).
#[inline(always)]
pub(super) fn fma_prod_err(x: f64, y: f64, p: f64) -> f64 {
    #[cfg(any(target_feature = "fma", target_arch = "aarch64"))]
    {
        x.mul_add(y, -p)
    }
    #[cfg(not(any(target_feature = "fma", target_arch = "aarch64")))]
    {
        // 2^27 + 1 overflows only when |x| or |y| >= 2^996 (~6.7e299).
        const SPLIT_LIMIT: f64 = 6.696_928_794_914_17e299;
        if x.abs() < SPLIT_LIMIT && y.abs() < SPLIT_LIMIT && p.is_finite() {
            const C: f64 = 134_217_729.0; // 2^27 + 1
            let cx = C * x;
            let xh = cx - (cx - x);
            let xl = x - xh;
            let cy = C * y;
            let yh = cy - (cy - y);
            let yl = y - yh;
            (((xh * yh - p) + xh * yl) + xl * yh) + xl * yl
        } else {
            x.mul_add(y, -p)
        }
    }
}

/// Sign-exact residual `x - a * b` where `p = a * b` is within 1-2 ulps of `x`
/// (Sterbenz's Lemma makes `x - p` exact; used by `quot_err` and `sqrt`).
#[inline(always)]
pub(super) fn residual_sub_prod(a: f64, b: f64, x: f64) -> f64 {
    #[cfg(any(target_feature = "fma", target_arch = "aarch64"))]
    {
        (-a).mul_add(b, x)
    }
    #[cfg(not(any(target_feature = "fma", target_arch = "aarch64")))]
    {
        const SPLIT_LIMIT: f64 = 6.696_928_794_914_17e299;
        let p = a * b;
        if a.abs() < SPLIT_LIMIT && b.abs() < SPLIT_LIMIT && p.is_finite() && p.abs() >= TINY {
            let e = fma_prod_err(a, b, p);
            (x - p) - e
        } else {
            (-a).mul_add(b, x)
        }
    }
}

#[inline(always)]
fn prod_err_nz(x: f64, y: f64) -> (f64, f64) {
    let p = x * y;
    (p, if p.abs() >= TINY { fma_prod_err(x, y, p) } else { f64::NAN })
}

/// 0 times anything is 0: as a limit (real numbers in a range are finite) and as
/// a value.
#[inline(always)]
pub(super) fn prod_err(x: f64, y: f64) -> (f64, f64) {
    if x == 0.0 || y == 0.0 {
        return (0.0, 0.0);
    }
    prod_err_nz(x, y)
}

/// x - q y is exact by fma when the quotient is normal and x is far from
/// underflow, and x / y - q = (x - q y) / y.
#[inline(always)]
fn quot_err(x: f64, y: f64) -> (f64, f64) {
    if x == 0.0 {
        return (x / y, 0.0);
    }
    let q = x / y;
    let ok = x.abs() >= TINY && q.abs() >= f64::MIN_POSITIVE && q.is_finite() && y.is_finite();
    (q, if ok { residual_sub_prod(q, y, x) * y.signum() } else { f64::NAN })
}

#[cold]
#[inline(never)]
fn mul_o_straddling(a: I, b: I) -> I {
    let (p0, e0) = prod_err_nz(a.lo, b.hi);
    let (p1, e1) = prod_err_nz(a.hi, b.lo);
    let (p2, e2) = prod_err_nz(a.lo, b.lo);
    let (p3, e3) = prod_err_nz(a.hi, b.hi);
    I::new(down(p0, e0).min(down(p1, e1)), up(p2, e2).max(up(p3, e3)))
}

// AVX-512 can round a single operation outward without changing the thread's
// rounding mode. Keep the residual path for cancellation and near underflow.
#[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
mod directed {
    use super::I;
    use std::arch::x86_64::*;

    const DOWN: i32 = _MM_FROUND_TO_NEG_INF | _MM_FROUND_NO_EXC;
    const UP: i32 = _MM_FROUND_TO_POS_INF | _MM_FROUND_NO_EXC;

    #[inline(always)]
    pub(super) fn add(a: I, b: I) -> I {
        // SAFETY: this module is compiled only for targets with AVX-512F.
        unsafe {
            let lo = _mm_cvtsd_f64(_mm_add_round_sd::<DOWN>(_mm_set_sd(a.lo), _mm_set_sd(b.lo)));
            let hi = _mm_cvtsd_f64(_mm_add_round_sd::<UP>(_mm_set_sd(a.hi), _mm_set_sd(b.hi)));
            I { lo, hi }
        }
    }

    #[inline(always)]
    pub(super) fn products(x: f64, y: f64, z: f64, w: f64) -> I {
        // SAFETY: as above.
        unsafe {
            let lo = _mm_cvtsd_f64(_mm_mul_round_sd::<DOWN>(_mm_set_sd(x), _mm_set_sd(y)));
            let hi = _mm_cvtsd_f64(_mm_mul_round_sd::<UP>(_mm_set_sd(z), _mm_set_sd(w)));
            I { lo, hi }
        }
    }
}

#[inline(always)]
fn extremes(x: f64, y: f64, z: f64, w: f64) -> I {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    {
        let r = directed::products(x, y, z, w);
        // Strictly past TINY, the nearest product cannot need extra widening
        // for underflow. A zero factor gives +0 even for 0 × infinity.
        let use_lo = r.lo.abs() > TINY;
        let use_hi = r.hi.abs() > TINY;
        if (use_lo || x == 0.0 || y == 0.0) && (use_hi || z == 0.0 || w == 0.0) {
            // With an infinite factor the residual is NaN, so down(+∞) is
            // MAX and up(−∞) is −MAX. Infinities facing outward stay infinite.
            return I { lo: if use_lo { r.lo.min(f64::MAX) } else { 0.0 }, hi: if use_hi { r.hi.max(-f64::MAX) } else { 0.0 } };
        }
    }
    residual_products(x, y, z, w)
}

#[cfg_attr(all(target_arch = "x86_64", target_feature = "avx512f"), cold)]
#[cfg_attr(not(all(target_arch = "x86_64", target_feature = "avx512f")), inline(always))]
fn residual_products(x: f64, y: f64, z: f64, w: f64) -> I {
    let (p, ep) = prod_err(x, y);
    let (q, eq) = prod_err(z, w);
    I::new(down(p, ep), up(q, eq))
}

/// Every endpoint pair that ties for an end is rounded by its own error: equal
/// rounded products can err either way.
#[inline]
pub fn mul_o(a: I, b: I) -> I {
    mul_o_inline(a, b)
}

/// `mul_o`, inlined where a product is taken per instruction (the interval
/// interpreter): a call per product cost more than its arithmetic.
#[inline(always)]
pub(crate) fn mul_o_inline(a: I, b: I) -> I {
    if a.lo == a.hi || b.lo == b.hi {
        let (c, r) = if a.lo == a.hi { (a.lo, b) } else { (b.lo, a) };
        if c == 0.0 {
            return I::point(0.0);
        }
        if c == 1.0 {
            return r;
        }
        let (x, y) = if c > 0.0 { (r.lo, r.hi) } else { (r.hi, r.lo) };
        return extremes(c, x, c, y);
    }
    // A constant turn coefficient usually has one sign: monotonicity picks the
    // extreme corners before multiplying.
    let (s, r) = if a.lo >= 0.0 || a.hi <= 0.0 { (a, b) } else { (b, a) };
    if s.lo >= 0.0 {
        return extremes(if r.lo < 0.0 { s.hi } else { s.lo }, r.lo, if r.hi < 0.0 { s.lo } else { s.hi }, r.hi);
    }
    if s.hi <= 0.0 {
        return extremes(if r.hi < 0.0 { s.hi } else { s.lo }, r.hi, if r.lo < 0.0 { s.lo } else { s.hi }, r.lo);
    }
    // Both intervals strictly straddle 0 (or contain NaN): negative corners give lo, positive corners give hi.
    if !(a.lo < 0.0 && a.hi > 0.0 && b.lo < 0.0 && b.hi > 0.0) {
        return I::ENTIRE;
    }
    mul_o_straddling(a, b)
}

/// Not via the reciprocal: 1 / b can overflow where a / b is fine (u / u for the
/// least subnormal u), and two roundings exceed one ulp.
#[inline]
pub fn div_o(a: I, b: I) -> I {
    // x / 0 = 0.
    if b.lo == 0.0 && b.hi == 0.0 {
        return I::point(0.0);
    }
    if b.contains_zero() {
        return I::ENTIRE;
    }
    if b.hi < 0.0 {
        return div_o(-a, -b);
    }
    let (lo, el) = quot_err(a.lo, if a.lo >= 0.0 { b.hi } else { b.lo });
    let (hi, eh) = quot_err(a.hi, if a.hi >= 0.0 { b.lo } else { b.hi });
    I::new(down(lo, el), up(hi, eh))
}

#[inline]
pub fn add_dir(x: f64, y: f64, upper: bool) -> f64 {
    let (s, e) = sum_err(x, y);
    if s.is_nan() {
        return if upper { f64::INFINITY } else { f64::NEG_INFINITY };
    }
    if upper { up(s, e) } else { down(s, e) }
}

#[inline]
pub fn mul_dir(x: f64, y: f64, upper: bool) -> f64 {
    let (p, e) = prod_err(x, y);
    if p.is_nan() {
        return if upper { f64::INFINITY } else { f64::NEG_INFINITY };
    }
    if upper { up(p, e) } else { down(p, e) }
}

// Upper bounds of nonnegative quantities, rounded up at every step: the next
// float up is at least the exact result, so a positive product never rounds to
// 0, which a relative margin x (1 + e) cannot repair. 0 times inf stays NaN.

#[inline(always)]
pub fn mul_up(a: f64, b: f64) -> f64 {
    if a == 0.0 || b == 0.0 { a * b } else { fast_next_up(a * b) }
}

/// b >= 0, itself rounded down.
#[inline(always)]
pub(super) fn div_up(a: f64, b: f64) -> f64 {
    if a == 0.0 { 0.0 } else { fast_next_up(a / b) }
}

#[inline(always)]
pub fn add_up(a: f64, b: f64) -> f64 {
    if a == 0.0 || b == 0.0 { a + b } else { fast_next_up(a + b) }
}

pub fn sum_up(v: impl Iterator<Item = f64>) -> f64 {
    v.fold(0.0, add_up)
}

#[inline]
pub fn sqrt_up(a: f64) -> f64 {
    if a == 0.0 { 0.0 } else { a.sqrt().next_up() }
}

/// A float s with s |v| <= 1, proven: a field along that direction stays at most
/// 1-Lipschitz in real numbers, where a nearest quotient or norm can leave it an
/// ulp over. Exactly 1 / |v| where that is a float.
pub fn inv_norm_down(v: &[f64]) -> f64 {
    let nz: Vec<f64> = v.iter().map(|x| x.abs()).filter(|&x| x != 0.0).collect();
    let l = match nz.as_slice() {
        [] => return f64::INFINITY,
        [one] => *one,
        _ => {
            let m = nz.iter().fold(0.0f64, |a, &x| a.max(x));
            mul_up(
                m,
                sqrt_up(sum_up(nz.iter().map(|&x| {
                    // x / m rounded up: its square at least the exact one.
                    let q = if x == m { 1.0 } else { (x / m).next_up() };
                    mul_up(q, q)
                }))),
            )
        }
    };
    let s = 1.0 / l;
    // s l - 1, exactly rounded: above 0 only where s l > 1.
    if s.mul_add(l, -1.0) > 0.0 { s.next_down() } else { s }
}

#[inline(always)]
pub fn add_o(a: I, b: I) -> I {
    if b == I::point(0.0) {
        return a;
    }
    if a == I::point(0.0) {
        return b;
    }
    #[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
    {
        let r = directed::add(a, b);
        if r.is_finite() && r.lo != 0.0 && r.hi != 0.0 {
            return r;
        }
        std::hint::cold_path();
    }
    let ((lo, el), (hi, eh)) = (sum_err(a.lo, b.lo), sum_err(a.hi, b.hi));
    I::new(down(lo, el), up(hi, eh))
}
#[inline(always)]
pub fn sub_o(a: I, b: I) -> I {
    add_o(a, -b)
}
/// x . y, outward.
#[inline]
pub fn dot_o(x: &[I; 3], y: &[I; 3]) -> I {
    (0..3).fold(I::point(0.0), |acc, k| add_o(acc, mul_o(x[k], y[k])))
}

/// x × y, outward.
#[inline]
pub fn cross_o(x: &[I; 3], y: &[I; 3]) -> [I; 3] {
    std::array::from_fn(|k| {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        sub_o(mul_o(x[i], y[j]), mul_o(x[j], y[i]))
    })
}

/// Their dot product is below the product of their least lengths throughout.
/// False where either box holds 0.
pub fn apart(x: &[I; 3], y: &[I; 3]) -> bool {
    // Each box scaled by a power of 2 (exact) to its largest bound near 1:
    // directions kept, products neither underflow nor overflow.
    let scaled = |v: &[I; 3]| -> [I; 3] {
        let m = v.iter().map(|&i| mag(i)).fold(0.0, f64::max);
        if !(m > 0.0 && m.is_finite()) {
            return *v;
        }
        // In two steps: 2^e itself may not be a float (e up to 1074).
        let e = -m.log2().round() as i32;
        let (a, b) = (2f64.powi(e / 2), 2f64.powi(e - e / 2));
        v.map(|i| I::new(i.lo * a * b, i.hi * a * b))
    };
    let (x, y) = (&scaled(x), &scaled(y));
    let least = |v: &[I; 3]| {
        v.iter()
            .map(|i| {
                if i.lo > 0.0 {
                    i.lo
                } else if i.hi < 0.0 {
                    -i.hi
                } else {
                    0.0
                }
            })
            .map(|m| m * m)
            .sum::<f64>()
    };
    let (lx, ly, d) = (least(x), least(y), dot_o(x, y).hi);
    lx > 0.0 && ly > 0.0 && (d < 0.0 || d * d < lx * ly * (1.0 - 1e-12))
}

/// Scaled by the largest term so squares neither underflow nor overflow; the
/// scaled sum is at least 1, so 8 ulps cover its relative errors (three terms
/// only); the final rescale rounds up.
pub fn norm(v: [f64; 3]) -> f64 {
    let m = v.iter().fold(0.0f64, |a, x| a.max(x.abs()));
    if m == 0.0 || !m.is_finite() {
        return m;
    }
    mul_up(m, v.iter().map(|x| (x / m).powi(2)).sum::<f64>().sqrt() * (1.0 + 8.0 * f64::EPSILON))
}
