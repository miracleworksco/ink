//! Switches written apart: split together only where proven one switch, and
//! every pairing of branches some real point has stays in the bound.

mod overflow;

use super::cases::{Monotone, cases};
use super::cases_tests::{Rng, VARS, q};
use super::poly::Reader;
use super::{Ctx, ParamSpans, eval_interval_cases, eval_point, span_mid};
use crate::graph::{BinOp, Graph, NodeId, UnOp, Var};
use crate::interval::I;
use crate::tape::Tape;
use num_rational::BigRational as Q;

fn over_t(span: (f64, f64)) -> Ctx {
    Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![]) }
}

const ORIGIN: [I; 3] = [I { lo: 0.0, hi: 0.0 }; 3];

/// The sum, over the selects, of `lo` where its condition is negative and `hi`
/// elsewhere.
fn steps(g: &mut Graph, sel: &[(NodeId, f64, f64)]) -> NodeId {
    let mut f = g.constant(0.0);
    for &(c, lo, hi) in sel {
        let (l, h) = (g.constant(lo), g.constant(hi));
        let s = g.select(c, l, h);
        f = g.bin(BinOp::Add, f, s);
    }
    f
}

fn bound(g: &mut Graph, sel: &[(NodeId, f64, f64)], ctx: &Ctx, b: [I; 3]) -> I {
    let f = steps(g, sel);
    eval_interval_cases(&Tape::new(g, f), ctx, b)
}

/// 0 + 1 or 1 + 0 by one switch, were the two conditions one.
fn sum_of(g: &mut Graph, c: NodeId, d: NodeId) -> Tape {
    let f = steps(g, &[(c, 0.0, 1.0), (d, 1.0, 0.0)]);
    Tape::new(g, f)
}

/// k v^2 - c and k v - c.
fn square_less(g: &mut Graph, v: NodeId, k: f64, c: f64) -> NodeId {
    let (k, c) = (g.constant(k), g.constant(c));
    let kv = g.bin(BinOp::Mul, k, v);
    let kvv = g.bin(BinOp::Mul, kv, v);
    g.bin(BinOp::Sub, kvv, c)
}

fn line_less(g: &mut Graph, v: NodeId, k: f64, c: f64) -> NodeId {
    let (k, c) = (g.constant(k), g.constant(c));
    let kv = g.bin(BinOp::Mul, k, v);
    g.bin(BinOp::Sub, kv, c)
}

#[test]
fn a_square_switches_with_its_factor_at_a_root_no_float_is() {
    for var in [Var::T, Var::Param(0), Var::X] {
        let scope = |span: (f64, f64)| match var {
            Var::T => (over_t(span), ORIGIN),
            Var::Param(_) => (Ctx { p_spans: ParamSpans::new([(0, span)]), ..Ctx::new(0.0, vec![span_mid(span)]) }, ORIGIN),
            _ => (Ctx::new(0.0, vec![]), [I::new(span.0, span.1), I::point(0.0), I::point(0.0)]),
        };
        let mut g = Graph::new();
        let v = g.var(var);
        // 9v^2 - 1 is (3v - 1)(3v + 1): one switch with 3v - 1 where 3v + 1 keeps a sign.
        let (square, line) = (square_less(&mut g, v, 9.0, 1.0), line_less(&mut g, v, 3.0, 1.0));
        let (ctx, b) = scope((0.0, 1.0));
        assert_eq!(bound(&mut g, &[(square, 0.0, 1.0), (line, 1.0, 0.0)], &ctx, b), I::point(1.0), "{var:?}");
        assert_eq!(bound(&mut g, &[(line, 0.0, 1.0), (square, 1.0, 0.0)], &ctx, b), I::point(1.0), "{var:?}");
        // 1 - 9v^2 has the other sign: both second only at the root.
        let one = g.constant(1.0);
        let nine_vv = g.bin(BinOp::Add, square, one);
        let falling = g.bin(BinOp::Sub, one, nine_vv);
        assert_eq!(bound(&mut g, &[(falling, 0.0, 1.0), (line, 0.0, 1.0)], &ctx, b), I::new(1.0, 2.0), "{var:?}");
        // Over a span holding -1/3 the square is positive below it, where the line
        // is negative: 1 + 1.
        let (ctx, b) = scope((-1.0, 1.0));
        assert_eq!(bound(&mut g, &[(square, 0.0, 1.0), (line, 1.0, 0.0)], &ctx, b), I::new(0.0, 2.0), "{var:?}");
        // (2v)^2 - 9 and 2v - 3 at 3/2; the cofactor 2v + 3 is negative below -3/2.
        let (square, line) = (square_less(&mut g, v, 4.0, 9.0), line_less(&mut g, v, 2.0, 3.0));
        let (ctx, b) = scope((1.0, 2.0));
        assert_eq!(bound(&mut g, &[(square, 0.0, 1.0), (line, 1.0, 0.0)], &ctx, b), I::point(1.0), "{var:?}");
        let (ctx, b) = scope((-4.0, -2.0));
        assert_eq!(bound(&mut g, &[(square, 0.0, 1.0), (line, 0.0, 1.0)], &ctx, b), I::point(1.0), "{var:?}");
    }
}

