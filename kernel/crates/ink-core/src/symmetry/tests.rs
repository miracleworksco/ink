use super::*;
use std::f64::consts::{PI, TAU};

fn xy(g: &mut Graph) -> (NodeId, NodeId) {
    (g.var(Var::X), g.var(Var::Y))
}

fn len2(g: &mut Graph, u: NodeId, v: NodeId) -> NodeId {
    let (u2, v2) = (g.un(UnOp::Square, u), g.un(UnOp::Square, v));
    let s = g.add(u2, v2);
    g.un(UnOp::Sqrt, s)
}

fn modulo(g: &mut Graph, a: NodeId, m: NodeId) -> NodeId {
    let d = g.bin(BinOp::Div, a, m);
    let f = g.un(UnOp::Floor, d);
    let k = g.mul(m, f);
    g.sub(a, k)
}

fn polar_subst(g: &mut Graph, f: NodeId, a: NodeId) -> NodeId {
    let (x, y) = xy(g);
    let r = len2(g, x, y);
    let (c, s) = (g.un(UnOp::Cos, a), g.un(UnOp::Sin, a));
    let (rx, ry) = (g.mul(r, c), g.mul(r, s));
    g.subst(f, &[(Var::X, rx), (Var::Y, ry)])
}

fn rotate_z(g: &mut Graph, rad: f64) -> (NodeId, NodeId) {
    let (x, y) = xy(g);
    let (c, s) = (g.constant(rad.cos()), g.constant(rad.sin()));
    let (cx, sy, cy, sx) = (g.mul(c, x), g.mul(s, y), g.mul(c, y), g.mul(s, x));
    (g.add(cx, sy), g.sub(cy, sx))
}

fn repeat_polar(g: &mut Graph, f: NodeId, n: f64) -> NodeId {
    let (x, y) = xy(g);
    let p = g.constant(2.0 * PI / n);
    let half = g.constant(0.5 * (2.0 * PI / n));
    let at = g.bin(BinOp::Atan2, y, x);
    let shifted = g.add(at, half);
    let m = modulo(g, shifted, p);
    let a = g.sub(m, half);
    polar_subst(g, f, a)
}

fn repeat_polar_deg(g: &mut Graph, f: NodeId, n: f64, pitch: Option<f64>) -> NodeId {
    let (x, y) = xy(g);
    let at = g.bin(BinOp::Atan2, y, x);
    let deg = g.un(UnOp::Deg, at);
    let wedge = match pitch {
        None => {
            let (k, full, half) = (g.constant(n), g.constant(360.0), g.constant(0.5));
            let kd = g.mul(k, deg);
            let s = g.bin(BinOp::Div, kd, full);
            let sh = g.add(s, half);
            let near = g.un(UnOp::Floor, sh);
            let u = g.sub(s, near);
            let uf = g.mul(full, u);
            g.bin(BinOp::Div, uf, k)
        }
        Some(p) => {
            let (pc, half) = (g.constant(p), g.constant(0.5 * p));
            let shifted = g.add(deg, half);
            let m = modulo(g, shifted, pc);
            g.sub(m, half)
        }
    };
    let a = g.un(UnOp::Rad, wedge);
    polar_subst(g, f, a)
}

#[test]
fn a_fold_counted_in_copies_through_degrees_is_exact() {
    let mut g = Graph::new();
    let t = tooth(&mut g);
    for n in [1.0, 2.0, 7.0, 12.0, 45.0, 360.0, 1001.0] {
        let f = repeat_polar_deg(&mut g, t, n, None);
        assert_eq!(turn_symmetry(&g, f), Symmetry { order: Order::Of(n as u64), slack: 0.0 }, "{n}");
    }
    let (twelve, eight) = (repeat_polar_deg(&mut g, t, 12.0, None), repeat_polar_deg(&mut g, t, 8.0, None));
    let both = g.min(twelve, eight);
    assert_eq!(turn_symmetry(&g, both), Symmetry { order: Order::Of(4), slack: 0.0 });
    let radians = repeat_polar(&mut g, t, 6.0);
    let mixed = g.min(twelve, radians);
    // An exact degrees fold (slack 0) and an inexact radian fold (slack > 0) do
    // not share one shifted-rotation angle: no order can be claimed.
    assert_eq!(turn_symmetry(&g, mixed), Symmetry { order: Order::Of(1), slack: 0.0 });
    let odd = repeat_polar_deg(&mut g, t, 7.5, None);
    assert_eq!(order(&g, odd), Order::Of(1));
    let thirty = repeat_polar_deg(&mut g, t, 12.0, Some(30.0));
    assert_eq!(turn_symmetry(&g, thirty), Symmetry { order: Order::Of(12), slack: 0.0 });
    for pitch in [360.0 / 7.0, 359.9] {
        let f = repeat_polar_deg(&mut g, t, 1.0, Some(pitch));
        assert_eq!(order(&g, f), Order::Of(1), "{pitch}");
    }
}

