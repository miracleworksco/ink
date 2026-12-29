use super::*;

fn extent_work(tape: &Tape) -> (Extent, (usize, usize)) {
    WORK.with(|w| w.set((0, 0)));
    let e = extent_now(&Arc::new(tape.clone()), &Ctx::new(0.0, vec![]), ([-500.0; 3], [500.0; 3]), crate::stop::Limit::NEVER);
    (e, WORK.with(|w| w.get()))
}

#[test]
fn stopping_one_extent_mid_search_leaves_the_other_running() {
    use crate::stop::{Limit, until};
    use std::sync::atomic::{AtomicBool, Ordering};

    let mut b = crate::test_fields::B::new();
    let part = b.cuboid([14.0, 9.0, 7.0], [1.0; 3]);
    let tape = Arc::new(b.tape(part));
    let ctx = Ctx::new(0.0, vec![]);
    let window = ([-1.0; 3], [1.0; 3]);
    let other = Limit::current();
    // The stop is seen just once, after the first read. The final check must still reject the answer.
    WORK.with(|w| w.set((0, 0)));
    let sent = AtomicBool::new(false);
    let stop = || WORK.with(|w| w.get().0 > 0) && !sent.swap(true, Ordering::Relaxed);
    assert_eq!(until(&stop, |limit| extent_now(&tape, &ctx, window, limit)), Extent::Stopped);
    assert!(matches!(extent_now(&tape, &ctx, window, other), Extent::Bounded(..)));
}

#[test]
fn a_larger_extent_budget_resumes_both_covers() {
    let mut b = crate::test_fields::B::new();
    let part = b.cuboid([14.0, 9.0, 7.0], [1.0; 3]);
    let tape = Arc::new(b.tape(part));
    let root = [tape.len() - 1];
    let ctx = Ctx::new(0.0, vec![]);
    let window = ([-1.0; 3], [1.0; 3]);
    let mut kept = Found::default();
    let mut work = 0;
    let mut cold = 0;
    for budget in [8, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192] {
        WORK.with(|w| w.set((0, 0)));
        let answer = kept.search(&tape, &root, &ctx, window, budget);
        work += WORK.with(|w| w.get().0);
        WORK.with(|w| w.set((0, 0)));
        assert_eq!(answer, Found::default().search(&tape, &root, &ctx, window, budget));
        cold += WORK.with(|w| w.get().0);
        if let Some(answer) = answer {
            assert!(matches!(answer, Extent::Bounded(..)));
            assert!(work * 4 < cold * 3, "{work} instructions with resumption, {cold} starting over");
            return;
        }
    }
    panic!("neither cover bounded the box");
}

#[test]
fn an_extent_walk_is_the_same_on_any_number_of_threads() {
    let mut b = crate::test_fields::B::new();
    let part = b.cuboid([14.0, 9.0, 7.0], [1.0; 3]);
    let tape = Arc::new(b.tape(part));
    let root = [tape.len() - 1];
    let ctx = Ctx::new(0.0, vec![]);
    let window = ([-1.0; 3], [1.0; 3]);
    let walk = |threads: usize| {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
            let mut kept = Found::default();
            [8, 16, 32, 64, 128, 256, 512, 1024, 2048].map(|budget| {
                WORK.with(|w| w.set((0, 0)));
                (kept.search(&tape, &root, &ctx, window, budget), WORK.with(|w| w.get()))
            })
        })
    };
    let one = walk(1);
    assert!(one.iter().any(|x| x.0.is_none()) && one.iter().any(|x| x.0.is_some()), "{one:?}");
    assert_eq!(one, walk(4));
}

#[test]
fn material_where_no_model_reaches_is_unbounded_at_once() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let cube = b.cuboid([0.0; 3], [1.0; 3]);
    let u = b.bin(BinOp::Min, cube, x);
    let (e, (work, _)) = extent_work(&b.tape(u));
    assert_eq!(e, Extent::Unbounded);
    assert!(work <= 26 * b.tape(u).len(), "{work} instructions evaluated");
    let plate = b.cuboid([100.0, 0.0, 0.0], [4.0, 4.0, 1.0]);
    let (yy, zz) = (b.un(UnOp::Square, y), b.un(UnOp::Square, z));
    let (r2, d) = (b.c(1.0), b.bin(BinOp::Add, yy, zz));
    let hole = b.bin(BinOp::Sub, r2, d);
    let cut = b.bin(BinOp::Max, plate, hole);
    let (e, _) = extent_work(&b.tape(cut));
    assert!(matches!(e, Extent::Bounded(lo, hi) if lo[0] <= 96.0 && hi[0] >= 104.0), "{e:?}");
}

/// A bar running off between the directions the first probes read: no sector along it is settled, and one
/// doubled past the largest float is its own half, as is a box between two neighbouring floats. Read
/// again each splits the same way, so its walk ends there: 1,304 reads to say unbounded, where reading
/// that one cell for the rest of every budget took 16,436.
#[test]
fn a_cell_that_is_its_own_half_ends_its_walk() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let two = b.c(2.0);
    let across = b.bin(BinOp::Mul, two, x);
    let across = b.bin(BinOp::Sub, across, y);
    let (wide, thick) = (b.slab(across, 0.0, 1.0), b.slab(z, 0.0, 1.0));
    let bar = b.bin(BinOp::Max, wide, thick);
    let tape = b.tape(bar);
    let on = |threads: usize| rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| extent_work(&tape));
    let (e, (work, _)) = on(1);
    assert_eq!(e, Extent::Unbounded);
    assert!(work < 2048 * tape.len(), "{work} instructions evaluated, the tape {}", tape.len());
    let (parallel, (reads, _)) = on(4);
    assert_eq!((e, work), (parallel, reads), "the walk ends at another cell on four threads");
}

