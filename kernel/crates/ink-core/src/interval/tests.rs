use super::grad::quotient_slope;
use super::ops::atan;
use super::round::{down, prod_err, up};
use super::*;
use crate::graph::{BinOp, UnOp};
use crate::tape::BOTH;
use std::f64::consts::{FRAC_PI_2, PI};

#[test]
fn interval_products_enclose_every_corner_in_all_sign_combinations() {
    let ends = [-f64::INFINITY, -4.0, -0.1, 0.0, 0.1, 4.0, f64::INFINITY];
    let intervals = ends.iter().enumerate().flat_map(|(i, &lo)| ends[i..].iter().map(move |&hi| I::new(lo, hi))).collect::<Vec<_>>();
    for &a in &intervals {
        for &b in &intervals {
            let product = mul_o(a, b);
            for x in [a.lo, a.hi] {
                for y in [b.lo, b.hi] {
                    let (p, e) = prod_err(x, y);
                    assert!(product.lo <= down(p, e) && product.hi >= up(p, e), "{a:?} * {b:?} at ({x},{y})");
                }
            }
        }
    }
}

#[test]
fn inv_norm_down_is_at_most_the_reciprocal_length() {
    for (x, y) in (1..60u64).flat_map(|x| (0..60u64).map(move |y| (x, y))) {
        let s = inv_norm_down(&[x as f64, y as f64]);
        let (m, e) = {
            let b = s.to_bits();
            ((b & ((1 << 52) - 1)) | (1 << 52), ((b >> 52) & 0x7ff) as i32 - 1075)
        };
        let n = (x * x + y * y) as u128;
        assert!((m as u128) * (m as u128) * n <= 1u128 << (-2 * e), "({x}, {y}): {s}");
    }
    assert_eq!(inv_norm_down(&[0.0, 4.0]), 0.25);
    assert_eq!(inv_norm_down(&[0.0, 0.0]), f64::INFINITY);
}

#[test]
fn pi_constants_lie_below_pi() {
    // sin(PI) > 0 says PI < pi (by 1.2e-16, far beyond sin's error there), and
    // FRAC_PI_2 is PI halved, exactly.
    assert!(PI.sin() > 0.0 && FRAC_PI_2 * 2.0 == PI);
}

#[test]
fn upward_helpers_bound_subnormal_results() {
    let u = f64::from_bits(1);
    assert!(mul_up(u, 0.5) >= u, "u/2 rounds to 0");
    assert!(mul_up(1e-200, 1e-130) > 0.0, "1e-330 underflows");
    assert!(mul_up(3.0 * u, 0.5) >= 2.0 * u, "1.5 u rounds to 2 u (even), the next up 3 u");
    assert!(mul_up(u, 1.25) >= 2.0 * u && mul_up(0.0, 1.0) == 0.0);
    assert!(add_up(0.1, 0.2) > 0.1 + 0.2);
    // norm [u, u, 0] = sqrt(2) u: the next float up from u is 2 u.
    assert!(norm([u, u, 0.0]) >= 2.0 * u);
    assert!(norm([3.0 * u, 4.0 * u, 0.0]) >= 5.0 * u);
    assert!(norm([1e-200, 1e-200, 1e-200]) >= 1e-200 * 3f64.sqrt());
    assert_eq!((mul_up(0.0, 5.0), add_up(0.0, 0.0), sum_up([0.0; 3].into_iter()), norm([0.0; 3])), (0.0, 0.0, 0.0, 0.0));
    assert!(mul_up(0.0, f64::INFINITY).is_nan());
}

