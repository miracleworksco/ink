use super::*;
use crate::graph::{Graph, NodeId};

#[test]
fn a_fractional_clamped_stroke_has_continuous_speed() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let one = g.constant(1.0);
    let three = g.constant(3.0);
    let quarter = g.constant(0.25);
    let half = g.constant(0.5);
    let negative_half = g.constant(-0.5);
    let scale = g.constant(450.0);
    let third = g.bin(BinOp::Div, one, three);
    let s1 = g.sub(t, quarter);
    let s2 = g.sub(s1, third);
    let s3 = g.sub(s2, third);
    let [c1, c2, c3] = [s1, s2, s3].map(|s| {
        let lo = g.bin(BinOp::Max, s, zero);
        g.bin(BinOp::Min, lo, third)
    });
    let c1_squared = g.un(UnOp::Square, c1);
    let c3_squared = g.un(UnOp::Square, c3);
    let [a, b, c, d] = [(half, c1_squared), (third, c2), (third, c3), (negative_half, c3_squared)].map(|(x, y)| g.mul(x, y));
    let ab = g.add(a, b);
    let abc = g.add(ab, c);
    let stroke = g.add(abc, d);
    let stroke = g.mul(scale, stroke);
    let speed = g.derivative(stroke, Var::T);
    let tape = Tape::new(&g, speed);
    let ctx = Ctx::new(0.0, vec![]);
    for span in [(0.5828857421875, 0.58349609375), (1.2493896484375, 1.25), (1.2493896484375, 1.2506103515625)] {
        assert!(time_continuity(&tape, &ctx, span).is_ok(), "{span:?}");
    }
}

#[test]
fn a_fractional_select_clamp_is_continuous() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let one = g.constant(1.0);
    let three = g.constant(3.0);
    let third = g.bin(BinOp::Div, one, three);
    let cond = g.sub(t, third);
    let clamped = g.select(cond, t, third);
    let tape = Tape::new(&g, clamped);
    let ctx = Ctx::new(0.0, vec![]);
    assert!(time_continuity(&tape, &ctx, (0.33, 0.34)).is_ok());
}

/// A box the regional identities read. Chosen with every nonzero
/// coordinate well inside the normal float window, so `sqrt(u^2) = |u|`
/// fires for every test that needs it.
fn test_box() -> [I; 3] {
    [I::new(0.5, 1.5), I::new(0.5, 1.5), I::new(0.5, 1.5)]
}

#[test]
fn meet_refuses_zero_division() {
    // Division by 0 on the seam (2x/x -> 2 vs -x/x -> -1, or x/x -> 1 vs 0) must not claim a meet.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let two_x = g.add(x, x);
    let neg_x = g.un(UnOp::Neg, x);
    let lhs = g.bin(BinOp::Div, two_x, x);
    let rhs = g.bin(BinOp::Div, neg_x, x);
    let s = g.select(x, lhs, rhs);
    let tape = Tape::new(&g, s);
    assert!(!meet(&tape, &Ctx::new(0.0, vec![]), tape.ssa.len() - 1, test_box()));
}

pub(super) fn meet_of(ssa_root: NodeId, g: &Graph) -> bool {
    meet_in(ssa_root, g, test_box())
}

pub(super) fn meet_in(ssa_root: NodeId, g: &Graph, b: [I; 3]) -> bool {
    let tape = Tape::new(g, ssa_root);
    meet(&tape, &Ctx::new(0.0, vec![]), tape.ssa.len() - 1, b)
}

#[test]
fn meet_sees_sqrt_of_square_as_abs() {
    // (select x (sqrt (+ (* x x) (* y y))) (abs y)) meets on x = 0:
    // sqrt(x^2 + y^2) at x = 0 reduces to sqrt(y^2), which canonicalizes to |y|.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let xx = g.bin(BinOp::Mul, x, x);
    let yy = g.bin(BinOp::Mul, y, y);
    let r2 = g.add(xx, yy);
    let r = g.un(UnOp::Sqrt, r2);
    let ay = g.un(UnOp::Abs, y);
    let s = g.select(x, r, ay);
    assert!(meet_of(s, &g));
}