#[test]
fn an_intersection_of_one_member_is_that_member() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let u = g.min(x, y);
    let (a, b) = (g.tag("left", u), g.tag("right", u));
    let f = g.max(a, b);
    assert_eq!(extent_work(&Tape::new(&g, f)).0, Extent::Unbounded);
}

#[test]
fn an_assemblys_extent_searches_its_parts_not_the_whole() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let mut parts = Vec::new();
    for i in 0..40 {
        let c = [-195.0 + 10.0 * i as f64, 7.0, 3.0];
        let plate = b.cuboid(c, [4.0, 4.0, 1.0]);
        let (cx, cy) = (b.c(c[0]), b.c(c[1]));
        let (dx, dy) = (b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy));
        let (dx, dy) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, dy));
        let r = b.bin(BinOp::Add, dx, dy);
        let r = b.un(UnOp::Sqrt, r);
        let one = b.c(1.0);
        let hole = b.bin(BinOp::Sub, one, r);
        parts.push(b.bin(BinOp::Max, plate, hole));
    }
    let far = b.c(2e7);
    let dx = b.bin(BinOp::Sub, x, far);
    let (dx, dy, dz) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, y), b.un(UnOp::Square, z));
    let r = b.bin(BinOp::Add, dx, dy);
    let r = b.bin(BinOp::Add, r, dz);
    let r = b.un(UnOp::Sqrt, r);
    let one = b.c(1.0);
    parts.push(b.bin(BinOp::Sub, r, one));
    let parts_each = parts.clone();
    while parts.len() > 1 {
        parts = parts.chunks(2).map(|p| if p.len() == 2 { b.bin(BinOp::Min, p[0], p[1]) } else { p[0] }).collect();
    }
    let asked = b.cuboid([0.0; 3], [300.0; 3]);
    let outside = b.un(UnOp::Neg, asked);
    let f = b.bin(BinOp::Max, parts[0], outside);
    let tape = b.tape(f);
    let (e, (_, longest)) = extent_work(&tape);
    assert!(matches!(e, Extent::Bounded(lo, hi) if lo[0] <= -199.0 && hi[0] >= 2e7 + 1.0), "{e:?}");
    let each: Vec<_> = parts_each.iter().map(|&p| b.bin(BinOp::Max, p, outside)).collect();
    let part = each.iter().map(|&f| b.tape(f).len()).max().unwrap();
    assert!(longest <= part, "a tape {longest} long searched, a part with the box's outside {part}, the whole {}", tape.len());
}

#[test]
fn a_subsets_search_reads_its_parts_near_each_box() {
    let mut b = crate::test_fields::B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let mut parts = Vec::new();
    for i in 0..40 {
        let c = [-195.0 + 10.0 * i as f64, 7.0, 3.0];
        let plate = b.cuboid(c, [4.0, 4.0, 1.0]);
        let (cx, cy) = (b.c(c[0]), b.c(c[1]));
        let (dx, dy) = (b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy));
        let (dx, dy) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, dy));
        let r = b.bin(BinOp::Add, dx, dy);
        let r = b.un(UnOp::Sqrt, r);
        let one = b.c(1.0);
        let hole = b.bin(BinOp::Sub, one, r);
        parts.push(b.bin(BinOp::Max, plate, hole));
    }
    let plate = b.tape(parts[0]).len();
    while parts.len() > 1 {
        parts = parts.chunks(2).map(|p| if p.len() == 2 { b.bin(BinOp::Min, p[0], p[1]) } else { p[0] }).collect();
    }
    let asked = b.cuboid([0.0; 3], [200.0, 20.0, 20.0]);
    let outside = b.un(UnOp::Neg, asked);
    let f = b.bin(BinOp::Max, parts[0], outside);
    let (a, z) = (Arc::new(b.tape(parts[0])), Arc::new(b.tape(asked)));
    let except = Except { a: a.clone(), b: z };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let (p, tested, (read, _)) = pool.install(|| {
        WORK.with(|w| w.set((0, 0)));
        let (p, tested) = empty_now(&Arc::new(b.tape(f)), Some(&except), &Ctx::new(0.0, vec![]), [-250.0; 3], [250.0; 3], None, 0.025, 0.05);
        (p, tested, WORK.with(|w| w.get()))
    });
    assert_eq!(p.verdict, Verdict::Proven);
    assert!(read < tested * a.len(), "{read} instructions of a read over {tested} boxes; a plate's tape {plate}, the whole {}", a.len());
}

#[test]
fn a_subset_flush_with_b_reads_a_and_b_seldom() {
    let mut b = crate::test_fields::B::new();
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (xx, yy) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y));
    let rr = b.bin(BinOp::Add, xx, yy);
    let r = b.un(UnOp::Sqrt, rr);
    let ends = b.slab(z, 0.0, 1.0);
    let mut pin = |radius: f64| {
        let k = b.c(radius);
        let wall = b.bin(BinOp::Sub, r, k);
        b.bin(BinOp::Max, wall, ends)
    };
    let (inner, outer) = (pin(1.0), pin(1.03));
    let out = b.un(UnOp::Neg, outer);
    let f = b.bin(BinOp::Max, inner, out);
    let (a, z) = (Arc::new(b.tape(inner)), Arc::new(b.tape(outer)));
    let except = Except { a: a.clone(), b: z };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let (p, tested, (read, _)) = pool.install(|| {
        WORK.with(|w| w.set((0, 0)));
        let (p, tested) = empty_now(&Arc::new(b.tape(f)), Some(&except), &Ctx::new(0.0, vec![]), [-3.0; 3], [3.0; 3], None, 0.025, 0.05);
        (p, tested, WORK.with(|w| w.get()))
    });
    assert_eq!(p.verdict, Verdict::Proven);
    assert!(read < 4 * tested * a.len(), "{read} instructions of a and b read over {tested} boxes; a's tape {}", a.len());
}

