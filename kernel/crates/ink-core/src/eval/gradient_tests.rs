use super::point::GRAD_INSTRUCTIONS;
use super::{Ctx, L, eval_grads, eval_grads_at};
use crate::graph::{Graph, Var};
use crate::tape::Tape;

mod bounds;
#[test]
fn intermediate_gradients_share_one_pass_per_batch() {
    let mut graph = Graph::new();
    let x = graph.var(Var::X);
    let mut f = x;
    for i in 1..16 {
        let k = graph.constant(i as f64);
        let shifted = graph.add(x, k);
        f = graph.mul(f, shifted);
    }
    let tape = Tape::new(&graph, f);
    let instructions: Vec<_> = (0..tape.len()).step_by(3).collect();
    let pts = vec![[0.5; 3]; L + 1];
    let ctx = Ctx::new(0.0, vec![]);
    GRAD_INSTRUCTIONS.set(0);
    let rows = eval_grads_at(&tape, &ctx, &pts, &instructions);
    assert_eq!(GRAD_INSTRUCTIONS.get(), 2 * (instructions.last().unwrap() + 1));
    for (&i, row) in instructions.iter().zip(rows) {
        assert_eq!(row, eval_grads(&tape.cone(i), &ctx, &pts));
    }
}

#[test]
fn every_values_slopes_end_in_the_fields() {
    use super::{ParamSpans, eval_interval_grad, eval_interval_grad_every, forked_count, throttled_count};
    use crate::interval::I;
    let mut next = random();
    let (mut tapes, mut boxes, mut forked, mut throttled, mut differ) = (0, 0, 0, 0, 0);
    let forks0 = forked_count();
    while tapes < TAPES {
        let (g, f) = random_field(&mut next);
        let tape = Tape::new(&g, f);
        let mut pick = |n: u64| (next() % n) as usize;
        if !tape.remainders.is_empty() || tape.jumps.is_empty() {
            continue;
        }
        tapes += 1;
        for _ in 0..BOXES {
            let mut ctx = Ctx::new(pick(5) as f64 * 0.25, vec![0.4, -1.3]);
            if pick(3) == 0 {
                ctx.t_span = Some((ctx.t - 0.2, ctx.t + 0.3));
            }
            if pick(3) == 0 {
                ctx.p_spans = ParamSpans::new([(0, (0.1, 0.6)), (1, (-1.5, -1.0))]);
            }
            let w = 0.002 * 2f64.powi(pick(12) as i32);
            let c: [f64; 3] = std::array::from_fn(|_| if pick(4) == 0 { 0.0 } else { (pick(4001) as f64 - 2000.0) * 0.003 });
            let b: [I; 3] = std::array::from_fn(|k| I::new(c[k] - w * (1.0 + 0.3 * k as f64), c[k] + w));
            let before = forked_count();
            let want = eval_interval_grad(&tape, &ctx, b);
            forked += (forked_count() > before) as usize;
            let deep = throttled_count();
            let every = eval_interval_grad_every(&tape, &ctx, b);
            let got = every[every.len() - 1];
            if throttled_count() == deep {
                assert!(got.same_bits(&want), "box {b:?}, ctx {ctx:?}, tape {:?}: {got:?}, not {want:?}", tape.ssa);
            } else {
                throttled += 1;
                differ += !got.same_bits(&want) as usize;
            }
            boxes += 1;
        }
    }
    assert!(forked_count() > forks0 && forked * 10 > boxes, "{forked} of {boxes} boxes forked");
    assert!(throttled * 4 < boxes && differ > 0, "{throttled} of {boxes} boxes throttled, {differ} differ");
}