#[test]
fn a_square_a_rounding_from_its_factor_keeps_the_pairing_between() {
    // 0.25 t^2 - 0.01 and 0.5 t - 0.1 share 0.2 in decimals; in floats 0.1^2 is
    // not 0.01, so at the line's root the square has a sign of its own.
    let mut g = Graph::new();
    let t = g.var(Var::T);
    for (k, c, kl, cl) in [(0.25, 0.01, 0.5, 0.1), (9.0, 1.0f64.next_up(), 3.0, 1.0), (9.0, 1.0, 3.0, 1.0f64.next_down()), (1.0, 1.0 / 9.0, 3.0, 1.0)] {
        let (square, line) = (square_less(&mut g, t, k, c), line_less(&mut g, t, kl, cl));
        let root = q(cl) / q(kl);
        let there = q(k) * &root * &root - q(c);
        assert_ne!(there, q(0.0));
        // Before both roots 0 + 0, after both 1 + 1.
        let v = bound(&mut g, &[(square, 0.0, 1.0), (line, 0.0, 1.0)], &over_t((0.0, 1.0)), ORIGIN);
        assert!(v.contains(0.0) && v.contains(2.0), "{k} t^2 - {c}, {kl} t - {cl}: {v:?}");
        // The line's branches turned: 1 outside the roots. Strictly between them one
        // has switched alone: the square, positive at the line's root, its own root
        // before it (1 + 1), or the line (0 + 0).
        let v = bound(&mut g, &[(square, 0.0, 1.0), (line, 1.0, 0.0)], &over_t((0.0, 1.0)), ORIGIN);
        let between = if there > q(0.0) { 2.0 } else { 0.0 };
        assert!(v.contains(between) && v.contains(1.0), "{k} t^2 - {c}, {kl} t - {cl}: {v:?}");
    }
}

#[test]
fn roots_apart_keep_the_pairing_between_them_and_no_other() {
    let ctx = over_t((0.0, 1.0));
    for (first, second) in [(0.3, 0.3 + 1e-6), (0.3, 0.3 + 1e-15), (0.3, 0.3f64.next_up()), (0.75, 0.75f64.next_up())] {
        assert!(first < second);
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let (a, b) = (line_less(&mut g, t, 1.0, first), line_less(&mut g, t, 1.0, second));
        // Before both 0 + 1, between them 1 + 1, after both 1 + 0: never 0 + 0.
        assert_eq!(bound(&mut g, &[(a, 0.0, 1.0), (b, 1.0, 0.0)], &ctx, ORIGIN), I::new(1.0, 2.0), "{first} {second}");
        assert_eq!(bound(&mut g, &[(b, 1.0, 0.0), (a, 0.0, 1.0)], &ctx, ORIGIN), I::new(1.0, 2.0), "{first} {second}");
        // One falling: b's sign turned, its branches too.
        let c = g.constant(second);
        let falling = g.bin(BinOp::Sub, c, t);
        assert_eq!(bound(&mut g, &[(a, 0.0, 1.0), (falling, 0.0, 1.0)], &ctx, ORIGIN), I::new(1.0, 2.0), "{first} {second}");
    }
    // Curved: 9t^2 - c at sqrt(c)/3 beside 3t - 1 at 1/3. Between the roots the
    // earlier has switched alone; the later never has.
    for (c, apart) in [(1.0 + 1e-15, false), (1.0 + 1e-6, true), (1.0 - 1e-6, true)] {
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let (square, line) = (square_less(&mut g, t, 9.0, c), line_less(&mut g, t, 3.0, 1.0));
        let v = bound(&mut g, &[(square, 1.0, 0.0), (line, 0.0, 1.0)], &ctx, ORIGIN);
        let between = if c > 1.0 { I::new(1.0, 2.0) } else { I::new(0.0, 1.0) };
        assert!(v.lo <= between.lo && between.hi <= v.hi, "{c}: {v:?}");
        if apart {
            assert_eq!(v, between, "{c}");
        }
    }
    // Within an ulp: 3t - 1 at 1/3, t - fl(1/3) below it; between them 0 + 0.
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let (a, b) = (line_less(&mut g, t, 3.0, 1.0), line_less(&mut g, t, 1.0, 1.0 / 3.0));
    let v = bound(&mut g, &[(a, 0.0, 1.0), (b, 1.0, 0.0)], &ctx, ORIGIN);
    assert!(v.contains(0.0) && v.contains(1.0), "{v:?}");
}

