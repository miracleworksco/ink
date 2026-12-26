use super::joins::rejoins;
use super::{BOTH, FIRST, Op, SECOND, Tape};
use crate::eval::{Ctx, eval_interval_clamped, eval_point};
use crate::graph::{BinOp, Graph, UnOp, Var};
use crate::interval::I;

mod rounding;

#[test]
fn subtracting_the_intersection_from_the_union_leaves_material() {
    use crate::eval::{eval_interval, eval_interval_grad};

    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let union = g.min(x, y);
    let intersection = g.max(x, y);
    let ctx = Ctx::new(0.0, vec![]);
    let bounds = [I::new(-1.0, 1.0), I::new(-1.0, 1.0), I::point(0.0)];
    // At (-1, 1) the difference is -1 and its complement is +1.
    for (op, a, b, value) in [(BinOp::Max, union, intersection, -1.0), (BinOp::Min, intersection, union, 1.0)] {
        let neg_b = g.un(UnOp::Neg, b);
        let root = g.bin(op, a, neg_b);
        let tape = Tape::new(&g, root);
        for range in [eval_interval(&tape, &ctx, bounds, None), eval_interval_grad(&tape, &ctx, bounds).v] {
            assert!(range.contains(value), "{op:?}: {range:?} excludes {value}");
        }
    }
}

#[test]
fn joint_compilation_shares_work_and_keeps_output_order() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let p = g.var(Var::Param(0));
    let angle = g.mul(t, p);
    let a = g.un(UnOp::Sin, angle);
    let b = g.un(UnOp::Cos, angle);
    // A root can already have been compiled as another root's input, or requested twice.
    assert!(Tape::from_roots(&g, &[t, t]).same(&Tape::many(&[&Tape::new(&g, t); 2])));
    let roots = [b, angle, a, b, p];
    let together = Tape::from_roots(&g, &roots);
    let separate = roots.map(|r| Tape::new(&g, r));
    assert!(together.same(&Tape::many(&separate.each_ref())));
    assert_eq!(together.len(), g.reachable(&roots).len() + roots.len() - 1);
    let mut values = Vec::new();
    let mut ctx = Ctx::new(0.0, vec![2.0]);
    let times = [-1.0, 0.0, 0.25, 1.0];
    crate::eval::eval_times_many(&together, &ctx, [0.; 3], &times, &mut values);
    for (i, t) in times.into_iter().enumerate() {
        ctx.t = t;
        for (j, tape) in separate.iter().enumerate() {
            assert_eq!(values[i * roots.len() + j], eval_point(tape, &ctx, [0.; 3]));
        }
    }
}

#[test]
fn a_param_s_way_is_the_one_every_read_moves_the_output() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let [p0, p1, p2] = [0, 1, 2].map(|k| g.var(Var::Param(k)));
    let a = g.add(x, p0);
    let b = g.add(y, p1);
    let nb = g.un(UnOp::Neg, b);
    let f = g.max(a, nb);
    let c = g.add(x, p2);
    let both = g.un(UnOp::Abs, c);
    let out = g.min(f, both);
    let t = Tape::new(&g, out);
    assert_eq!(t.param_ways(&[0, 1, 2, 3]), [Some(1), Some(-1), Some(0), None]);
    assert_eq!(t.param_ways(&[3, 1]), [None, Some(-1)]);
}

#[test]
fn a_jump_joins_after_a_min_that_reads_it_to_order_two_values() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let a = g.un(UnOp::Abs, y);
    let k = g.constant(2.64);
    let zk = g.sub(z, k);
    let c = g.bin(BinOp::Atan2, x, zk);
    let v = g.add(a, c);
    let m = g.min(a, v);
    let fz = g.un(UnOp::Floor, z);
    let inner = g.max(v, m);
    let out = g.max(inner, fz);
    let t = Tape::new(&g, out);
    let ordered = (0..t.ssa.len()).find(|&i| Tape::apart_of(&t.ssa, i).is_some()).expect("a min of a and a + c");
    let wrong: Vec<bool> = (0..t.ssa.len()).map(|i| !t.jumps.contains(&(i as u32))).collect();
    let r = rejoins(&t.ssa, &t.jumps, &wrong);
    let at = t.jumps.iter().find(|&&j| matches!(t.ssa[j as usize].op, Op::Bin(BinOp::Atan2))).copied().unwrap();
    assert!(r[at as usize] as usize >= ordered, "atan2 at {at} joins at {}, before the min at {ordered} that reads it", r[at as usize]);
}