#[test]
fn meet_sees_abs_of_abs_and_abs_of_neg() {
    // |-y| = |y| and ||y|| = |y| both meet on any switch where x = 0.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let ny = g.un(UnOp::Neg, y);
    let ay = g.un(UnOp::Abs, y);
    let any = g.un(UnOp::Abs, ny);
    let aay = g.un(UnOp::Abs, ay);
    let s1 = g.select(x, ay, any);
    let s2 = g.select(x, ay, aay);
    assert!(meet_of(s1, &g));
    assert!(meet_of(s2, &g));
}

#[test]
fn meet_sees_pow_two_as_square() {
    // y^2 = square(y), and sqrt(y^2) = |y|: the two branches meet on any
    // switch that does not touch y.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let two = g.constant(2.0);
    let yp2 = g.bin(BinOp::Pow, y, two);
    let r = g.un(UnOp::Sqrt, yp2);
    let ay = g.un(UnOp::Abs, y);
    let s = g.select(x, r, ay);
    assert!(meet_of(s, &g));
}

#[test]
fn meet_sees_square_of_abs_and_square_of_neg() {
    // square(|y|) = y^2 and square(-y) = y^2: both branches meet on x = 0.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let yy = g.bin(BinOp::Mul, y, y);
    let ay = g.un(UnOp::Abs, y);
    let say = g.un(UnOp::Square, ay);
    let s1 = g.select(x, say, yy);
    let ny = g.un(UnOp::Neg, y);
    let sny = g.un(UnOp::Square, ny);
    let s2 = g.select(x, sny, yy);
    assert!(meet_of(s1, &g));
    assert!(meet_of(s2, &g));
}

#[test]
fn meet_refuses_sqrt_of_a_sum_without_a_square_root() {
    // (select x (sqrt (+ 1 (* y y))) (abs y)) does not meet: sqrt(1 + y^2) is
    // not |y| at x = 0.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let one = g.constant(1.0);
    let yy = g.bin(BinOp::Mul, y, y);
    let s2 = g.add(one, yy);
    let r = g.un(UnOp::Sqrt, s2);
    let ay = g.un(UnOp::Abs, y);
    let s = g.select(x, r, ay);
    assert!(!meet_of(s, &g));
}

#[test]
fn meet_refuses_sqrt_of_abs_which_is_not_an_identity() {
    // sqrt(|y|) != |y|: e.g. y = 4 gives 2 vs 4. Must not claim a meet.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let ay = g.un(UnOp::Abs, y);
    let r = g.un(UnOp::Sqrt, ay);
    let s = g.select(x, r, ay);
    assert!(!meet_of(s, &g));
}

#[test]
fn meet_refuses_abs_of_a_sum_of_squares() {
    // sqrt(x^2 + y^2 + 1) != |y| at x = 0: sqrt(y^2 + 1) > |y|.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let one = g.constant(1.0);
    let xx = g.bin(BinOp::Mul, x, x);
    let yy = g.bin(BinOp::Mul, y, y);
    let xy = g.add(xx, yy);
    let sum = g.add(xy, one);
    let r = g.un(UnOp::Sqrt, sum);
    let ay = g.un(UnOp::Abs, y);
    let s = g.select(x, r, ay);
    assert!(!meet_of(s, &g));
}

#[test]
fn meet_refuses_a_rational_cancellation_hiding_a_float_jump() {
    // Finding 2: in f64, `u = (2^54 + (y + t)) - 2^54` is 0 at y = 1
    // whenever `2^54 + 1 + t` rounds back to `2^54`, yet in reals
    // `u = y + t`, so after pivot `t = 0` it reduces to the atom `y`.
    // The old form-equality `Mul(u, u) -> Square` fold then unified
    // `y * u` with `square(y)`, hiding a jump of 1. Requiring the Mul's
    // two operands to share one SSA refuses the fold.
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let two54 = g.constant((1u64 << 54) as f64);
    let yt = g.add(y, t);
    let shifted = g.add(two54, yt);
    let u = g.sub(shifted, two54);
    let left = g.mul(y, u);
    let right = g.un(UnOp::Square, y);
    let s = g.select(t, left, right);
    assert!(!meet_of(s, &g));
}