/// A gear drawn the way std.ink draws its involute-external-2d or
/// involute-ring-2d (s = z * deg(atan2(y, x)) / 360, th = |rad of (360
/// (s - floor(s + 0.5)) / z)|, flank cut by a radial field). The
/// outside pattern is two forms of the same wedge: `|th|` for the
/// external gear and `pitch/2 - |th|` for the ring. Both are exact
/// folds of z copies, including the counts (21, 25, 29, 41, 42, 43,
/// 50, 53, 58, 63) that `2 pi / z` rounds just above `2 pi / z`.
fn gear_like(g: &mut Graph, z: f64, ring: bool) -> NodeId {
    let (x, y) = xy(g);
    let at = g.bin(BinOp::Atan2, y, x);
    let deg = g.un(UnOp::Deg, at);
    let (kc, full, half) = (g.constant(z), g.constant(360.0), g.constant(0.5));
    let kd = g.mul(kc, deg);
    let s = g.bin(BinOp::Div, kd, full);
    let sh = g.add(s, half);
    let near = g.un(UnOp::Floor, sh);
    let u = g.sub(s, near);
    let uf = g.mul(full, u);
    let wd = g.bin(BinOp::Div, uf, kc);
    let wr = g.un(UnOp::Rad, wd);
    let th = g.un(UnOp::Abs, wr);
    let r = len2(g, x, y);
    let pitch = g.constant(TAU / z);
    let (five, backlash) = (g.constant(5.0), g.constant(0.3));
    let th = if ring {
        let half_pitch = g.mul(half, pitch);
        g.sub(half_pitch, th)
    } else {
        th
    };
    let flank = g.sub(th, backlash);
    let rth = g.mul(r, flank);
    let rp = g.sub(r, five);
    g.max(rth, rp)
}

#[test]
fn every_integer_z_in_the_degrees_form_gives_an_exact_z_fold() {
    let mut g = Graph::new();
    for z in 2..=64u64 {
        for ring in [false, true] {
            let f = gear_like(&mut g, z as f64, ring);
            let s = turn_symmetry(&g, f);
            assert_eq!(s, Symmetry { order: Order::Of(z), slack: 0.0 }, "z = {z}, ring = {ring}: expected Of({z}) with slack 0.0, got {s:?}");
        }
    }
    // The counts whose f64 2 pi / z lies just over 2 pi / z (so the
    // radian-mod form fails): the degrees form still returns slack 0.
    for &z in &[21u64, 25, 29, 41, 42, 43, 50, 53, 58, 63] {
        for ring in [false, true] {
            let f = gear_like(&mut g, z as f64, ring);
            let s = turn_symmetry(&g, f);
            assert_eq!(s, Symmetry { order: Order::Of(z), slack: 0.0 }, "{z}/{ring}");
        }
    }
    // Union of two gears gives the gcd and keeps slack 0.
    let (twelve, twenty_one) = (gear_like(&mut g, 12.0, false), gear_like(&mut g, 21.0, false));
    let union = g.min(twelve, twenty_one);
    assert_eq!(turn_symmetry(&g, union), Symmetry { order: Order::Of(3), slack: 0.0 });
    // Fractional z is no fold: the exact-path's turns is not whole.
    let frac = gear_like(&mut g, 7.5, false);
    assert_eq!(order(&g, frac), Order::Of(1));
    // A z-count of 1 is a whole turn, which every field keeps.
    let one = gear_like(&mut g, 1.0, false);
    assert_eq!(turn_symmetry(&g, one), Symmetry { order: Order::Of(1), slack: 0.0 });
}

/// Two folds of the same phase (one through degrees, one through
/// radians) are each off by their own error after a turn: combined,
/// the result may change by any amount, so no order is proven.
#[test]
fn two_folds_of_the_same_phase_prove_no_order() {
    let mut g = Graph::new();
    let t = tooth(&mut g);
    let degrees = repeat_polar_deg(&mut g, t, 21.0, None);
    let radians = repeat_polar(&mut g, t, 21.0);
    let both = g.min(degrees, radians);
    assert_eq!(order(&g, both), Order::Of(1));
}

/// Off-period adversarial cases must stay Order::Of(1): a float pitch
/// that is not a whole-turn divisor, a double-fold through the same
/// phase with mismatched offsets, and a phase whose scale factor is a
/// non-rational constant.
#[test]
fn off_period_and_double_folds_stay_order_one() {
    let mut g = Graph::new();
    let t = tooth(&mut g);
    for p in [359.0, 361.0, 100.0, 7.7] {
        let f = repeat_polar_deg(&mut g, t, 1.0, Some(p));
        assert_eq!(order(&g, f), Order::Of(1), "pitch {p}");
    }
    let (x, y) = xy(&mut g);
    let at = g.bin(BinOp::Atan2, y, x);
    let deg = g.un(UnOp::Deg, at);
    // A phase scaled by a non-integer n: n * deg(atan2) / 360 folded at
    // 1.0 has turns = n * 360 / 360 = n, which the exact path rejects
    // unless n is a positive integer.
    let n_non_int = g.constant(12.5);
    let kd = g.mul(n_non_int, deg);
    let full = g.constant(360.0);
    let s = g.bin(BinOp::Div, kd, full);
    let half = g.constant(0.5);
    let sh = g.add(s, half);
    let near = g.un(UnOp::Floor, sh);
    let u = g.sub(s, near);
    let unused = g.mul(full, u);
    assert_eq!(order(&g, unused), Order::Of(1));
}

