use super::*;
use crate::eval::cases::moment;
use crate::eval::context::{ParamSpans, span_mid};
use crate::eval::point::eval_point;
use crate::graph::{BinOp, Graph, NodeId, UnOp, Var};

const ORIGIN: [I; 3] = [I { lo: 0.0, hi: 0.0 }; 3];

fn over_t(span: (f64, f64)) -> Ctx {
    Ctx { t_span: Some(span), ..Ctx::new(span_mid(span), vec![]) }
}

fn over_p0(span: (f64, f64)) -> Ctx {
    Ctx { p_spans: ParamSpans::new([(0, span)]), ..Ctx::new(0.0, vec![span_mid(span)]) }
}

fn assert_detects_jump(tape: &Tape, ctx: &Ctx, inputs: &Inputs, min_jump: f64, label: &str) {
    let (v, _sides, jump) = eval_interval_rates_jump(tape, ctx, ORIGIN, inputs);
    assert!(!v.lo.is_nan() && !v.hi.is_nan(), "{label}: NaN in value bound {v:?}");
    assert!(jump >= min_jump, "{label}: expected jump >= {min_jump}, got {jump:e}");
    let (_, rates) = eval_interval_rates(tape, ctx, ORIGIN, inputs);
    assert!(!rates[0].is_finite(), "{label}: expected unbounded rate, got {rates:?}");
    let (_, _, blur_jump) = eval_interval_scope_blur_jump(tape, ctx, ORIGIN, None);
    assert!(blur_jump >= min_jump, "{label}: expected blur jump >= {min_jump}, got {blur_jump:e}");
}

#[test]
fn select_sides_catches_one_sided_discontinuities_on_rising_switch() {
    let inputs = Inputs { t: true, params: Vec::new() };
    let ctx = over_t((-1.0, 1.0));
    let half = over_t((-0.5, 0.5));
    let wide = over_t((-1.5, 1.5));

    // 1. select(t, t / t, 0): left limit is 1, value at 0 is 0.
    {
        let mut g = Graph::new();
        let (t, zero) = (g.var(Var::T), g.constant(0.0));
        let ratio = g.bin(BinOp::Div, t, t);
        let f = g.select(t, ratio, zero);
        let tape = Tape::new(&g, f);
        assert_eq!(eval_point(&tape, &Ctx::new(-1e-6, vec![]), [0.0; 3]), 1.0);
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_detects_jump(&tape, &ctx, &inputs, 1.0, "select(t, t/t, 0)");
    }

    // 2. select(t, 0, t / t): removable discontinuity on the >= 0 branch (f(0) = 0, lim_{0+} = 1).
    {
        let mut g = Graph::new();
        let (t, zero) = (g.var(Var::T), g.constant(0.0));
        let ratio = g.bin(BinOp::Div, t, t);
        let f = g.select(t, zero, ratio);
        let tape = Tape::new(&g, f);
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_eq!(eval_point(&tape, &Ctx::new(1e-6, vec![]), [0.0; 3]), 1.0);
        assert_detects_jump(&tape, &ctx, &inputs, 1.0, "select(t, 0, t/t)");
    }

    // 3. select(t, floor(t), 0): left limit is -1, value at 0 is 0.
    {
        let mut g = Graph::new();
        let (t, zero) = (g.var(Var::T), g.constant(0.0));
        let fl = g.un(UnOp::Floor, t);
        let f = g.select(t, fl, zero);
        let tape = Tape::new(&g, f);
        assert_eq!(eval_point(&tape, &Ctx::new(-1e-6, vec![]), [0.0; 3]), -1.0);
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_detects_jump(&tape, &half, &inputs, 1.0, "select(t, floor(t), 0) half");
        assert_detects_jump(&tape, &wide, &inputs, 1.0, "select(t, floor(t), 0) wide");
    }

    // 4. select(t, 0, floor(-t)): f(0) = 0, right limit is -1.
    {
        let mut g = Graph::new();
        let (t, zero) = (g.var(Var::T), g.constant(0.0));
        let nt = g.neg(t);
        let fl = g.un(UnOp::Floor, nt);
        let f = g.select(t, zero, fl);
        let tape = Tape::new(&g, f);
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_eq!(eval_point(&tape, &Ctx::new(1e-6, vec![]), [0.0; 3]), -1.0);
        assert_detects_jump(&tape, &half, &inputs, 1.0, "select(t, 0, floor(-t))");
    }

    // 5. select(t, select(t, 1, 0), 0) and select(t, 0, select(-t, 1, 0)).
    {
        let mut g = Graph::new();
        let (t, zero, one) = (g.var(Var::T), g.constant(0.0), g.constant(1.0));
        let inner = g.select(t, one, zero);
        let f = g.select(t, inner, zero);
        let tape = Tape::new(&g, f);
        assert_eq!(eval_point(&tape, &Ctx::new(-1e-6, vec![]), [0.0; 3]), 1.0);
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_detects_jump(&tape, &ctx, &inputs, 1.0, "select(t, select(t, 1, 0), 0)");

        let nt = g.neg(t);
        let inner2 = g.select(nt, one, zero);
        let f2 = g.select(t, zero, inner2);
        let tape2 = Tape::new(&g, f2);
        assert_eq!(eval_point(&tape2, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_eq!(eval_point(&tape2, &Ctx::new(1e-6, vec![]), [0.0; 3]), 1.0);
        assert_detects_jump(&tape2, &ctx, &inputs, 1.0, "select(t, 0, select(-t, 1, 0))");
    }

    // 6. select(t, atan2(t, -1), pi): left limit is -pi, value at 0 is +pi.
    {
        let mut g = Graph::new();
        let (t, neg1, pi) = (g.var(Var::T), g.constant(-1.0), g.constant(std::f64::consts::PI));
        let ang = g.bin(BinOp::Atan2, t, neg1);
        let f = g.select(t, ang, pi);
        let tape = Tape::new(&g, f);
        assert!(eval_point(&tape, &Ctx::new(-1e-6, vec![]), [0.0; 3]) < -std::f64::consts::PI + 1e-3);
        assert!((eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]) - std::f64::consts::PI).abs() < 1e-12);
        assert_detects_jump(&tape, &ctx, &inputs, 2.0 * std::f64::consts::PI - 1e-6, "select(t, atan2(t, -1), pi)");
    }
}

