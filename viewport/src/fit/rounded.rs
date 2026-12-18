//! Interval rules rounded outward by each result's exact error (an FMA's residual): a float wider
//! only where the result is inexact, as `ink::eval::eval_interval_plain_in` bounds them. Each is
//! `#[inline(always)]`, so a caller compiled with `fma` runs them on the FMA unit.

use ink_core::interval::I;

const TINY: f64 = f64::MIN_POSITIVE * (1u64 << 54) as f64;

/// `r` stepped a float down where its error `e` is below zero (or unknown, NaN).
#[inline(always)]
fn down(r: f64, e: f64) -> f64 {
    let bits = r.to_bits();
    let abs = bits & 0x7fff_ffff_ffff_ffff;
    if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
        let step = u64::from(!(e >= 0.0));
        let next = if (bits as i64) >= 0 { bits.wrapping_sub(step) } else { bits.wrapping_add(step) };
        f64::from_bits(next)
    } else {
        std::hint::select_unpredictable(e >= 0.0, r, r.next_down())
    }
}

#[inline(always)]
fn up(r: f64, e: f64) -> f64 {
    let bits = r.to_bits();
    let abs = bits & 0x7fff_ffff_ffff_ffff;
    if abs.wrapping_sub(1) < 0x7fef_ffff_ffff_ffff {
        let step = u64::from(!(e <= 0.0));
        let next = if (bits as i64) >= 0 { bits.wrapping_add(step) } else { bits.wrapping_sub(step) };
        f64::from_bits(next)
    } else {
        std::hint::select_unpredictable(e <= 0.0, r, r.next_up())
    }
}

#[inline(always)]
fn sum_err(x: f64, y: f64) -> (f64, f64) {
    let s = x + y;
    let v = s - x;
    (s, (x - (s - v)) + (y - v))
}

#[inline(always)]
fn prod_err_nz(x: f64, y: f64) -> (f64, f64) {
    let p = x * y;
    (p, if p.abs() >= TINY { x.mul_add(y, -p) } else { f64::NAN })
}

#[inline(always)]
fn prod_err(x: f64, y: f64) -> (f64, f64) {
    if x == 0.0 || y == 0.0 { (0.0, 0.0) } else { prod_err_nz(x, y) }
}

#[inline(always)]
fn quot_err(x: f64, y: f64) -> (f64, f64) {
    if x == 0.0 {
        return (x / y, 0.0);
    }
    let q = x / y;
    let ok = x.abs() >= TINY && q.abs() >= f64::MIN_POSITIVE && q.is_finite() && y.is_finite();
    (q, if ok { (-q).mul_add(y, x) * y.signum() } else { f64::NAN })
}

#[inline(always)]
pub fn neg(a: I) -> I {
    I::new(-a.hi, -a.lo)
}

#[inline(always)]
pub fn abs(a: I) -> I {
    if a.lo >= 0.0 {
        a
    } else if a.hi <= 0.0 {
        neg(a)
    } else {
        I::new(0.0, (-a.lo).max(a.hi))
    }
}

#[inline(always)]
pub fn add(a: I, b: I) -> I {
    let ((lo, el), (hi, eh)) = (sum_err(a.lo, b.lo), sum_err(a.hi, b.hi));
    I::new(down(lo, el), up(hi, eh))
}

#[inline(always)]
pub fn sub(a: I, b: I) -> I {
    add(a, neg(b))
}

#[inline(always)]
pub fn mul(a: I, b: I) -> I {
    if a.lo == a.hi || b.lo == b.hi {
        let (c, r) = if a.lo == a.hi { (a.lo, b) } else { (b.lo, a) };
        if c == 0.0 {
            return I::point(0.0);
        }
        if c == 1.0 {
            return r;
        }
        let (x, y) = if c > 0.0 { (r.lo, r.hi) } else { (r.hi, r.lo) };
        let ((p, ep), (q, eq)) = (prod_err(c, x), prod_err(c, y));
        return I::new(down(p, ep), up(q, eq));
    }
    let (s, r) = if a.lo >= 0.0 || a.hi <= 0.0 { (a, b) } else { (b, a) };
    if s.lo >= 0.0 {
        let (p, ep) = prod_err(if r.lo < 0.0 { s.hi } else { s.lo }, r.lo);
        let (q, eq) = prod_err(if r.hi < 0.0 { s.lo } else { s.hi }, r.hi);
        return I::new(down(p, ep), up(q, eq));
    }
    if s.hi <= 0.0 {
        let (p, ep) = prod_err(if r.hi < 0.0 { s.hi } else { s.lo }, r.hi);
        let (q, eq) = prod_err(if r.lo < 0.0 { s.lo } else { s.hi }, r.lo);
        return I::new(down(p, ep), up(q, eq));
    }
    if !(a.lo < 0.0 && a.hi > 0.0 && b.lo < 0.0 && b.hi > 0.0) {
        return I::ENTIRE;
    }
    let (p0, e0) = prod_err_nz(a.lo, b.hi);
    let (p1, e1) = prod_err_nz(a.hi, b.lo);
    let (p2, e2) = prod_err_nz(a.lo, b.lo);
    let (p3, e3) = prod_err_nz(a.hi, b.hi);
    I::new(down(p0, e0).min(down(p1, e1)), up(p2, e2).max(up(p3, e3)))
}

#[inline(always)]
pub fn div(a: I, b: I) -> I {
    if b.lo == 0.0 && b.hi == 0.0 {
        return I::point(0.0);
    }
    if b.lo <= 0.0 && b.hi >= 0.0 {
        return I::ENTIRE;
    }
    let (a, b) = if b.hi < 0.0 { (neg(a), neg(b)) } else { (a, b) };
    let (lo, el) = quot_err(a.lo, if a.lo >= 0.0 { b.hi } else { b.lo });
    let (hi, eh) = quot_err(a.hi, if a.hi >= 0.0 { b.lo } else { b.hi });
    I::new(down(lo, el), up(hi, eh))
}

#[inline(always)]
pub fn sqrt(a: I) -> I {
    let root = |x: f64| {
        let r = x.max(0.0).sqrt();
        (
            r,
            if x == 0.0 {
                0.0
            } else if x >= TINY && x.is_finite() {
                (-r).mul_add(r, x)
            } else {
                f64::NAN
            },
        )
    };
    let ((lo, el), (hi, eh)) = (root(a.lo), root(a.hi));
    I::new(down(lo, el).max(0.0), up(hi, eh))
}

#[inline(always)]
pub fn square(a: I) -> I {
    let m = abs(a);
    let ((lo, el), (hi, eh)) = (prod_err(m.lo, m.lo), prod_err(m.hi, m.hi));
    I::new(down(lo, el).max(0.0), up(hi, eh))
}