/// For any remaining radian-mod fold, the slack is strictly inside
/// 1e-9 and `within_the_circle` guards against the counts (21, 25,
/// 29, 41, 42, 43, 50, 53, 58, 63) whose rounded pitch overruns it:
/// those folds return Order::Of(1) rather than claiming an order
/// they cannot hold. For the counts that do fold, the slack bound is
/// within 1e-13.
#[test]
fn the_radian_fold_rejects_the_counts_whose_pitch_overruns() {
    let mut g = Graph::new();
    let t = tooth(&mut g);
    let overruns: &[u32] = &[21, 25, 29, 41, 42, 43, 50, 53, 58, 63];
    for n in 2..=64u32 {
        let f = repeat_polar(&mut g, t, n as f64);
        let s = turn_symmetry(&g, f);
        if overruns.contains(&n) {
            assert_eq!(s.order, Order::Of(1), "{n} overruns; must be rejected");
            assert_eq!(s.slack, 0.0, "{n} rejected => slack 0");
        } else {
            assert_eq!(s.order, Order::Of(n as u64), "{n}");
            assert!(s.slack >= 0.0 && s.slack < 1e-13, "{n}: {s:?}");
        }
    }
}

#[test]
fn a_non_fixed_atan2_coefficient_proves_no_order_in_fold_or_periodic() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let z = g.var(Var::Z);
    let one = g.constant(1.0);
    let inf = g.constant(f64::INFINITY);
    let c = g.select(z, one, inf);
    let (cx, cy) = (g.mul(c, x), g.mul(c, y));
    let at = g.bin(BinOp::Atan2, cy, cx);
    let deg = g.un(UnOp::Deg, at);
    let three = g.constant(3.0);
    let full = g.constant(360.0);
    let half = g.constant(0.5);
    let kd = g.mul(three, deg);
    let s = g.bin(BinOp::Div, kd, full);
    let sh = g.add(s, half);
    let near = g.un(UnOp::Floor, sh);
    let rem = g.sub(s, near);
    let folded = g.un(UnOp::Abs, rem);
    assert_eq!(order(&g, folded), Order::Of(1));
    let triple = g.mul(three, at);
    let wave = g.un(UnOp::Cos, triple);
    assert_eq!(order(&g, wave), Order::Of(1));
}

fn tooth(g: &mut Graph) -> NodeId {
    let (x, y) = xy(g);
    let five = g.constant(5.0);
    let dx = g.sub(x, five);
    let (ax, ay) = (g.un(UnOp::Abs, dx), g.un(UnOp::Abs, y));
    let (one, half) = (g.constant(1.0), g.constant(0.5));
    let (qx, qy) = (g.sub(ax, one), g.sub(ay, half));
    g.max(qx, qy)
}

fn order(g: &Graph, f: NodeId) -> Order {
    turn_symmetry(g, f).order
}

#[test]
fn a_centred_box_keeps_a_half_turn() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let z = g.var(Var::Z);
    let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
    let (a, b, c) = (g.constant(200.0), g.constant(150.0), g.constant(100.0));
    let (qx, qy, qz) = (g.sub(ax, a), g.sub(ay, b), g.sub(az, c));
    let m = g.max(qx, qy);
    let bx = g.max(m, qz);
    assert_eq!(order(&g, bx), Order::Of(2));
    let (u, v) = rotate_z(&mut g, 17f64.to_radians());
    let turned = g.subst(bx, &[(Var::X, u), (Var::Y, v)]);
    assert_eq!(order(&g, turned), Order::Of(2));
    let xy_ = g.mul(x, y);
    assert_eq!(order(&g, xy_), Order::Of(2));
    let one = g.constant(1.0);
    let moved = g.sub(x, one);
    let off = g.subst(bx, &[(Var::X, moved)]);
    assert_eq!(order(&g, off), Order::Of(1));
    let lone = tooth(&mut g);
    assert_eq!(order(&g, lone), Order::Of(1));
    let t = tooth(&mut g);
    let three = repeat_polar(&mut g, t, 3.0);
    let both = g.min(bx, three);
    assert_eq!(order(&g, both), Order::Of(1));
}