#[test]
fn select_sides_catches_one_sided_discontinuities_on_falling_switch_and_param() {
    for var in [Var::T, Var::Param(0)] {
        let (ctx, half, inputs) = match var {
            Var::T => (over_t((-1.0, 1.0)), over_t((-0.5, 0.5)), Inputs { t: true, params: Vec::new() }),
            Var::Param(_) => (over_p0((-1.0, 1.0)), over_p0((-0.5, 0.5)), Inputs { t: false, params: vec![0] }),
            _ => unreachable!(),
        };
        let pt = |u: f64| match var {
            Var::T => Ctx::new(u, vec![]),
            Var::Param(_) => Ctx::new(0.0, vec![u]),
            _ => unreachable!(),
        };

        // select(-u, u / u, 0): < 0 branch lives on u > 0 (limit 1), >= 0 branch on u <= 0 (0).
        {
            let mut g = Graph::new();
            let (u, zero) = (g.var(var), g.constant(0.0));
            let nu = g.neg(u);
            let ratio = g.bin(BinOp::Div, u, u);
            let f = g.select(nu, ratio, zero);
            let tape = Tape::new(&g, f);
            assert_eq!(eval_point(&tape, &pt(0.0), [0.0; 3]), 0.0);
            assert_eq!(eval_point(&tape, &pt(1e-6), [0.0; 3]), 1.0);
            assert_detects_jump(&tape, &ctx, &inputs, 1.0, "select(-u, u/u, 0)");
        }

        // select(-u, 0, u / u): >= 0 branch has removable discontinuity at u = 0.
        {
            let mut g = Graph::new();
            let (u, zero) = (g.var(var), g.constant(0.0));
            let nu = g.neg(u);
            let ratio = g.bin(BinOp::Div, u, u);
            let f = g.select(nu, zero, ratio);
            let tape = Tape::new(&g, f);
            assert_eq!(eval_point(&tape, &pt(-1e-6), [0.0; 3]), 1.0);
            assert_eq!(eval_point(&tape, &pt(0.0), [0.0; 3]), 0.0);
            assert_detects_jump(&tape, &ctx, &inputs, 1.0, "select(-u, 0, u/u)");
        }

        // select(-u, floor(-u), 0): right limit is -1, value at 0 is 0.
        {
            let mut g = Graph::new();
            let (u, zero) = (g.var(var), g.constant(0.0));
            let nu = g.neg(u);
            let fl = g.un(UnOp::Floor, nu);
            let f = g.select(nu, fl, zero);
            let tape = Tape::new(&g, f);
            assert_eq!(eval_point(&tape, &pt(0.0), [0.0; 3]), 0.0);
            assert_eq!(eval_point(&tape, &pt(1e-6), [0.0; 3]), -1.0);
            assert_detects_jump(&tape, &half, &inputs, 1.0, "select(-u, floor(-u), 0)");
        }

        // select(-u, 0, floor(u)): left limit is -1, value at 0 is 0.
        {
            let mut g = Graph::new();
            let (u, zero) = (g.var(var), g.constant(0.0));
            let nu = g.neg(u);
            let fl = g.un(UnOp::Floor, u);
            let f = g.select(nu, zero, fl);
            let tape = Tape::new(&g, f);
            assert_eq!(eval_point(&tape, &pt(-1e-6), [0.0; 3]), -1.0);
            assert_eq!(eval_point(&tape, &pt(0.0), [0.0; 3]), 0.0);
            assert_detects_jump(&tape, &half, &inputs, 1.0, "select(-u, 0, floor(u))");
        }

        // select(-u, select(-u, 1, 0), 0): u > 0 gives 1, u <= 0 gives 0.
        {
            let mut g = Graph::new();
            let (u, zero, one) = (g.var(var), g.constant(0.0), g.constant(1.0));
            let nu = g.neg(u);
            let inner = g.select(nu, one, zero);
            let f = g.select(nu, inner, zero);
            let tape = Tape::new(&g, f);
            assert_eq!(eval_point(&tape, &pt(0.0), [0.0; 3]), 0.0);
            assert_eq!(eval_point(&tape, &pt(1e-6), [0.0; 3]), 1.0);
            assert_detects_jump(&tape, &ctx, &inputs, 1.0, "select(-u, select(-u, 1, 0), 0)");
        }
    }
}