#[test]
fn a_subset_across_a_sheet_of_0_in_b_holds_outright() {
    let mut b = crate::test_fields::B::new();
    let cube = b.cuboid([0.0; 3], [1.0; 3]);
    let (x, y, z) = (b.v(Var::X), b.v(Var::Y), b.v(Var::Z));
    let (xx, yy, zz) = (b.un(UnOp::Square, x), b.un(UnOp::Square, y), b.un(UnOp::Square, z));
    let xy = b.bin(BinOp::Add, xx, yy);
    let rr = b.bin(BinOp::Add, xy, zz);
    let quarter = b.c(0.25);
    let d = b.bin(BinOp::Sub, rr, quarter);
    let dd = b.un(UnOp::Square, d);
    let sheet = b.un(UnOp::Neg, dd);
    let out = b.un(UnOp::Neg, sheet);
    let f = b.bin(BinOp::Max, cube, out);
    let except = Except { a: Arc::new(b.tape(cube)), b: Arc::new(b.tape(sheet)) };
    let p = prove_empty_except(&Arc::new(b.tape(f)), &except, &Ctx::new(0.0, vec![]), [-3.0; 3], [3.0; 3], None, 0.025, 0.05);
    assert_eq!(p.verdict, Verdict::Proven);
    assert!(p.exact && p.loose.is_empty(), "{p:?}");
}

#[test]
fn a_subset_on_a_sheet_of_a_at_the_edge_asked_does_not_hold_outright() {
    let mut b = crate::test_fields::B::new();
    let cube = b.cuboid([0.0; 3], [2.0; 3]);
    let x = b.v(Var::X);
    let ax = b.un(UnOp::Abs, x);
    let sheet = b.un(UnOp::Neg, ax);
    let a = b.bin(BinOp::Max, cube, sheet);
    let xx = b.un(UnOp::Square, x);
    let xxx = b.bin(BinOp::Mul, xx, x);
    let inner = b.un(UnOp::Neg, xxx);
    let out = b.un(UnOp::Neg, inner);
    let f = b.bin(BinOp::Max, a, out);
    let except = Except { a: Arc::new(b.tape(a)), b: Arc::new(b.tape(inner)) };
    let p = prove_empty_except(&Arc::new(b.tape(f)), &except, &Ctx::new(0.0, vec![]), [0.0, -3.0, -3.0], [3.0; 3], None, 0.025, 0.05);
    assert_eq!(p.verdict, Verdict::Proven);
    assert!(!p.exact && !p.loose.is_empty(), "held outright, with the origin inside a and outside b: {p:?}");
}

#[test]
fn a_subsets_0s_on_b_at_the_edge_asked_are_not_held_outright() {
    let mut b = crate::test_fields::B::new();
    let cube = b.cuboid([0.0; 3], [1.0; 3]);
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let (nx, ny) = (b.un(UnOp::Neg, x), b.un(UnOp::Neg, y));
    let quadrant = b.bin(BinOp::Max, nx, ny);
    let out = b.un(UnOp::Neg, quadrant);
    let f = b.bin(BinOp::Max, cube, out);
    let except = Except { a: Arc::new(b.tape(cube)), b: Arc::new(b.tape(quadrant)) };
    let tape = Arc::new(b.tape(f));
    let ctx = Ctx::new(0.0, vec![]);
    let held = prove_empty_except(&tape, &except, &ctx, [0.0, 0.0, -3.0], [3.0; 3], None, 0.025, 0.05);
    assert_eq!(held.verdict, Verdict::Proven);
    assert!(!held.exact && !held.loose.is_empty(), "held outright, with a's points on b's 0 at the edge asked outside b");
    let exactly = prove_empty_except(&tape, &except, &ctx, [0.0, 0.0, -3.0], [3.0; 3], None, 0.025, 0.0);
    assert_ne!(exactly.verdict, Verdict::Proven, "proven exactly, with a's points on b's 0 at the edge asked outside b");
}

#[test]
fn a_subsets_0s_on_a_falling_b_at_the_edge_asked_are_not_held_outright() {
    for switched in [false, true] {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let one = g.constant(1.0);
        let sides: Vec<_> = [x, y, z]
            .into_iter()
            .map(|v| {
                let av = g.un(UnOp::Abs, v);
                g.sub(av, one)
            })
            .collect();
        let xy = g.max(sides[0], sides[1]);
        let cube = g.max(xy, sides[2]);
        let nx = g.neg(x);
        let b = if switched {
            let (two, mone, mtwo) = (g.constant(2.0), g.constant(-1.0), g.constant(-2.0));
            let (p, n) = (g.select(y, one, two), g.select(y, mone, mtwo));
            let pn = g.add(p, n);
            g.add(nx, pn)
        } else {
            nx
        };
        let out = g.neg(b);
        let f = g.max(cube, out);
        let except = Except { a: Arc::new(Tape::new(&g, cube)), b: Arc::new(Tape::new(&g, b)) };
        let tape = Arc::new(Tape::new(&g, f));
        let ctx = Ctx::new(0.0, vec![]);
        let held = prove_empty_except(&tape, &except, &ctx, [0.0, -3.0, -3.0], [3.0; 3], None, 0.025, 0.05);
        assert_eq!(held.verdict, Verdict::Proven, "switched {switched}");
        assert!(!held.exact && !held.loose.is_empty(), "switched {switched}: held outright, with a's points on b's 0 at the edge asked outside b");
        let exactly = prove_empty_except(&tape, &except, &ctx, [0.0, -3.0, -3.0], [3.0; 3], None, 0.025, 0.0);
        assert_ne!(exactly.verdict, Verdict::Proven, "switched {switched}: proven exactly, with a's points on b's 0 at the edge asked outside b");
    }
}