#[test]
fn product_partials_survive_cancellation() {
    // (ab)' = (1 + e)(1 - e) - 1 = -e^2, which a sum of nearest products cancels to 0.
    let e = 2f64.powi(-27);
    let z = I::point(0.0);
    let a = G { d: [I::point(1.0 + e), z, z], ..G::unbounded(I::point(-1.0)) };
    let b = G { d: [I::point(1.0), z, z], ..G::unbounded(I::point(1.0 - e)) };
    let r = g_bin(BinOp::Mul, a, b);
    let exact = -2f64.powi(-54);
    assert!(r.d[0].contains(exact), "{r:?}");
    assert!(lipschitz(&r) >= exact.abs(), "{r:?}");
    // b = 2^600: b^2 overflows, the partial is 2^-600.
    let a = G::coordinate(I::point(0.0), 0);
    let b = G::constant(2f64.powi(600));
    let r = g_bin(BinOp::Div, a, b);
    assert!(r.d[0].contains(2f64.powi(-600)), "{r:?}");
}

fn frexp(x: f64) -> (f64, i32) {
    if x == 0.0 {
        return (0.0, 0);
    }
    let (x, k) = if x.abs() < f64::MIN_POSITIVE { (x * 2f64.powi(64), -64) } else { (x, 0) };
    let bits = x.to_bits();
    (f64::from_bits(bits & !(0x7ff << 52) | 1022 << 52), ((bits >> 52) & 0x7ff) as i32 - 1022 + k)
}

/// p and q scaled to [0.5, 1) first, so the fma error of their product cannot
/// underflow, and the product cannot overflow or underflow.
fn cmp_product(p: f64, q: f64, n: f64) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let ((mp, ep), (mq, eq), (mn, en)) = (frexp(p), frexp(q), frexp(n));
    let m = mp * mq;
    if m == 0.0 || n == 0.0 {
        return m.partial_cmp(&0.0).unwrap().then(0.0f64.partial_cmp(&n).unwrap());
    }
    if (m < 0.0) != (n < 0.0) {
        return m.partial_cmp(&0.0).unwrap();
    }
    // |m| in (0.25, 1), |mn| in [0.5, 1): a gap of more than 2 in the exponents
    // decides.
    let (e, k, s) = (mp.mul_add(mq, -m), ep + eq - en, if m < 0.0 { Less } else { Greater });
    if k.abs() > 2 {
        return if k > 0 { s } else { s.reverse() };
    }
    // The error is under half an ulp of m, so m against the float t decides unless
    // they are equal.
    let t = mn * 2f64.powi(-k);
    m.partial_cmp(&t).unwrap().then(e.partial_cmp(&0.0).unwrap())
}

fn holds_product(x: f64, y: f64, p: f64, q: f64) -> bool {
    use std::cmp::Ordering::*;
    (x == f64::NEG_INFINITY || cmp_product(p, q, x) != Less) && (y == f64::INFINITY || cmp_product(p, q, y) != Greater)
}

#[test]
fn products_compare_exactly_at_any_scale() {
    use std::cmp::Ordering::*;
    assert_eq!(cmp_product(2f64.powi(-300), 2f64.powi(-900), 0.0), Greater);
    assert!(!holds_product(0.0, 0.0, 2f64.powi(-300), 2f64.powi(-900)));
    assert_eq!(cmp_product(2f64.powi(600), 2f64.powi(600), f64::MAX), Greater);
    assert_eq!(cmp_product(3.0 * 2f64.powi(-600), 2f64.powi(-474), 3.0 * 2f64.powi(-1074)), Equal);
    // (1 + 2^-52)^2 = 1 + 2^-51 + 2^-104 rounds to 1 + 2^-51, below it.
    let a = 1.0 + f64::EPSILON;
    assert_eq!(cmp_product(a, a, a * a), Greater);
    assert_eq!(cmp_product(-a, a, -(a * a)), Less);
    assert_eq!(cmp_product(-2.0, 3.0, -6.0), Equal);
    assert_eq!(cmp_product(0.0, 3.0, -1.0), Greater);
}

