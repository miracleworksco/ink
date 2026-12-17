//! Switches and atoms where floats overflow or round apart: no root is held
//! past the floats, and the rounded value stays in the bound.

use super::*;

#[test]
fn an_infinite_input_is_no_atom_of_a_polynomial() {
    // In real arithmetic ((p + t) - p) t - 1 is t^2 - 1 for a finite p.
    // With p at -inf, both selects pick 0 at t = 2. Rounding can also
    // separate the switches at t = 1 for a finite p.
    let mut g = Graph::new();
    let (p, t, one) = (g.var(Var::Param(0)), g.var(Var::T), g.constant(1.0));
    let sum = g.bin(BinOp::Add, p, t);
    let less = g.bin(BinOp::Sub, sum, p);
    let square = g.bin(BinOp::Mul, less, t);
    let (c, d) = (g.bin(BinOp::Sub, square, one), g.bin(BinOp::Sub, t, one));
    let tape = sum_of(&mut g, c, d);
    let over = |p: (f64, f64)| Ctx { t_span: Some((0.0, 2.0)), p_spans: ParamSpans::new([(0, p)]), ..Ctx::new(1.0, vec![p.0]) };
    let inf = f64::NEG_INFINITY;
    let at = eval_point(&tape, &Ctx::new(2.0, vec![inf]), [0.0; 3]);
    let v = eval_interval_cases(&tape, &over((inf, inf)), ORIGIN);
    assert!(at == 0.0 && v.contains(at) && v.contains(1.0), "{at} outside {v:?}");
    let at = eval_point(&tape, &Ctx::new(1.0, vec![2f64.powi(-53)]), [0.0; 3]);
    let v = eval_interval_cases(&tape, &over((-3.0, 5.0)), ORIGIN);
    assert!(at == 0.0 && v.contains(at) && v.contains(1.0), "{at} outside {v:?}");
    // A finite input, a product past the floats: (3x - 2x) - 1 is x - 1, and
    // x^2 - 1 that times x + 1, until 3x and 2x are both inf.
    let mut g = Graph::new();
    let (x, three, two, one) = (g.var(Var::X), g.constant(3.0), g.constant(2.0), g.constant(1.0));
    let (x3, x2, xx) = (g.bin(BinOp::Mul, three, x), g.bin(BinOp::Mul, two, x), g.bin(BinOp::Mul, x, x));
    let line = g.bin(BinOp::Sub, x3, x2);
    let (c, d) = (g.bin(BinOp::Sub, line, one), g.bin(BinOp::Sub, xx, one));
    let tape = sum_of(&mut g, c, d);
    let (ctx, b) = (Ctx::new(0.0, vec![]), |hi: f64| [I::new(0.0, hi), I::point(0.0), I::point(0.0)]);
    let at = eval_point(&tape, &ctx, [f64::MAX, 0.0, 0.0]);
    let v = eval_interval_cases(&tape, &ctx, b(f64::MAX));
    assert!(at == 0.0 && v.contains(at) && v.contains(1.0), "{at} outside {v:?}");
    assert_eq!(eval_interval_cases(&tape, &ctx, b(1e100)), I::point(1.0));
}