#[test]
fn round_fields_keep_every_turn() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let z = g.var(Var::Z);
    let r = len2(&mut g, x, y);
    let three = g.constant(3.0);
    let dr = g.sub(r, three);
    let dz = g.un(UnOp::Abs, z);
    let cyl = g.bin(BinOp::Emax, dr, dz);
    assert_eq!(order(&g, cyl), Order::Every);
    let (u, v) = rotate_z(&mut g, PI / 6.0);
    let nu = g.neg(u);
    let turned = g.subst(cyl, &[(Var::X, nu), (Var::Y, v)]);
    assert_eq!(order(&g, turned), Order::Every);
    let moved = g.sub(x, three);
    let off = g.subst(cyl, &[(Var::X, moved)]);
    assert_eq!(order(&g, off), Order::Of(1));
    let squashed = g.mul(three, x);
    let oval = g.subst(cyl, &[(Var::X, squashed)]);
    assert_eq!(order(&g, oval), Order::Of(1));
    assert_eq!(order(&g, x), Order::Of(1));
    let two = g.constant(2.0);
    let flat = g.sub(x, two);
    let d = g.max(cyl, flat);
    assert_eq!(order(&g, d), Order::Of(1));
}

#[test]
fn a_ring_written_by_its_tooth_count_keeps_a_tooth_of_turn() {
    let mut g = Graph::new();
    let ring = |g: &mut Graph, n: f64| {
        let (x, y) = xy(g);
        let (at, turn, n) = (g.bin(BinOp::Atan2, y, x), g.constant(0.1), g.constant(n));
        let a = g.sub(at, turn);
        let phase = g.mul(n, a);
        let (c, s) = (g.un(UnOp::Cos, phase), g.un(UnOp::Sin, phase));
        let wave = g.bin(BinOp::Atan2, c, s);
        let (r, five) = (len2(g, x, y), g.constant(5.0));
        let d = g.sub(r, five);
        g.sub(d, wave)
    };
    let (twenty, back, half) = (ring(&mut g, 20.0), ring(&mut g, -6.0), ring(&mut g, 2.5));
    assert_eq!(order(&g, twenty), Order::Of(20));
    assert_eq!(order(&g, back), Order::Of(6));
    assert_eq!(order(&g, half), Order::Of(1));
    let (x, two) = (g.var(Var::X), g.constant(2.0));
    let flat = g.sub(x, two);
    let keyed = g.max(twenty, flat);
    assert_eq!(order(&g, keyed), Order::Of(1));
}

#[test]
fn a_fixed_product_is_its_float_not_its_factors() {
    // (p a) b and p b are floats of params and constants: at p = 1e-200 the first
    // underflows to 0 while the second is 1e100.
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let p = g.var(Var::Param(0));
    let (a, b, c) = (g.constant(1e-200), g.constant(1e300), g.constant(1e100));
    let pa = g.mul(p, a);
    let pab = g.mul(pa, b);
    let xk = g.mul(x, pab);
    let u = g.mul(xk, c);
    let pb = g.mul(p, b);
    let yk = g.mul(y, pb);
    let yka = g.mul(yk, a);
    let v = g.mul(yka, c);
    let r = len2(&mut g, u, v);
    assert_eq!(order(&g, r), Order::Of(1));
    let (xp, yp) = (g.mul(x, p), g.mul(y, p));
    let (xpa, ypb) = (g.mul(xp, a), g.mul(yp, b));
    let (u, v) = (g.mul(xpa, b), g.mul(ypb, a));
    let r = len2(&mut g, u, v);
    assert_eq!(order(&g, r), Order::Every);
    let (u, v) = (g.mul(x, pab), g.mul(pab, y));
    let r = len2(&mut g, u, v);
    assert_eq!(order(&g, r), Order::Every);
}

#[test]
fn folds_give_their_count_and_unions_the_gcd() {
    let mut g = Graph::new();
    let t = tooth(&mut g);
    assert_eq!(order(&g, t), Order::Of(1));
    for n in [1.0, 2.0, 7.0, 12.0, 45.0, 360.0] {
        let f = repeat_polar(&mut g, t, n);
        let s = turn_symmetry(&g, f);
        assert_eq!(s.order, Order::Of(n as u64), "{n}");
        if n > 1.0 {
            let p = 2.0 * PI / n;
            assert!(s.slack >= (n * p - TAU).abs() && s.slack < 1e-13, "{n}: {}", s.slack);
        }
    }
    let (twelve, eight) = (repeat_polar(&mut g, t, 12.0), repeat_polar(&mut g, t, 8.0));
    let both = g.min(twelve, eight);
    assert_eq!(order(&g, both), Order::Of(1));
    let odd = repeat_polar(&mut g, t, 7.5);
    assert_eq!(order(&g, odd), Order::Of(1));
    let (x, y) = xy(&mut g);
    let at = g.bin(BinOp::Atan2, y, x);
    let p = g.constant(2.0 * PI / 12.0);
    let cell = g.bin(BinOp::Div, at, p);
    let cell = g.un(UnOp::Floor, cell);
    let folded = modulo(&mut g, at, p);
    assert_eq!([at, cell, folded].map(|f| order(&g, f)), [Order::Of(1), Order::Of(1), Order::Of(12)]);
}

