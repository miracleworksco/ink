//! Value rules: each op's range over intervals, rounded outward.

use super::round::{TINY, add_o, div_o, down, mul_o, prod_err, residual_sub_prod, sub_o, up};
use super::{I, hull, mag, widen};
use crate::graph::{BinOp, UnOp, emax_f64};
use crate::tape::{BOTH, FIRST, SECOND};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

fn abs(a: I) -> I {
    if a.lo >= 0.0 {
        a
    } else if a.hi <= 0.0 {
        -a
    } else {
        I::new(0.0, (-a.lo).max(a.hi))
    }
}

fn sin(a: I) -> I {
    if !a.is_finite() || a.hi - a.lo >= TAU {
        return I::new(-1.0, 1.0);
    }
    let (s0, s1) = (libm::sin(a.lo), libm::sin(a.hi));
    let mut lo = s0.min(s1);
    let mut hi = s0.max(s1);
    // Maxima at pi/2 + 2k pi, minima at -pi/2 + 2k pi, found with slack, so
    // rounding can only add an extremum.
    let slack = 8.0 * (mag(a) + TAU).next_up().max(1.0) * f64::EPSILON;
    let k = ((a.lo - FRAC_PI_2 - slack) / TAU).ceil();
    if FRAC_PI_2 + TAU * k <= a.hi + slack {
        hi = 1.0;
    }
    let k = ((a.lo + FRAC_PI_2 - slack) / TAU).ceil();
    if -FRAC_PI_2 + TAU * k <= a.hi + slack {
        lo = -1.0;
    }
    I::new(lo, hi)
}

fn tan(a: I) -> I {
    if !a.is_finite() || a.hi - a.lo >= PI {
        return I::ENTIRE;
    }
    // Poles at pi/2 + k pi, found with slack, so rounding of the constants and of
    // k pi can only add a pole.
    let slack = 8.0 * (mag(a) + PI).next_up().max(1.0) * f64::EPSILON;
    let k = ((a.lo - FRAC_PI_2 - slack) / PI).ceil();
    if FRAC_PI_2 + PI * k <= a.hi + slack {
        return I::ENTIRE;
    }
    I::new(libm::tan(a.lo), libm::tan(a.hi))
}

/// Exact at 0, else four ulps out (ulps_un).
pub(super) fn atan(a: I) -> I {
    if a.lo == 0.0 && a.hi == 0.0 {
        return I::point(0.0);
    }
    widen(I::new(libm::atan(a.lo), libm::atan(a.hi)), 4)
}

fn ln(a: I) -> I {
    // ln 0 = -inf; ln of a negative is 0.
    if a.hi < 0.0 {
        return I::point(0.0);
    }
    let f = |v: f64| if v > 0.0 { libm::log(v) } else { f64::NEG_INFINITY };
    let r = I::new(f(a.lo), f(a.hi));
    if a.lo < 0.0 { hull(r, I::point(0.0)) } else { r }
}

fn exp(a: I) -> I {
    I::new(libm::exp(a.lo), libm::exp(a.hi))
}

/// Composed of outward-rounded rules, with pi/2 and pi enclosed by the floats
/// either side. Not ulps added at the end: near the +x axis pi/2 - atan(x / y)
/// cancels to a small angle, whose rounding errors are ulps of pi/2 (2e-16),
/// billions of ulps of an angle of 1e-10.
fn atan2(y: I, x: I) -> I {
    let half_pi = I::new(FRAC_PI_2, FRAC_PI_2.next_up());
    let atan_of = |a: I, b: I| atan(bin(BinOp::Div, a, b).0);
    if x.lo > 0.0 {
        atan_of(y, x)
    } else if y.lo > 0.0 {
        sub_o(half_pi, atan_of(x, y))
    } else if y.hi < 0.0 {
        sub_o(-half_pi, atan_of(x, y))
    } else if y.lo >= 0.0 && x.hi < 0.0 {
        // One zero: the negative x axis is +pi, so y >= 0 left of the y axis stays on
        // the upper side of the cut.
        sub_o(I::new(PI, PI.next_up()), atan_of(y, -x))
    } else {
        I::new(-PI.next_up(), PI.next_up())
    }
}

/// Over x < 0 throughout, the branch taken where y >= 0 (`up`) or y < 0,
/// continued over the whole region.
pub fn atan2_branch(y: I, x: I, up: bool) -> I {
    let (pi, a) = (I::new(PI, PI.next_up()), atan(bin(BinOp::Div, y, x).0));
    if up { add_o(pi, a) } else { sub_o(a, pi) }
}