#[test]
fn a_simplified_tape_joins_each_jump_where_its_value_is_last_read() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let j = g.un(UnOp::Floor, y);
    let sj = g.un(UnOp::Sin, j);
    let k = g.un(UnOp::Floor, z);
    let sk = g.un(UnOp::Sin, k);
    let c10 = g.constant(10.0);
    let q = g.add(sk, c10);
    let fx = g.un(UnOp::Floor, x);
    let c20 = g.constant(20.0);
    let wx = g.mul(fx, c20);
    let shifted = g.add(j, wx);
    let ck = g.un(UnOp::Cos, k);
    let c11 = g.constant(11.0);
    let h = g.sub(ck, c11);
    let b = [I::new(-1.0, 1.0), I::new(0.5, 1.5), I::new(0.2, 0.4)];
    let ctx = Ctx::new(0.0, vec![]);
    let p = [0.5, 0.7, 0.3];
    let bound_of = |t: &Tape| {
        let mut ch = vec![BOTH; t.len()];
        crate::eval::eval_interval(t, &ctx, b, Some(&mut ch));
        let s = t.simplify(&ch);
        (crate::eval::eval_interval(&s, &ctx, b, None), eval_point(&s, &ctx, p))
    };
    let plain = {
        let m = g.min(q, j);
        let r = g.max(sj, m);
        let out = g.add(r, h);
        bound_of(&Tape::new(&g, out))
    };
    let cased = {
        let m = g.min(q, shifted);
        let r = g.max(sj, m);
        let out = g.add(r, h);
        let t = Tape::new(&g, out);
        let at = (0..t.len()).find(|&i| matches!(t.ssa[i].op, Op::Un(UnOp::Floor)) && matches!(t.ssa[t.ssa[i].a as usize].op, Op::Var(Var::X))).unwrap();
        bound_of(&t.with_consts(&[(at, 0.0)]))
    };
    for (r, v) in [plain, cased] {
        assert!(v == -10.0 && r.lo <= v && v <= r.hi, "{r:?} misses {v}");
    }
}

#[test]
fn conjuncts_are_as_many_as_the_instructions_at_most() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (xx, yy, zz) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y), g.un(UnOp::Square, z));
    let xy = g.add(xx, yy);
    let r2 = g.add(xy, zz);
    let r = g.un(UnOp::Sqrt, r2);
    let one = g.constant(1.0);
    let mut f = g.sub(r, one);
    for _ in 0..20 {
        f = g.bin(BinOp::Emax, f, f);
    }
    let t = Tape::new(&g, f);
    let terms = t.conjuncts();
    assert!(terms.len() <= t.len() && terms.len() == 1, "{} terms of a tape {} long", terms.len(), t.len());
}

#[test]
fn a_lipschitz_promise_is_one_conjunct() {
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let slab = g.max(x, z);
    let one = g.constant(1.0);
    let f = g.lipschitz(slab, one);
    let t = Tape::new(&g, f);
    assert_eq!((t.conjuncts().len(), t.conjuncts_in(true).len()), (1, 2));
}

#[test]
fn sign_pruning_keeps_no_promise_on_a_changed_field() {
    let mut g = Graph::new();
    let (x, one, half) = (g.var(Var::X), g.constant(1.0), g.constant(0.5));
    let floor = g.constant(-0.25);
    let clipped = g.max(x, floor);
    let f = g.lipschitz(clipped, one);
    let offset = g.add(f, half);
    let eighth = g.constant(0.125);
    let near = g.add(f, eighth);
    let y = g.var(Var::Y);
    let side = g.max(y, f);
    let shared = g.min(near, side);
    let ctx = Ctx::new(0.0, vec![]);
    let prune = |root| {
        let t = Tape::new(&g, root);
        let mut vals = Vec::new();
        eval_interval_clamped(&t, &ctx, [I::new(-1.0, 1.0); 3], &[], &mut vals).unwrap();
        let mut ch = vec![BOTH; t.len()];
        t.sign_choices(&vals, &mut ch);
        t.simplify(&ch)
    };
    // The floor cannot change the sign of f but can change the sign of f + 0.5.
    assert_eq!(prune(f).len(), 1);
    assert_eq!(eval_point(&prune(offset), &ctx, [-1.0; 3]), 0.25);
    // One path to the root needs only the sign, the other needs the actual distance.
    let shared = prune(shared);
    assert!(shared.ssa.iter().any(|i| matches!(i.op, Op::Lipschitz)));
    assert_eq!(eval_point(&shared, &ctx, [-1.0, 1.0, 0.0]), -0.125);
}