/// An exact 2-fold (`|x|`) and an inexact 2-fold (`atan2(y, x) mod (pi - 4e-10)`)
/// have DIFFERENT shifted-rotation angles: the exact fold is invariant only at
/// angle pi exactly, the inexact fold only at angle pi - 4e-10 (modulo its own
/// slack). No single rotation leaves both invariant, so the composite
/// `|x| + M - 1e-10` holds no order.
#[test]
fn an_exact_fold_and_an_inexact_fold_prove_no_order() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let e = g.un(UnOp::Abs, x);
    let at = g.bin(BinOp::Atan2, y, x);
    let p = g.constant(PI - 4e-10);
    let m = modulo(&mut g, at, p);
    let sum = g.add(e, m);
    let tiny = g.constant(1e-10);
    let composite = g.sub(sum, tiny);
    assert_eq!(turn_symmetry(&g, composite), Symmetry { order: Order::Of(1), slack: 0.0 });
}

/// A non-finite coefficient like `inf * x` collapses atan2 to a value that does
/// not advance with its input: at (1, 1) it reads 45 degrees, at a 120-degree
/// turn to (-1.366, 0.366) it reads 135 degrees (quadrant II), so an absolute
/// 3-copy fold around it reads 3/8 vs 1/8 of a period. No order can be claimed.
#[test]
fn a_non_finite_atan2_coefficient_proves_no_order() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let inf = g.constant(f64::INFINITY);
    let (ix, iy) = (g.mul(inf, x), g.mul(inf, y));
    let at = g.bin(BinOp::Atan2, iy, ix);
    let three = 3.0;
    let (p, half) = (g.constant(2.0 * PI / three), g.constant(PI / three));
    let shifted = g.add(at, half);
    let m = modulo(&mut g, shifted, p);
    let a = g.sub(m, half);
    let fold = g.un(UnOp::Abs, a);
    assert_eq!(order(&g, fold), Order::Of(1));
    // And via `atan2(inf * y, inf * x)` combined with a tooth as a 3-copy polar
    // repeat: the fold still returns Order::Of(1).
    let t = tooth(&mut g);
    let f = polar_subst(&mut g, t, a);
    assert_eq!(order(&g, f), Order::Of(1));
}

/// Two folds of pi + e overrun the circle by 2 e: the fold's first e is read by
/// the +x axis and never across the seam, so what is there (a blade e / 2 wide)
/// has no copy at -x, and no slack turns a point onto one. Two of pi - e fall
/// short, and what the seam cuts is within 2 e of what is there.
#[test]
fn a_fold_whose_pitch_overruns_the_circle_is_no_fold_of_it() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let at = g.bin(BinOp::Atan2, y, x);
    let fold = |g: &mut Graph, pitch: f64| {
        let p = g.constant(pitch);
        modulo(g, at, p)
    };
    let (over, under) = (fold(&mut g, PI + 4e-10), fold(&mut g, PI - 4e-10));
    assert_eq!(order(&g, over), Order::Of(1));
    let s = turn_symmetry(&g, under);
    assert!(s.order == Order::Of(2) && s.slack >= 8e-10 && s.slack < 1e-9, "{s:?}");
    // A float nearest 2 pi / n is over it for some n (21, 29) and under for others.
    for n in 1..=64u32 {
        let pitch = TAU / n as f64;
        let f = fold(&mut g, pitch);
        let exact = |m: f64| num_rational::BigRational::from_float(m).expect("finite");
        // 2 pi between two rationals 1e-30 apart.
        let tau = exact(TAU) + exact(2.4492935982947064e-16);
        let within = exact(pitch) * exact(n as f64) <= tau;
        assert_eq!(order(&g, f), if within { Order::Of(n as u64) } else { Order::Of(1) }, "{n}");
        assert_eq!(within, ![21, 25, 29, 41, 42, 43, 50, 53, 58, 63].contains(&n), "{n}");
    }
}

/// 2 pi / n as a float is over its share of the circle for 171 counts to 720:
/// none has a turn symmetry, each a cover of order n, under 1e-14 of slack. The
/// cover has none of its own (two folds), and none of its own cover.
#[test]
fn every_count_whose_pitch_overruns_has_a_cover_of_its_count() {
    let exact = |m: f64| num_rational::BigRational::from_float(m).expect("finite");
    let (mut g, mut over) = (Graph::new(), Vec::new());
    let t = tooth(&mut g);
    for n in 1..=720u64 {
        let f = repeat_polar(&mut g, t, n as f64);
        let within = exact(TAU / n as f64) * exact(n as f64) <= exact(TAU) + exact(2.4492935982947064e-16);
        if within {
            assert!(cover(&mut g, f).is_none(), "{n}");
            continue;
        }
        over.push(n);
        assert_eq!(turn_symmetry(&g, f), Symmetry { order: Order::Of(1), slack: 0.0 }, "{n}");
        let c = cover(&mut g, f).unwrap_or_else(|| panic!("{n} has a cover"));
        let (s, sym) = (c.shape, c.symmetry);
        let e = n as f64 * (TAU / n as f64) - TAU;
        assert!(sym.order == Order::Of(n) && sym.slack >= e + 2.5e-16 && sym.slack < 1e-14, "{n}: {sym:?}");
        assert!(order(&g, s) == Order::Of(1) && cover(&mut g, s).is_none(), "{n}");
        assert_eq!(read_on(&mut g, f, &c.folds, c.by), c.other, "{n}");
    }
    assert_eq!((over.len(), &over[..7]), (171, &[21, 25, 29, 41, 42, 43, 50][..]));
}

