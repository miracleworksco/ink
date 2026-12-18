use super::bounds::{bound_arith, const_bound, coord_interval};
use super::*;
use ink_core::{
    graph::{Graph, Var},
    tape::Op,
};

#[test]
fn hashes_distinguish_grid_and_component() {
    let hash = |grid, component, literals| {
        let x = Node { op: 1, a: 0, b: 0, c: 0, v: 0.0 };
        Program { code: vec![x, Node { op: 25, v: grid_step(grid, component), ..x }] }.hash(literals)
    };
    for literals in [true, false] {
        assert_ne!(hash(0, 0, literals), hash(1, 0, literals));
        assert_ne!(hash(0, 0, literals), hash(0, 1, literals));
    }
}

#[test]
fn compaction_keeps_only_the_chosen_roots_dependencies() {
    let mut p = Program {
        code: vec![
            Node { op: 1, a: 0, b: 0, c: 0, v: 0. },
            Node { op: 8, a: 0, b: 0, c: 0, v: 0. },
            Node { op: 0, a: 0, b: 0, c: 0, v: 2. },
            Node { op: 16, a: 0, b: 2, c: 0, v: 0. },
            Node { op: 15, a: 3, b: 1, c: 0, v: 0. },
        ],
    };
    p.compact(3);
    assert_eq!(p.code.len(), 3);
    assert_eq!((p.code[2].op, p.code[2].a, p.code[2].b), (16, 0, 1));
    assert_eq!(p.eval(&[[5., 0., 0.]], &mut vec![]), [3.]);
}

#[test]
fn lowering_and_evaluation_agree() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let two = g.constant(2.);
    let xx = g.un(UnOp::Square, x);
    let yy = g.un(UnOp::Square, y);
    let q = g.bin(BinOp::Add, xx, yy);
    let sq = g.un(UnOp::Sqrt, q);
    let f = g.bin(BinOp::Sub, sq, two);
    let plane = g.bin(BinOp::Sub, x, two);
    let root = g.bin(BinOp::Max, f, plane);
    let t = Tape::new(&g, root);
    let ctx = Ctx::new(0., vec![]);
    let p = Program::from_tape(&t, &ctx);
    let lo = [1.8, -0.1, -0.1];
    let hi = [2.2, 0.1, 0.1];
    for k in 0..100 {
        let pt = std::array::from_fn(|a| lo[a] + (hi[a] - lo[a]) * ((k * 17 + a * 31) % 101) as f64 / 100.);
        let a = p.eval(&[pt], &mut vec![])[0];
        let b = ink_core::eval::eval_point(&t, &ctx, pt);
        assert!((a - b).abs() < 1e-12)
    }
}

#[test]
fn a_grid_read_at_a_constant_point_is_a_constant() {
    let mut g = Graph::new();
    let values: Vec<f32> = (0..27).map(|i| i as f32 * 0.25).collect();
    let data = std::sync::Arc::new(ink_core::grid::GridData::new([0.; 3], 1.0, [3, 3, 3], values));
    let at = [g.constant(0.5), g.constant(1.25), g.constant(1.5)];
    let read = g.grid(data, at);
    let x = g.var(Var::X);
    let f = g.bin(BinOp::Sub, x, read);
    let t = Tape::new(&g, f);
    assert!(t.ssa.iter().any(|x| matches!(x.op, Op::Grid(..))), "the tape reads the grid at its constant point");
    let ctx = Ctx::new(0., vec![]);
    let p = Program::from_tape(&t, &ctx);
    assert!(p.code.iter().all(|n| n.op != 25), "the read is folded: {:?}", p.code);
    for k in 0..20 {
        let pt = [-1. + 0.15 * k as f64, 0.3, -0.2];
        let a = p.eval(&[pt], &mut vec![])[0];
        let b = ink_core::eval::eval_point(&t, &ctx, pt);
        assert!((a - b).abs() < 1e-12, "at {pt:?}: {a} vs {b}");
    }
}

#[test]
fn corner_reach_lowers_and_matches_kernel() {
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let r = g.constant(2.);
    let guard = g.constant(-1.);
    let cr = g.corner_reach(x, y, r, guard);
    let t = Tape::new(&g, cr);
    let ctx = Ctx::new(0., vec![]);
    let p = Program::from_tape(&t, &ctx);
    for k in 0..50 {
        let pt = [-1. + 0.08 * k as f64, -1. + 0.06 * ((k * 7) % 50) as f64, 0.];
        let a = p.eval(&[pt], &mut vec![])[0];
        let b = ink_core::eval::eval_point(&t, &ctx, pt);
        assert!((a - b).abs() < 1e-12, "at {pt:?}: {a} vs {b}");
    }
}