#[test]
fn select_sides_catches_one_sided_jump_at_span_boundary() {
    let inputs = Inputs { t: true, params: Vec::new() };

    // Rising switch with exact root at span's upper end (t = 0):
    // sin(t) < 0 on [-0.5, 0) and sin(0) = 0 >= 0.
    for (label, build) in [
        ("boundary rising t/t", (|g: &mut Graph, t: NodeId| g.bin(BinOp::Div, t, t)) as fn(&mut Graph, NodeId) -> NodeId),
        ("boundary rising floor(t)", (|g: &mut Graph, t: NodeId| g.un(UnOp::Floor, t)) as fn(&mut Graph, NodeId) -> NodeId),
    ] {
        let mut g = Graph::new();
        let (t, zero) = (g.var(Var::T), g.constant(0.0));
        let cond = g.un(UnOp::Sin, t);
        let lt = build(&mut g, t);
        let f = g.select(cond, lt, zero);
        let tape = Tape::new(&g, f);
        let ctx = over_t((-0.5, 0.0));
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_eq!(eval_point(&tape, &Ctx::new(-1e-6, vec![]), [0.0; 3]).abs(), 1.0);
        assert_detects_jump(&tape, &ctx, &inputs, 1.0, label);
    }

    // Falling switch with exact root at span's lower end (t = 0):
    // -sin(0) = 0 >= 0 and -sin(t) < 0 on (0, 0.5].
    for (label, build) in [
        ("boundary falling t/t", (|g: &mut Graph, t: NodeId| g.bin(BinOp::Div, t, t)) as fn(&mut Graph, NodeId) -> NodeId),
        (
            "boundary falling floor(-t)",
            (|g: &mut Graph, t: NodeId| {
                let nt = g.neg(t);
                g.un(UnOp::Floor, nt)
            }) as fn(&mut Graph, NodeId) -> NodeId,
        ),
    ] {
        let mut g = Graph::new();
        let (t, zero) = (g.var(Var::T), g.constant(0.0));
        let st = g.un(UnOp::Sin, t);
        let cond = g.neg(st);
        let lt = build(&mut g, t);
        let f = g.select(cond, lt, zero);
        let tape = Tape::new(&g, f);
        let ctx = over_t((0.0, 0.5));
        assert_eq!(eval_point(&tape, &Ctx::new(0.0, vec![]), [0.0; 3]), 0.0);
        assert_eq!(eval_point(&tape, &Ctx::new(1e-6, vec![]), [0.0; 3]).abs(), 1.0);
        assert_detects_jump(&tape, &ctx, &inputs, 1.0, label);
    }
}