#[test]
fn an_untagged_rewrite_keeps_spatial_arithmetic_real() {
    let ctx = Ctx::new(0.0, vec![0.5]);
    for negated in [false, true] {
        let mut g = Graph::new();
        let (x, y, p) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Param(0)));
        let (half, big, quarter) = (g.constant(0.5), g.constant(1e16), g.constant(0.25));
        let d = g.sub(x, y);
        let a = g.add(d, half);
        let b = g.add(big, a);
        let c = g.sub(b, big);
        let f = g.sub(c, quarter);
        let f = if negated { g.neg(f) } else { f };
        let named = g.tag("same-input", p);
        let rewritten = g.subst(f, &[(Var::X, p), (Var::Y, named)]);
        let untagged = g.untagged(rewritten);
        let tape = Arc::new(Tape::new(&g, untagged));
        let v = eval_interval(&tape, &ctx, [I::new(-5.0, 5.0); 3], None);
        let real = if negated { -0.25 } else { 0.25 };
        assert!(v.lo <= real && real <= v.hi, "untagged, {} is {real}, bounded [{}, {}]", if negated { "its negation" } else { "the field" }, v.lo, v.hi);
        let proof = prove_empty(&tape, &ctx, [-5.0; 3], [5.0; 3], Some(0.1), 0.05, 0.05);
        let wrong = if negated { matches!(proof.verdict, Verdict::Proven) } else { matches!(proof.verdict, Verdict::Disproven { .. }) };
        assert!(!wrong, "untagged, {} is decided wrong: {:?}", if negated { "its negation" } else { "the field" }, proof.verdict);
    }
}

#[test]
fn a_real_question_keeps_its_key_whatever_its_params_number() {
    if std::env::var_os("INK_NO_CACHE").is_some() {
        return;
    }
    let opts = crate::ranged::ProofOptions { res: Some(0.1), finest: 0.05, depth: 12, tol: 0.05, boxes: crate::query::BOXES };
    let key = |k: u32, real: bool| {
        let mut g = Graph::new();
        let (x, p) = (g.var(Var::X), g.var(Var::Param(k)));
        let (big, quarter) = (g.constant(1e16), g.constant(0.25));
        let on = if real { x } else { p };
        let s = g.add(big, on);
        let s = g.sub(s, big);
        let f = g.sub(s, quarter);
        let f = if real { g.subst(f, &[(Var::X, p)]) } else { f };
        assert_eq!(g.reachable(&[f]).iter().any(|&n| matches!(g.nodes[n as usize], ink_core::graph::Node::Real(_))), real);
        let mut params = vec![0.0; k as usize + 1];
        params[k as usize] = 0.5;
        crate::ranged::prove_key(&Tape::new(&g, f), None, &Ctx::new(0.0, params), [-5.0; 3], [5.0; 3], &opts)
    };
    for real in [true, false] {
        let (a, b) = (key(0, real), key(71, real));
        assert!(a.is_some() && a == b, "real {real}: keys {a:?}, {b:?}");
    }
    assert!(key(0, true) != key(0, false), "a real question and its float are different questions");
}

#[test]
fn a_density_varying_inside_full_cells_is_measured() {
    use crate::test_fields::*;
    use ink_core::graph::{BinOp, UnOp};
    let ctx = at(0.0);
    let mut b = B::new();
    let cube = b.cuboid([0.0; 3], [5.0; 3]);
    let tape = b.clip(cube);
    let x = b.v(Var::X);
    let ax = b.un(UnOp::Abs, x);
    let edge = b.c(0.1);
    let side = b.bin(BinOp::Sub, ax, edge);
    let (dense, none) = (b.c(0.01), b.c(0.0));
    let layer = b.0.select(side, dense, none);
    let base = b.c(0.001);
    let rho = b.bin(BinOp::Add, base, layer);
    let rho = b.tape(rho);
    let (lo, hi, _) = bounds(&tape, &ctx, LO, HI).unwrap();
    let m = measured(&tape, &[Some(&rho), None], true, &ctx, lo, hi, Until::Accuracy(ACCURACY));
    assert!(m.settled && m.lo[0] <= 1.2 && 1.2 <= m.hi[0] && m.error(0) <= ACCURACY * m.sums[0], "{m:?}");
    let m = measured(&tape, &[Some(&rho), None], true, &ctx, lo, hi, Until::Res(0.025));
    assert!(m.lo[0] <= 1.2 && 1.2 <= m.hi[0] && (m.sums[0] / 1.2 - 1.0).abs() <= ACCURACY, "{m:?}");
}

#[test]
fn sums_with_an_integrand_in_another_slot_are_another_question() {
    let mut g = Graph::new();
    let (inside, two) = (g.constant(-1.0), g.constant(2.0));
    let shape = Arc::new(Tape::new(&g, inside));
    let two = Tape::new(&g, two);
    let ctx = Ctx::new(0.0, vec![]);
    let sums = |at: usize| {
        let mut gs = vec![None; 65];
        gs[at] = Some(&two);
        measured(&shape, &gs, false, &ctx, [-1.0; 3], [1.0; 3], Until::Res(0.5)).sums
    };
    let (a, b) = (sums(0), sums(64));
    let near = |x: f64, y: f64| (x - y).abs() <= 1e-9 * y;
    assert!(near(a[0], 16.0) && near(a[64], 8.0), "{a:?}");
    assert!(near(b[0], 8.0) && near(b[64], 16.0), "{b:?}");
}