/// One blade, 2e-10 rad wide, in the first 8e-10 of a fold of pi + 4e-10: the
/// fold reads it at +x and the seam cuts its copy at -x off. The cover has it
/// there, and every point of f turned by P is in the cover, there too.
#[test]
fn the_cover_has_the_blade_the_seam_cuts_off() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let at = g.bin(BinOp::Atan2, y, x);
    let pitch = PI + 4e-10;
    let p = g.constant(pitch);
    let c = modulo(&mut g, at, p);
    let r = len2(&mut g, x, y);
    let (mid, half, ten, forty) = (g.constant(2e-10), g.constant(1e-10), g.constant(10.0), g.constant(40.0));
    let off = g.sub(c, mid);
    let off = g.un(UnOp::Abs, off);
    let (wide, edge) = (g.mul(r, off), g.mul(r, half));
    let blade = g.sub(wide, edge);
    let (outer, inner) = (g.sub(r, forty), g.sub(ten, r));
    let blade = g.max(blade, outer);
    let f = g.max(blade, inner);
    assert_eq!(order(&g, f), Order::Of(1));
    let Cover { shape: s, symmetry: sym, .. } = cover(&mut g, f).expect("a cover");
    assert!(sym.order == Order::Of(2) && sym.slack >= 8e-10 && sym.slack < 1e-9, "{sym:?}");
    let (tf, ts) = (crate::tape::Tape::new(&g, f), crate::tape::Tape::new(&g, s));
    let ctx = crate::eval::Ctx::new(0.0, Vec::new());
    let read = |tape: &crate::tape::Tape, a: f64| crate::eval::eval_point(tape, &ctx, [25.0 * a.cos(), 25.0 * a.sin(), 0.0]);
    // 2e-10 turned by P is -pi + 6e-10: past the seam, where f reads 1e-9.
    let seam = 2e-10 + pitch - TAU;
    assert!(read(&tf, 2e-10) < 0.0 && read(&tf, seam) > 0.0 && read(&ts, seam) < 0.0);
    for i in 0..=4000 {
        let a = -PI + i as f64 * (TAU / 4000.0) + 1e-11;
        for (j, turned) in [(0, a), (1, a + pitch)] {
            let turned = if turned > PI { turned - TAU } else { turned };
            assert!(read(&ts, turned) <= read(&tf, a) + 1e-6, "{a} by {j}");
        }
    }
    // Read through anything else, the angle leaves f no fold: no cover.
    let wave = g.un(UnOp::Cos, at);
    let waved = g.min(f, wave);
    assert!(cover(&mut g, waved).is_none());
    let (twice, exact) = (g.constant(PI / 2.0 + 2e-10), g.un(UnOp::Abs, x));
    let quarter = modulo(&mut g, at, twice);
    let (two, with_exact) = (g.min(f, quarter), g.min(f, exact));
    assert!(cover(&mut g, two).is_none() && cover(&mut g, with_exact).is_none());
}