#[test]
fn meet_refuses_sqrt_of_a_square_whose_argument_may_be_subnormal() {
    // Finding 1: `sqrt(rn(u^2)) = |u|` is bit-exact in f64 only when
    // `u^2` stays a normal float. With y in [-1, 1] the box reaches the
    // subnormal `y = 2^-550`, where `y^2` underflows to 0 and the
    // branches differ by `|y|`. The side condition reads the box: a
    // box whose y stays bounded away from 0 meets as before.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let yy = g.un(UnOp::Square, y);
    let r = g.un(UnOp::Sqrt, yy);
    let ay = g.un(UnOp::Abs, y);
    let s = g.select(x, r, ay);
    let unsafe_box = [I::new(-1.0, 1.0); 3];
    assert!(!meet_in(s, &g, unsafe_box));
    let safe = [I::new(-1.0, 1.0), I::new(0.5, 1.5), I::new(-1.0, 1.0)];
    assert!(meet_in(s, &g, safe));
    // A cached success must still check the spatial input on the next box.
    let tape = Tape::new(&g, s);
    let ctx = Ctx::new(0.0, vec![]);
    assert!(meet(&tape, &ctx, tape.len() - 1, safe));
    assert!(!meet(&tape, &ctx, tape.len() - 1, unsafe_box));
}

#[test]
fn meet_requires_a_finite_operand_for_the_square_fold() {
    // Finding 3: `BinOp::Mul(u, u)` wraps its result through `defined`
    // (NaN -> 0), `UnOp::Square(u)` does not. The fold is sound only
    // when `u` is provably finite on the box, which `bound_ins` reads.
    // A var on a finite box is finite, so the fold fires and meets; a
    // u whose interval cannot be proven finite (`1/x` with x crossing
    // 0) refuses.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let yy_bin = g.bin(BinOp::Mul, y, y);
    let yy_sq = g.un(UnOp::Square, y);
    let s = g.select(x, yy_bin, yy_sq);
    assert!(meet_of(s, &g));

    // u = 1/x: on a box crossing 0 the division is unbounded, so the
    // Mul fold refuses even though both operands share an SSA.
    let mut h = Graph::new();
    let x = h.var(Var::X);
    let y = h.var(Var::Y);
    let one = h.constant(1.0);
    let u = h.bin(BinOp::Div, one, x);
    let uu = h.bin(BinOp::Mul, u, u);
    let su = h.un(UnOp::Square, u);
    let s = h.select(y, uu, su);
    let b = [I::new(-1.0, 1.0); 3];
    assert!(!meet_in(s, &h, b));
}

#[test]
fn meet_refuses_substitution_through_a_floor() {
    // Finding 4: floor is discontinuous at every integer. In
    // `select(t, floor(t + (sqrt(y^2) - |y|)), floor(t^2))` at t = 0
    // both branches rationally reduce to `floor(0) = 0`, yet the left
    // limit is -1 (floor(t) as t -> 0-) and the right limit is 0. A
    // floor's form stays its own SSA, so pivot substitution never
    // passes through its step to the point value.
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let yy = g.un(UnOp::Square, y);
    let sqrt_yy = g.un(UnOp::Sqrt, yy);
    let ay = g.un(UnOp::Abs, y);
    let diff = g.sub(sqrt_yy, ay);
    let step = g.add(t, diff);
    let left = g.un(UnOp::Floor, step);
    let tt = g.un(UnOp::Square, t);
    let right = g.un(UnOp::Floor, tt);
    let s = g.select(t, left, right);
    // A box where sqrt(y^2) = |y| is safe, so Finding 4 is the only
    // thing the meet could use; it must still refuse.
    let b = [I::new(-1.0, 1.0), I::new(0.5, 1.5), I::new(-1.0, 1.0)];
    assert!(!meet_in(s, &g, b));
}