#[test]
fn quotient_slopes_hold_the_partial() {
    // Integers scaled by powers of two, so at points inside n = da b - a db and
    // d = b^2 are exact floats: the partial n / d lies in the rule's bound, checked
    // exactly at any scale (cmp_product).
    let seed = std::cell::Cell::new(0x9e3779b97f4a7c15u64);
    let next = || {
        seed.set(seed.get().wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407));
        seed.get() >> 11
    };
    let (mut tighter, cases) = (0, 20000);
    for _ in 0..cases {
        let int = |m: u64| (next() % (2 * m + 1)) as f64 - m as f64;
        let range = |m: u64| {
            let (x, y) = (int(m), int(m));
            (x.min(y), x.max(y))
        };
        let m = if next() % 3 == 0 { 3 } else { 1 << 20 };
        let (a, da, db) = (range(m), range(m), range(m));
        let (x, y) = (int(m).abs() + 1.0, int(m).abs() + 1.0);
        let b = if next() % 2 == 0 { (x.min(y), x.max(y)) } else { (-x.max(y), -x.min(y)) };
        let k = || (next() % 601) as i32 - 300;
        let (ka, kb, kdb) = (k(), k(), k());
        let kda = ka + kdb - kb;
        let sc = |v: f64, k: i32| v * 2f64.powi(k);
        let iv = |(lo, hi): (f64, f64), k| I::new(sc(lo, k), sc(hi, k));
        let (ai, bi, dai, dbi) = (iv(a, ka), iv(b, kb), iv(da, kda), iv(db, kdb));
        let r = d_bin(BinOp::Div, ai, bi, I::ENTIRE, BOTH, [dai], [dbi]).unwrap()[0];
        let q = quotient_slope(dai, mul_o(ai, dbi), div_o(I::point(1.0), bi)).unwrap_or(I::ENTIRE);
        let q0 = quotient_slope(dai, I::point(0.0), div_o(I::point(1.0), bi)).unwrap_or(I::ENTIRE);
        for _ in 0..8 {
            let pick = |(lo, hi): (f64, f64)| lo + (next() % ((hi - lo) as u64 + 1)) as f64;
            let (x, y, dx, dy) = (pick(a), pick(b), pick(da), pick(db));
            let (n, d) = (sc(dx * y - x * dy, ka + kdb), sc(y * y, 2 * kb));
            for r in [r, q] {
                let lo = r.lo == f64::NEG_INFINITY || cmp_product(r.lo, d, n) != std::cmp::Ordering::Greater;
                let hi = r.hi == f64::INFINITY || cmp_product(r.hi, d, n) != std::cmp::Ordering::Less;
                assert!(lo && hi, "a {ai:?} b {bi:?} da {dai:?} db {dbi:?}: {r:?} misses {n} / {d}");
            }
        }
        let r0 = d_bin(BinOp::Div, ai, bi, I::ENTIRE, BOTH, [dai], [I::point(0.0)]).unwrap()[0];
        for (y, dx) in [(b.0, da.0), (b.1, da.1), (b.0, da.1)] {
            let (f, dx) = (1.0 / sc(y, kb), sc(dx, kda));
            for r0 in [r0, q0] {
                assert!(holds_product(r0.lo, r0.hi, f, dx) && r0.lo <= f * dx && f * dx <= r0.hi, "{r0:?} misses {f} {dx}");
            }
        }
        let formula = add_o(mul_o(div_o(I::point(1.0), bi), dai), -mul_o(div_o(div_o(ai, bi), bi), dbi));
        let old = div_o(add_o(mul_o(dai, bi), -mul_o(ai, dbi)), mul_o(bi, bi));
        for o in [formula, old] {
            let slack = 1e-12 * o.lo.abs().max(o.hi.abs());
            assert!(r.lo >= o.lo - slack && r.hi <= o.hi + slack, "a {ai:?} b {bi:?} da {dai:?} db {dbi:?}: {r:?} looser than {o:?}");
        }
        if r.hi - r.lo < 0.9 * (formula.hi - formula.lo).min(old.hi - old.lo) {
            tighter += 1;
        }
    }
    assert!(tighter > cases / 10, "{tighter} of {cases} tighter by 10%");
    // Over the box, da / b - a db / b^2 spans exactly [-1, 1/4].
    let (ab, one) = (I::new(1.0, 2.0), [I::point(1.0)]);
    let r = d_bin(BinOp::Div, ab, ab, I::ENTIRE, BOTH, one, one).unwrap()[0];
    assert!(r.lo <= -1.0 && r.lo > -1.0 - 1e-12 && r.hi >= 0.25 && r.hi < 0.25 + 1e-12, "{r:?}");
    // At b = 3, da = 3, (1 / b) da with 1 / b a float is 1 - 2^-54, below the real 1.
    let r = d_bin(BinOp::Div, I::new(0.0, 1.0), I::point(3.0), I::ENTIRE, BOTH, [I::point(3.0)], [I::point(0.0)]).unwrap()[0];
    assert!(holds_product(r.lo, r.hi, 1.0 / 3.0, 3.0) && r.hi >= 1.0 && r.hi - r.lo < 1e-15, "{r:?}");
}