#[test]
fn every_value_alone_is_the_gradient_runs() {
    use super::{ParamSpans, eval_interval_every, eval_interval_grad_every, forked_count};
    use crate::interval::I;
    let mut next = random();
    let (mut boxes, mut forked, mut points_forked, mut derivs) = (0, 0, 0, 0);
    for n in 0..TAPES {
        let (mut g, mut f) = random_field(&mut next);
        let mut pick = |n: u64| (next() % n) as usize;
        if n % 8 == 0 {
            let d = g.derivative(f, Var::X);
            f = g.bin(crate::graph::BinOp::Max, f, d);
        }
        let tape = Tape::new(&g, f);
        derivs += !tape.slopes.is_empty() as usize;
        for _ in 0..BOXES {
            let mut ctx = Ctx::new(pick(5) as f64 * 0.25, vec![0.4, -1.3]);
            if pick(3) == 0 {
                ctx.t_span = Some((ctx.t - 0.2, ctx.t + 0.3));
            }
            if pick(3) == 0 {
                ctx.p_spans = ParamSpans::new([(0, (0.1, 0.6)), (1, (-1.5, -1.0))]);
            }
            let w = 0.002 * 2f64.powi(pick(12) as i32);
            let c: [f64; 3] = std::array::from_fn(|_| match pick(6) {
                0 => 0.0,
                1 => pick(7) as f64 - 3.0,
                2 => (pick(13) as f64 - 6.0) / 3.0,
                _ => (pick(4001) as f64 - 2000.0) * 0.003,
            });
            let b: [I; 3] = std::array::from_fn(|k| I::new(c[k] - w * (1.0 + 0.3 * k as f64), c[k] + w));
            for (b, point) in [(b, false), (b.map(|x| I::point(x.mid())), true)] {
                let f0 = forked_count();
                let want: Vec<I> = eval_interval_grad_every(&tape, &ctx, b).into_iter().map(|g| g.v).collect();
                let f1 = forked_count();
                let got = eval_interval_every(&tape, &ctx, b);
                let did = f1 > f0;
                assert!(forked_count() - f1 == f1 - f0, "box {b:?}: {} forks, not {}", forked_count() - f1, f1 - f0);
                let same = got.len() == want.len() && got.iter().zip(&want).all(|(x, y)| x.lo.to_bits() == y.lo.to_bits() && x.hi.to_bits() == y.hi.to_bits());
                assert!(same, "box {b:?}, ctx {ctx:?}, tape {:?}: {got:?}, not {want:?}", tape.ssa);
                forked += did as usize;
                points_forked += (did && point) as usize;
                boxes += 1;
            }
        }
    }
    assert!(forked * 10 > boxes && points_forked > 0 && derivs * 20 > TAPES, "{forked} of {boxes} boxes forked, {points_forked} points; {derivs} tapes read a derivative");
}

fn same_alone(tape: &Tape, ctx: &Ctx, b: [crate::interval::I; 3]) {
    use super::{eval_interval_every, eval_interval_grad_every};
    let (want, got) = std::thread::scope(|s| {
        let want: Vec<_> = s.spawn(|| eval_interval_grad_every(tape, ctx, b).into_iter().map(|g| g.v).collect()).join().unwrap();
        (want, s.spawn(|| eval_interval_every(tape, ctx, b)).join().unwrap())
    });
    let bits = |v: &[crate::interval::I]| v.iter().map(|x| (x.lo.to_bits(), x.hi.to_bits())).collect::<Vec<_>>();
    assert_eq!(bits(&got), bits(&want), "box {b:?}, ctx {ctx:?}: {got:?}, not {want:?}");
}

fn nested_floors(g: &mut Graph) -> crate::graph::NodeId {
    use crate::graph::{BinOp, UnOp};
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let (fx, fz, half) = (g.un(UnOp::Floor, x), g.un(UnOp::Floor, z), g.constant(0.5));
    let wz = g.bin(BinOp::Sub, z, fz);
    let qz = g.bin(BinOp::Sub, wz, half);
    let qz = g.un(UnOp::Abs, qz);
    let fx_qz = g.bin(BinOp::Add, fx, qz);
    let wx = g.bin(BinOp::Sub, x, fx);
    g.bin(BinOp::Add, fx_qz, wx)
}