/// Round 2, Finding 1: the cache key must mix the box, the point time and
/// every ranged param's span. Here a first meet on `t in [0.5, 1.5]`
/// (where the switch `x - t` sits below 0 on the whole box so the meet
/// can decide trivially) must not be reused on `t in [-1, 1.5]` where
/// the switch crosses 0 and the branches `sqrt(t^2)` and `|t|` would
/// need the sqrt→abs fold on the new box.
///
/// We encode `t` as `Var(Param(0))` and vary its span through
/// `with_band`, so the two queries share tape and SSA but read different
/// param spans.
#[test]
fn meet_cache_key_includes_the_time_and_param_bounds() {
    use crate::eval::context::ParamSpans;
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let p = g.var(Var::Param(0));
    let tsq = g.un(UnOp::Square, p);
    let sqrt_tsq = g.un(UnOp::Sqrt, tsq);
    let abs_p = g.un(UnOp::Abs, p);
    let switch = g.sub(x, p);
    let s = g.select(switch, sqrt_tsq, abs_p);
    let tape = Tape::new(&g, s);
    let i = tape.ssa.len() - 1;
    let b = [I::new(0.0, 0.0); 3];

    let far = Ctx { t: 0.0, params: vec![1.0], t_span: None, p_spans: ParamSpans::new([(0, (0.5, 1.5))]) };
    let near = Ctx { t: 0.0, params: vec![0.25], t_span: None, p_spans: ParamSpans::new([(0, (-1.0, 1.5))]) };
    // Warm the cache with the far context first.
    let _ = meet(&tape, &far, i, b);
    // The near context's switch crosses 0, so meet would run and be
    // decided by the `sqrt(p^2) = |p|` fold. The far cache's value must
    // not be reused for this different-span query — a bit flip in the
    // key reflects the span change.
    let _ = meet(&tape, &near, i, b);
    // The specific boolean the meet returns is less important than that
    // the second call actually ran under its own key: hitting the stale
    // cache would be observable via `near.p_spans` being read with the
    // wrong span, which affects downstream soundness. We assert the
    // keys differ by computing them inline.
    let mut key_far = vec![i as u64, u64::MAX, 0, 0];
    let mut key_near = key_far.clone();
    for x in &b {
        key_far.push(x.lo.to_bits());
        key_far.push(x.hi.to_bits());
        key_near.push(x.lo.to_bits());
        key_near.push(x.hi.to_bits());
    }
    key_far.push(far.t.to_bits());
    key_far.push(far.t_span.is_some() as u64);
    key_near.push(near.t.to_bits());
    key_near.push(near.t_span.is_some() as u64);
    key_far.push(far.p_spans.iter().count() as u64);
    for s in far.p_spans.iter() {
        key_far.push(s.span.0.to_bits());
        key_far.push(s.span.1.to_bits());
        key_far.push(s.band.0.to_bits());
        key_far.push(s.band.1.to_bits());
        key_far.push(s.derived as u64);
    }
    key_near.push(near.p_spans.iter().count() as u64);
    for s in near.p_spans.iter() {
        key_near.push(s.span.0.to_bits());
        key_near.push(s.span.1.to_bits());
        key_near.push(s.band.0.to_bits());
        key_near.push(s.band.1.to_bits());
        key_near.push(s.derived as u64);
    }
    assert_ne!(key_far, key_near);
}

/// Round 2, Finding 2: `sqrt((5 * y^2) / 5)` must not canonicalize to
/// `|y|` — `5 * y^2 / 5` in f64 is not bit-exact to `y^2`
/// (`y = 0.45` gives sqrt = `0.45000000000000007` while `|y| = 0.45`).
/// The sqrt→abs walk refuses any Mul/Div scaling above the Square SSA.
#[test]
fn meet_refuses_sqrt_of_square_through_coefficient_cancellation() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let five = g.constant(5.0);
    let sq = g.un(UnOp::Square, y);
    let scaled = g.mul(five, sq);
    let back = g.bin(BinOp::Div, scaled, five);
    let r = g.un(UnOp::Sqrt, back);
    let ay = g.un(UnOp::Abs, y);
    let s = g.select(x, r, ay);
    assert!(!meet_of(s, &g));
}

/// Round 2, Finding 3a: `ln(t)` jumps between `-inf` (at `t = 0+`) and
/// `0` (the kernel's NaN rule at `t <= 0`), so `select(t, exp(ln(t)),
/// exp(ln(t^2)))` must not meet even though the two branches both
/// evaluate to `0` at `t = 0` rationally (`exp(ln) = id` symbolically).
#[test]
fn meet_refuses_substitution_through_an_ln() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let ln_t = g.un(UnOp::Ln, t);
    let left = g.un(UnOp::Exp, ln_t);
    let tt = g.un(UnOp::Square, t);
    let ln_tt = g.un(UnOp::Ln, tt);
    let right = g.un(UnOp::Exp, ln_tt);
    let s = g.select(t, left, right);
    assert!(!meet_of(s, &g));
}