#[test]
fn riding_select_preserves_true_jump_for_both_moment_and_meet_paths() {
    let ctx = over_t((-1.0, 1.0));
    let inputs = Inputs { t: true, params: Vec::new() };

    // Moment path in ride(): p = select(t, 1, 0) jumps by -1, s = select(t, p, 1)
    // is identically 1, so u = s - p jumps by +1 (h = u * u forces s to ride p).
    // Double-counting p's gap onto s's moment gap would falsely cancel u's jump to 0.
    {
        let mut g = Graph::new();
        let (t, zero, one) = (g.var(Var::T), g.constant(0.0), g.constant(1.0));
        let p = g.select(t, one, zero);
        let s = g.select(t, p, one);
        let u = g.sub(s, p);
        let h = g.mul(u, u);
        let tape = Tape::new(&g, h);
        assert_eq!(eval_point(&tape, &Ctx::new(-0.5, vec![]), [0.0; 3]), 0.0);
        assert_eq!(eval_point(&tape, &Ctx::new(0.5, vec![]), [0.0; 3]), 1.0);
        assert_detects_jump(&tape, &ctx, &inputs, 1.0, "riding select moment path");
        let v = eval_interval_scope(&tape, &ctx, ORIGIN, None);
        assert!(v.contains(0.0) && v.contains(1.0), "{v:?}");
    }

    // Meet path in ride(): p = select(t, 1, 0), s = select(t, p + t, p) meets holding
    // p fixed, so u = s - p = min(t, 0) is continuous with rate in [0, 1].
    {
        let mut g = Graph::new();
        let (t, zero, one) = (g.var(Var::T), g.constant(0.0), g.constant(1.0));
        let p = g.select(t, one, zero);
        let pt = g.add(p, t);
        let s = g.select(t, pt, p);
        let u = g.sub(s, p);
        let tape = Tape::new(&g, u);
        let (_, rates, jump) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert_eq!(jump, 0.0, "continuous riding difference should not jump");
        assert!(rates[0].lo >= -1e-12 && rates[0].hi <= 1.0 + 1e-12, "{rates:?}");
    }
}