#[test]
fn no_root_is_held_where_floats_overflow() {
    // (3t - 2t) - 1 rises through 1 in real numbers. At t = f64::MAX both
    // products are inf and inf less inf is 0: -1, the first branch, far past 1.
    let mut g = Graph::new();
    let (t, three, two, one, zero) = (g.var(Var::T), g.constant(3.0), g.constant(2.0), g.constant(1.0), g.constant(0.0));
    let (t3, t2) = (g.bin(BinOp::Mul, three, t), g.bin(BinOp::Mul, two, t));
    let line = g.bin(BinOp::Sub, t3, t2);
    let c = g.bin(BinOp::Sub, line, one);
    let f = g.select(c, t, zero);
    let tape = Tape::new(&g, f);
    let (all, last) = (over_t((0.0, f64::MAX)), Ctx::new(f64::MAX, vec![]));
    let at = eval_point(&tape, &last, [0.0; 3]);
    let v = eval_interval_cases(&tape, &all, ORIGIN);
    assert!(at == f64::MAX && v.contains(at), "{at} outside {v:?}");
    let cond = tape.ssa[tape.ssa.len() - 1].a as usize;
    assert!(Monotone::of(&tape, &all, cond, ORIGIN).is_none() && crate::eval::moment(&tape, &all, cond, ORIGIN).is_none());
    // Where no product overflows the root is held: t only up to 1.
    let near = over_t((0.0, 1e300));
    assert!(crate::eval::moment(&tape, &near, cond, ORIGIN).is_some_and(|m| m.at == 1.0 && m.rising));
    assert_eq!(eval_interval_cases(&tape, &near, ORIGIN), I::new(0.0, 1.0));
    // Beside a second switch, its own root held: t + 1 there.
    let d = g.bin(BinOp::Sub, t, two);
    let step = g.select(d, zero, one);
    let both = g.bin(BinOp::Add, f, step);
    let tape = Tape::new(&g, both);
    let (at, v) = (eval_point(&tape, &last, [0.0; 3]), eval_interval_cases(&tape, &all, ORIGIN));
    assert!(at == f64::MAX && v.contains(at), "{at} outside {v:?}");
    // With t - 1, 0 at the same float: one switch only where neither overflows.
    let d = g.bin(BinOp::Sub, t, one);
    let tape = sum_of(&mut g, c, d);
    let (at, v) = (eval_point(&tape, &last, [0.0; 3]), eval_interval_cases(&tape, &all, ORIGIN));
    assert!(at == 0.0 && v.contains(at) && v.contains(1.0), "{at} outside {v:?}");
    assert_eq!(eval_interval_cases(&tape, &near, ORIGIN), I::point(1.0));
}

#[test]
fn an_atom_made_of_values_past_the_floats_has_its_plain_bound() {
    // k, 1 + ((3t - 2t) - t) held between 0 and 1, is 1 for real numbers: x k
    // would be one switch with x. At t = 2^1023 both products are inf and inf
    // less inf is 0, so k is 0 and x k is not negative at x = -1: 1 + 1.
    let mut g = Graph::new();
    let (x, t, three, two, one, zero) = (g.var(Var::X), g.var(Var::T), g.constant(3.0), g.constant(2.0), g.constant(1.0), g.constant(0.0));
    let (t3, t2) = (g.bin(BinOp::Mul, three, t), g.bin(BinOp::Mul, two, t));
    let line = g.bin(BinOp::Sub, t3, t2);
    let level = g.bin(BinOp::Sub, line, t);
    let lifted = g.bin(BinOp::Add, one, level);
    let floored = g.bin(BinOp::Max, lifted, zero);
    let k = g.bin(BinOp::Min, floored, one);
    let xk = g.bin(BinOp::Mul, x, k);
    let tape = sum_of(&mut g, xk, x);
    let (top, b) = (2f64.powi(1023), [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)]);
    let at = eval_point(&tape, &Ctx::new(top, vec![]), [-1.0, 0.0, 0.0]);
    let v = eval_interval_cases(&tape, &over_t((0.0, top)), b);
    assert!(at == 2.0 && v.contains(at) && v.contains(1.0), "{at} outside {v:?}");
    // The atom's own bound is finite, what it is made of is not: no scope's bound
    // of it (1, for real numbers) proves the cofactor's sign.
    let ctx = over_t((0.0, top));
    let mut reader = Reader::new(&tape, &ctx, b);
    let of: Vec<usize> = tape.ssa.iter().filter(|i| matches!(i.op, crate::tape::Op::Select)).map(|i| i.a as usize).collect();
    let (with_k, alone) = (reader.form(of[0]).expect("x k"), reader.form(of[1]).expect("x"));
    assert_eq!(reader.real_relation(&with_k, &alone), None);
    assert!(reader.plain(of[0]) == (I::new(-1.0, 1.0), false) && reader.plain(of[1]) == (I::new(-1.0, 1.0), true));
    // Half the least negative subnormal rounds to zero at the overflow endpoint.
    let half = g.constant(0.5);
    let above = g.bin(BinOp::Max, k, half);
    let xk = g.bin(BinOp::Mul, x, above);
    let tape = sum_of(&mut g, xk, x);
    for t in [0.0, 1.0, 1e17 + 2.0, top] {
        assert_eq!(eval_point(&tape, &Ctx::new(t, vec![]), [-1.0, 0.0, 0.0]), 1.0);
    }
    let at = eval_point(&tape, &Ctx::new(top, vec![]), [-f64::from_bits(1), 0.0, 0.0]);
    let v = eval_interval_cases(&tape, &ctx, b);
    assert!(at == 2.0 && v.contains(at) && v.contains(1.0), "{at} outside {v:?}");
}