fn in_window(g: &mut Graph, s: f64, v: impl FnOnce(&mut Graph) -> crate::graph::NodeId) -> crate::graph::NodeId {
    use crate::graph::{BinOp, UnOp};
    let t = g.var(Var::T);
    let s = g.constant(s);
    let ts = g.bin(BinOp::Add, t, s);
    let ft = g.un(UnOp::Floor, ts);
    let v = v(g);
    let a = g.bin(BinOp::Add, ft, v);
    let w = g.bin(BinOp::Sub, t, ft);
    g.bin(BinOp::Add, a, w)
}

#[test]
fn values_alone_with_a_promise_and_a_corner_test() {
    use crate::graph::BinOp;
    use crate::interval::I;
    let mut g = Graph::new();
    let a = nested_floors(&mut g);
    let (x, y, p) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Param(0)));
    let (r, guard, two) = (g.constant(1.0), g.constant(-1.0), g.constant(2.0));
    let mut cr = 0;
    let first = in_window(&mut g, 0.0, |g| {
        cr = g.corner_reach(a, y, r, guard);
        cr
    });
    let one = g.constant(1.0);
    let k = g.bin(BinOp::Div, one, p);
    let k = g.select(cr, k, two);
    let promise = g.lipschitz(x, k);
    let second = in_window(&mut g, -0.25, |g| {
        let guard = g.bin(BinOp::Sub, p, two);
        g.corner_reach(a, y, r, guard)
    });
    let f = g.bin(BinOp::Sub, first, promise);
    let f = g.bin(BinOp::Sub, f, second);
    let tape = Tape::new(&g, f);
    let mut ctx = Ctx::new(1.0, vec![1.0]);
    ctx.t_span = Some((0.5, 1.5));
    let b = [I::new(0.5, 1.5), I::new(-0.1, 0.1), I::new(0.875, 1.125)];
    same_alone(&tape, &ctx, b);
}

#[test]
fn values_alone_through_every_kind_of_instruction() {
    use crate::graph::{BinOp, UnOp};
    use crate::interval::I;
    let mut g = Graph::new();
    let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
    let w = g.within(0.2, 0.3, 0.25, 7);
    let xw = g.bin(BinOp::Mul, x, w);
    let e = g.un(UnOp::Exp, xw);
    let (two, half) = (g.constant(2.0), g.constant(1.5));
    let yy = g.bin(BinOp::Mul, y, y);
    let s = g.bin(BinOp::Add, e, yy);
    let s = g.bin(BinOp::Pow, s, half);
    let s = g.bin(BinOp::Add, s, two);
    let l = g.un(UnOp::Ln, s);
    let one = g.constant(1.0);
    let promise = g.lipschitz(l, one);
    let tz = g.bin(BinOp::Mul, t, z);
    let st = g.un(UnOp::Sin, tz);
    let rate = g.speed_read(st, &[st]);
    let field = g.bin(BinOp::Add, promise, rate);
    let field = in_window(&mut g, 0.0, |_| field);
    let a = nested_floors(&mut g);
    let (r, guard) = (g.constant(0.5), g.constant(-1.0));
    let corner = in_window(&mut g, -0.25, |g| g.corner_reach(a, y, r, guard));
    let promised = Tape::new(&g, field);
    use crate::tape::Op;
    let ops = |t: &Tape, f: fn(&Op) -> bool| t.ssa.iter().any(|i| f(&i.op));
    assert!(promised.slopes.is_empty() && ops(&promised, |o| matches!(o, Op::Deriv(3))) && ops(&promised, |o| matches!(o, Op::Lipschitz)));
    assert!(ops(&promised, |o| matches!(o, Op::Within(_))) && ops(&promised, |o| matches!(o, Op::Bin(BinOp::Pow))));
    assert!(ops(&promised, |o| matches!(o, Op::Un(UnOp::Exp))) && ops(&promised, |o| matches!(o, Op::Un(UnOp::Ln))));
    let cornered = Tape::new(&g, corner);
    assert!(ops(&cornered, |o| matches!(o, Op::CornerReach(..))));
    let mut ctx = Ctx::new(1.0, vec![]);
    ctx.t_span = Some((0.5, 1.5));
    for tape in [&promised, &cornered] {
        for w in [0.001, 0.03, 0.125, 0.6] {
            for c in [[0.0, 0.0, 1.0], [0.4, -0.05, 0.9], [1.0, 0.3, -2.0]] {
                let b = c.map(|c| I::new(c - w, c + w));
                same_alone(tape, &ctx, b);
                same_alone(tape, &ctx, b.map(|x| I::point(x.mid())));
            }
        }
    }
}