#[test]
fn non_dyadic_roots_and_continuous_or_step_switches_stay_sound_and_tight() {
    let inputs = Inputs { t: true, params: Vec::new() };

    // Non-dyadic root: 3t - 1 = 0 at 1/3 has no exact float root, so moment returns None
    // and scope stays sound (unbounded rate, enclosing all values).
    {
        let mut g = Graph::new();
        let (t, three, one, zero) = (g.var(Var::T), g.constant(3.0), g.constant(1.0), g.constant(0.0));
        let t3 = g.mul(three, t);
        let cond = g.sub(t3, one);
        let f = g.select(cond, zero, one);
        let tape = Tape::new(&g, f);
        let ctx = over_t((0.0, 1.0));
        assert_eq!(moment(&tape, &ctx, tape.ssa[tape.ssa.len() - 1].a as usize, ORIGIN), None);
        let (v, rates) = eval_interval_rates(&tape, &ctx, ORIGIN, &inputs);
        assert!(v.contains(0.0) && v.contains(1.0), "{v:?}");
        assert!(!rates[0].is_finite(), "{rates:?}");
    }

    // Continuous switch proven by join::meet keeps zero jump and exact rates.
    {
        let mut g = Graph::new();
        let (t, two, half) = (g.var(Var::T), g.constant(2.0), g.constant(0.5));
        let cond = g.sub(t, half);
        let a = g.mul(two, t);
        let b = g.add(t, half);
        let f = g.select(cond, a, b);
        let tape = Tape::new(&g, f);
        let ctx = over_t((0.0, 1.0));
        let (v, rates, jump) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert_eq!(jump, 0.0);
        assert!(rates[0].lo >= 1.0 && rates[0].hi <= 2.0, "{rates:?}");
        assert!(v.contains(0.0) && v.contains(1.5), "{v:?}");
    }

    // Continuous transcendental switch: select(t, sin(t), t) at t = 0.
    {
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let st = g.un(UnOp::Sin, t);
        let f = g.select(t, st, t);
        let tape = Tape::new(&g, f);
        let ctx = over_t((-1.0, 1.0));
        let (_, rates, jump) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert_eq!(jump, 0.0);
        assert!(rates[0].is_finite() && rates[0].hi <= 1.0 + 1e-12, "{rates:?}");
    }

    // Continuous switch with a non-linear condition (bypasses join::meet, hits moment):
    // select(t^2 - 0.25, 2t, t + 0.5) on [0.25, 1.0] meets at t = 0.5.
    {
        let mut g = Graph::new();
        let (t, qtr, half, two) = (g.var(Var::T), g.constant(0.25), g.constant(0.5), g.constant(2.0));
        let t2 = g.un(UnOp::Square, t);
        let cond = g.sub(t2, qtr);
        let a = g.mul(two, t);
        let b = g.add(t, half);
        let f = g.select(cond, a, b);
        let tape = Tape::new(&g, f);
        let ctx = over_t((0.25, 1.0));
        let (_, rates, jump) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert_eq!(jump, 0.0);
        assert!(rates[0].lo >= 1.0 && rates[0].hi <= 2.0, "{rates:?}");
    }

    // Continuous division bounded away from zero on the seam: select(t, t / (t + 1), 0).
    {
        let mut g = Graph::new();
        let (t, zero, one) = (g.var(Var::T), g.constant(0.0), g.constant(1.0));
        let denom = g.add(t, one);
        let ratio = g.bin(BinOp::Div, t, denom);
        let f = g.select(t, ratio, zero);
        let tape = Tape::new(&g, f);
        let ctx = over_t((-0.5, 0.5));
        let (_, rates, jump) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert_eq!(jump, 0.0);
        assert!(rates[0].is_finite(), "{rates:?}");
    }

    // Discontinuous step switches via moment keep exact jump bounds.
    {
        let mut g = Graph::new();
        let (t, half, two) = (g.var(Var::T), g.constant(0.5), g.constant(2.0));
        let cond = g.sub(t, half);
        let shifted = g.add(t, two);
        let f = g.select(cond, t, shifted);
        let tape = Tape::new(&g, f);
        let ctx = over_t((0.0, 1.0));
        let (v, sides, jump) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert!(sides[0] == I::point(1.0), "{sides:?}");
        assert_eq!(jump, 2.0);
        assert!(v.contains(0.0) && v.contains(3.0), "{v:?}");
    }
}

#[test]
fn eval_interval_scope_handles_overflow_without_nan_or_unsound_bounds() {
    let inputs = Inputs { t: true, params: Vec::new() };

    // Overflowing intermediate u = t + 1e308, f = u - u.
    {
        let mut g = Graph::new();
        let (t, big) = (g.var(Var::T), g.constant(1e308));
        let u = g.add(t, big);
        let f = g.sub(u, u);
        let tape = Tape::new(&g, f);
        let ctx = over_t((1e308, 1.1e308));
        let v = eval_interval_scope(&tape, &ctx, ORIGIN, None);
        assert!(!v.lo.is_nan() && !v.hi.is_nan() && v.contains(0.0), "{v:?}");
    }

    // Half-overflowing sum 1e308 + t on [0.5e308, 1.0e308].
    {
        let mut g = Graph::new();
        let (t, big) = (g.var(Var::T), g.constant(1e308));
        let f = g.add(t, big);
        let tape = Tape::new(&g, f);
        let ctx = over_t((0.5e308, 1.0e308));
        let (v, d, j) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
        assert!(!v.lo.is_nan() && !v.hi.is_nan() && !j.is_nan(), "{v:?} {d:?} {j}");
        assert!(v.contains(1.5e308) && v.hi == f64::INFINITY, "{v:?}");
    }

    // Select with infinite branch and with t/t branch stays NaN-free.
    {
        let mut g = Graph::new();
        let (t, big, two, zero) = (g.var(Var::T), g.constant(1e308), g.constant(2.0), g.constant(0.0));
        let inf = g.mul(big, two);
        let f = g.select(t, inf, zero);
        let tape = Tape::new(&g, f);
        let ctx = over_t((-1.0, 1.0));
        let sc = eval_interval_scope_every(&tape, &ctx, &inputs, ORIGIN, true);
        let o = tape.ssa.len() - 1;
        assert!(!sc.v[o].lo.is_nan() && !sc.v[o].hi.is_nan() && !sc.j[o].is_nan());
        assert!(sc.v[o].contains(0.0) && sc.v[o].hi == f64::INFINITY, "{:?}", sc.v[o]);
        assert!(!sc.rate(o, 1, 0).is_finite());
    }
}