#[test]
fn a_switch_the_scope_decides_stays_open_where_floats_overflow() {
    // (3t - 2t) - 1 is t - 1 for real numbers, positive over t from 2^1020 to
    // 2^1023: the scope's bound takes the second branch, 0. At 2^1023 both
    // products are inf, and inf less inf is 0: -1, the first branch, t.
    let mut g = Graph::new();
    let (t, three, two, one, zero) = (g.var(Var::T), g.constant(3.0), g.constant(2.0), g.constant(1.0), g.constant(0.0));
    let (t3, t2) = (g.bin(BinOp::Mul, three, t), g.bin(BinOp::Mul, two, t));
    let line = g.bin(BinOp::Sub, t3, t2);
    let c = g.bin(BinOp::Sub, line, one);
    let f = g.select(c, t, zero);
    let tape = Tape::new(&g, f);
    let (low, top) = (2f64.powi(1020), 2f64.powi(1023));
    let ctx = over_t((low, top));
    assert_eq!(crate::eval::eval_interval_scope(&tape, &ctx, ORIGIN, None), I::point(0.0));
    let at = eval_point(&tape, &Ctx::new(top, vec![]), [0.0; 3]);
    let v = eval_interval_cases(&tape, &ctx, ORIGIN);
    assert!(at == top && v == I::new(0.0, top), "{at} outside {v:?}");
    // Beside a second switch, and among more than are split: still both branches.
    let mut sum = f;
    for k in 0..4 {
        let (edge, step) = (g.constant(low * f64::from(2 + k)), g.constant(1.0));
        let d = g.bin(BinOp::Sub, t, edge);
        let s = g.select(d, zero, step);
        sum = g.bin(BinOp::Add, sum, s);
        let tape = Tape::new(&g, sum);
        let (at, v) = (eval_point(&tape, &Ctx::new(top, vec![]), [0.0; 3]), eval_interval_cases(&tape, &ctx, ORIGIN));
        assert!(at >= top && v.contains(at) && v.contains(0.0), "{k}: {at} outside {v:?}");
    }
    // Where no product overflows the scope's decision stands: 0 alone.
    assert_eq!(eval_interval_cases(&tape, &over_t((2f64.powi(1000), 2f64.powi(1010))), ORIGIN), I::point(0.0));
    // It stands too where the plain bound, which holds the float value, decides
    // alike: at least 1 whatever the difference is. The rest keeps the scope's
    // bound: (p + 1) - p is 1, between 0 and 2 in plain bounds.
    let floored = g.bin(BinOp::Max, c, one);
    let p = g.var(Var::Param(0));
    let lifted = g.bin(BinOp::Add, p, one);
    let unit = g.bin(BinOp::Sub, lifted, p);
    let s = g.select(floored, t, zero);
    let f = g.bin(BinOp::Add, s, unit);
    let tape = Tape::new(&g, f);
    let ctx = Ctx { t_span: Some((low, top)), p_spans: ParamSpans::new([(0, (0.0, 1.0))]), ..Ctx::new(span_mid((low, top)), vec![0.5]) };
    let v = eval_interval_cases(&tape, &ctx, ORIGIN);
    assert!(v.contains(1.0) && v.hi - v.lo < 1e-9, "{v:?}");
}