const TAPES: usize = 5000;
const BOXES: usize = 4;

pub(super) fn random() -> impl FnMut() -> u64 {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    move || {
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

fn random_field(next: &mut impl FnMut() -> u64) -> (Graph, crate::graph::NodeId) {
    use crate::graph::{BinOp, NodeId, UnOp};
    let mut g = Graph::new();
    let mut pick = |n: u64| (next() % n) as usize;
    let mut v: Vec<NodeId> = vec![g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T), g.var(Var::Param(0)), g.var(Var::Param(1))];
    for c in [0.5, -1.0, 2.0, 0.3] {
        v.push(g.constant(c));
    }
    let size = 6 + pick(30);
    for _ in 0..size {
        let n = v.len() as u64;
        let (a, b, c) = (v[pick(n)], v[pick(n)], v[pick(n)]);
        let a = if pick(2) == 0 { v[v.len() - 1 - pick(n.min(4))] } else { a };
        let x = match pick(25) {
            22..=24 => {
                let half = g.constant(0.5);
                let k = g.un(UnOp::Floor, a);
                let hk = g.bin(BinOp::Mul, half, k);
                let bk = g.bin(BinOp::Add, b, hk);
                let j = g.un(UnOp::Floor, bk);
                let fc = g.un(UnOp::Floor, c);
                let wc = g.bin(BinOp::Sub, c, fc);
                let q = g.bin(BinOp::Sub, wc, half);
                let q = g.un(UnOp::Abs, q);
                let ak = g.bin(BinOp::Sub, a, k);
                let akj = g.bin(BinOp::Sub, ak, j);
                let s = g.constant([5.0, 0.25, -1.0][pick(3)]);
                let m = g.bin(BinOp::Max, q, s);
                let mj = g.bin(BinOp::Add, m, j);
                let mjk = g.bin(BinOp::Add, mj, k);
                let n = g.un(UnOp::Neg, mjk);
                let e = g.bin(BinOp::Sub, akj, n);
                let nq = g.un(UnOp::Neg, q);
                g.bin(BinOp::Sub, e, nq)
            }
            19..=21 => {
                let j = if pick(3) == 0 { g.bin(BinOp::Atan2, a, b) } else { g.un(UnOp::Floor, a) };
                let w = if pick(3) == 0 {
                    c
                } else {
                    let (bb, cc) = (g.bin(BinOp::Mul, b, b), g.bin(BinOp::Mul, c, c));
                    g.bin(BinOp::Add, bb, cc)
                };
                let (aj, wj) = (g.bin(BinOp::Sub, a, j), g.bin(BinOp::Sub, w, j));
                let e = g.bin(BinOp::Sub, aj, wj);
                let r = g.un(UnOp::Sqrt, w);
                g.bin(BinOp::Sub, e, r)
            }
            0 | 1 => g.un(UnOp::Floor, a),
            2 => g.bin(BinOp::Atan2, a, b),
            3 => g.bin(BinOp::Mul, a, a),
            4 => {
                let (aa, bb) = (g.bin(BinOp::Mul, a, a), g.bin(BinOp::Mul, b, b));
                g.bin(BinOp::Add, aa, bb)
            }
            5 => g.un(UnOp::Sqrt, a),
            6 => g.select(a, b, c),
            7 => g.bin(BinOp::Min, a, b),
            8 => g.bin(BinOp::Max, a, b),
            9 => g.bin(BinOp::Add, a, b),
            10 => g.bin(BinOp::Sub, a, b),
            11 => g.bin(BinOp::Mul, a, b),
            12 => g.un(UnOp::Abs, a),
            13 => g.un(UnOp::Sin, a),
            14 => g.un(UnOp::Neg, a),
            15 => g.bin(BinOp::Emax, a, b),
            16 => g.un(UnOp::Cos, a),
            17 => g.bin(BinOp::Div, a, b),
            _ => {
                let k = g.constant([0.7, 3.0, 0.25][pick(3)]);
                g.bin(BinOp::Mul, a, k)
            }
        };
        v.push(x);
    }
    let mut f = v[v.len() - 1];
    for _ in 0..pick(3) {
        let o = v[10 + pick((v.len() - 10) as u64)];
        f = if pick(2) == 0 { g.bin(BinOp::Max, f, o) } else { g.bin(BinOp::Min, f, o) };
    }
    (g, f)
}

#[test]
fn live_gradients_and_values_match_the_simplified_tape() {
    use super::{eval_interval, eval_interval_every, eval_interval_every_live, eval_interval_grad_every, eval_interval_grad_live, forked_count};
    use crate::graph::{BinOp, UnOp};
    use crate::interval::I;
    use crate::tape::Op;

    let encloses = |outer: I, inner: I| outer.lo <= inner.lo && inner.hi <= outer.hi;
    let mut next = random();
    let (mut checked, mut with_floor, mut with_atan2, mut with_select, mut with_fork) = (0, 0, 0, 0, 0);
    for _ in 0..160 {
        let (g, f) = random_field(&mut next);
        let tape = Tape::new(&g, f);
        let mut pick = |n: u64| (next() % n) as usize;
        let ctx = Ctx::new(pick(5) as f64 * 0.25, vec![0.4, -1.3]);
        for _ in 0..8 {
            let b: [I; 3] = std::array::from_fn(|_| {
                let a = (pick(21) as f64 - 10.0) * 0.25;
                I::new(a, a + (pick(4) + 1) as f64 * 0.25)
            });
            let mut ch = vec![crate::tape::BOTH; tape.len()];
            eval_interval(&tape, &ctx, b, Some(&mut ch));
            let live = tape.live(&ch);
            if live.iter().all(|&l| l) {
                continue;
            }
            let simple = tape.simplify(&ch);
            let f0 = forked_count();
            let gl = eval_interval_grad_live(&tape, &ctx, b, &ch, &live);
            let did_fork = forked_count() > f0;
            let gs = eval_interval_grad_every(&simple, &ctx, b);
            let vl = eval_interval_every_live(&tape, &ctx, b, &ch, &live);
            let vs = eval_interval_every(&simple, &ctx, b);
            let v_full = eval_interval_every(&tape, &ctx, b);
            let v_mid = eval_interval_every(&tape, &ctx, b.map(|x| I::point(x.mid())));
            let (gl_root, gs_root) = (gl[gl.len() - 1], gs[gs.len() - 1]);
            assert!(encloses(gl_root.v, gs_root.v), "root value does not enclose simplified: {gl_root:?} vs {gs_root:?}");
            for k in 0..3 {
                assert!(encloses(gl_root.d[k], gs_root.d[k]), "root grad[{k}] does not enclose simplified: {gl_root:?} vs {gs_root:?}");
            }
            let (vl_root, vs_root) = (vl[vl.len() - 1], vs[vs.len() - 1]);
            assert!(encloses(vl_root, vs_root), "live root value {vl_root:?} does not enclose simplified {vs_root:?}");
            for (i, (&v, &g)) in vl.iter().zip(&gl).enumerate() {
                if live[i] {
                    assert_eq!((v.lo.to_bits(), v.hi.to_bits()), (g.v.lo.to_bits(), g.v.hi.to_bits()), "live node {i} value differs");
                    assert!(encloses(v_full[i], v), "full eval {:?} does not enclose live node {i} value {v:?}", v_full[i]);
                    assert!(v.lo <= v_mid[i].hi && v_mid[i].lo <= v.hi, "live node {i} value {v:?} misses midpoint {:?}", v_mid[i]);
                }
            }
            with_floor += live.iter().enumerate().any(|(i, &l)| l && matches!(tape.ssa[i].op, Op::Un(UnOp::Floor))) as usize;
            with_atan2 += live.iter().enumerate().any(|(i, &l)| l && matches!(tape.ssa[i].op, Op::Bin(BinOp::Atan2))) as usize;
            with_select += live.iter().enumerate().any(|(i, &l)| l && matches!(tape.ssa[i].op, Op::Select)) as usize;
            with_fork += did_fork as usize;
            checked += 1;
        }
    }
    assert!(checked >= 50, "expected dead branches in random tapes, checked {checked}");
    assert!(with_floor > 0 && with_atan2 > 0 && with_select > 0, "expected live floor/atan2/select: {with_floor}/{with_atan2}/{with_select}");
    assert!(with_fork > 0, "expected live evaluation to exercise jump forks");

    // Operand aliasing: `x * min(x, 2)` on [-1, 1] simplifies to `square(x)` ([0, 1]),
    // whereas live evaluation keeps the distinct SSA slot and evaluates general `mul` ([-1, 1]),
    // which soundly encloses the simplified result.
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let two = g.constant(2.0);
    let m = g.min(x, two);
    let f = g.mul(x, m);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::new(-1.0, 1.0), I::point(0.0), I::point(0.0)];
    let mut ch = vec![crate::tape::BOTH; tape.len()];
    eval_interval(&tape, &ctx, b, Some(&mut ch));
    let live = tape.live(&ch);
    let simple = tape.simplify(&ch);
    let gl = eval_interval_grad_live(&tape, &ctx, b, &ch, &live);
    let gs = eval_interval_grad_every(&simple, &ctx, b);
    let vl = eval_interval_every_live(&tape, &ctx, b, &ch, &live);
    let vs = eval_interval_every(&simple, &ctx, b);
    let (gl_root, gs_root) = (gl[gl.len() - 1], gs[gs.len() - 1]);
    let (vl_root, vs_root) = (vl[vl.len() - 1], vs[vs.len() - 1]);
    assert!(encloses(vl_root, vs_root) && encloses(gl_root.v, gs_root.v), "aliased mul should enclose square: {vl_root:?} vs {vs_root:?}");
    for k in 0..3 {
        assert!(encloses(gl_root.d[k], gs_root.d[k]), "aliased grad[{k}] should enclose square: {gl_root:?} vs {gs_root:?}");
    }
}