#[test]
fn from_tape_in_prunes_corner_reach_forms_soundly() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    // Union of 12 well-separated spheres as `tb`, filleted against the plane `z = 0`.
    let mut spheres = None;
    for i in 0..12 {
        let cx = g.constant(i as f64 * 12.0);
        let dx = g.bin(BinOp::Sub, x, cx);
        let dx2 = g.un(UnOp::Square, dx);
        let y2 = g.un(UnOp::Square, y);
        let z2 = g.un(UnOp::Square, z);
        let s = g.bin(BinOp::Add, dx2, y2);
        let s = g.bin(BinOp::Add, s, z2);
        let rad = g.constant(3.0);
        let dist = g.un(UnOp::Sqrt, s);
        let d = g.bin(BinOp::Sub, dist, rad);
        spheres = Some(spheres.map_or(d, |u| g.bin(BinOp::Min, u, d)));
    }
    let r = g.constant(0.5);
    let guard = g.constant(-1.0);
    let cr = g.corner_reach(z, spheres.unwrap(), r, guard);
    let t = Tape::new(&g, cr);
    let ctx = Ctx::new(0., vec![]);
    let full = Program::from_tape(&t, &ctx);
    // Box around sphere 0 only: the other 11 spheres are > 6 mm away and must prune out.
    let lo = [2.4, -0.4, -0.4];
    let hi = [3.6, 0.4, 0.4];
    let pruned = Program::from_tape_in(&t, &ctx, Some((lo, hi)));
    assert!(pruned.code.len() < full.code.len() / 3, "expected CornerReach form pruning: pruned {} vs full {}", pruned.code.len(), full.code.len());
    let mut s_full = Vec::new();
    let mut s_pruned = Vec::new();
    for ix in 0..5 {
        for iy in 0..5 {
            for iz in 0..5 {
                let pt = [lo[0] + (hi[0] - lo[0]) * ix as f64 / 4.0, lo[1] + (hi[1] - lo[1]) * iy as f64 / 4.0, lo[2] + (hi[2] - lo[2]) * iz as f64 / 4.0];
                let a = full.eval(&[pt], &mut s_full)[0];
                let b = pruned.eval(&[pt], &mut s_pruned)[0];
                assert!((a - b).abs() < 1e-12, "mismatch at {pt:?}: full {a} vs pruned {b}");
            }
        }
    }
}

#[test]
fn prune_form_retains_f32_rounding_sensitive_select() {
    // At x = 0.5, ((x + 16777216) - 16777216) - 0.25 is +0.25 in f64 but -0.25 in f32
    // (16777216.0_f32 + 0.5_f32 rounds to 16777216.0_f32). `prune_form` must NOT drop
    // the `select` branch that f32 shaders actually take.
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let big = g.constant(16_777_216.0);
    let q = g.constant(0.25);
    let added = g.bin(BinOp::Add, x, big);
    let subbed = g.bin(BinOp::Sub, added, big);
    let cond = g.bin(BinOp::Sub, subbed, q);
    let sel = g.select(cond, y, z);
    let r = g.constant(0.5);
    let guard = g.constant(-1.0);
    let cr = g.corner_reach(sel, x, r, guard);
    let t = Tape::new(&g, cr);
    let ctx = Ctx::new(0., vec![]);
    let lo = [0.45, -1.0, -1.0];
    let hi = [0.55, 1.0, 1.0];
    let p = Program::from_tape_in(&t, &ctx, Some((lo, hi)));
    assert!(p.code.iter().any(|n| n.op == 24), "f32-sensitive select must be retained");
}

#[test]
fn code_bounds_respects_wgsl_domains_and_subnormal_ftz() {
    let sub = 1e-40_f64;
    let iv = coord_interval(sub, 2.0 * sub).unwrap();
    assert_eq!(iv.lo, 0.0, "positive subnormal interval must include 0.0 for FTZ");
    let iv_neg = coord_interval(-2.0 * sub, -sub).unwrap();
    assert_eq!(iv_neg.hi, 0.0, "negative subnormal interval must include 0.0 for FTZ");
    let (cv, ce) = const_bound(sub);
    assert!(cv.lo - ce <= 0.0 && cv.hi + ce >= sub, "subnormal literal bound must include 0.0");

    // Outside WGSL's specified sin/cos domain [-pi, pi], error must remain unknown (infinite).
    assert!(!bound_arith(11, (I::new(3.5, 4.0), 0.0), (I::point(0.0), 0.0)).1.is_finite());
    assert!(!bound_arith(12, (I::new(-4.0, -3.5), 0.0), (I::point(0.0), 0.0)).1.is_finite());
    // atan2 on cut or beyond 2^126 must remain unknown (infinite).
    assert!(!bound_arith(21, (I::new(-0.1, 0.1), 0.0), (I::new(-2.0, -1.0), 0.0)).1.is_finite());
    assert!(!bound_arith(21, (I::point(1e38), 0.0), (I::point(1.0), 0.0)).1.is_finite());
}