#[test]
fn forced_case_keeps_the_rounded_value_when_its_condition_overflows() {
    let mut g = Graph::new();
    let (t, p, one) = (g.var(Var::T), g.var(Var::Param(0)), g.constant(1.0));
    let line = overflow_line(&mut g, t);
    let condition = g.bin(BinOp::Sub, line, one);
    let lifted = g.bin(BinOp::Add, p, one);
    let difference = g.bin(BinOp::Sub, lifted, p);
    let result = g.select(condition, difference, one);
    let tape = Tape::new(&g, result);

    let time = (2f64.powi(1020), 2f64.powi(1023));
    let top = 2f64.powi(53);
    let param = (top - 4.0, top);
    let ctx = Ctx { t_span: Some(time), p_spans: ParamSpans::new([(0, param)]), ..Ctx::new(span_mid(time), vec![span_mid(param)]) };
    let at = eval_point(&tape, &Ctx::new(time.1, vec![param.1]), [0.0; 3]);
    assert_eq!(at, 0.0);
    let bound = eval_interval_cases(&tape, &ctx, ORIGIN);
    assert!(bound.contains(at), "{at} outside {bound:?}");
}

#[test]
fn confirmed_select_keeps_its_overflowing_branch_value() {
    let mut g = Graph::new();
    let (t, zero, one) = (g.var(Var::T), g.constant(0.0), g.constant(1.0));
    let line = overflow_line(&mut g, t);
    let offset = g.bin(BinOp::Sub, line, one);
    let condition = g.bin(BinOp::Max, offset, one);
    let value = g.bin(BinOp::Min, line, one);
    let selected = g.select(condition, zero, value);
    let x = g.var(Var::X);
    let outer = g.select(x, selected, one);
    let top = 2f64.powi(1023);
    // Check the base result and the value inside a forced case.
    for result in [selected, outer] {
        let tape = Tape::new(&g, result);
        let at = eval_point(&tape, &Ctx::new(top, vec![]), [-1.0, 0.0, 0.0]);
        assert_eq!(at, 0.0);
        let v = eval_interval_cases(&tape, &over_t((2f64.powi(1020), top)), [I::new(-1.0, 1.0), ORIGIN[1], ORIGIN[2]]);
        assert!(v.contains(at), "{at} outside {v:?}");
    }
}

fn check_rounded_switch(g: &mut Graph, k: NodeId, ctx: &Ctx, point: &Ctx) {
    let x = g.var(Var::X);
    let sum = g.bin(BinOp::Add, x, k);
    let d = g.bin(BinOp::Sub, sum, k);
    let tape = sum_of(g, d, x);
    let at = eval_point(&tape, point, [-0.25, 0.0, 0.0]);
    assert_eq!(at, 2.0);
    let v = eval_interval_cases(&tape, ctx, [I::new(-1.0, 1.0), ORIGIN[1], ORIGIN[2]]);
    assert!(v.contains(at), "{at} outside {v:?}");
}

#[test]
fn rounded_switch_keeps_the_overflow_endpoint() {
    let mut g = Graph::new();
    let (t, zero, cap) = (g.var(Var::T), g.constant(0.0), g.constant(2f64.powi(52)));
    let line = overflow_line(&mut g, t);
    let delta = g.bin(BinOp::Sub, t, line);
    let lower = g.bin(BinOp::Max, delta, zero);
    let k = g.bin(BinOp::Min, lower, cap);
    let top = 2f64.powi(1023);
    check_rounded_switch(&mut g, k, &over_t((2f64.powi(1020), top)), &Ctx::new(top, vec![]));
}