#[test]
fn bounds_read_an_outside_cell_only_once() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let tape = Arc::new(Tape::new(&g, x));
    let ctx = Ctx::new(0.0, vec![]);
    let (grid, root) = try_root_for([-1.0; 3], [1.0; 3], 1.0, 1).unwrap();
    let (found, reads, _) = bounds_cells(&material_parts(&tape), &ctx, &grid, root, crate::stop::Limit::NEVER);
    assert_eq!(found, ([-1.0; 3], [0.0, 1.0, 1.0]));
    assert_eq!(reads, 8);
}

#[test]
fn bounds_visit_extrema_without_walking_the_whole_surface() {
    use ink_core::graph::BinOp;
    let mut b = crate::test_fields::B::new();
    let cube = b.cuboid([0.0; 3], [10.0; 3]);
    let remote = b.cuboid([30.0, 2.0, -1.0], [1.0; 3]);
    let both = b.bin(BinOp::Min, cube, remote);
    let ctx = Ctx::new(0.0, vec![]);
    for f in [cube, both] {
        let tape = Arc::new(b.tape(f));
        let (grid, root) = try_root_for([-40.0; 3], [40.0; 3], 0.25, 1).unwrap();
        let (found, work, _) = bounds_cells(&material_parts(&tape), &ctx, &grid, root, crate::stop::Limit::NEVER);
        let held = |t: &Arc<Tape>, c: Cell| eval_interval(t, &ctx, grid.cell_box(c), None).may_be_inside().then(|| grid.cell_bounds(c));
        let leaves: Vec<(V3, V3)> = crate::octree::descend(&tape, &ctx, &grid, root, 1, &held, &|_, c| Some(grid.cell_bounds(c)));
        assert_eq!(found, leaves.into_iter().fold(ink_core::v3::EMPTY_BOX, ink_core::v3::box_union));
        assert!(work < 10_000, "bounding a flat face must not visit all its leaves: {work} cells");
    }
}

#[test]
fn an_assemblys_bounds_read_each_part_on_its_own() {
    let mut b = crate::test_fields::B::new();
    let (x, y) = (b.v(Var::X), b.v(Var::Y));
    let mut parts = Vec::new();
    for i in 0..40 {
        let c = [-195.0 + 10.0 * i as f64, 7.0 * (i % 3) as f64, 3.0];
        let mut part = b.cuboid(c, [4.0, 4.0, 1.0]);
        for h in 0..4 {
            let (cx, cy) = (b.c(c[0] + [-2.0, 2.0][h % 2]), b.c(c[1] + [-2.0, 2.0][h / 2]));
            let (dx, dy) = (b.bin(BinOp::Sub, x, cx), b.bin(BinOp::Sub, y, cy));
            let (dx, dy) = (b.un(UnOp::Square, dx), b.un(UnOp::Square, dy));
            let r = b.bin(BinOp::Add, dx, dy);
            let r = b.un(UnOp::Sqrt, r);
            let one = b.c(1.0);
            let hole = b.bin(BinOp::Sub, one, r);
            part = b.bin(BinOp::Max, part, hole);
        }
        parts.push(part);
    }
    while parts.len() > 1 {
        parts = parts.chunks(2).map(|p| if p.len() == 2 { b.bin(BinOp::Min, p[0], p[1]) } else { p[0] }).collect();
    }
    let tape = b.clip(parts[0]);
    let piece = material_parts(&tape).iter().map(|t| t.len()).max().unwrap();
    let ctx = Ctx::new(0.0, vec![]);
    let (grid, root) = try_root_for([-250.0; 3], [250.0; 3], 500.0 / 64.0, 1).unwrap();
    let (found, _, longest) = bounds_cells(&material_parts(&tape), &ctx, &grid, root, crate::stop::Limit::NEVER);
    let held = |t: &Arc<Tape>, c: Cell| eval_interval(t, &ctx, grid.cell_box(c), None).may_be_inside().then(|| grid.cell_bounds(c));
    let leaves: Vec<(V3, V3)> = crate::octree::descend(&tape, &ctx, &grid, root, 1, &held, &|_, c| Some(grid.cell_bounds(c)));
    assert_eq!(found, leaves.into_iter().fold(ink_core::v3::EMPTY_BOX, ink_core::v3::box_union));
    assert!(longest <= piece && 4 * piece < tape.len(), "a tape {longest} long read; a part clipped {piece}, the whole {}", tape.len());
    let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap().install(|| bounds_cells(&material_parts(&tape), &ctx, &grid, root, crate::stop::Limit::NEVER).0);
    assert_eq!(found, one, "the parts read side by side join as they do one by one");
}

/// f at (cu + sv, cv - su, w): std's twist-z of f where (u, v, w) are x, y, z and the angle is `rate` w.
fn twisted(b: &mut crate::test_fields::B, [u, v, w]: [NodeId; 3], angle: NodeId, f: impl FnOnce(&mut crate::test_fields::B, [NodeId; 3]) -> NodeId) -> NodeId {
    let (c, s) = (b.un(UnOp::Cos, angle), b.un(UnOp::Sin, angle));
    let [cu, sv, cv, su] = [(c, u), (s, v), (c, v), (s, u)].map(|(k, x)| b.bin(BinOp::Mul, k, x));
    let at = [b.bin(BinOp::Add, cu, sv), b.bin(BinOp::Sub, cv, su), w];
    f(b, at)
}

fn ball_at(b: &mut crate::test_fields::B, at: [NodeId; 3], r: f64) -> NodeId {
    let [xx, yy, zz] = at.map(|a| b.un(UnOp::Square, a));
    let rr = b.bin(BinOp::Add, xx, yy);
    let r2 = b.bin(BinOp::Add, rr, zz);
    let (len, r) = (b.un(UnOp::Sqrt, r2), b.c(r));
    b.bin(BinOp::Sub, len, r)
}

fn box_at(b: &mut crate::test_fields::B, at: [NodeId; 3], h: V3) -> NodeId {
    let [x, y, z] = std::array::from_fn(|k| b.slab(at[k], 0.0, h[k]));
    b.max3(x, y, z)
}

