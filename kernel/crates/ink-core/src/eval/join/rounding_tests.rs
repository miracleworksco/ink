use super::tests::{meet_in, meet_of};
use super::*;
use crate::graph::Graph;

/// Round 3, S1: `sqrt_operand_as_square` must not strip an Add/Sub
/// partner whose rational form is 0 unless that partner's SSA is on a
/// `trusted` tape chain. With `d = ((2^54 + y) - 2^54) - y`, `d`'s form
/// reduces to 0 rationally but is -1 at `y = 1` in f64. The old code
/// stripped `d` and claimed `sqrt(z^2 + d) = |z|`, collapsing a real
/// `sqrt(8) ≈ 2.83` vs `|3| = 3` jump at `(z, y) = (3, 1)`.
#[test]
fn meet_refuses_sqrt_discarding_a_cancelled_zero_partner() {
    let mut g = Graph::new();
    let z = g.var(Var::X);
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, y);
    let diff = g.sub(shifted, two54);
    let d = g.sub(diff, y);
    let zsq = g.un(UnOp::Square, z);
    let inner = g.add(zsq, d);
    let r = g.un(UnOp::Sqrt, inner);
    let az = g.un(UnOp::Abs, z);
    let s = g.select(t, r, az);
    assert!(!meet_of(s, &g));
}

/// Round 3, S2a: a `Div` buried inside the switch (here `t/t`, which
/// jumps 0 → 1 at t = 0) must refuse the whole meet before any pivot is
/// picked. The outer `Sub` of `sqrt(t/t) - 0.5` looks continuous at its
/// SSA, so the old per-atom check never reached the `Div`.
#[test]
fn meet_refuses_switch_hiding_a_non_fixed_div() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let half = g.constant(0.5);
    let tt = g.bin(BinOp::Div, t, t);
    let sqt = g.un(UnOp::Sqrt, tt);
    let switch = g.sub(sqt, half);
    let s = g.select(switch, sqt, half);
    assert!(!meet_of(s, &g));
}

/// Round 3, S2b: a `Floor` buried under an otherwise continuous switch
/// jumps across every integer. In `c = t + floor(t) + 0.5` the old pivot
/// picker chose the continuous atom `t` and substituted `t = -floor(t) -
/// 0.5` through the branches, matching `t` with `-floor(t) - 0.5` rationally
/// and claiming a false meet across the floor jump.
#[test]
fn meet_refuses_switch_hiding_a_floor() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let half = g.constant(0.5);
    let ft = g.un(UnOp::Floor, t);
    let tplus = g.add(t, ft);
    let switch = g.add(tplus, half);
    let nft = g.un(UnOp::Neg, ft);
    let nhalf = g.constant(-0.5);
    let branch2 = g.add(nft, nhalf);
    let s = g.select(switch, t, branch2);
    assert!(!meet_of(s, &g));
}