#[test]
fn rounded_switch_keeps_a_finite_constant() {
    let mut g = Graph::new();
    let k = g.constant(2f64.powi(52));
    let ctx = Ctx::new(0.0, vec![]);
    check_rounded_switch(&mut g, k, &ctx, &ctx);
}

#[test]
fn rounded_switch_keeps_a_finite_parameter() {
    let mut g = Graph::new();
    let k = g.var(Var::Param(0));
    let cap = 2f64.powi(52);
    let point = Ctx::new(0.0, vec![cap]);
    let ctx = Ctx { p_spans: ParamSpans::new([(0, (0.0, cap))]), ..point.clone() };
    check_rounded_switch(&mut g, k, &ctx, &point);
}

#[test]
fn doubling_separately_rounded_subnormal_products_can_move_a_switch() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let tiny = f64::from_bits(1);
    let a = line_less(&mut g, x, 0.5, 2.0 * tiny);
    let b = line_less(&mut g, x, 1.0, 4.0 * tiny);
    let tape = sum_of(&mut g, a, b);
    let ctx = Ctx::new(0.0, vec![]);
    let at = eval_point(&tape, &ctx, [3.0 * tiny, 0.0, 0.0]);
    assert_eq!(at, 2.0);
    let v = eval_interval_cases(&tape, &ctx, [I::new(0.0, 8.0 * tiny), ORIGIN[1], ORIGIN[2]]);
    assert!(v.contains(at), "{at} outside {v:?}");
}

#[test]
fn scoped_fork_keeps_the_overflow_endpoint() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let edge = line_less(&mut g, t, 1.0, 2f64.powi(1022));
    let (zero, one, neg_one, half) = (g.constant(0.0), g.constant(1.0), g.constant(-1.0), g.constant(0.5));
    let switch = g.select(edge, zero, one);
    let line = overflow_line(&mut g, t);
    let residual = g.bin(BinOp::Sub, line, t);
    let lower = g.bin(BinOp::Max, residual, neg_one);
    let clamped = g.bin(BinOp::Min, lower, one);
    let shifted = g.bin(BinOp::Add, switch, clamped);
    let condition = g.bin(BinOp::Sub, shifted, half);
    let inner = g.select(condition, one, zero);
    let sum = g.bin(BinOp::Add, switch, inner);
    assert_overflow_endpoint(&Tape::new(&g, sum), ORIGIN);
}

#[test]
fn floor_cases_keep_the_overflow_endpoint() {
    let mut g = Graph::new();
    let (t, x, one, two) = (g.var(Var::T), g.var(Var::X), g.constant(1.0), g.constant(2.0));
    let line = overflow_line(&mut g, t);
    let condition = g.bin(BinOp::Sub, line, one);
    let operand = g.select(condition, two, x);
    let floor = g.un(UnOp::Floor, operand);
    assert_overflow_endpoint(&Tape::new(&g, floor), [I::new(0.0, 1.0), ORIGIN[1], ORIGIN[2]]);
}

fn overflow_line(g: &mut Graph, time: NodeId) -> NodeId {
    let (three, two) = (g.constant(3.0), g.constant(2.0));
    let (triple, double) = (g.bin(BinOp::Mul, three, time), g.bin(BinOp::Mul, two, time));
    g.bin(BinOp::Sub, triple, double)
}

fn assert_overflow_endpoint(tape: &Tape, bounds: [I; 3]) {
    let top = 2f64.powi(1023);
    let at = eval_point(tape, &Ctx::new(top, vec![]), [0.0; 3]);
    assert_eq!(at, 2.0);
    let interval = eval_interval_cases(tape, &over_t((2f64.powi(1020), top)), bounds);
    assert!(interval.contains(at), "{at} outside {interval:?}");
}