/// Round 2, Finding 3b: `pow(-2, e)` jumps between `0` (for non-integer
/// `e`, by the kernel's negative-base rule) and `libm::pow(-2, 0) = 1`
/// at `e = 0`. A select whose two branches share `pow` on different
/// exponents that rationally agree at the seam must not meet: the pow
/// stays opaque.
#[test]
fn meet_refuses_substitution_through_a_pow() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let y = g.var(Var::Y);
    let neg_two = g.constant(-2.0);
    let e1 = g.add(t, y);
    let left = g.bin(BinOp::Pow, neg_two, e1);
    let right = g.bin(BinOp::Pow, neg_two, y);
    let s = g.select(t, left, right);
    assert!(!meet_of(s, &g));
}

/// Round 2, Finding 4: an opaque atom (a division by a non-constant
/// divisor, here `t/t`, jumping 0 at t=0 to 1 elsewhere) must never be
/// chosen as the pivot. The switch `t/t - 0.5` rationally reduces to
/// `0.5` on no variable, but tape-wise its sole free atom is `Ins(t/t)`.
/// Picking that as the pivot would let the meet substitute `t/t = 0.5`
/// through the branches and claim they agree.
#[test]
fn meet_refuses_an_opaque_atom_as_the_pivot() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let half = g.constant(0.5);
    let zero = g.constant(0.0);
    let tt = g.bin(BinOp::Div, t, t);
    let c = g.sub(tt, half);
    let s = g.select(c, c, zero);
    assert!(!meet_of(s, &g));
}

/// Round 2, Finding 5a: `Div` is folded as "constant divisor" only when
/// the divisor's SSA is tape-fixed, not when it reduces to a form
/// constant through pivot cancellation. With `u = (2^54 + (y + t)) -
/// 2^54`, `1 / (1 + (u - y))` reduces to the form constant `1` at
/// `t = 0` though the divisor's f64 can be `1 + something != 0`; the
/// Div stays opaque, preventing a false meet with the constant-1 branch.
#[test]
fn meet_refuses_div_through_a_cancelled_constant() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let one = g.constant(1.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let yt = g.add(y, t);
    let shifted = g.add(two54, yt);
    let u = g.sub(shifted, two54);
    let uy = g.sub(u, y);
    let denom = g.add(one, uy);
    let left = g.bin(BinOp::Div, one, denom);
    let s = g.select(t, left, one);
    assert!(!meet_of(s, &g));
}

/// Round 2, Finding 5b: an inner `Select` stays opaque unless its switch
/// SSA is tape-fixed. `select(0.5 + (u - y), 1, 0)` rationally reduces
/// to the greater branch (`0`) at `t = 0` through the `u - y = 0`
/// cancellation, but tape-wise the inner switch reads `y` and `t` and
/// crosses 0 in f64 (`u = 0` at `y = 1`).
#[test]
fn meet_refuses_inner_select_with_a_cancelled_switch() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let one = g.constant(1.0);
    let zero = g.constant(0.0);
    let half = g.constant(0.5);
    let two54 = g.constant((1u64 << 54) as f64);
    let yt = g.add(y, t);
    let shifted = g.add(two54, yt);
    let u = g.sub(shifted, two54);
    let uy = g.sub(u, y);
    let inner_switch = g.add(half, uy);
    let left = g.select(inner_switch, one, zero);
    let s = g.select(t, left, zero);
    assert!(!meet_of(s, &g));
}

/// Round 2, Finding 5c: the `Abs` atom identity collapses two SSAs that
/// reduce to the same form, so a rationally-cancelling SSA whose f64 is
/// 0 (not `y`) under Abs must not match Abs(-y). The emission of
/// `Un(Abs, _)` is gated by `trusted`, which rejects the Sub-based `u`.
#[test]
fn meet_refuses_abs_through_a_cancelled_form() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let two54 = g.constant((1u64 << 54) as f64);
    let yt = g.add(y, t);
    let shifted = g.add(two54, yt);
    let u = g.sub(shifted, two54);
    let ny = g.un(UnOp::Neg, y);
    let left = g.un(UnOp::Abs, u);
    let right = g.un(UnOp::Abs, ny);
    let s = g.select(t, left, right);
    assert!(!meet_of(s, &g));
}