/// Without length prefixes the variable-length params and p_spans sections
/// can fuse across two distinct `Ctx`es, so a cached meet result for one
/// is read back for the other. Example: `params = [1, f(7), 1, 0, f(1), 1, 0]`
/// with no p_spans produces the same key bytes as `params = [1]` with
/// param 0 ranged `[f(7), 1]` on band `[f(1), 1]` (`f(n) =
/// f64::from_bits(n)`). The fix pushes an explicit count before every
/// variable-length section. The two contexts here return different
/// `meet` values — `a_ctx` fixes `p = 1` so both branches evaluate to
/// the constant `1` and meet, while `b_ctx` ranges `p` over
/// `[subnormal, 1]` so `safe_sqrt_of_square` refuses the sqrt→abs fold
/// and the branches stay opaquely distinct — so observing both proves
/// the keys reach a fresh evaluation and the stale cache cannot leak.
#[test]
fn meet_cache_key_domain_separates_params_from_param_spans() {
    use crate::eval::context::ParamSpans;
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let p = g.var(Var::Param(0));
    let psq = g.un(UnOp::Square, p);
    let sqrt_psq = g.un(UnOp::Sqrt, psq);
    let abs_p = g.un(UnOp::Abs, p);
    let s = g.select(t, sqrt_psq, abs_p);
    let tape = Tape::new(&g, s);
    let i = tape.ssa.len() - 1;
    let b = [I::new(0.0, 0.0); 3];

    let f = f64::from_bits;
    let a_ctx = Ctx { t: 0.0, params: vec![1.0, f(7), 1.0, 0.0, f(1), 1.0, 0.0], t_span: None, p_spans: ParamSpans::NONE };
    let mut b_spans = ParamSpans::new([(0, (f(1), 1.0))]);
    b_spans.set_span(0, (f(7), 1.0));
    let b_ctx = Ctx { t: 0.0, params: vec![1.0], t_span: None, p_spans: b_spans };
    // The key test: the two contexts return different meet values, so
    // if the cache keys collided the second call would read the stale
    // first value and this assertion would flip.
    assert!(meet(&tape, &a_ctx, i, b), "a_ctx fixes p = 1 so both branches reduce to the constant 1");
    assert!(!meet(&tape, &b_ctx, i, b), "b_ctx's subnormal-reaching span refuses the sqrt→abs identity");

    // Belt and braces: reconstruct the keys inline and show they
    // differ at all, mirroring the real implementation.
    let mut key_a = vec![i as u64, u64::MAX, 0, 0];
    let mut key_b = key_a.clone();
    for x in &b {
        key_a.push(x.lo.to_bits());
        key_a.push(x.hi.to_bits());
        key_b.push(x.lo.to_bits());
        key_b.push(x.hi.to_bits());
    }
    key_a.push(a_ctx.t.to_bits());
    key_a.push(a_ctx.t_span.is_some() as u64);
    key_b.push(b_ctx.t.to_bits());
    key_b.push(b_ctx.t_span.is_some() as u64);
    key_a.push(a_ctx.p_spans.iter().count() as u64);
    for s in a_ctx.p_spans.iter() {
        key_a.push(s.span.0.to_bits());
        key_a.push(s.span.1.to_bits());
        key_a.push(s.band.0.to_bits());
        key_a.push(s.band.1.to_bits());
        key_a.push(s.derived as u64);
    }
    key_b.push(b_ctx.p_spans.iter().count() as u64);
    for s in b_ctx.p_spans.iter() {
        key_b.push(s.span.0.to_bits());
        key_b.push(s.span.1.to_bits());
        key_b.push(s.band.0.to_bits());
        key_b.push(s.band.1.to_bits());
        key_b.push(s.derived as u64);
    }
    assert_ne!(key_a, key_b);
}

/// Round 3, S4a: `select(t, abs(d), 0)` with `d = ((2^54 + y) - 2^54) - y`
/// must not meet. The old constant-form fold `(UnOp::Abs, Some(0)) =>
/// Form::constant(0)` bypassed `emit_un`'s `trusted` guard, so `abs(d)`
/// reduced to the rational constant 0 and claimed a meet with the zero
/// branch. In f64, at y = 1, `abs(d) = 1 ≠ 0`.
#[test]
fn meet_refuses_abs_of_a_cancelled_zero() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, y);
    let diff = g.sub(shifted, two54);
    let d = g.sub(diff, y);
    let abs_d = g.un(UnOp::Abs, d);
    let s = g.select(t, abs_d, zero);
    assert!(!meet_of(s, &g));
}

/// Round 3, S4b: same but for `Square`. In f64 at y = 1 `square(d) = 1 ≠ 0`.
#[test]
fn meet_refuses_square_of_a_cancelled_zero() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, y);
    let diff = g.sub(shifted, two54);
    let d = g.sub(diff, y);
    let sq_d = g.un(UnOp::Square, d);
    let s = g.select(t, sq_d, zero);
    assert!(!meet_of(s, &g));
}

/// Round 4, S1: the sqrt→|u| rewrite reaches an `u_ssa` through the
/// Add/Sub strip walk but `forms[u_ssa]` is empty when `u_ssa` sits
/// beneath a fixed ancestor the needed-set skipped. With a fixed
/// param `p = 3`, `square(p)` is fixed so its operand `p_ssa` never
/// gets a form, yet the walker still lands on `p_ssa` as the square
/// root of a zero-stripped partner. The old `.expect("square operand
/// needed")` panicked; the fix evaluates the fixed value in place
/// (or falls through cleanly). The meet should succeed here:
/// `sqrt(t² + 9)` at `t = 0` is `3`, matching `|p| = 3`.
#[test]
fn meet_tolerates_sqrt_with_a_fixed_square_partner() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let p = g.var(Var::Param(0));
    let sq_t = g.un(UnOp::Square, t);
    let sq_p = g.un(UnOp::Square, p);
    let sum = g.add(sq_t, sq_p);
    let r = g.un(UnOp::Sqrt, sum);
    let ap = g.un(UnOp::Abs, p);
    let s = g.select(t, r, ap);
    let tape = Tape::new(&g, s);
    let ctx = Ctx::new(0.0, vec![3.0]);
    let b = [I::new(-1.0, 1.0); 3];
    // Pre-fix: this call panicked at join.rs:376 instead of returning.
    assert!(meet(&tape, &ctx, tape.ssa.len() - 1, b));
}