#[test]
fn a_min_of_a_and_a_less_c_is_ordered_by_c() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let a = g.un(UnOp::Square, x);
    let yy = g.un(UnOp::Square, y);
    let one = g.constant(1.0);
    let c = g.add(yy, one);
    let less = g.sub(a, c);
    let blend = g.tag("blend", less);
    for f in [g.min(a, blend), g.min(blend, a)] {
        let t = Tape::new(&g, f);
        let mut ch = vec![BOTH; t.len()];
        let b = [I::new(-1.0, 1.0), I::new(-0.5, 0.5), I::point(0.0)];
        let r = crate::eval::eval_interval(&t, &Ctx::new(0.0, vec![]), b, Some(&mut ch));
        assert!(r.lo >= -1.25 - 1e-12 && r.hi <= 0.0, "{r:?}");
        let i = t.len() - 1;
        let picked = match ch[i] {
            FIRST => t.ssa[i].a,
            SECOND => t.ssa[i].b,
            _ => panic!("undecided: {r:?}"),
        };
        assert!(matches!(t.ssa[picked as usize].op, Op::Tag(_)), "{:?}", t.ssa[i]);
    }
}

#[test]
fn sign_choices_keep_the_sign_everywhere() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (quarter, half, zero, two) = (g.constant(0.25), g.constant(0.5), g.constant(0.0), g.constant(2.0));
    let zh = g.add(z, half);
    let step = g.un(UnOp::Floor, zh);
    let plateau = g.max(zero, step);
    let xq = g.sub(x, quarter);
    let left = g.min(xq, plateau);
    let yy = g.mul(y, y);
    let ring = g.sub(yy, quarter);
    let slab = g.sub(z, half);
    let cap = g.bin(BinOp::Emax, ring, slab);
    let out = g.neg(cap);
    let scaled = g.mul(two, out);
    let f = g.max(left, scaled);
    let t = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let class = |v: f64| {
        if v < 0.0 {
            -1
        } else if v > 0.0 {
            1
        } else {
            0
        }
    };
    let mut made = 0;
    for i in 0..64 {
        let at = |k: usize| -1.0 + 0.5 * ((i >> (2 * k)) & 3) as f64;
        let b: [I; 3] = std::array::from_fn(|k| I::new(at(k), at(k) + 0.5));
        let mut vals = Vec::new();
        eval_interval_clamped(&t, &ctx, b, &[], &mut vals).unwrap();
        let mut ch = vec![BOTH; t.len()];
        if !t.sign_choices(&vals, &mut ch) {
            continue;
        }
        made += 1;
        let s = t.simplify(&ch);
        assert!(s.len() < t.len());
        for q in 0..216 {
            let p: crate::V3 = std::array::from_fn(|k| b[k].lo + (b[k].hi - b[k].lo) * ((q / [1, 6, 36][k]) % 6) as f64 / 5.0);
            assert_eq!(class(eval_point(&t, &ctx, p)), class(eval_point(&s, &ctx, p)), "at {p:?} in {b:?}");
        }
    }
    assert!(made > 8, "choices made in {made} boxes");
}