fn xyz(b: &mut crate::test_fields::B) -> [NodeId; 3] {
    [Var::X, Var::Y, Var::Z].map(|v| b.v(v))
}

fn turning(b: &mut crate::test_fields::B, along: NodeId, rate: f64) -> NodeId {
    let k = b.c(rate);
    b.bin(BinOp::Mul, k, along)
}

#[test]
fn a_twist_past_the_window_is_bounded_by_its_untwisted_cylinder() {
    let mut b = crate::test_fields::B::new();
    let at = xyz(&mut b);
    let angle = turning(&mut b, at[2], 0.02);
    let f = twisted(&mut b, at, angle, |b, at| ball_at(b, at, 1800.0));
    let Extent::Bounded(lo, hi) = extent_work(&b.tape(f)).0 else { panic!("a twisted ball is bounded") };
    assert!(lo.iter().chain(&hi).all(|e| (e.abs() - 1800.0).abs() < 1e-5), "{lo:?} {hi:?}");

    // Coupled with the twist's axis: the ball is off it, its box leans across it.
    let mut b = crate::test_fields::B::new();
    let at = xyz(&mut b);
    let angle = turning(&mut b, at[2], 0.02);
    let f = twisted(&mut b, at, angle, |b, [x, y, z]| {
        let (off, lean) = (b.c(700.0), b.c(0.5));
        let (x, yz) = (b.bin(BinOp::Sub, x, off), b.bin(BinOp::Mul, lean, z));
        let (y1, y2) = (b.bin(BinOp::Add, y, yz), b.bin(BinOp::Sub, y, yz));
        let (ball, slanted) = (ball_at(b, [x, y, z], 300.0), box_at(b, [x, y1, y2], [20.0, 900.0, 900.0]));
        b.bin(BinOp::Min, ball, slanted)
    });
    let tape = b.tape(f);
    let Extent::Bounded(lo, hi) = extent_work(&tape).0 else { panic!("a twisted ball and slanted box are bounded") };
    // The box's far edges are 720 mm out and 900 across at z = 0; its ends are at z = +-1800.
    let reach = 720f64.hypot(900.0);
    assert!((0..2).all(|k| lo[k] <= -reach && hi[k] >= reach && hi[k] - lo[k] < 2.4 * reach) && lo[2] <= -1800.0 && hi[2] >= 1800.0, "{lo:?} {hi:?}");
    let ctx = Ctx::new(0.0, vec![]);
    let mut state = 7u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..20000 {
        let p: V3 = std::array::from_fn(|k| lo[k] - 0.5 * (hi[k] - lo[k]) + 2.0 * (hi[k] - lo[k]) * next());
        let within = (0..3).all(|k| lo[k] <= p[k] && p[k] <= hi[k]);
        assert!(within || eval_point(&tape, &ctx, p) >= 0.0, "solid at {p:?} outside {lo:?} {hi:?}");
    }
}

#[test]
fn a_twist_about_a_moved_and_turned_axis_is_bounded_too() {
    let mut b = crate::test_fields::B::new();
    let [x, y, z] = xyz(&mut b);
    // The axis is the line through (3000, 0, 0) along (0, 0.6, 0.8).
    let (far, c, s) = (b.c(3000.0), b.c(0.8), b.c(0.6));
    let u = b.bin(BinOp::Sub, x, far);
    let [cy, sz, cz, sy] = [(c, y), (s, z), (c, z), (s, y)].map(|(k, a)| b.bin(BinOp::Mul, k, a));
    let (v, w) = (b.bin(BinOp::Sub, cy, sz), b.bin(BinOp::Add, cz, sy));
    let angle = turning(&mut b, w, 0.03);
    let f = twisted(&mut b, [u, v, w], angle, |b, at| box_at(b, at, [800.0, 40.0, 1500.0]));
    let Extent::Bounded(lo, hi) = extent_work(&b.tape(f)).0 else { panic!("a twisted box is bounded") };
    assert!(lo[0] <= 2199.0 && hi[0] >= 3801.0 && lo[0] > -8000.0 && hi[0] < 16000.0, "{lo:?} {hi:?}");
    assert!((1..3).all(|k| lo[k] <= -1200.0 && hi[k] >= 1200.0 && hi[k] - lo[k] < 20000.0), "{lo:?} {hi:?}");
}

#[test]
fn a_twist_of_an_unbounded_shape_stays_unbounded() {
    // Each is 30 mm off the axis, so no far point on an axis or a diagonal is solid and says so at once.
    let unbounded = |f: &dyn Fn(&mut crate::test_fields::B, [NodeId; 3]) -> NodeId| {
        let mut b = crate::test_fields::B::new();
        let at = xyz(&mut b);
        let angle = turning(&mut b, at[2], 0.02);
        let f = twisted(&mut b, at, angle, |b, [x, y, z]| {
            let off = b.c(30.0);
            let y = b.bin(BinOp::Sub, y, off);
            f(b, [x, y, z])
        });
        let tape = b.tape(f);
        let (e, (work, _)) = extent_work(&tape);
        assert!(e == Extent::Unbounded && work > 26 * tape.len(), "{e:?} after {work} instructions");
    };
    // A bar solid at every real x and air only where x has overflowed: nothing but the
    // untwisted shape's own extent says it has no end.
    unbounded(&|b, [x, y, z]| {
        let (far, most, solid, air) = (b.un(UnOp::Abs, x), b.c(f64::MAX), b.c(-1.0), b.c(1.0));
        let real = b.bin(BinOp::Sub, far, most);
        let (along, sy, sz) = (b.0.select(real, solid, air), b.slab(y, 0.0, 10.0), b.slab(z, 0.0, 10.0));
        b.max3(along, sy, sz)
    });
    // A prism along the axis.
    unbounded(&|b, [x, y, _]| {
        let (sx, sy) = (b.slab(x, 0.0, 10.0), b.slab(y, 0.0, 10.0));
        b.bin(BinOp::Max, sx, sy)
    });
}