/// Round 4, S2: `switch_continuous` must refuse `CornerReach` — the
/// kernel's corner primitive is NOT continuous everywhere on finite
/// inputs, so a switch cone that contains it cannot be solved by
/// pivot substitution. The old denylist with `_ => true` admitted it.
/// Here `u = sqrt(corner_reach(0, 0, 1, t))`, and the switch
/// `u - 0.5` takes `u` on one side and `0.5` on the other: the two
/// jump from `0.5` to `0` as `u` crosses `0.5`.
#[test]
fn meet_refuses_switch_hiding_a_corner_reach() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let one = g.constant(1.0);
    let half = g.constant(0.5);
    let cr = g.corner_reach(zero, zero, one, t);
    let u = g.un(UnOp::Sqrt, cr);
    let switch = g.sub(u, half);
    let s = g.select(switch, u, half);
    assert!(!meet_of(s, &g));
}

/// Round 4, S4a: `c = ((2^54 + t) - 2^54) - 4` rationally solves to
/// `t = 4` and both branches `square(t)` and `16` match there, but
/// the f64 switch flips sign far from `t = 4` (near `t = 2^53`),
/// and at the actual f64 crossing `square(t) != 16`. The outer
/// `Sub` has catastrophic cancellation at the inner `(2^54 + t) -
/// 2^54`, so the Form at that SSA stays an opaque atom, the
/// rational pivot for the outer switch falls on that atom instead
/// of `t`, and the branches compare as `{square(t)}` against
/// `{const 16}` — distinct.
#[test]
fn meet_refuses_switch_with_a_cancelled_pivot() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let four = g.constant(4.0);
    let sixteen = g.constant(16.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, t);
    let diff = g.sub(shifted, two54);
    let c = g.sub(diff, four);
    let sq_t = g.un(UnOp::Square, t);
    let s = g.select(c, sq_t, sixteen);
    assert!(!meet_of(s, &g));
}

/// Round 4, S4b: `d = ((2^54 + y) - 2^54) - y` folds rationally to
/// `0`, but `d = -1` at `y = 1` in f64. The old code let the Mul
/// constant-form fold `(BinOp::Mul, Some(0), _) => b.scale(0)`
/// collapse `d * d` to the constant `0`, matching the constant-`0`
/// branch and claiming a meet. With the cancellation-safe Add/Sub
/// guard the inner `(2^54 + y) - 2^54` stays an opaque `Atom::Ins`,
/// so `d`'s form carries that atom and never reduces to `0`; `d * d`
/// falls through to `Atom::Bin(Mul, d_form, d_form)`, distinct from
/// `Form::constant(0)`.
#[test]
fn meet_refuses_mul_folding_a_cancelled_zero() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, y);
    let diff = g.sub(shifted, two54);
    let d = g.sub(diff, y);
    let dd = g.mul(d, d);
    let s = g.select(t, dd, zero);
    assert!(!meet_of(s, &g));
}

/// Round 5, S1: `safe_sqrt_of_square` accepted a `[0, 0]` square
/// operand bound as the "identically zero" case, but with a fixed
/// `p = 2^-600` the f64 `p * p` underflows to `0.0` while `|p|` stays
/// `2^-600` exactly. `sqrt_operand_as_square` then folded through the
/// `Graph::real` wrapper (which keeps `sqrt(real(sq_p))` out of the
/// `fixed` fast path), read `fixed_q(p_ssa) = 2^-600`, and emitted
/// `Form::constant(2^-600)` for the sqrt branch, matching
/// `abs(p)`'s constant. In f64 the branches are `sqrt(0) = 0` and
/// `|p| = 2^-600` — a `2^-600` jump. The fix adds a `u_ssa` bound
/// check: if the `sq` bound collapses to `[0, 0]`, the operand
/// itself must be identically zero too.
#[test]
fn meet_refuses_sqrt_of_square_underflowing_for_a_fixed_param() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let p = g.var(Var::Param(0));
    let sq_p = g.un(UnOp::Square, p);
    let real_sq_p = g.real(sq_p);
    let r = g.un(UnOp::Sqrt, real_sq_p);
    let ap = g.un(UnOp::Abs, p);
    let s = g.select(t, r, ap);
    let tape = Tape::new(&g, s);
    let ctx = Ctx::new(0.0, vec![2.0f64.powi(-600)]);
    let b = [I::new(-1.0, 1.0); 3];
    assert!(!meet(&tape, &ctx, tape.ssa.len() - 1, b));
}