#[test]
fn a_pairing_between_near_roots_is_bounded_only_between_them() {
    // max(a, 0) + max(b, 0), a = t - 0.3 and b = 2t - 0.6000002: a alone is
    // positive only from 0.3 to 0.3000001, not over the whole span.
    let mut g = Graph::new();
    let (t, zero) = (g.var(Var::T), g.constant(0.0));
    let (a, b) = (line_less(&mut g, t, 1.0, 0.3), line_less(&mut g, t, 2.0, 0.6000002));
    let (ra, rb) = (g.select(a, zero, a), g.select(b, zero, b));
    let f = g.bin(BinOp::Add, ra, rb);
    let tape = Tape::new(&g, f);
    let ctx = over_t((0.0, 1.0));
    let v = eval_interval_cases(&tape, &ctx, ORIGIN);
    assert!(v.lo == 0.0 && v.hi >= 0.7 + 1.3999998 && v.hi < 2.1, "{v:?}");
    let wide = super::eval_interval_scope(&tape, &ctx, ORIGIN, None);
    assert!(wide.lo < -0.5, "{wide:?}");
}

#[test]
fn a_branch_is_bounded_only_on_its_side_of_the_root() {
    let ctx = over_t((0.0, 1.0));
    let mut g = Graph::new();
    let t = g.var(Var::T);
    // t before 1/3 and 10 - t after: neither over the whole span.
    let (c, ten) = (line_less(&mut g, t, 3.0, 1.0), g.constant(10.0));
    let after = g.bin(BinOp::Sub, ten, t);
    let f = g.select(c, t, after);
    let v = eval_interval_cases(&Tape::new(&g, f), &ctx, ORIGIN);
    assert!(v.lo == 0.0 && v.hi >= 10.0 - 1.0 / 3.0 && v.hi < 9.667, "{v:?}");
    // At the root alone both a condition and its negation pick their second:
    // 2 k t there, k (t - 1) elsewhere. In exact arithmetic the bound holds 2k/3,
    // and little more: the root's ends are floats apart.
    let k = 2f64.powi(57);
    let (kn, minus_k) = (g.constant(k), g.constant(-k));
    let (kt, neg) = (g.bin(BinOp::Mul, kn, t), g.neg(c));
    let (s1, s2) = (g.select(c, minus_k, kt), g.select(neg, minus_k, kt));
    let f = g.bin(BinOp::Add, s1, s2);
    let v = eval_interval_cases(&Tape::new(&g, f), &ctx, ORIGIN);
    let peak = q(2.0 * k) / q(3.0);
    assert!(q(v.hi) >= peak && q(v.hi) < peak + q(1e3) && v.lo == -k, "{v:?}");
    // Level at 0 up to 1/2, where a float is exactly 0 without being the one
    // zero: second (t) from the span's start, not only from 1/2.
    let half = g.constant(0.5);
    let (held, lifted) = (g.bin(BinOp::Max, t, half), g.bin(BinOp::Add, half, t));
    let sum = g.bin(BinOp::Add, held, t);
    let level = g.bin(BinOp::Sub, sum, lifted);
    let hundred = g.constant(100.0);
    let f = g.select(level, hundred, t);
    let tape = Tape::new(&g, f);
    let m = Monotone::of(&tape, &ctx, tape.ssa[tape.ssa.len() - 1].a as usize, ORIGIN).expect("level, then rising");
    let r = m.root(&ctx, ORIGIN);
    assert!(r.rising && !r.exact && r.lo == 0.0 && r.hi > 0.5 && r.hi < 0.5001, "{r:?}");
    let v = eval_interval_cases(&tape, &ctx, ORIGIN);
    assert!(v.lo == 0.0 && v.hi >= 1.0, "{v:?}");
}

#[test]
fn a_joined_switch_takes_a_members_root_turned_its_way() {
    // 9t^2 - 1 falls, then rises, over t from -0.1: no root of its own. Read as
    // 1 - 9t^2 (its constant made first) it is 3t - 1 times -(3t + 1), negative
    // there, so it takes 3t - 1's root, falling where that rises: t + 1 before
    // 1/3, 10 from it.
    let ctx = over_t((-0.1, 1.0));
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let square = square_less(&mut g, t, 9.0, 1.0);
    let (three, minus_one, ten, one) = (g.constant(3.0), g.constant(-1.0), g.constant(10.0), g.constant(1.0));
    let three_t = g.bin(BinOp::Mul, three, t);
    let rising = g.bin(BinOp::Add, three_t, minus_one);
    // The square's select is read by the line's, so it is the earlier: the one joined to.
    let s1 = g.select(square, t, ten);
    let lifted = g.bin(BinOp::Add, s1, one);
    let f = g.select(rising, lifted, s1);
    let tape = Tape::new(&g, f);
    assert!(Monotone::of(&tape, &ctx, tape.ssa[tape.ssa.len() - 1].a as usize, ORIGIN).is_some_and(|m| m.root(&ctx, ORIGIN).rising));
    let first = tape.ssa.iter().position(|i| matches!(i.op, crate::tape::Op::Select)).unwrap();
    assert!(Monotone::of(&tape, &ctx, tape.ssa[first].a as usize, ORIGIN).is_none());
    let v = eval_interval_cases(&tape, &ctx, ORIGIN);
    assert!(v.lo <= 0.9 && v.lo > 0.899 && v.hi == 10.0, "{v:?}");
    // Nearer below 1/3 than any float: still t + 1.
    let (third, near) = (q(1.0) / q(3.0), q(2f64.powi(-70)));
    for (at, value) in [(q(-0.1), q(0.9)), (q(0.25), q(1.25)), (&third - &near, &third + q(1.0) - &near), (third, q(10.0)), (q(0.5), q(10.0))] {
        assert!(q(v.lo) <= value && value <= q(v.hi), "{value} at {at} outside {v:?}");
    }
}