/// Proofs read a shape in real numbers (an interval bound holds for the real
/// result). Two blades floats lose after a half turn, in a fold of pi + 4e-10
/// on a ring about r = 1: one 2^-55 wide at bearing 2^-55 (an angle near pi is
/// a multiple of 2^-51), and one 0.5 wide about 1 in the fold of the angle read
/// 2^53 on (which rounds it to an even integer). Read as floats, nothing of the
/// cover lies within the charge of the blade turned; nor, at the first's scale,
/// of the same blade in a fold of pi - 4e-10, which `turn_symmetry` repeats. In
/// real numbers each blade turned is within the charge of the cover's solid, and
/// its interval bound there is never clear.
#[test]
fn a_cover_holds_in_real_numbers_where_floats_lose_the_blade() {
    type Q = num_rational::BigRational;
    let q = |x: f64| Q::from_float(x).expect("finite");
    let to_f64 = |x: &Q| x.numer().to_string().parse::<f64>().unwrap() / x.denom().to_string().parse::<f64>().unwrap();
    // pi to 62 places: within 1e-62 of it.
    let pi: Q = format!("314159265358979323846264338327950288419716939937510582097494459/1{}", "0".repeat(62)).parse().unwrap();
    let window = |mut u: Q| {
        while u > pi {
            u -= &pi + &pi;
        }
        while u <= -&pi {
            u += &pi + &pi;
        }
        u
    };
    let fold = |u: Q, p: &Q| {
        let m = (&u / p).floor();
        u - p * m
    };
    let blade = |g: &mut Graph, pitch: f64, h: f64, centre: f64, half: f64| {
        let (x, y) = xy(g);
        let at = g.bin(BinOp::Atan2, y, x);
        let a = match h {
            0.0 => at,
            h => {
                let h = g.constant(h);
                g.add(at, h)
            }
        };
        let p = g.constant(pitch);
        let m = modulo(g, a, p);
        let (c, w) = (g.constant(centre), g.constant(half));
        let off = g.sub(m, c);
        let off = g.un(UnOp::Abs, off);
        let blade = g.sub(off, w);
        let r = len2(g, x, y);
        let (one, quarter) = (g.constant(1.0), g.constant(0.25));
        let ring = g.sub(r, one);
        let ring = g.un(UnOp::Abs, ring);
        let ring = g.sub(ring, quarter);
        g.max(blade, ring)
    };
    let ctx = crate::eval::Ctx::new(0.0, Vec::new());
    let point = |a: f64| [a.cos(), a.sin(), 0.0];
    let tiny = 2f64.powi(-55);
    let over = 3.141592653989793;
    for (h, centre, half, seen) in [(0.0, tiny, tiny / 4.0, tiny), (2f64.powi(53), 1.0, 0.25, 0.8)] {
        let mut g = Graph::new();
        let f = blade(&mut g, over, h, centre, half);
        assert_eq!(order(&g, f), Order::Of(1));
        let c = cover(&mut g, f).expect("a cover");
        assert_eq!(c.symmetry.order, Order::Of(2));
        let (tf, ts) = (crate::tape::Tape::new(&g, f), crate::tape::Tape::new(&g, c.shape));
        // The charge: 2 r slack along the ring, r no more than 1.25.
        let charge = 2.0 * c.symmetry.slack;
        // As floats: the blade read at `seen`, and nothing of the cover within the
        // charge of it turned half a turn.
        assert!(crate::eval::eval_point(&tf, &ctx, point(seen)) < 0.0, "{h}");
        for i in -64..=64 {
            let a = seen + PI + i as f64 * charge / 64.0;
            assert!(crate::eval::eval_point(&ts, &ctx, point(a)) > 0.0, "{h}: {a}");
        }
        // In real numbers: each middle of a blade, u + h = centre + m P within the
        // circle, turned by pi, is within the charge of one of f or f' (a + by).
        let (p, h, centre, by) = (q(over), q(h), q(centre), q(c.by));
        let middles = |shift: &Q| -> Vec<Q> {
            let m0 = ((&h + shift - &centre - &pi) / &p).floor();
            (0..4).map(|i| &centre - &h - shift + &p * (&m0 + Q::from_integer(i.into()))).filter(|u| *u > -&pi && *u <= pi).collect()
        };
        let mine = middles(&Q::from_integer(0.into()));
        assert!(!mine.is_empty());
        for u in mine {
            assert_eq!(fold(&u + &h, &p), centre);
            let turned = window(&u + &pi);
            let near = [Q::from_integer(0.into()), by.clone()]
                .iter()
                .flat_map(&middles)
                .map(|v| {
                    let d = window(&v - &turned);
                    if d < Q::from_integer(0.into()) { -d } else { d }
                })
                .min()
                .expect("a blade");
            assert!(near <= q(charge), "{}: {} over {charge}", to_f64(&u), to_f64(&near));
            // What a proof reads about the blade turned: never clear.
            let b = point(to_f64(&turned)).map(|x| I::new(x - 1.25 * charge, x + 1.25 * charge));
            assert!(crate::eval::eval_interval(&ts, &ctx, b, None).lo < 0.0, "{}", to_f64(&u));
        }
    }
    // Read as floats, a fold that falls short loses the first blade at the same
    // scale, though `turn_symmetry` repeats it (in real numbers, by its slack).
    let mut g = Graph::new();
    let f = blade(&mut g, 3.141592653189793, 0.0, tiny, tiny / 4.0);
    let sym = turn_symmetry(&g, f);
    assert_eq!(sym.order, Order::Of(2));
    let tf = crate::tape::Tape::new(&g, f);
    assert!(crate::eval::eval_point(&tf, &ctx, point(tiny)) < 0.0);
    for i in -64..=64 {
        let a = tiny + PI + i as f64 * sym.slack / 32.0;
        assert!(crate::eval::eval_point(&tf, &ctx, point(a)) > 0.0, "{a}");
    }
}

/// sin(mod(atan2 + 2, P)) - sin(2) as a float: at (1, 0, 0) the fold reads 2 exactly,
/// and the real value is -1.4e-17, under the float sin(2). Every bound of the shape
/// and of its cover (whose copy is 3.3e-10 there) holds it: sin is four ulps out.
#[test]
fn a_cover_is_bounded_at_the_real_value_a_float_point_rounds_away() {
    let mut g = Graph::new();
    let (x, y) = xy(&mut g);
    let at = g.bin(BinOp::Atan2, y, x);
    let two = g.constant(2.0);
    let a = g.add(at, two);
    let p = g.constant(3.141592653989793);
    let m = modulo(&mut g, a, p);
    let s = g.un(UnOp::Sin, m);
    let c = g.constant(0.9092974268256817);
    let f = g.sub(s, c);
    let cover = cover(&mut g, f).expect("a cover");
    assert_eq!(cover.symmetry.order, Order::Of(2));
    let ctx = crate::eval::Ctx::new(0.0, Vec::new());
    for root in [f, cover.shape] {
        let tape = crate::tape::Tape::new(&g, root);
        for w in [0.0, 1e-300, 1e-17, 1e-12] {
            let b = [I::new(1.0 - w, 1.0 + w), I::new(-w, w), I::new(-w, w)];
            let mut choices = vec![crate::tape::BOTH; tape.code.len()];
            for bound in [crate::eval::eval_interval(&tape, &ctx, b, None), crate::eval::eval_interval(&tape, &ctx, b, Some(&mut choices))] {
                assert!(bound.lo < -1.5e-17 && bound.hi >= 0.0, "{root} {w}: {bound:?}");
            }
        }
    }
}