/// Round 5, S2: `switch_continuous` admitted any cone whose operations
/// were each named "continuous", even when interval evaluation of an
/// intermediate SSA produced `±inf`. With
/// `u = max(-2, min(0, square(t) - square(2*t)))` on a span containing
/// `t = 2^512`, `square(t)` overflows to `inf`, `square(2*t)` overflows
/// to `inf`, and `inf - inf` becomes `0` through the kernel's
/// `defined` rule. Just below `2^512` the inner diff is a huge negative
/// clamped to `-2`; at `2^512` it is `0`, so `u` jumps from `-2` to
/// `0` and `select(u + 1, u, -1)` jumps from `-2` to `-1`. The old
/// pivot picker folded this into a rational meet. The new
/// finite-bounds gate refuses it: `min(0, ±inf)` has `lo = -inf`.
#[test]
fn meet_refuses_switch_hiding_an_overflow_induced_inf_minus_inf() {
    use crate::eval::context::ParamSpans;
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let two = g.constant(2.0);
    let neg_two = g.constant(-2.0);
    let zero = g.constant(0.0);
    let one = g.constant(1.0);
    let neg_one = g.constant(-1.0);
    let two_t = g.mul(two, t);
    let sq_t = g.un(UnOp::Square, t);
    let sq_two_t = g.un(UnOp::Square, two_t);
    let diff = g.sub(sq_t, sq_two_t);
    let clamp_hi = g.bin(BinOp::Min, zero, diff);
    let u = g.bin(BinOp::Max, neg_two, clamp_hi);
    let switch = g.add(u, one);
    let s = g.select(switch, u, neg_one);
    let tape = Tape::new(&g, s);
    let ctx = Ctx { t: 2.0f64.powi(512), params: vec![], t_span: Some((2.0f64.powi(511), f64::MAX / 2.0)), p_spans: ParamSpans::NONE };
    let b = [I::new(0.0, 0.0); 3];
    assert!(!meet(&tape, &ctx, tape.ssa.len() - 1, b));
}

/// Round 5, S4a: `add_sub_lossless` used a `2^50` magic threshold on
/// `max_op / max_res`. With `y ∈ [-64, 64]`, the inner Sub
/// `(2^54 + y) - 2^54` has result interval `[-64, 64]` and operand
/// magnitude `2^54`, so `2^54 / 64 = 2^48 < 2^50` and the threshold
/// certified the subtraction as lossless. Combined with the cancelled
/// `((2^54 + y) - 2^54) - y`, Form folded `d` to `0` and `d * d` to
/// `0`, claiming a meet with the zero branch though in f64 at `y = 1`
/// `d = -1`. The new rule — `min_mag(res) >= max_op * EPSILON * 2` —
/// is the mathematical no-rounding condition: the result interval
/// contains 0 so its min magnitude is 0, which cannot exceed
/// `ulp(2^54) = 4`. Rejected without any magic constant.
#[test]
fn meet_refuses_mul_folding_a_cancelled_zero_on_a_large_box() {
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let t = g.var(Var::T);
    let zero = g.constant(0.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, y);
    let diff = g.sub(shifted, two54);
    let d = g.sub(diff, y);
    let dd = g.mul(d, d);
    let s = g.select(t, dd, zero);
    let b = [I::new(-64.0, 64.0); 3];
    assert!(!meet_in(s, &g, b));
}