/// The plane `scale` (c x + s y - d), each product written out.
fn plane(g: &mut Graph, [s, c]: [NodeId; 2], scale: f64, d: f64) -> NodeId {
    let (x, y, k) = (g.var(Var::X), g.var(Var::Y), g.constant(scale));
    let (kc, ks) = (g.bin(BinOp::Mul, k, c), g.bin(BinOp::Mul, k, s));
    let (kcx, ksy, kd) = (g.bin(BinOp::Mul, kc, x), g.bin(BinOp::Mul, y, ks), g.constant(scale * d));
    let sum = g.bin(BinOp::Add, ksy, kcx);
    g.bin(BinOp::Sub, sum, kd)
}

/// These two points lie on opposite sides of the separately rounded planes.
fn assert_plane_rounding(g: &mut Graph, a: NodeId, b: NodeId, ctx: &Ctx, bounds: [I; 3], points: [[f64; 3]; 2]) {
    let tape = sum_of(g, a, b);
    for (p, expected) in points.into_iter().zip([0.0, 2.0]) {
        assert!(bounds.iter().zip(p).all(|(v, x)| v.contains(x)));
        assert_eq!(eval_point(&tape, ctx, p), expected, "{p:?}");
    }
    assert_eq!(eval_interval_cases(&tape, ctx, bounds), I::new(0.0, 2.0));
}

const THRICE_WITNESSES: [[f64; 3]; 2] = [[0.4480295602520792, -0.5, 0.0], [0.584518398101905, -0.875, 0.0]];

#[test]
fn a_turned_frames_plane_written_twice_switches_together() {
    let b = [I::new(-1.0, 1.0), I::new(-1.0, 1.0), I::point(0.0)];
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let twenty = g.constant(20.0);
    let turn = g.turn_components(twenty);
    // A constant turn's sin and cos are bands, not floats.
    assert!(turn.iter().all(|&n| matches!(g.nodes[n as usize], crate::graph::Node::Within(..))));
    let (once, thrice, back) = (plane(&mut g, turn, 1.0, 0.25), plane(&mut g, turn, 3.0, 0.25), plane(&mut g, turn, -2.0, 0.25));
    assert_plane_rounding(&mut g, once, thrice, &ctx, b, THRICE_WITNESSES);
    assert_eq!(bound(&mut g, &[(once, 0.0, 1.0), (back, 0.0, 1.0)], &ctx, b), I::new(1.0, 2.0));
    // c (x - 1/2) + s (y + 1/4) is c x + s y - (c/2 - s/4).
    let [s, c] = turn;
    let (x, y, half, quarter) = (g.var(Var::X), g.var(Var::Y), g.constant(0.5), g.constant(0.25));
    let (dx, dy) = (g.bin(BinOp::Sub, x, half), g.bin(BinOp::Add, y, quarter));
    let (cdx, sdy) = (g.bin(BinOp::Mul, c, dx), g.bin(BinOp::Mul, s, dy));
    let framed = g.bin(BinOp::Add, cdx, sdy);
    let (cx, sy, ch, sq) = (g.bin(BinOp::Mul, c, x), g.bin(BinOp::Mul, s, y), g.bin(BinOp::Mul, half, c), g.bin(BinOp::Mul, quarter, s));
    let (sum, d) = (g.bin(BinOp::Add, cx, sy), g.bin(BinOp::Sub, ch, sq));
    let spread = g.bin(BinOp::Sub, sum, d);
    assert_plane_rounding(&mut g, framed, spread, &ctx, b, [[0.7729776756996517, -1.0, 0.0], [0.22702232430034824, 0.5, 0.0]]);
    // The plane times cos 20, positive anywhere in its band.
    let scaled = g.bin(BinOp::Mul, c, once);
    assert_eq!(bound(&mut g, &[(scaled, 0.0, 1.0), (once, 1.0, 0.0)], &ctx, b), I::point(1.0));
    // Another turn's plane is another plane, however near: the planes cross in the
    // box, so each is negative somewhere the other is not.
    let near = g.constant(20.000001);
    let other = g.turn_components(near);
    let crossing = plane(&mut g, other, 1.0, 0.25);
    assert_eq!(bound(&mut g, &[(once, 0.0, 1.0), (crossing, 1.0, 0.0)], &ctx, b), I::new(0.0, 2.0));
    // Two numbers in one band are two numbers.
    let band = |g: &mut Graph, id: u64| g.within(0.34, 0.35, 0.342, id);
    let (s1, s2, c1) = (band(&mut g, 1), band(&mut g, 2), g.within(0.93, 0.94, 0.9397, 3));
    assert_ne!(s1, s2);
    let (p1, p2) = (plane(&mut g, [s1, c1], 1.0, 0.25), plane(&mut g, [s2, c1], 2.0, 0.25));
    assert_eq!(bound(&mut g, &[(p1, 0.0, 1.0), (p2, 1.0, 0.0)], &ctx, b), I::new(0.0, 2.0));
    let p3 = plane(&mut g, [s1, c1], 2.0, 0.25);
    assert_eq!(bound(&mut g, &[(p1, 0.0, 1.0), (p3, 1.0, 0.0)], &ctx, b), I::point(1.0));
}