/// Every product rounded in one direction: a fixed allowance of ulps is no bound,
/// as repeated squaring's errors grow with n (31 ulps at n = 64).
fn powi_dir(m: f64, n: u64, round_up: bool) -> f64 {
    let step = |x: f64, y: f64| {
        let (p, e) = prod_err(x, y);
        if round_up { up(p, e) } else { down(p, e).max(0.0) }
    };
    let (mut r, mut b, mut n) = (None, m, n);
    loop {
        if n & 1 == 1 {
            r = Some(r.map_or(b, |r| step(r, b)));
        }
        n >>= 1;
        if n == 0 {
            return r.unwrap_or(1.0);
        }
        b = step(b, b);
    }
}

fn powi(a: I, n: i64) -> I {
    if n == 0 {
        return I::point(1.0);
    }
    if n < 0 {
        // pow(0, n < 0) is +inf (not 1 / 0, which the value rules make 0).
        let p = powi(a, -n);
        if p.lo == 0.0 && p.hi == 0.0 {
            return I::point(f64::INFINITY);
        }
        if p.contains_zero() {
            return I::ENTIRE;
        }
        return div_o(I::point(1.0), p);
    }
    let n = n as u64;
    let signed = |v: f64, up: bool| if v >= 0.0 { powi_dir(v, n, up) } else { -powi_dir(-v, n, !up) };
    if n.is_multiple_of(2) {
        let m = abs(a);
        I::new(powi_dir(m.lo, n, false), powi_dir(m.hi, n, true))
    } else {
        I::new(signed(a.lo, false), signed(a.hi, true))
    }
}

fn pow(a: I, b: I) -> I {
    if b.lo == b.hi && b.lo.fract() == 0.0 && b.lo.abs() < 1e9 {
        return powi(a, b.lo as i64);
    }
    let of = |m: I| {
        let r = widen(exp(widen(mul_o(b, widen(ln(m), 4)), 2)), 4);
        if m.lo == 0.0 { I::new(0.0f64.min(r.lo), r.hi) } else { r }
    };
    let pos = (a.hi >= 0.0).then(|| of(I::new(a.lo.max(0.0), a.hi)));
    if a.lo >= 0.0 {
        return pos.unwrap();
    }
    // Negative bases: 0 where the exponent is not a whole number, and +-|a|^n at
    // whole numbers n in b.
    let mut r = pos.map_or(I::point(0.0), |p| hull(p, I::point(0.0)));
    if b.lo.ceil() <= b.hi {
        let m = of(I::new(if a.hi < 0.0 { -a.hi } else { 0.0 }, -a.lo)).hi;
        r = hull(r, I::new(-m, m));
    }
    r
}

/// Four ulps for one call of `libm` (musl's, FreeBSD's routines: under one ulp
/// for exp and ln, "nearly rounded" for sin and tan, no stated bound for atan).
/// An op of several roundings composes these rules instead: an allowance at the
/// end covers the last rounding, not earlier errors carried through it.
fn ulps_un(op: UnOp) -> u32 {
    match op {
        // Sqrt and square are rounded by their errors (un_rounded).
        UnOp::Neg | UnOp::Abs | UnOp::Floor | UnOp::Sqrt | UnOp::Square | UnOp::Rad | UnOp::Deg => 0,
        UnOp::Exp | UnOp::Ln | UnOp::Sin | UnOp::Cos | UnOp::Tan => 4,
    }
}

/// At every other float (an algebraic number) each value is transcendental
/// (Lindemann-Weierstrass), so a point's bound there is never exact.
fn exact_at(op: UnOp, x: f64) -> Option<f64> {
    match op {
        UnOp::Sin | UnOp::Tan if x == 0.0 => Some(0.0),
        UnOp::Cos | UnOp::Exp if x == 0.0 => Some(1.0),
        UnOp::Ln if x == 1.0 => Some(0.0),
        _ => None,
    }
}

#[inline]
pub fn un(op: UnOp, a: I) -> I {
    match op {
        UnOp::Neg => -a,
        UnOp::Abs => abs(a),
        UnOp::Floor => I::new(a.lo.floor(), a.hi.floor()),
        UnOp::Square => {
            let m = abs(a);
            let ((lo, el), (hi, eh)) = (prod_err(m.lo, m.lo), prod_err(m.hi, m.hi));
            I::new(down(lo, el).max(0.0), up(hi, eh))
        }
        UnOp::Sqrt => {
            // sqrt(x) - r has the sign of x - r^2, exact by fma/Dekker for x far from underflow.
            let root = |x: f64| {
                let r = x.max(0.0).sqrt();
                (
                    r,
                    if x == 0.0 {
                        0.0
                    } else if x >= TINY && x.is_finite() {
                        residual_sub_prod(r, r, x)
                    } else {
                        f64::NAN
                    },
                )
            };
            let ((lo, el), (hi, eh)) = (root(a.lo), root(a.hi));
            I::new(down(lo, el).max(0.0), up(hi, eh))
        }
        UnOp::Rad => mul_o(a, RAD),
        UnOp::Deg => mul_o(a, DEG),
        _ => un_transcendental(op, a),
    }
}