/// Round 5, S4b: the same magic `2^50` threshold also missed
/// `((2^54 + t) - 2^54) - 3` as a switch on `t ∈ [-64, 64]`. In
/// rationals the switch is `t - 3`, with root `t = 3` where
/// `square(t) = 9` matches the constant-`9` branch. In f64 the inner
/// `fl(2^54 + t)` rounds to the nearest multiple of `ulp(2^54) = 4`,
/// so the actual f64 root is near `t = 2` where `square(t) = 4 ≠ 9`.
/// The no-rounding rule rejects the inner Sub (result interval
/// `[-64, 64]` contains 0, operand magnitude `2^54`), keeping the
/// switch an opaque atom so the rational pivot never equates the
/// branches.
#[test]
fn meet_refuses_switch_with_a_cancelled_pivot_on_a_large_box() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let three = g.constant(3.0);
    let nine = g.constant(9.0);
    let two54 = g.constant((1u64 << 54) as f64);
    let shifted = g.add(two54, t);
    let diff = g.sub(shifted, two54);
    let c = g.sub(diff, three);
    let sq_t = g.un(UnOp::Square, t);
    let s = g.select(c, sq_t, nine);
    let tape = Tape::new(&g, s);
    let ctx = Ctx { t: 0.0, params: vec![], t_span: Some((-64.0, 64.0)), p_spans: crate::eval::context::ParamSpans::NONE };
    let b = [I::new(-64.0, 64.0); 3];
    assert!(!meet(&tape, &ctx, tape.ssa.len() - 1, b));
}

/// Round 6, S1: with fixed `p = 1 + 2^-27`, `square(p)` rounds in f64 to
/// `1 + 2^-26` (dropping `2^-54`), so `sqrt(t^2 + square(p))` approaches
/// `sqrt(1 + 2^-26) < p` as `t -> 0`, strictly below `abs(p)`. A fixed
/// square only folds to `|p|` when its f64 value equals the exact rational
/// square `p * p`.
#[test]
fn meet_refuses_sqrt_of_inexact_fixed_square() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let p = g.var(Var::Param(0));
    let sq_t = g.un(UnOp::Square, t);
    let sq_p = g.un(UnOp::Square, p);
    let sum = g.add(sq_t, sq_p);
    let root = g.un(UnOp::Sqrt, sum);
    let abs_p = g.un(UnOp::Abs, p);
    let s = g.select(t, root, abs_p);
    let tape = Tape::new(&g, s);
    let ctx = Ctx { t: 0.0, params: vec![1.0 + 2.0_f64.powi(-27)], t_span: Some((-1.0, 1.0)), p_spans: crate::eval::context::ParamSpans::NONE };
    let b = [I::new(-1.0, 1.0); 3];
    assert!(!meet(&tape, &ctx, tape.ssa.len() - 1, b));
}

/// `t * (1 / t)` has right-hand limit `1` as `t -> 0+`, not `0`. A
/// vanishing divisor must bail out unconditionally, and multiplying `0` by
/// an unbounded operand (`1 / sin(t)`, `ln(t)`) must never fold to `0`.
#[test]
fn meet_refuses_zero_times_singular_reciprocal() {
    let b = [I::new(-0.25, 0.25); 3];
    let ctx = Ctx { t: 0.0, params: vec![], t_span: Some((-0.25, 0.25)), p_spans: crate::eval::context::ParamSpans::NONE };
    // Direct t * (1 / t) vs t * p on shared switch t.
    {
        let mut g = Graph::new();
        let (t, one, zero) = (g.var(Var::T), g.constant(1.0), g.constant(0.0));
        let p = g.select(t, one, zero);
        let tp = g.mul(t, p);
        let inv = g.bin(BinOp::Div, one, t);
        let tinv = g.mul(t, inv);
        let s = g.select(t, tp, tinv);
        let tape = Tape::new(&g, s);
        assert!(!meet(&tape, &ctx, tape.ssa.len() - 1, b));
    }
    // Opaque singular reciprocal: t * (1 / sin(t)) has limit 1 as t -> 0.
    {
        let mut g = Graph::new();
        let (t, one, zero) = (g.var(Var::T), g.constant(1.0), g.constant(0.0));
        let st = g.un(UnOp::Sin, t);
        let inv = g.bin(BinOp::Div, one, st);
        let prod = g.mul(t, inv);
        let s = g.select(t, zero, prod);
        let tape = Tape::new(&g, s);
        assert!(!meet(&tape, &ctx, tape.ssa.len() - 1, b));
    }
}