#[test]
fn a_warp_that_is_no_rotation_proves_nothing() {
    // The second coordinate's u scaled, its sign flipped, or its angle another: none keeps a² + b² = u² + v².
    for case in 0..3 {
        let mut b = crate::test_fields::B::new();
        let [x, y, z] = xyz(&mut b);
        let angle = turning(&mut b, z, 0.02);
        let other = turning(&mut b, z, 0.03);
        let (c, s) = (b.un(UnOp::Cos, angle), b.un(UnOp::Sin, angle));
        let two = b.c(2.0);
        let (u2, s2) = match case {
            0 => (b.bin(BinOp::Mul, two, x), s),
            1 => (x, s),
            _ => (x, b.un(UnOp::Sin, other)),
        };
        let [cu, sv, cv, su] = [(c, x), (s, y), (c, y), (s2, u2)].map(|(k, a)| b.bin(BinOp::Mul, k, a));
        let at = [b.bin(BinOp::Add, cu, sv), b.bin(if case == 1 { BinOp::Add } else { BinOp::Sub }, cv, su), z];
        let f = box_at(&mut b, at, [10.0, 10.0, 25.0]);
        let tape = b.tape(f);
        assert_eq!(extent_work(&tape).0, Extent::Unbounded, "case {case}");
    }
}

#[test]
fn a_twist_whose_angle_or_coordinates_overflow_on_the_solid_is_refused() {
    let ctx = Ctx::new(0.0, vec![]);
    // The angle overflows within the ball's height: sin and cos read 0 there, and the ball's axis fills the plane.
    let mut b = crate::test_fields::B::new();
    let at = xyz(&mut b);
    let angle = turning(&mut b, at[2], 1e305);
    let f = twisted(&mut b, at, angle, |b, at| ball_at(b, at, 1800.0));
    let tape = b.tape(f);
    assert!(eval_point(&tape, &ctx, [9e5, -4e6, 1799.0]) < 0.0);
    assert_eq!(extent_work(&tape).0, Extent::Unbounded);
    // One that stays finite on the ball is bounded.
    let mut b = crate::test_fields::B::new();
    let at = xyz(&mut b);
    let angle = turning(&mut b, at[2], 1e303);
    let f = twisted(&mut b, at, angle, |b, at| ball_at(b, at, 1800.0));
    assert!(matches!(extent_work(&b.tape(f)).0, Extent::Bounded(..)));

    // Bounds read ((a + 1) - a) - 1/2 as the 1/2 it is over the reals, so untwisted this is a
    // 20 mm cube. At an a that overflowed it is -1/2: the twist of 1e290 x is solid past x = 1.8e18.
    let mut b = crate::test_fields::B::new();
    let [x, y, z] = xyz(&mut b);
    let k = b.c(1e290);
    let u = b.bin(BinOp::Mul, k, x);
    let angle = turning(&mut b, z, 0.02);
    let f = twisted(&mut b, [u, y, z], angle, |b, [a, y, z]| {
        let (one, half) = (b.c(1.0), b.c(0.5));
        let more = b.bin(BinOp::Add, a, one);
        let step = b.bin(BinOp::Sub, more, a);
        let (slab, sign) = (b.slab(a, 0.0, 10.0), b.bin(BinOp::Sub, step, half));
        let flipped = b.bin(BinOp::Mul, slab, sign);
        let (sy, sz) = (b.slab(y, 0.0, 10.0), b.slab(z, 0.0, 10.0));
        b.max3(flipped, sy, sz)
    });
    let tape = b.tape(f);
    assert!(eval_point(&tape, &ctx, [1e19, 0.0, 0.0]) < 0.0);
    assert_eq!(extent_work(&tape).0, Extent::Unbounded);
}

fn contains_distant_material(tape: &Tape, witness: V3) {
    let ctx = Ctx::new(0.0, vec![]);
    assert!(eval_point(tape, &ctx, witness) < 0.0);
    let extent = extent_work(tape).0;
    assert!(
        match extent {
            Extent::Unbounded => true,
            Extent::Bounded(lo, hi) => (0..3).all(|k| lo[k] <= witness[k] && witness[k] <= hi[k]),
            _ => false,
        },
        "{witness:?} is solid outside {extent:?}"
    );
}

#[test]
fn finite_cancellation_in_a_twist_input_preserves_distant_material() {
    let mut b = crate::test_fields::B::new();
    let [x, y, z] = xyz(&mut b);
    let u = rounded_coordinate(&mut b, x);
    let f = twisted(&mut b, [u, y, z], z, |b, at| box_at(b, at, [1800.0; 3]));
    contains_distant_material(&b.tape(f), [2f64.powi(54), 0.0, 0.0]);
}

#[test]
fn finite_cancellation_in_the_untwisted_field_preserves_distant_material() {
    let mut b = crate::test_fields::B::new();
    let at = xyz(&mut b);
    let f = twisted(&mut b, at, at[2], |b, [a, y, z]| {
        let (one, half, cutoff) = (b.c(1.0), b.c(0.5), b.c(1e100));
        let more = b.bin(BinOp::Add, a, one);
        let step = b.bin(BinOp::Sub, more, a);
        let (slab, sign) = (b.slab(a, 0.0, 10.0), b.bin(BinOp::Sub, step, half));
        let flipped = b.bin(BinOp::Mul, slab, sign);
        let abs = b.un(UnOp::Abs, a);
        let finite = b.bin(BinOp::Sub, abs, cutoff);
        let along = b.0.select(finite, flipped, one);
        let (sy, sz) = (b.slab(y, 0.0, 10.0), b.slab(z, 0.0, 10.0));
        b.max3(along, sy, sz)
    });
    contains_distant_material(&b.tape(f), [2f64.powi(54), 0.0, 0.0]);
}