#[test]
fn live_point_gradients_and_buffer_reuse_match_direct_eval() {
    use super::{eval_grads_at, eval_grads_at_live_in, eval_interval, eval_interval_every_live_in, eval_interval_grad_live_in};
    use crate::interval::I;

    let mut next = random();
    let mut gbuf = Vec::new();
    let mut vbuf = Vec::new();
    let mut pbuf = Vec::new();
    let mut live = Vec::new();
    let mut checked = 0usize;
    for _ in 0..100 {
        let (g, f) = random_field(&mut next);
        let tape = Tape::new(&g, f);
        let mut pick = |n: u64| (next() % n) as usize;
        let ctx = Ctx::new(pick(5) as f64 * 0.25, vec![0.4, -1.3]);
        for _ in 0..4 {
            let b: [I; 3] = std::array::from_fn(|_| {
                let a = (pick(21) as f64 - 10.0) * 0.25;
                I::new(a, a + (pick(4) + 1) as f64 * 0.25)
            });
            let mut ch = vec![crate::tape::BOTH; tape.len()];
            eval_interval(&tape, &ctx, b, Some(&mut ch));
            let kept = tape.live_into(&ch, &mut live);
            assert_eq!(live, tape.live(&ch));
            let simple = tape.simplify(&ch);
            assert_eq!(kept, simple.len());
            if kept == tape.len() {
                continue;
            }
            eval_interval_grad_live_in(&tape, &ctx, b, &ch, &live, &mut gbuf);
            eval_interval_every_live_in(&tape, &ctx, b, &ch, &live, &mut vbuf);
            assert_eq!(gbuf.len(), tape.len());
            assert_eq!(vbuf.len(), tape.len());
            for i in 0..tape.len() {
                if live[i] {
                    assert_eq!((vbuf[i].lo.to_bits(), vbuf[i].hi.to_bits()), (gbuf[i].v.lo.to_bits(), gbuf[i].v.hi.to_bits()));
                }
            }
            // Pick up to 8 interior points strictly inside `b` and compare live point gradients
            // against evaluating the unpruned tape at the same live roots.
            let pts: Vec<[f64; 3]> = (0..8).map(|p| std::array::from_fn(|k| b[k].lo + (b[k].hi - b[k].lo) * (p as f64 + 0.5) / 8.0)).collect();
            let root = tape.picked(&ch, tape.len() - 1);
            let mut roots = vec![root];
            if let Some(alt) = (0..tape.len()).rev().find(|&i| live[i] && tape.pick(&ch, i).is_none() && i != root) {
                roots.push(alt);
            }
            roots.sort_unstable();
            eval_grads_at_live_in(&tape, &ctx, &pts, &roots, Some((&ch, &live)), &mut pbuf);
            let want = eval_grads_at(&tape, &ctx, &pts, &roots);
            assert_eq!(pbuf.len(), roots.len() * pts.len());
            for (r, row) in want.iter().enumerate() {
                for (p, &w) in row.iter().enumerate() {
                    let got = pbuf[r * pts.len() + p];
                    for c in 0..4 {
                        if w[c].is_nan() {
                            assert!(got[c].is_nan(), "expected NaN at root {r} pt {p} comp {c}, got {got:?}");
                        } else {
                            assert_eq!(got[c].to_bits(), w[c].to_bits(), "mismatch at root {r} pt {p} comp {c}: got {got:?} want {w:?}");
                        }
                    }
                }
            }
            checked += 1;
        }
    }
    assert!(checked >= 30, "expected dead-branch cases, checked {checked}");

    // Thread-local slot reuse in eval_interval_grad must never leak a previous call's Gram matrix.
    let mut g2 = Graph::new();
    let x2 = g2.var(Var::X);
    let sq = g2.mul(x2, x2);
    let _ = super::eval_interval_grad(&Tape::new(&g2, sq), &Ctx::new(0.0, vec![]), [I::new(-1.0, 1.0); 3]);
    let mut g1 = Graph::new();
    let x1 = g1.var(Var::X);
    let res = super::eval_interval_grad(&Tape::new(&g1, x1), &Ctx::new(0.0, vec![]), [I::new(-1.0, 1.0); 3]);
    assert!(res.s2.is_none());
    assert_eq!(res.m, crate::interval::NO_GRAM);
}