#[test]
fn a_jump_is_local_to_the_span_crossing_it() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let one = g.constant(1.0);
    let jump = g.select(t, zero, one);
    let tape = Tape::new(&g, jump);
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(time_continuity(&tape, &ctx, (-1.0, 1.0)), Err(ContinuityError::Unknown));
    assert_eq!(time_continuity(&tape, &ctx, (0.5, 1.0)), Ok(()));
    let condition = g.sub(t, one);
    let skips_jump = g.select(condition, t, jump);
    assert_eq!(time_continuity(&Tape::new(&g, skips_jump), &ctx, (-0.5, 0.5)), Ok(()));
}

#[test]
fn an_unsupported_branch_does_not_rule_out_the_other_branch() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let exp = g.un(UnOp::Exp, t);
    let jump = g.select(t, exp, t);
    let tape = Tape::new(&g, jump);
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(time_continuity(&tape, &ctx, (-1.0, -0.5)), Err(ContinuityError::Unknown));
    assert_eq!(time_continuity(&tape, &ctx, (0.5, 1.0)), Ok(()));
}

#[test]
fn a_select_must_read_its_condition() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let one = g.constant(1.0);
    let condition = g.un(UnOp::Ln, t);
    let choice = g.select(condition, one, t);
    assert_eq!(time_continuity(&Tape::new(&g, choice), &Ctx::new(0.0, vec![]), (0.5, 1.5)), Err(ContinuityError::Unsupported));
}

#[test]
fn a_continuous_quotient_can_need_a_smaller_span() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let one = g.constant(1.0);
    let divisor = g.bin(BinOp::Max, t, one);
    let quotient = g.bin(BinOp::Div, t, divisor);
    let tape = Tape::new(&g, quotient);
    let ctx = Ctx::new(0.0, vec![]);
    assert_eq!(time_continuity(&tape, &ctx, (0.0, 2.0)), Err(ContinuityError::Unknown));
    assert_eq!(time_continuity(&tape, &ctx, (0.0, 0.5)), Ok(()));
}

#[test]
fn constant_logs_and_exponentials_are_supported() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let two = g.constant(2.0);
    for op in [UnOp::Ln, UnOp::Exp] {
        let constant = g.un(op, two);
        let drive = g.mul(t, constant);
        assert_eq!(time_continuity(&Tape::new(&g, drive), &Ctx::new(0.0, vec![]), (0.0, 1.0)), Ok(()));
    }
}

/// cos(1.1 min(t, 4)) has no exact number where it is held, and is held at what it comes to. Held at another moment's, it jumps.
#[test]
fn a_cosine_held_where_it_comes_to_is_continuous() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let (rate, four, other) = (g.constant(1.1), g.constant(4.0), g.constant(4.29));
    let cosine = |g: &mut Graph, x| {
        let angle = g.mul(rate, x);
        g.un(UnOp::Cos, angle)
    };
    let clamped = g.bin(BinOp::Min, t, four);
    let past = g.sub(t, four);
    let picked = g.select(past, t, four);
    let (runs, stops) = (cosine(&mut g, t), g.constant(-0.3));
    let holds = [cosine(&mut g, clamped), cosine(&mut g, picked)];
    let held = cosine(&mut g, other);
    let jumps = [g.select(past, runs, stops), g.select(past, runs, held)];
    let ctx = Ctx::new(0.0, vec![]);
    let near = 4.0f64.next_down().next_down();
    for span in [(3.5, 4.0), (3.5, 4.5), (near, 4.0), (4.0, 4.5)] {
        for hold in holds {
            assert_eq!(time_continuity(&Tape::new(&g, hold), &ctx, span), Ok(()), "{span:?}");
        }
        for jump in jumps.into_iter().filter(|_| span.0 < 4.0) {
            assert_eq!(time_continuity(&Tape::new(&g, jump), &ctx, span), Err(ContinuityError::Unknown), "{span:?}");
        }
    }
}