fn rounded_coordinate(b: &mut crate::test_fields::B, v: NodeId) -> NodeId {
    let one = b.c(1.0);
    let more = b.bin(BinOp::Add, v, one);
    let step = b.bin(BinOp::Sub, more, v);
    b.bin(BinOp::Mul, step, v)
}

#[test]
fn cheap_cover_preserves_material_in_a_small_angle_twist_input() {
    let mut b = crate::test_fields::B::new();
    let [x, y, z] = xyz(&mut b);
    let u = rounded_coordinate(&mut b, x);
    let wave = b.un(UnOp::Sin, z);
    let angle = turning(&mut b, wave, 0.01);
    let f = twisted(&mut b, [u, y, z], angle, |b, at| box_at(b, at, [10.0; 3]));
    contains_distant_material(&b.tape(f), [2f64.powi(54), 0.0, 0.0]);
}

#[test]
fn cheap_cover_preserves_material_in_the_height_of_a_small_angle_twist() {
    let mut b = crate::test_fields::B::new();
    let at = xyz(&mut b);
    let wave = b.un(UnOp::Sin, at[2]);
    let angle = turning(&mut b, wave, 0.01);
    let f = twisted(&mut b, at, angle, |b, [x, y, z]| {
        let height = rounded_coordinate(b, z);
        box_at(b, [x, y, height], [10.0; 3])
    });
    contains_distant_material(&b.tape(f), [0.0, 0.0, 2f64.powi(54)]);
}

/// A union's members are walked side by side; the box they join is the same on any
/// number of threads, and is the members' own boxes joined.
#[test]
fn a_unions_extent_joins_its_members_alike_on_any_number_of_threads() {
    use ink_core::graph::BinOp;
    let mut b = crate::test_fields::B::new();
    let mut parts: Vec<NodeId> = (0..64).map(|i| b.cuboid([-190.0 + 6.0 * i as f64, 5.0 * (i % 4) as f64, 2.0 * (i % 3) as f64], [2.0, 1.5, 1.0])).collect();
    let alone = parts.iter().map(|&p| extent_work(&b.tape(p)).0).fold(ink_core::v3::EMPTY_BOX, |u, e| match e {
        Extent::Bounded(lo, hi) => ink_core::v3::box_union(u, (lo, hi)),
        e => panic!("a box alone: {e:?}"),
    });
    while parts.len() > 1 {
        parts = parts.chunks(2).map(|p| if p.len() == 2 { b.bin(BinOp::Min, p[0], p[1]) } else { p[0] }).collect();
    }
    let tape = Arc::new(b.tape(parts[0]));
    let on = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| extent_now(&tape, &Ctx::new(0.0, vec![]), ([-500.0; 3], [500.0; 3]), crate::stop::Limit::NEVER))
    };
    let one = on(1);
    assert_eq!(one, on(8));
    assert_eq!(one, Extent::Bounded(alone.0, alone.1));
}

/// (within (min a_1 .. a_64) lo hi): held outright with every box inside; one box out
/// is a witness. Two slivers, each within the accuracy alone, stack past it: no
/// member's own proof may stand for the union's, so the union is not held.
#[test]
fn a_union_within_a_box_is_read_whole() {
    use ink_core::graph::{BinOp, UnOp};
    let tol = 0.05;
    let prove = |extra: &[([f64; 3], [f64; 3])]| {
        let mut b = crate::test_fields::B::new();
        let mut parts: Vec<NodeId> = (0..64).map(|i| b.cuboid([-189.0 + 6.0 * i as f64, 5.0 * (i % 4) as f64 - 7.5, 0.0], [2.0, 1.5, 1.0])).collect();
        parts.extend(extra.iter().map(|&(c, h)| b.cuboid(c, h)));
        while parts.len() > 1 {
            parts = parts.chunks(2).map(|p| if p.len() == 2 { b.bin(BinOp::Min, p[0], p[1]) } else { p[0] }).collect();
        }
        let asked = b.cuboid([0.0; 3], [200.0, 20.0, 5.0]);
        let out = b.un(UnOp::Neg, asked);
        let f = b.bin(BinOp::Max, parts[0], out);
        let except = Except { a: Arc::new(b.tape(parts[0])), b: Arc::new(b.tape(asked)) };
        prove_empty_except(&Arc::new(b.tape(f)), &except, &Ctx::new(0.0, vec![]), [-250.0; 3], [250.0; 3], None, 0.5 * tol, tol)
    };
    let p = prove(&[]);
    assert!(p.verdict == Verdict::Proven && p.exact, "{p:?}");
    let p = prove(&[([0.0, 0.0, 5.5], [1.0, 1.0, 1.0])]);
    assert!(matches!(p.verdict, Verdict::Disproven { witness, .. } if witness[2] > 5.0), "{p:?}");
    // Through the top face at z = 5: one 1.5 tol thick from 4 to 5 + 1.5 tol, one on it to 5 + 3 tol.
    let (lower, upper) = (([0.0, 0.0, 4.5 + 0.75 * tol], [1.0, 1.0, 0.5 + 0.75 * tol]), ([0.0, 0.0, 5.0 + 2.25 * tol], [1.0, 1.0, 0.75 * tol]));
    for alone in [lower, upper] {
        assert_eq!(prove(&[alone]).verdict, Verdict::Proven, "a sliver 1.5 tol thick is within the accuracy");
    }
    let p = prove(&[lower, upper]);
    assert_ne!(p.verdict, Verdict::Proven, "3 tol through the face is past the accuracy: {p:?}");
}