/// A move eased by ln cosh, or by a logistic step, slopes by next to nothing once it is over: its slopes along time are
/// right at its ease, and bounded there and far from it, where the powers of e they are made of are past e^400.
#[test]
fn slopes_along_time_of_an_eased_move_are_bounded_far_from_its_ease() {
    use crate::graph::{BinOp, UnOp};
    use crate::interval::{I, mag};
    const K: f64 = 57.0;
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let [half, one, k] = [0.5, 1.0, K].map(|c| g.constant(c));
    let from = g.sub(t, one);
    let z = g.mul(k, from);
    let back = g.neg(z);
    let (up, down) = (g.un(UnOp::Exp, z), g.un(UnOp::Exp, back));
    let both = g.add(up, down);
    let cosh = g.mul(half, both);
    let eased = g.un(UnOp::Ln, cosh);
    let under = g.add(one, down);
    let step = g.bin(BinOp::Div, one, under);
    let (th, p) = (|t: f64| (K * (t - 1.0)).tanh(), |t: f64| 1.0 / (1.0 + (-K * (t - 1.0)).exp()));
    let slopes_of_eased = move |t: f64| {
        let (th, s) = (th(t), 1.0 - th(t).powi(2));
        [K * th, K.powi(2) * s, -2.0 * K.powi(3) * s * th, K.powi(4) * s * (4.0 * th * th - 2.0 * s)]
    };
    let slopes_of_step = move |t: f64| {
        let (p, d) = (p(t), p(t) * (1.0 - p(t)));
        [K * d, K.powi(2) * d * (1.0 - 2.0 * p), K.powi(3) * d * (1.0 - 6.0 * d), K.powi(4) * d * (1.0 - 2.0 * p) * (1.0 - 12.0 * d)]
    };
    let check = |g: &mut Graph, mut f: u32, slopes: &dyn Fn(f64) -> [f64; 4], moving: usize| {
        for order in 0..4 {
            f = g.diff(f, Var::T);
            let tape = Tape::new(g, f);
            let over = |s: (f64, f64)| super::eval_interval(&tape, &Ctx { t_span: Some(s), ..Ctx::new(0.5 * (s.0 + s.1), vec![]) }, [I::point(0.0); 3], None);
            for t in [0.98, 0.995, 1.0, 1.01, 1.03] {
                let (is, want) = (super::eval_point(&tape, &Ctx::new(t, vec![]), [0.0; 3]), slopes(t)[order]);
                assert!((is - want).abs() <= 1e-9 * K.powi(order as i32 + 1), "order {order} at {t}: {is}, not {want}");
                assert!(over((t - 1e-4, t + 1e-4)).contains(want), "order {order} about {t}");
            }
            for s in [(0.0, 0.1), (9.0, 9.1), (13.0, 14.0)] {
                assert!(order < moving || mag(over(s)) < 1e-15, "order {order} over {s:?}: {:?}", over(s));
            }
        }
    };
    check(&mut g, eased, &slopes_of_eased, 1);
    check(&mut g, step, &slopes_of_step, 0);
}