#[test]
fn positive_subnormal_seam_gap_never_collapses_to_one_sheet() {
    let delta = f64::from_bits(1);
    let mut g = Graph::new();
    let y = g.var(Var::Y);
    let (four, d) = (g.constant(4.0), g.constant(delta));
    let fy = g.mul(four, y);
    let below = g.add(fy, d);
    let above = g.sub(fy, d);
    let f = g.select(y, below, above);
    let tape = Tape::new(&g, f);
    let ctx = Ctx::new(0.0, vec![]);
    let bx = [I::new(-0.5, 0.5); 3];
    let mut ch = vec![BOTH; tape.len()];
    crate::eval::eval_interval(&tape, &ctx, bx, Some(&mut ch));
    assert_eq!(ch[tape.len() - 1], BOTH);

    let grads = crate::eval::eval_interval_grad_every(&tape, &ctx, bx);
    let at = crate::eval::eval_interval_grad_every(&tape, &ctx, [I::point(0.0); 3]);
    let held = tape.sheet(&ch, &grads, Some((&at, [0.5; 3])), [0.0, 1.0, 0.0]);
    assert!(matches!(held, super::Sheet::Thin(t) if t > 0.0), "subnormal seam gap must not collapse to Sheet::One: {held:?}");

    let live = tape.live(&ch);
    let grads_live = crate::eval::eval_interval_grad_live(&tape, &ctx, bx, &ch, &live);
    let sheets = tape.sheets_live(&ch, &grads_live, live);
    let mut scratch = super::SheetScratch::default();
    for need_thin in [false, true] {
        let mut pv = super::PointValues::new(&tape, &ctx, [0.0; 3], &ch, sheets.live());
        let lazy = sheets.sheet_lazy(&mut pv, [0.5; 3], need_thin, [0.0, 1.0, 0.0], &mut scratch);
        assert!(matches!(lazy, super::Sheet::Thin(t) if t > 0.0), "need_thin={need_thin}: {lazy:?}");
    }

    // Also verify a positive subnormal slope difference * half never underflows to 0.0.
    let mut g2 = Graph::new();
    let (x2, y2) = (g2.var(Var::X), g2.var(Var::Y));
    let (four2, d2) = (g2.constant(4.0), g2.constant(delta));
    let b1 = g2.mul(four2, y2);
    let dx2 = g2.mul(d2, x2);
    let b2 = g2.add(b1, dx2);
    let f2 = g2.select(y2, b1, b2);
    let t2 = Tape::new(&g2, f2);
    let mut ch2 = vec![BOTH; t2.len()];
    crate::eval::eval_interval(&t2, &ctx, bx, Some(&mut ch2));
    let g2_all = crate::eval::eval_interval_grad_every(&t2, &ctx, bx);
    let at2 = crate::eval::eval_interval_grad_every(&t2, &ctx, [I::point(0.0); 3]);
    let held2 = t2.sheet(&ch2, &g2_all, Some((&at2, [0.25; 3])), [0.0, 1.0, 0.0]);
    assert!(matches!(held2, super::Sheet::Thin(t) if t > 0.0), "subnormal slope gap must not collapse to Sheet::One: {held2:?}");
}

#[test]
fn a_simplified_tape_is_read_as_one_built_whole_from_its_instructions() {
    let mut g = Graph::new();
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |m: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % m
    };
    let mut nodes = vec![g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T), g.var(Var::Param(0)), g.constant(1.5)];
    for _ in 0..400 {
        let (a, b, c) = (nodes[next(nodes.len())], nodes[next(nodes.len())], nodes[next(nodes.len())]);
        let n = match next(10) {
            0 => g.min(a, b),
            1 => g.max(a, b),
            2 => {
                let s = g.add(a, b);
                g.min(a, s)
            }
            3 => {
                let q = g.bin(BinOp::Div, a, b);
                let fl = g.un(UnOp::Floor, q);
                let p = g.mul(b, fl);
                g.sub(a, p)
            }
            4 => g.select(a, b, c),
            5 => g.bin(BinOp::Atan2, a, b),
            6 => g.tag("t", a),
            7 => g.un(UnOp::Sin, a),
            _ => g.add(a, b),
        };
        nodes.push(n);
    }
    let all = nodes[nodes.len() - 64..].iter().fold(nodes[0], |m, &n| g.max(m, n));
    let t = Tape::new(&g, all);
    let mut read = [0; 3];
    for _ in 0..64 {
        let ch: Vec<u8> = (0..t.len()).map(|_| [BOTH, BOTH, FIRST, SECOND][next(4)]).collect();
        let s = t.simplify(&ch);
        let whole = Tape::from_ssa(s.ssa.clone(), s.outputs.clone());
        let code = |t: &Tape| t.code.iter().map(|i| (Tape::op_words(i.op), i.out, i.a, i.b, i.c)).collect::<Vec<_>>();
        assert_eq!(code(&s), code(&whole));
        assert_eq!(
            (s.nslots, &s.jumps, &s.apart, &s.remainders, s.work, s.spatial_minmax, &s.slopes),
            (whole.nslots, &whole.jumps, &whole.apart, &whole.remainders, whole.work, whole.spatial_minmax, &whole.slopes)
        );
        read = [read[0] + s.jumps.len(), read[1] + s.apart.len(), read[2] + s.remainders.len()];
    }
    assert!(read.iter().all(|&n| n > 0), "jumps, apart and remainders read: {read:?}");
}