#[test]
fn division_handles_subnormal_denominators() {
    let u = f64::from_bits(1);
    for a in [u, -u] {
        let r = bin(BinOp::Div, I::point(a), I::point(u)).0;
        assert!(r.contains(if a > 0.0 { 1.0 } else { -1.0 }), "{r:?}");
        let r = bin(BinOp::Div, I::point(1.0), I::point(a)).0;
        assert!(r.lo <= 1.0 / a && 1.0 / a <= r.hi, "{r:?}");
    }
    let r = d_un(UnOp::Ln, I::point(u), un(UnOp::Ln, I::point(u)), [I::point(u)]).unwrap();
    assert!(r[0].contains(1.0), "{r:?}");
    assert!(bin(BinOp::Div, I::point(1.0), I::point(0.0)).0.contains(0.0));
    for b in [I::new(0.0, u), I::new(-u, 0.0), I::new(-u, u)] {
        assert_eq!(bin(BinOp::Div, I::point(1.0), b).0, I::ENTIRE);
    }
    assert!(bin(BinOp::Div, I::point(u), I::point(2.0)).0.hi >= u);
    let r = bin(BinOp::Div, I::new(1.0, f64::INFINITY), I::new(1.0, f64::INFINITY)).0;
    assert!(r.lo <= 0.0 && r.hi == f64::INFINITY && r.lo > -1e-300, "{r:?}");
    let r = bin(BinOp::Div, I::new(-3.0, 2.0), I::new(-4.0, -0.5)).0;
    assert!(r.lo <= -4.0 && r.lo > -4.0001 && r.hi >= 6.0 && r.hi < 6.0001, "{r:?}");
}

#[test]
fn power_slopes_round_the_exponent_outward() {
    // n - 1 rounds to -1, and a^(n - 1) at a = 2^500 is 2^-500 (1 + 1.9e-14), 87
    // ulps above a^-1.
    let n = 2f64.powi(-54);
    let a = I::point(2f64.powi(500));
    let v = bin(BinOp::Pow, a, I::point(n)).0;
    let r = d_bin(BinOp::Pow, a, I::point(n), v, BOTH, [I::point(1.0)], [I::point(0.0)]).unwrap();
    assert!(r[0].hi >= 2f64.powi(-554) * (1.0 + 1.9e-14), "{r:?}");
    let r = d_bin(BinOp::Pow, I::new(-2.0, 1.0), I::point(3.0), I::new(-8.0, 1.0), BOTH, [I::point(1.0)], [I::point(0.0)]).unwrap();
    assert!(r[0].lo > -1e-12 && r[0].hi < 12.0 + 1e-12, "{r:?}");
}