#[inline(never)]
fn un_transcendental(op: UnOp, a: I) -> I {
    // Exact results stay exact: a point on the +x axis has angle 0, not a few ulps
    // either side of a wrap at 0.
    if let Some(v) = exact_at(op, a.lo).filter(|_| a.lo == a.hi) {
        return I::point(v);
    }
    let r = widen(un_rounded(op, a), ulps_un(op));
    match op {
        // cos(a) = sin(a + pi/2): the float sum is within half an ulp of m of the real
        // one, FRAC_PI_2 within 6.2e-17 of pi/2 (0.28 ulp), so sin moves under 0.78 ulp
        // of m; subtracting e rounds by half an ulp more: 1.28 ulps, under the 4 allowed.
        UnOp::Cos => {
            let m = mag(a) + FRAC_PI_2;
            let e = 4.0 * (m.next_up() - m);
            I::new((r.lo - e).max(-1.0), (r.hi + e).min(1.0))
        }
        _ => r,
    }
}

fn un_rounded(op: UnOp, a: I) -> I {
    match op {
        UnOp::Exp => exp(a),
        UnOp::Ln => ln(a),
        UnOp::Sin => sin(a),
        UnOp::Cos => sin(I::new(a.lo + FRAC_PI_2, a.hi + FRAC_PI_2)),
        UnOp::Tan => tan(a),
        _ => unreachable!("handled inline in un()"),
    }
}

/// pi / 180 between adjacent floats: the nearest, below it, and the next.
pub const RAD: I = I { lo: 0.017453292519943295, hi: 0.0174532925199433 };
/// 180 / pi likewise: the float before the nearest, and the nearest, above it.
pub const DEG: I = I { lo: 57.295779513082316, hi: 57.29577951308232 };

/// Rounded outward only where inexact: a field exactly 0 on a face bounds to 0
/// there, and opposite faces' slopes cancel exactly. Small enough to inline.
#[inline(always)]
pub fn bin(op: BinOp, a: I, b: I) -> (I, u8) {
    match op {
        BinOp::Add => (add_o(a, b), BOTH),
        BinOp::Sub => (sub_o(a, b), BOTH),
        BinOp::Mul => (mul_o(a, b), BOTH),
        BinOp::Div => (div_o(a, b), BOTH),
        // Decided only when strictly apart: where the ranges touch the two may tie, and
        // there the derivative is the average of both sides.
        BinOp::Min => {
            if a.hi < b.lo {
                (a, FIRST)
            } else if b.hi < a.lo {
                (b, SECOND)
            } else {
                (I::new(a.lo.min(b.lo), a.hi.min(b.hi)), BOTH)
            }
        }
        BinOp::Max => {
            if a.lo > b.hi {
                (a, FIRST)
            } else if b.lo > a.hi {
                (b, SECOND)
            } else {
                (I::new(a.lo.max(b.lo), a.hi.max(b.hi)), BOTH)
            }
        }
        BinOp::Atan2 => (atan2(a, b), BOTH),
        BinOp::Pow => (pow(a, b), BOTH),
        BinOp::Emax => emax(a, b),
    }
}

/// Nondecreasing in both arguments; with one side <= 0 it is max, exact, else
/// one hypot call (no overflow or underflow on the way), allowed 4 ulps.
fn emax(a: I, b: I) -> (I, u8) {
    let c = if b.hi <= 0.0 && b.hi < a.lo {
        FIRST
    } else if a.hi <= 0.0 && a.hi < b.lo {
        SECOND
    } else {
        BOTH
    };
    let hypot = |x: f64, y: f64| x > 0.0 && y > 0.0;
    let lo = emax_f64(a.lo, b.lo);
    let hi = emax_f64(a.hi, b.hi);
    // Even when hypot rounds down, its real value is at least either leg.
    let lo = if hypot(a.lo, b.lo) { widen(I::point(lo), 4).lo.max(a.lo).max(b.lo) } else { lo };
    let hi = if hypot(a.hi, b.hi) { widen(I::point(hi), 4).hi } else { hi };
    (I::new(lo, hi), c)
}

pub fn select(c: I, a: I, b: I) -> (I, u8) {
    if c.hi < 0.0 {
        (a, FIRST)
    } else if c.lo >= 0.0 {
        (b, SECOND)
    } else {
        (I::new(a.lo.min(b.lo), a.hi.max(b.hi)), BOTH)
    }
}