#[test]
fn every_op_is_read_as_its_kind() {
    use super::instruction::{KINDS, Kind};
    use crate::graph::Var;
    let bins = [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div, BinOp::Min, BinOp::Max, BinOp::Atan2, BinOp::Pow, BinOp::Emax];
    let uns = [UnOp::Neg, UnOp::Abs, UnOp::Sqrt, UnOp::Square, UnOp::Exp, UnOp::Ln, UnOp::Sin, UnOp::Cos, UnOp::Tan, UnOp::Floor, UnOp::Rad, UnOp::Deg];
    let vars = [Var::X, Var::Y, Var::Z, Var::T, Var::Param(3)];
    let ops = [Op::Const(1.0), Op::Select, Op::Tag(2), Op::Grid(1, 3), Op::Read, Op::Lipschitz, Op::Frame, Op::Real, Op::Within(4), Op::CornerReach(1, 2)]
        .into_iter()
        .chain(bins.map(Op::Bin))
        .chain(uns.map(Op::Un))
        .chain(vars.map(Op::Var))
        .chain((0..6).map(Op::Deriv));
    for op in ops {
        assert_eq!(KINDS[op.kind() as usize], Kind::of(op), "{op:?}");
    }
}

#[test]
fn simplify_respects_public_ssa_op_edits() {
    use crate::eval::{Ctx, eval_point};
    use crate::graph::Var;
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let t = g.var(Var::T);
    let root = g.max(x, t);
    let mut tape = Tape::new(&g, root);
    let last = tape.ssa.len() - 1;
    tape.ssa[last].op = Op::Bin(BinOp::Add);
    tape.code[last].op = Op::Bin(BinOp::Add);
    let mut choices = vec![BOTH; tape.len()];
    choices[last] = FIRST;
    let simplified = tape.simplify(&choices);
    let ctx = Ctx::new(5.0, vec![]);
    assert_eq!(eval_point(&simplified, &ctx, [2.0, 0.0, 0.0]), 7.0);
}

#[test]
fn simplify_during_thread_teardown_does_not_panic() {
    use crate::graph::Var;
    struct SimplifyOnDrop(Option<Tape>);
    impl Drop for SimplifyOnDrop {
        fn drop(&mut self) {
            if let Some(t) = self.0.take() {
                let choices = vec![BOTH; t.len()];
                let s = t.simplify(&choices);
                assert_eq!(s.len(), t.len());
            }
        }
    }
    thread_local! {
        static OWNER: std::cell::RefCell<SimplifyOnDrop> = const { std::cell::RefCell::new(SimplifyOnDrop(None)) };
    }
    let handle = std::thread::spawn(|| {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let y = g.var(Var::Y);
        let m = g.max(x, y);
        let t = Tape::new(&g, m);
        // Initialize OWNER before this thread ever touches simplify's thread-local SCRATCH,
        // so SCRATCH is destroyed before OWNER runs Drop.
        OWNER.with(|o| o.borrow_mut().0 = Some(t.clone()));
        let mut choices = vec![BOTH; t.len()];
        let last = t.len() - 1;
        choices[last] = FIRST;
        let s = t.simplify(&choices);
        assert_eq!(s.len(), 1);
    });
    handle.join().expect("thread teardown simplify should not panic");
}