#[test]
fn a_frame_turned_by_a_ranged_angle_switches_with_itself() {
    let b = [I::new(-1.0, 1.0), I::new(-1.0, 1.0), I::point(0.0)];
    let turned = |span: (f64, f64)| {
        let mut g = Graph::new();
        let angle = g.var(Var::Param(0));
        let turn = g.turn_components(angle);
        let ctx = Ctx { p_spans: ParamSpans::new([(0, span)]), ..Ctx::new(0.0, vec![span_mid(span)]) };
        (g, turn, ctx)
    };
    let (mut g, turn, ctx) = turned((10.0, 30.0));
    let (once, thrice, back) = (plane(&mut g, turn, 1.0, 0.25), plane(&mut g, turn, 3.0, 0.25), plane(&mut g, turn, -2.0, 0.25));
    assert_plane_rounding(&mut g, once, thrice, &ctx, b, THRICE_WITNESSES);
    assert_eq!(bound(&mut g, &[(once, 0.0, 1.0), (back, 0.0, 1.0)], &ctx, b), I::new(1.0, 2.0));
    // Times the cos: one switch while the cos keeps its sign, two past 90 degrees.
    for (span, one) in [((10.0, 30.0), true), ((100.0, 170.0), true), ((60.0, 120.0), false)] {
        let (mut g, turn, ctx) = turned(span);
        let (x, quarter) = (g.var(Var::X), g.constant(0.25));
        let dx = g.bin(BinOp::Sub, x, quarter);
        let scaled = g.bin(BinOp::Mul, turn[1], dx);
        let v = bound(&mut g, &[(scaled, 0.0, 1.0), (dx, 1.0, 0.0)], &ctx, b);
        let opposed = bound(&mut g, &[(scaled, 0.0, 1.0), (dx, 0.0, 1.0)], &ctx, b);
        match (one, span.0 < 90.0) {
            (true, true) => assert_eq!((v, opposed.lo), (I::point(1.0), 0.0), "{span:?}"),
            (true, false) => assert_eq!((v.lo, opposed), (0.0, I::new(1.0, 2.0)), "{span:?}"),
            (false, _) => assert_eq!((v, opposed), (I::new(0.0, 2.0), I::new(0.0, 2.0)), "{span:?}"),
        }
    }
}

#[test]
fn an_infinite_value_is_no_atom_of_a_polynomial() {
    // At y = 0 the two logarithms are -inf. Their difference evaluates to
    // zero while x keeps its sign.
    let b = [I::new(-1.0, 1.0), I::new(0.0, 1.0), I::point(0.0)];
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let ln = g.un(UnOp::Ln, y);
    let sum = g.bin(BinOp::Add, ln, x);
    let less = g.bin(BinOp::Sub, sum, ln);
    let two = g.constant(2.0);
    let twice = g.bin(BinOp::Mul, two, x);
    let v = bound(&mut g, &[(less, 0.0, 1.0), (twice, 1.0, 0.0)], &ctx, b);
    assert!(v.contains(2.0) && v.contains(1.0), "{v:?}");
    let tape = sum_of(&mut g, less, twice);
    assert_eq!(eval_point(&tape, &ctx, [-2f64.powi(-60), 0.5, 0.0]), 2.0);
    // Adding the tiny x to finite ln(1/2) rounds it away.
    let b = [I::new(-1.0, 1.0), I::new(0.5, 1.0), I::point(0.0)];
    let v = eval_interval_cases(&tape, &ctx, b);
    assert!(v.contains(1.0) && v.contains(2.0), "{v:?}");
}

const RANGES: [(f64, f64); 5] = [(0.0, 1.0), (0.0, 1.0), (-1.0, 1.0), (0.0, 2.0), (-1.0, 1.0)];

/// k . p + c, exactly.
#[derive(Clone)]
struct Line {
    k: [Q; 5],
    c: Q,
}

impl Line {
    fn at(&self, p: &[Q; 5]) -> Q {
        self.k.iter().zip(p).fold(self.c.clone(), |s, (k, x)| s + k * x)
    }
}

/// A product of lines.
#[derive(Clone)]
struct Cond {
    node: NodeId,
    lines: Vec<Line>,
    neg: bool,
}

impl Cond {
    fn at(&self, p: &[Q; 5]) -> Q {
        let v = self.lines.iter().fold(q(1.0), |v, l| v * l.at(p));
        if self.neg { -v } else { v }
    }
}