#[test]
fn shared_switch_rider_with_singular_reciprocal_preserves_jump() {
    let inputs = Inputs { t: true, params: Vec::new() };
    let ctx = over_t((-0.25, 0.25));
    // p = select(t, 1, 0), s = select(t, t * p, t * (1 / t)), out = (s - p)^2.
    // For t < 0: p = 1, s = t, (s - p)^2 -> 1 at 0-. For t > 0: p = 0, s = 1, (s - p)^2 = 1.
    // At t = 0: p = 0, s = 0, (s - p)^2 = 0. So out jumps at t = 0 and has an unbounded rate.
    let mut g = Graph::new();
    let (t, one, zero) = (g.var(Var::T), g.constant(1.0), g.constant(0.0));
    let p = g.select(t, one, zero);
    let tp = g.mul(t, p);
    let inv = g.bin(BinOp::Div, one, t);
    let tinv = g.mul(t, inv);
    let s = g.select(t, tp, tinv);
    let diff = g.sub(s, p);
    let out = g.un(UnOp::Square, diff);
    let tape = Tape::new(&g, out);
    let (v, _, j) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
    assert!(v.contains(0.0) && v.contains(1.0), "out bound must cover 0 and 1: {v:?}");
    assert!(j >= 1.0, "must not record a small or zero jump on (s - p)^2: j={j}");
}

#[test]
fn falling_switch_nested_select_preserves_full_jump_bound() {
    let inputs = Inputs { t: true, params: Vec::new() };
    let ctx = over_t((-1.0, 1.0));
    // select(-t, 1, select(t, 0, 2)): left limit 0, point value 2, right limit 1.
    let mut g = Graph::new();
    let (t, zero, one, two) = (g.var(Var::T), g.constant(0.0), g.constant(1.0), g.constant(2.0));
    let nt = g.neg(t);
    let inner = g.select(t, zero, two);
    let out = g.select(nt, one, inner);
    let tape = Tape::new(&g, out);
    let (v, _, j) = eval_interval_rates_jump(&tape, &ctx, ORIGIN, &inputs);
    assert!(v.contains(0.0) && v.contains(1.0) && v.contains(2.0), "{v:?}");
    assert!(j >= 2.0, "nested jump of 2 must be preserved in final jump bound: j={j}");
}

#[test]
fn parameter_moves_a_continuous_switch_through_space() {
    let mut g = Graph::new();
    let (x, p, t) = (g.var(Var::X), g.var(Var::Param(0)), g.var(Var::T));
    let seam = g.sub(x, p);
    let left = g.add(t, seam);
    let one = g.constant(1.0);
    let raised = g.add(t, one);
    let ctx = Ctx { t_span: Some((-1.0, 1.0)), ..over_p0((-1.0, 1.0)) };
    for right in [t, raised] {
        let f = g.select(seam, left, right);
        let tape = Tape::new(&g, f);
        let inputs = Inputs::of([&tape], &ctx);
        let (_, d) = eval_interval_rates(&tape, &ctx, ORIGIN, &inputs);
        if right == t {
            assert!(d[0].lo > 0.99 && d[0].lo <= 1.0 && d[0].hi >= 1.0 && d[0].hi < 1.01, "{d:?}");
            assert!(d[1].lo <= -1.0 && d[1].hi >= 0.0 && d[1].is_finite(), "{d:?}");
        } else {
            assert!(!d[1].is_finite(), "{d:?}");
        }
    }
}