fn ring(g: &mut Graph, n: f64, cx: f64, speed: f64, s: NodeId) -> (NodeId, NodeId) {
    let (x, y) = xy(g);
    let c = g.constant(cx);
    let qx = g.sub(x, c);
    let a = g.bin(BinOp::Atan2, y, qx);
    let r = g.constant(n * 2.0 / TAU);
    let station = g.mul(r, a);
    let k = g.constant(speed);
    let moved = g.mul(k, s);
    let d = g.sub(station, moved);
    let w = g.constant(PI);
    let ph = g.mul(w, d);
    let cos = g.un(UnOp::Cos, ph);
    let rho = len2(g, qx, y);
    let dr = g.sub(rho, r);
    let ar = g.un(UnOp::Abs, dr);
    let half = g.constant(0.5);
    let radial = g.sub(ar, half);
    let nine = g.constant(0.9);
    let ac = g.un(UnOp::Neg, cos);
    let along = g.add(ac, nine);
    let tooth = g.max(radial, along);
    (g.max(tooth, qx), tooth)
}

#[test]
fn a_ring_of_teeth_running_with_its_drive_is_carried() {
    let mut g = Graph::new();
    let drive = Some(Var::Param(0));
    let u = g.var(Var::Param(0));
    let three = g.constant(3.0);
    let s = g.mul(three, u);
    let r = 40.0 / TAU;
    for cx in [0.0, 430.0] {
        let (cut, tooth) = ring(&mut g, 20.0, cx, 1.0, s);
        let c = carried(&g, cut, [cx, 0.0], drive);
        let k = c.coupling.expect("carried");
        let ([(d, cs)], n) = (&k.drives[..], 20.0) else { panic!("{:?}", k.drives) };
        let rate = -k.k.mid() / cs.mid();
        assert!(g.depends_on(*d, |v| v == Var::Param(0)) && k.k.lo <= n && n <= k.k.hi && (rate - r).abs() < 1e-12, "{k:?}");
        assert!(k.seam > 0.0 && k.seam < 1e-12, "{}", k.seam);
        let tape = crate::tape::Tape::new(&g, tooth);
        let at = |u: f64| crate::eval::Ctx { t: 0.0, params: vec![u], t_span: None, p_spans: Default::default() };
        for i in 0..200 {
            let (b, u0) = (0.37 * i as f64 - 30.0, 0.11 * i as f64);
            let p = [cx + r * (0.05 * i as f64).cos(), r * (0.05 * i as f64).sin(), 0.0];
            let q = [cx + (p[0] - cx) * b.cos() - p[1] * b.sin(), (p[0] - cx) * b.sin() + p[1] * b.cos(), 0.0];
            let (f, h) = (crate::eval::eval_point(&tape, &at(u0), p), crate::eval::eval_point(&tape, &at(u0 + rate * b / 3.0), q));
            assert!((f - h).abs() < 1e-9, "{b} {u0}: {f} {h}");
        }
        assert!(carried(&g, cut, [cx + 1.0, 0.0], drive).coupling.is_none());
        assert!(carried(&g, cut, [cx, 0.0], None).invariant.iter().all(|&n| n != tooth));
    }
    let (odd, _) = ring(&mut g, 20.5, 0.0, 1.0, s);
    assert!(carried(&g, odd, [0.0, 0.0], drive).coupling.is_none());
    let zero = g.constant(0.0);
    let (still, _) = ring(&mut g, 20.0, 0.0, 1.0, zero);
    assert!(carried(&g, still, [0.0, 0.0], drive).coupling.is_none());
    let (x, y) = xy(&mut g);
    let teeth = |g: &mut Graph, a: NodeId| {
        let (ax, ay) = (g.mul(a, x), g.mul(a, y));
        let angle = g.bin(BinOp::Atan2, ay, ax);
        let twenty = g.constant(20.0);
        let k = g.mul(twenty, angle);
        let ph = g.sub(k, s);
        g.un(UnOp::Cos, ph)
    };
    let (two, param) = (g.constant(2.0), g.var(Var::Param(1)));
    let (by_two, by_param) = (teeth(&mut g, two), teeth(&mut g, param));
    assert!(carried(&g, by_two, [0.0, 0.0], drive).coupling.is_some() && carried(&g, by_param, [0.0, 0.0], drive).coupling.is_none());
}