fn line(g: &mut Graph, a: [f64; 5], d: f64) -> Cond {
    let mut node = g.constant(d);
    for (k, &ak) in a.iter().enumerate() {
        if ak != 0.0 {
            let (v, c) = (g.var(VARS[k]), g.constant(ak));
            let term = g.bin(BinOp::Mul, c, v);
            node = g.bin(BinOp::Add, term, node);
        }
    }
    Cond { node, lines: vec![Line { k: a.map(q), c: q(d) }], neg: false }
}

fn product(g: &mut Graph, a: &Cond, b: &Cond) -> Cond {
    Cond { node: g.bin(BinOp::Mul, a.node, b.node), lines: a.lines.iter().chain(&b.lines).cloned().collect(), neg: a.neg ^ b.neg }
}

/// Fields of selects on products of lines sharing factors: times a factor of one
/// sign over the box, of none, squared, a rounding apart. Every value at exact
/// rational points (random, on each factor's zero set, and beside it nearer than
/// any float) is in the bound.
#[test]
fn bounds_by_case_hold_products_of_shared_factors() {
    let ctx = Ctx { t_span: Some(RANGES[0]), p_spans: ParamSpans::new([(0, RANGES[4])]), ..Ctx::new(span_mid(RANGES[0]), vec![0.0]) };
    let b = [1, 2, 3].map(|k| I::new(RANGES[k].0, RANGES[k].1));
    let mut rng = Rng(0xc01d);
    let (mut narrower, mut exact, mut checked) = (0, 0, 0);
    for field in 0..600 {
        let mut g = Graph::new();
        // Mostly one input, so roots are found; some planes.
        let reads: &[usize] = rng.pick(&[&[0][..], &[0], &[0], &[4], &[4], &[1], &[1, 2], &[0, 1]]);
        let mut a = [0.0f64; 5];
        for &k in reads {
            a[k] = rng.pick(&[1.0, -1.0, 3.0, -2.0, 0.5, 0.1, 7.0, -0.3]);
        }
        let zero = rng.pick(&[1.0 / 3.0, 0.5, 1.0 / 7.0, 2.0 / 9.0, 0.3, 0.25]);
        let lead = reads[0];
        let d = -zero * a[lead] * if RANGES[lead].0 < 0.0 { 0.5 } else { 1.0 };
        let base = line(&mut g, a, d);
        let mut conds = vec![base.clone()];
        for _ in 0..1 + rng.below(3) {
            let c = match rng.below(9) {
                // A cofactor of one sign over the box: 3 + v or v - 5.
                0 | 1 => {
                    let mut k = [0.0; 5];
                    k[rng.pick(reads)] = rng.pick(&[1.0, -1.0, 0.5]);
                    let far = line(&mut g, k, rng.pick(&[3.0, -5.0, 4.5]));
                    product(&mut g, &base, &far)
                }
                // One with a zero of its own in the box.
                2 => {
                    let mut k = [0.0; 5];
                    let v = rng.pick(reads);
                    k[v] = 1.0;
                    let near = line(&mut g, k, -(RANGES[v].0 + (RANGES[v].1 - RANGES[v].0) * rng.pick(&[0.25, 0.5, 0.8])));
                    product(&mut g, &base, &near)
                }
                // The conjugate: (a v + d)(a v - d), a difference of squares.
                3 => {
                    let conj = line(&mut g, a, -d);
                    product(&mut g, &base, &conj)
                }
                4 => Cond { node: g.un(UnOp::Square, base.node), lines: vec![base.lines[0].clone(), base.lines[0].clone()], neg: false },
                // A rounding, or a little more, apart.
                5 => line(&mut g, a, rng.pick(&[d.next_up(), d.next_down(), d * (1.0 + 1e-15), d + 1e-6, d - 1e-9])),
                6 => {
                    let k = rng.pick(&[2.0, -4.0, 3.0, -6.0]);
                    line(&mut g, a.map(|x| x * k), d * k)
                }
                7 => Cond { node: g.neg(base.node), neg: true, ..base.clone() },
                // Two cofactors.
                _ => {
                    let mut k = [0.0; 5];
                    k[rng.pick(reads)] = 1.0;
                    let (far, near) = (line(&mut g, k, 3.0), line(&mut g, k, rng.pick(&[-5.0, -0.5])));
                    let both = product(&mut g, &far, &near);
                    product(&mut g, &both, &base)
                }
            };
            conds.push(c);
        }
        let mut sel: Vec<(usize, f64, f64)> = Vec::new();
        let mut f = g.constant(0.0);
        for k in 0..2 + rng.below(3) {
            let (c, lo, hi) = (if k < conds.len() { k } else { rng.below(conds.len()) }, rng.pick(&[0.0, 1.0, -2.0, 5.0]), rng.pick(&[0.0, 1.0, 3.0, -1.0]));
            let (l, h) = (g.constant(lo), g.constant(hi));
            let s = g.select(conds[c].node, l, h);
            f = g.bin(BinOp::Add, f, s);
            sel.push((c, lo, hi));
        }
        let tape = Tape::new(&g, f);
        let v = eval_interval_cases(&tape, &ctx, b);
        let wide = super::eval_interval_scope(&tape, &ctx, b, None);
        narrower += usize::from(v.hi - v.lo < wide.hi - wide.lo);
        let value = |p: &[Q; 5]| sel.iter().map(|&(c, lo, hi)| if conds[c].at(p) < q(0.0) { lo } else { hi }).sum::<f64>();
        let inside = |p: &[Q; 5]| p.iter().zip(&RANGES).all(|(x, r)| q(r.0) <= *x && *x <= q(r.1));
        let mut points: Vec<[Q; 5]> = (0..20).map(|_| RANGES.map(|r| q(r.0 + (r.1 - r.0) * rng.unit()))).collect();
        for l in conds.iter().flat_map(|c| &c.lines) {
            for _ in 0..2 {
                let mut p = RANGES.map(|r| {
                    let mid = r.0 + (r.1 - r.0) * rng.unit();
                    q(rng.pick(&[r.0, r.1, mid]))
                });
                let Some(lead) = (0..5).find(|&k| l.k[k] != q(0.0)) else { continue };
                p[lead] = q(0.0);
                p[lead] = -l.at(&p) / &l.k[lead];
                assert_eq!(l.at(&p), q(0.0));
                for off in [0.0, 2f64.powi(-70), -(2f64.powi(-70)), 2f64.powi(-56), -(2f64.powi(-56)), 1e-15, -1e-15, 3e-7, -3e-7] {
                    let mut beside = p.clone();
                    beside[lead] += q(off);
                    points.extend(inside(&beside).then_some(beside));
                }
            }
        }
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in &points {
            let x = value(p);
            (lo, hi) = (lo.min(x), hi.max(x));
            checked += 1;
            assert!(v.lo <= x && x <= v.hi, "field {field}: {x} at {p:?} outside {v:?}");
        }
        exact += usize::from((v.lo, v.hi) == (lo, hi));
    }
    eprintln!("{checked} values checked; narrower than the scope's in {narrower} of 600 fields, the sampled values' own range in {exact}");
    assert!(narrower > 240 && exact > 400, "{narrower} {exact}");
}