#[test]
fn a_spatial_promise_keeps_both_sides_of_a_jump() {
    // Two moving faces driven by the same sawtooth overlap just before
    // t = 1/3. The midpoint of this interval is on the other side.
    let mut g = Graph::new();
    let (t, x) = (g.var(Var::Param(0)), g.var(Var::X));
    let (one, two, three, twelve, width) = (g.constant(1.0), g.constant(2.0), g.constant(3.0), g.constant(12.0), g.constant(6.625));
    let time = g.mul(three, t);
    let step = g.un(UnOp::Floor, time);
    let phase = g.sub(time, step);
    let left = g.mul(three, phase);
    let right = g.mul(two, phase);
    let right = g.sub(twelve, right);
    let right = g.add(right, t);
    // The moving face has a slope bound in its own frame and in the world.
    let face = g.lipschitz(x, one);
    let dx = g.sub(x, left);
    let a = g.replace(face, &[(x, dx)].into());
    let a = g.lipschitz(a, one);
    let a = g.sub(a, width);
    let b = g.sub(right, x);
    let b = g.sub(b, one);
    let f = g.max(a, b);
    let tape = Tape::new(&g, f);
    let at = [9.5, 0.0, 0.0];
    let value = eval_point(&tape, &Ctx::new(0.0, vec![0.33]), at);
    assert!(value < 0.0);
    let bound = eval_interval_scope(&tape, &over_p0((0.25, 0.5)), at.map(I::point), None);
    assert!(bound.lo <= value && value <= bound.hi, "{bound:?} misses {value}");
}

#[test]
fn a_remainder_continued_across_its_jump_can_exceed_one() {
    // At negative u, u - frac(frac(u)) is -1. Extending that side
    // to the positive midpoint takes the inner fraction above one.
    let mut g = Graph::new();
    let (x, u) = (g.var(Var::X), g.var(Var::Param(0)));
    let mut f = u;
    for _ in 0..2 {
        let floor = g.un(UnOp::Floor, f);
        f = g.sub(f, floor);
    }
    let offset = g.sub(u, f);
    let phase = g.add(x, offset);
    let wave = g.un(UnOp::Sin, phase);
    let tape = Tape::new(&g, wave);
    let at = [1.1865234375, 0., 0.];
    let ctx = over_p0((-0.0625, 0.1875));
    let v = eval_interval_scope(&tape, &ctx, at.map(I::point), None);
    let y = eval_point(&tape, &Ctx::new(0., vec![-0.0625]), at);
    assert!(v.contains(y), "{v:?} misses {y}");
}

#[test]
fn sampled_points_stay_inside_forked_bounds() {
    let mut next = crate::eval::gradient_tests::random();
    for case in 0..1024 {
        let mut g = Graph::new();
        let time = case % 2 == 0;
        let u = g.var(if time { Var::T } else { Var::Param(0) });
        let x = g.var(Var::X);
        let one = g.constant(1.0);
        let mut f = u;
        for _ in 0..1 + next() % 3 {
            let scale = g.constant([1., 2., -1., 0.5][next() as usize % 4]);
            f = g.mul(f, scale);
            let step = g.un(UnOp::Floor, f);
            f = g.sub(f, step);
        }
        let offset = g.sub(u, f);
        let phase = g.add(x, offset);
        let wave = g.un(UnOp::Sin, phase);
        let wave = if next().is_multiple_of(2) { g.lipschitz(wave, one) } else { wave };
        let other = g.sub(f, x);
        let field = match next() % 3 {
            0 => g.max(wave, other),
            1 => g.min(wave, other),
            _ => wave,
        };
        let tape = Tape::new(&g, field);
        let span = (-((1 + next() % 8) as f64) / 16., (1 + next() % 8) as f64 / 16.);
        let ctx = if time { over_t(span) } else { over_p0(span) };
        let at = [(next() % 4096) as f64 / 1024. - 2., 0., 0.];
        let bound = eval_interval_scope(&tape, &ctx, at.map(I::point), None);
        for u in [span.0, span.0 / 2., 0., span.1 / 2., span.1] {
            let v = eval_point(&tape, &Ctx::new(u, vec![u]), at);
            assert!(bound.contains(v), "case {case}, u={u}: {bound:?} misses {v}");
        }
    }
}