#[test]
fn integer_powers_round_outward_for_any_exponent() {
    // Repeated squaring to nearest is off by 31 ulps at n = 64 and 731 at n = 1000
    // (exact values from rational arithmetic: between the two doubles given).
    for (x, n, lo, hi) in [
        (1.0020677346905054, 64.0, 1.1413347280818533, 1.1413347280818535),
        (1.0036629244665904, 100.0, 1.4414120588965522, 1.4414120588965524),
        (1.000654916230334, 1000.0, 1.9245686530402346, 1.9245686530402348),
    ] {
        let r = bin(BinOp::Pow, I::point(x), I::point(n)).0;
        assert!(r.lo <= lo && hi <= r.hi && r.hi - r.lo < 1e-12, "{x}^{n}: {r:?}");
        let r = bin(BinOp::Pow, I::point(-x), I::point(n + 1.0)).0;
        assert!(r.lo <= -x * hi && -x * lo <= r.hi && r.hi < 0.0, "{r:?}");
        let r = bin(BinOp::Pow, I::point(x), I::point(-n)).0;
        assert!(r.lo <= 1.0 / hi && 1.0 / lo <= r.hi && r.lo > 0.0, "{r:?}");
    }
    assert_eq!(bin(BinOp::Pow, I::new(-3.0, 2.0), I::point(2.0)).0, I::new(0.0, 9.0));
    assert_eq!(bin(BinOp::Pow, I::new(-3.0, 2.0), I::point(3.0)).0, I::new(-27.0, 8.0));
    assert_eq!(bin(BinOp::Pow, I::point(0.0), I::point(-2.0)).0, I::point(f64::INFINITY));
}

#[test]
fn tangent_poles_are_found_through_rounding() {
    // Adjacent doubles around the poles 22.5 pi and 332.5 pi (100 digits of pi): the
    // rounded pole FRAC_PI_2 + k PI falls outside them.
    for (a, b) in [(70.68583470577035, 70.68583470577036), (1044.5795573186062, 1044.5795573186065)] {
        assert_eq!(b, f64::next_up(a));
        assert_eq!(un(UnOp::Tan, I::new(a, b)), I::ENTIRE, "{a} {b}");
    }
    for p in [FRAC_PI_2, 1000.0 * PI + FRAC_PI_2, -FRAC_PI_2] {
        for (a, b) in [(p, p.next_up()), (p.next_down(), p), (p.next_down().next_down(), p.next_up().next_up())] {
            let t = un(UnOp::Tan, I::new(a, b));
            assert_eq!(t, I::ENTIRE, "{a} {b}");
            assert!(d_un(UnOp::Tan, I::new(a, b), t, [I::point(1.0)]).is_none());
        }
    }
    let r = un(UnOp::Tan, I::new(-1.0, 1.0));
    assert!(r.lo < -1.557 && r.hi > 1.557 && r.hi < 1.5575, "{r:?}");
}

#[test]
fn grid_slopes_vanish_where_coordinates_clamp() {
    // value(i, j, k) = i + j at x = p - 1, y = 0.5 - p: x clamps to 0, so the value
    // is 0.5 - p, slope -1.
    let values = (0..8).map(|n| ((n & 1) + (n >> 1 & 1)) as f32).collect();
    let g = crate::grid::GridData::new([0.0; 3], 1.0, [2, 2, 2], values);
    let (z, one) = (I::point(0.0), I::point(1.0));
    let cx = G { v: I::new(-1.1, -0.9), d: [one, z, z], l: 1.0, s2: None, m: NO_GRAM };
    let cy = G { v: I::new(0.4, 0.6), d: [I::point(-1.0), z, z], l: 1.0, s2: None, m: NO_GRAM };
    let r = g_grid(&g, 0, [cx, cy, G::constant(0.5)]);
    assert!(r.v.contains(0.5), "{r:?}");
    assert!(r.d[0].contains(-1.0), "{r:?}");
    assert!(lipschitz(&r) >= 1.0, "{r:?}");
}