/// A root's ends hold the proven sign in exact arithmetic, a few floats apart.
#[test]
fn a_roots_ends_have_its_sides_signs() {
    let mut rng = Rng(0x2007);
    let (mut found, mut exact) = (0, 0);
    for _ in 0..300 {
        let mut g = Graph::new();
        let v = rng.pick(&[0usize, 4]);
        let mut k = [0.0; 5];
        k[v] = rng.pick(&[1.0, -1.0, 3.0, -2.0, 0.5, 0.1, 7.0, -0.3, 1e3, 1e-3]);
        let span = RANGES[v];
        let zero = span.0 + (span.1 - span.0) * rng.pick(&[1.0 / 3.0, 0.5, 1.0 / 7.0, 0.3, 0.75, 0.9, 1.5, -0.2]);
        let base = line(&mut g, k, -zero * k[v]);
        let kind = rng.below(4);
        let c = match kind {
            0 => base,
            1 => {
                let mut one = [0.0; 5];
                one[v] = rng.pick(&[1.0, 0.25]);
                let far = line(&mut g, one, rng.pick(&[3.0, 1e6, 2.5]));
                product(&mut g, &base, &far)
            }
            2 => {
                let far = line(&mut g, k, zero * k[v] + rng.pick(&[4.0, -4.0]) * k[v].abs());
                product(&mut g, &far, &base)
            }
            // Known only to 1e9's rounding: its root's ends are far apart.
            _ => {
                let big = g.constant(1e9);
                let lifted = g.bin(BinOp::Add, base.node, big);
                Cond { node: g.bin(BinOp::Sub, lifted, big), ..base }
            }
        };
        let ctx = Ctx { t_span: Some(RANGES[0]), p_spans: ParamSpans::new([(0, RANGES[4])]), ..Ctx::new(span_mid(RANGES[0]), vec![0.0]) };
        let tape = Tape::new(&g, c.node);
        let Some(m) = Monotone::of(&tape, &ctx, tape.ssa.len() - 1, ORIGIN) else { continue };
        let r = m.root(&ctx, ORIGIN);
        found += 1;
        exact += usize::from(r.exact);
        let at = |u: f64| {
            let mut p = RANGES.map(|r| q(r.0));
            p[v] = q(u);
            c.at(&p)
        };
        assert!(span.0 <= r.lo && r.lo <= r.hi && r.hi <= span.1, "{r:?}");
        let (below, above) = (at(r.lo), at(r.hi));
        if r.exact {
            assert!(r.lo == r.hi && below == q(0.0), "{r:?}");
        }
        // Before `lo` nothing of the later side's sign, after `hi` nothing of the earlier's.
        let (first, second) = if r.rising { (below, above) } else { (-below, -above) };
        assert!(r.exact || first < q(0.0) || r.lo == span.0, "{r:?}: {first}");
        assert!(r.exact || second > q(0.0) || r.hi == span.1, "{r:?}: {second}");
        // A root inside the span is held within a few floats.
        if span.0 < zero && zero < span.1 && kind < 3 {
            assert!(r.hi - r.lo <= 64.0 * f64::EPSILON * zero.abs().max(1e-3), "{r:?} about {zero}");
        }
    }
    assert!(found > 200 && exact > 25 && exact < found, "{found} {exact}");
}