/// A cap a design writes on a power of e is no share's own: past it e^min(2000 t, c) stands still, and ln of it with
/// e^(1000 t), or a share of it, slopes by the other alone.
#[test]
fn a_cap_written_on_a_power_of_e_is_kept_in_its_slope() {
    use crate::graph::{BinOp, UnOp};
    for cap in [700.0, 650.0] {
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let [one, fast, slow, cap_at] = [1.0, 2000.0, 1000.0, cap].map(|c| g.constant(c));
        let (x, y) = (g.mul(fast, t), g.mul(slow, t));
        let capped = g.min(x, cap_at);
        let (held, other) = (g.un(UnOp::Exp, capped), g.un(UnOp::Exp, y));
        let both = g.add(held, other);
        let (ln, share) = (g.un(UnOp::Ln, both), g.bin(BinOp::Div, other, both));
        let under = g.add(one, held);
        let (alone, step) = (g.un(UnOp::Ln, under), g.bin(BinOp::Div, one, under));
        let [ln, share, alone, step] = [ln, share, alone, step].map(|f| g.diff(f, Var::T));
        let slope = |f: u32, t: f64| super::eval_point(&Tape::new(&g, f), &Ctx::new(t, vec![]), [0.0; 3]);
        let near = |is: f64, want: f64| assert!((is - want).abs() <= 1e-9 * want.abs(), "{is}, not {want}");
        let of_other = |t: f64| 1.0 / (1.0 + (cap - 1000.0 * t).exp());
        for t in [cap / 1000.0 - 0.002, cap / 1000.0 + 0.003] {
            let p = of_other(t);
            near(slope(ln, t), 1000.0 * p);
            near(slope(share, t), 1000.0 * p * (1.0 - p));
            assert_eq!([slope(alone, t), slope(step, t)], [0.0; 2], "at {t}");
        }
        near(slope(alone, 0.3), 2000.0);
    }
}