#[test]
fn exact_point_results_stay_points() {
    let c = (30f64).to_radians().cos();
    assert_eq!(bin(BinOp::Mul, I::point(c), I::point(1.0)).0, I::point(c));
    assert_eq!(bin(BinOp::Mul, I::point(-1.0), I::new(c, 2.0)).0, I::new(-2.0, -c));
    assert_eq!(bin(BinOp::Sub, I::point(0.0), I::point(c)).0, I::point(-c));
    // The real sum of the floats 0.1 and 0.2, 0.30000000000000001665..., lies
    // strictly between 0.3 and 0.30000000000000004: a bound must hold both.
    let r = bin(BinOp::Add, I::point(0.1), I::point(0.2)).0;
    assert!(r.lo <= 0.3 && 0.1 + 0.2 <= r.hi, "{r:?}");
    let r = bin(BinOp::Mul, I::point(0.1), I::point(3.0)).0;
    assert!(r.lo < r.hi, "{r:?}");
    let u = f64::from_bits(1);
    for (x, y) in [(u, 0.5), (3.0 * u, 0.5), (1e-200, 1e-150), (1e-160, 1e-160)] {
        let r = bin(BinOp::Mul, I::point(x), I::point(y)).0;
        assert!(r.lo < x * y && x * y < r.hi, "{x:e} {y:e}: {r:?}");
    }
    let comb = |x: f64, y: f64| add_o(mul_o(I::point(0.5), I::point(x)), mul_o(I::point(0.5), I::point(y)));
    assert_eq!(comb(c, -c), I::point(0.0));
    assert!(comb(0.1, 0.2).lo < comb(0.1, 0.2).hi);
    assert!(comb(u, 0.0).lo < comb(u, 0.0).hi);
    // 3.175 - 3.175 is 0, not a range around it, so a ray along a face is not inside
    // it by rounding.
    assert_eq!(bin(BinOp::Sub, I::point(3.175), I::point(3.175)).0, I::point(0.0));
    assert_eq!(bin(BinOp::Div, I::point(1.0), I::point(4.0)).0, I::point(0.25));
    assert_eq!(un(UnOp::Sqrt, I::point(2.25)), I::point(1.5));
    assert_eq!(un(UnOp::Square, I::point(-1.5)), I::point(2.25));
    assert_eq!(bin(BinOp::Emax, I::point(-1.0), I::point(0.0)).0, I::point(0.0));
    let third = bin(BinOp::Div, I::point(1.0), I::point(3.0)).0;
    assert!(third.lo < 1.0 / 3.0 || third.hi > 1.0 / 3.0);
    assert!(third.hi == third.lo.next_up(), "{third:?}");
    let r = un(UnOp::Sqrt, I::point(2.0));
    assert!(r.lo * r.lo < 2.0 && r.hi * r.hi > 2.0 && r.hi == r.lo.next_up(), "{r:?}");
    let (m, _) = bin(BinOp::Min, I::point(1.5), I::point(2.5));
    assert_eq!((m.lo, m.hi), (1.5, 1.5));
    let s = un(UnOp::Sin, I::point(1.0));
    assert!(s.lo < 1f64.sin() && 1f64.sin() < s.hi && s.hi - s.lo < 1e-14);
    let at = |op, x| un(op, I::point(x));
    let exact = [at(UnOp::Sin, 0.0), at(UnOp::Tan, -0.0), atan(I::point(0.0)), at(UnOp::Cos, 0.0), at(UnOp::Exp, 0.0), at(UnOp::Ln, 1.0)];
    assert_eq!(exact.map(|i| (i.lo, i.hi)), [(0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (1.0, 1.0), (1.0, 1.0), (0.0, 0.0)]);
}

#[test]
fn fast_rounding_and_straddling_mul_are_bit_exact() {
    use super::round::{down, prod_err, up};
    let edge_vals = [
        round::TINY.next_down(),
        round::TINY,
        round::TINY.next_up(),
        0.0,
        -0.0,
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE,
        1e-200,
        -1e-200,
        0.1,
        -0.1,
        1.0,
        -1.0,
        1.0 + f64::EPSILON,
        1.0 - f64::EPSILON,
        PI,
        1e150,
        -1e150,
        1e300,
        -1e300,
        f64::MAX,
        -f64::MAX,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ];
    let errs = [-1.0, -f64::from_bits(1), -0.0, 0.0, f64::from_bits(1), 1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    for &r in &edge_vals {
        for &e in &errs {
            let ref_d = if e >= 0.0 { r } else { r.next_down() };
            let ref_u = if e <= 0.0 { r } else { r.next_up() };
            let got_d = down(r, e);
            let got_u = up(r, e);
            assert_eq!(got_d.is_nan(), ref_d.is_nan(), "down NaN mismatch for ({r:?}, {e:?})");
            if !ref_d.is_nan() {
                assert_eq!(got_d.to_bits(), ref_d.to_bits(), "down bits mismatch for ({r:?}, {e:?})");
            }
            assert_eq!(got_u.is_nan(), ref_u.is_nan(), "up NaN mismatch for ({r:?}, {e:?})");
            if !ref_u.is_nan() {
                assert_eq!(got_u.to_bits(), ref_u.to_bits(), "up bits mismatch for ({r:?}, {e:?})");
            }
        }
        for &b in &edge_vals {
            // Hardware-directed endpoints must agree with the residual, even
            // at cancellation, overflow and the product underflow cutoff.
            if !r.is_nan() && !b.is_nan() {
                let bits = |i: I| [i.lo.to_bits(), i.hi.to_bits()];
                let (x, y) = (I::point(r), I::point(b));
                if r != 0.0 && b != 0.0 {
                    assert_eq!(bits(add_o(x, y)), bits(I::new(add_dir(r, b, false), add_dir(r, b, true))), "{r} + {b}");
                }
                let expected = if r == 1.0 { y } else { I::new(mul_dir(r, b, false), mul_dir(r, b, true)) };
                assert_eq!(bits(mul_o(x, y)), bits(expected), "{r} * {b}");
            }
            let ref_add = if r == 0.0 || b == 0.0 { r + b } else { (r + b).next_up() };
            let got_add = add_up(r, b);
            assert_eq!(got_add.is_nan(), ref_add.is_nan());
            if !ref_add.is_nan() {
                assert_eq!(got_add.to_bits(), ref_add.to_bits(), "add_up mismatch for ({r:?}, {b:?})");
            }
            let ref_mul = if r == 0.0 || b == 0.0 { r * b } else { (r * b).next_up() };
            let got_mul = mul_up(r, b);
            assert_eq!(got_mul.is_nan(), ref_mul.is_nan());
            if !ref_mul.is_nan() {
                assert_eq!(got_mul.to_bits(), ref_mul.to_bits(), "mul_up mismatch for ({r:?}, {b:?})");
            }
        }
    }
    // Only one endpoint is zero. A tiny nonzero product still needs the residual.
    for (lo, hi, c) in [(0.0, 2.0, 3.0), (-2.0, -0.0, 3.0), (0.0, f64::INFINITY, 2.0), (0.0, 1e-200, 1e-200)] {
        let got = mul_o(I::new(lo, hi), I::point(c));
        assert_eq!(got.lo.to_bits(), mul_dir(lo, c, false).to_bits());
        assert_eq!(got.hi.to_bits(), mul_dir(hi, c, true).to_bits());
    }
    // Straddling mul_o matches 4-corner reference bit-for-bit.
    let straddles = [
        I::new(-3.0, 2.0),
        I::new(-0.1, 0.3),
        I::new(-1e200, 1e150),
        I::new(-f64::from_bits(1), f64::from_bits(1)),
        I::new(f64::NEG_INFINITY, 1.0),
        I::new(-2.0, f64::INFINITY),
        I::ENTIRE,
    ];
    for &a in &straddles {
        for &b in &straddles {
            let corners = [(a.lo, b.lo), (a.lo, b.hi), (a.hi, b.lo), (a.hi, b.hi)].map(|(x, y)| prod_err(x, y));
            let expected = if corners.iter().any(|v| v.0.is_nan()) {
                I::ENTIRE
            } else {
                I::new(corners.iter().map(|&(p, e)| down(p, e)).fold(f64::INFINITY, f64::min), corners.iter().map(|&(p, e)| up(p, e)).fold(f64::NEG_INFINITY, f64::max))
            };
            let got = mul_o(a, b);
            assert_eq!((got.lo.to_bits(), got.hi.to_bits()), (expected.lo.to_bits(), expected.hi.to_bits()), "mul_o({a:?}, {b:?})");
        }
    }
}