#[test]
fn plain_bound_charges_before_descending() {
    let mut graph = Graph::new();
    let time = graph.var(Var::T);
    let result = (0..64).fold(time, |node, _| graph.un(UnOp::Sin, node));
    let tape = Tape::new(&graph, result);
    let ctx = over_t((0.0, 1.0));
    let mut floats = super::range::Floats::new(&tape, &ctx, ORIGIN);
    let mut work = 1;
    assert_eq!(floats.of(tape.ssa.len() - 1, &mut work), None);
    assert_eq!(floats.of(0, &mut work), None);
    work = tape.ssa.len();
    assert!(floats.of(tape.ssa.len() - 1, &mut work).is_some());
    assert_eq!(work, 0);
}

#[test]
fn proof_work_is_one_budget_however_many_the_switches() {
    // 9t^2 - k^2 is 3t - k times 3t + k: each square with each line is a quotient
    // tried, 1600 of them, and 40 exact.
    let ctx = over_t((0.0, 1.0));
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let conds: Vec<[NodeId; 2]> = (1..=40).map(|k| [square_less(&mut g, t, 9.0, f64::from(k * k)), line_less(&mut g, t, 3.0, f64::from(k))]).collect();
    let sel: Vec<(NodeId, f64, f64)> = conds.iter().flatten().map(|&c| (c, 0.0, 1.0)).collect();
    let f = steps(&mut g, &sel);
    let tape = Tape::new(&g, f);
    let of: Vec<usize> = tape.ssa.iter().filter(|i| matches!(i.op, crate::tape::Op::Select)).map(|i| i.a as usize).collect();
    let one = |reader: &mut Reader, (i, j): (usize, usize)| {
        let (x, y) = (reader.form(of[i])?, reader.form(of[j])?);
        reader.real_relation(&x, &y)
    };
    let all: Vec<(usize, usize)> = (0..of.len()).flat_map(|i| (0..i).map(move |j| (i, j))).collect();
    let exact: Vec<(usize, usize)> = all.iter().copied().filter(|&p| one(&mut Reader::new(&tape, &ctx, ORIGIN), p) == Some(false)).collect();
    assert_eq!((of.len(), exact.len()), (80, 40));
    // On one reader: proven while the budget lasts, and nothing past it.
    let mut reader = Reader::new(&tape, &ctx, ORIGIN);
    assert_eq!(one(&mut reader, exact[0]), Some(false));
    let shared = all.iter().filter(|&&p| one(&mut reader, p) == Some(false)).count();
    assert!(shared < 40 && !reader.spend(1), "{shared}");
    assert_eq!(one(&mut reader, exact[0]), None);
    // A root held is paid for by its cone: none past the budget.
    let mut reader = Reader::new(&tape, &ctx, ORIGIN);
    let held = (0..1 << 20).take_while(|_| reader.spend_cone(of[0])).count();
    assert!(held > 80 && held < 1 << 20 && !reader.spend(1), "{held}");
    // Over a span every condition switches in, the bound itself runs the budget
    // out: 80 roots, 80 forms, and pairings until nothing is left. More cases
    // than are split: the scope's bound, at no more proof than that.
    let ctx = over_t((0.0, 14.0));
    let mut ch = vec![crate::tape::BOTH; tape.code.len()];
    let wide = super::eval_interval_scope(&tape, &ctx, ORIGIN, Some(&mut ch));
    let open = tape.ssa.iter().zip(&ch).filter(|(i, c)| matches!(i.op, crate::tape::Op::Select) && **c == crate::tape::BOTH).count();
    assert_eq!(open, 80);
    let mut reader = Reader::new(&tape, &ctx, ORIGIN);
    assert_eq!(cases(&tape, &ctx, ORIGIN, &mut reader, false), wide);
    assert!(!reader.spend(1));
}

#[test]
fn two_products_switch_together_only_while_both_cofactors_keep_their_signs() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let line = line_less(&mut g, t, 3.0, 1.0);
    let (two, five) = (g.constant(2.0), g.constant(5.0));
    let (a, b) = (g.bin(BinOp::Add, t, two), g.bin(BinOp::Add, t, five));
    let (p, q) = (g.bin(BinOp::Mul, line, a), g.bin(BinOp::Mul, line, b));
    let tape = sum_of(&mut g, p, q);
    // Both signs switch at 1/3. The two steps always add to one.
    assert_eq!(eval_interval_cases(&tape, &over_t((0.0, 1.0)), ORIGIN), I::point(1.0));
    // At -2 the first product is zero while the second remains negative.
    assert!(eval_interval_cases(&tape, &over_t((-2.0, 1.0)), ORIGIN).contains(2.0));
}
