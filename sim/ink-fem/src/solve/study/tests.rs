use super::contract::contract_solid;
use super::*;
use crate::cells::PROPERTY;
use crate::solve::tests::half_space;
use ink_core::eval;
use ink_core::graph::Graph;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::tape::Op;
use std::sync::Arc;

/// `contract_solid` keeps a solid point `pt` in `b`: it does not reject the box, and every SSA
/// instruction's contracted interval holds its value at `pt`.
fn assert_contract_keeps_solid(tape: &Tape, b: [interval::I; 3], pt: V3) {
    let ctx = Ctx::new(0.0, vec![]);
    let mut sv = Vec::new();
    eval_points(tape, &ctx, &[pt], &mut sv);
    assert!(sv[0] <= 0.0, "test point {pt:?} must be solid, got {}", sv[0]);
    let mut vals = Vec::new();
    let sr = eval::eval_interval_clamped(tape, &ctx, b, &[], &mut vals).expect("forward interval");
    assert!(sr.lo <= 0.0, "forward interval must allow solid: {sr:?}");
    assert!(contract_solid(&tape.ssa, &mut vals), "contract_solid falsely rejected solid point {pt:?}");
    let mut pt_vals = Vec::with_capacity(tape.ssa.len());
    for ins in &tape.ssa {
        let v = match ins.op {
            Op::Const(c) => c,
            Op::Var(Var::X) => pt[0],
            Op::Var(Var::Y) => pt[1],
            Op::Var(Var::Z) => pt[2],
            Op::Var(Var::T) => ctx.t,
            Op::Var(Var::Param(p)) => ctx.params[p as usize],
            Op::Un(op) => ink_core::graph::un_f64(op, pt_vals[ins.a as usize]),
            Op::Bin(op) => ink_core::graph::bin_f64(op, pt_vals[ins.a as usize], pt_vals[ins.b as usize]),
            Op::Select => {
                if pt_vals[ins.a as usize] < 0.0 {
                    pt_vals[ins.b as usize]
                } else {
                    pt_vals[ins.c as usize]
                }
            }
            Op::Tag(_) | Op::Lipschitz | Op::Read | Op::Deriv(_) | Op::Real => pt_vals[ins.a as usize],
            Op::Within(_) => pt_vals[ins.c as usize],
            Op::Frame => 0.0,
            other => panic!("unsupported op in assert_contract_keeps_solid: {other:?}"),
        };
        pt_vals.push(v);
    }
    assert_eq!(pt_vals.last().copied().unwrap().to_bits(), sv[0].to_bits(), "SSA point eval mismatch");
    for (i, (&v, &iv)) in pt_vals.iter().zip(&vals).enumerate() {
        assert!(!v.is_nan(), "ssa[{i}] ({:?}) evaluated to NaN", tape.ssa[i].op);
        if !iv.lo.is_nan() && !iv.hi.is_nan() {
            assert!(iv.contains(v), "ssa[{i}] ({:?}) contracted past {v}: {iv:?}", tape.ssa[i].op);
        }
    }
}

#[test]
fn contract_solid_keeps_negative_sqrt_preimages() {
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    // max(z - sqrt(4 - x^2), -z - 1) at (2.7, 0.5, -0.25): 4 - x^2 < 0, so sqrt is 0 and shape -0.25.
    let c4 = g.constant(4.0);
    let x2 = g.un(UnOp::Square, x);
    let under = g.bin(BinOp::Sub, c4, x2);
    let root = g.un(UnOp::Sqrt, under);
    let a = g.bin(BinOp::Sub, z, root);
    let neg_z = g.un(UnOp::Neg, z);
    let c1 = g.constant(1.0);
    let b_expr = g.bin(BinOp::Sub, neg_z, c1);
    let shape = g.bin(BinOp::Max, a, b_expr);
    let tape = Tape::new(&g, shape);
    let bx = [interval::I::new(2.0, 3.0), interval::I::new(0.0, 1.0), interval::I::new(-0.5, 0.5)];
    assert_contract_keeps_solid(&tape, bx, [2.7, 0.5, -0.25]);

    // max(bar on x in [-5, -1], sqrt(x) - 2): sqrt of negative x is 0, so the whole bar is solid.
    let mut g2 = Graph::new();
    let x = g2.var(Var::X);
    let c3 = g2.constant(-3.0);
    let c2 = g2.constant(2.0);
    let dx = g2.bin(BinOp::Sub, x, c3);
    let adx = g2.un(UnOp::Abs, dx);
    let bar = g2.bin(BinOp::Sub, adx, c2);
    let sx = g2.un(UnOp::Sqrt, x);
    let clip = g2.bin(BinOp::Sub, sx, c2);
    let shape2 = g2.bin(BinOp::Max, bar, clip);
    let tape2 = Tape::new(&g2, shape2);
    let bx2 = [interval::I::new(-5.5, -0.5), interval::I::new(-1.0, 1.0), interval::I::new(-1.0, 1.0)];
    assert_contract_keeps_solid(&tape2, bx2, [-3.0, 0.0, 0.0]);
}

#[test]
fn contract_solid_is_sound_under_ieee754_rounding_and_underflow() {
    // fl(0.1 + 0.2) - (x + y) == 0.0 at (0.1, 0.2, 0.0).
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let sum = g.bin(BinOp::Add, x, y);
    let fl_sum = g.constant(0.1_f64 + 0.2_f64);
    let diff = g.bin(BinOp::Sub, fl_sum, sum);
    let tape = Tape::new(&g, diff);
    let bx = [interval::I::point(0.1), interval::I::point(0.2), interval::I::point(0.0)];
    assert_contract_keeps_solid(&tape, bx, [0.1, 0.2, 0.0]);

    // fl(1e-200 * 1e-200) underflows to 0.
    let mut g2 = Graph::new();
    let (x, y) = (g2.var(Var::X), g2.var(Var::Y));
    let prod = g2.bin(BinOp::Mul, x, y);
    let tape2 = Tape::new(&g2, prod);
    let bx2 = [interval::I::new(1e-200, 1e-199), interval::I::new(1e-200, 1e-199), interval::I::point(0.0)];
    assert_contract_keeps_solid(&tape2, bx2, [1e-200, 1e-200, 0.0]);

    // fl(1e-170^2) underflows to 0.
    let mut g3 = Graph::new();
    let x = g3.var(Var::X);
    let sq = g3.un(UnOp::Square, x);
    let tape3 = Tape::new(&g3, sq);
    let bx3 = [interval::I::new(1e-170, 1e-160), interval::I::point(0.0), interval::I::point(0.0)];
    assert_contract_keeps_solid(&tape3, bx3, [1e-170, 0.0, 0.0]);
}

#[test]
fn solid_sample_pts_falls_back_into_solid_when_centroid_lies_in_air() {
    // Rings about the origin, whose centroid lies in the bore at zero gradient; the narrow one
    // falls between every coarse probe (stage 2).
    for (r_mid_v, half_t_v) in [(0.075, 0.015), (0.080, 0.005), (0.021, 0.001)] {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let x2 = g.un(UnOp::Square, x);
        let y2 = g.un(UnOp::Square, y);
        let r2 = g.bin(BinOp::Add, x2, y2);
        let r = g.un(UnOp::Sqrt, r2);
        let r_mid = g.constant(r_mid_v);
        let half_t = g.constant(half_t_v);
        let dr = g.bin(BinOp::Sub, r, r_mid);
        let adr = g.un(UnOp::Abs, dr);
        let ring = g.bin(BinOp::Sub, adr, half_t);
        let tape = Arc::new(Tape::new(&g, ring));
        let c1 = g.constant(1.0);
        let setup = Setup::heat(tape.clone(), Arc::new(Tape::new(&g, c1)), Some(1.0), [-1.0; 3], [1.0; 3], 1.0);
        let ctx = Ctx::new(0.0, vec![]);
        let st = Study::new(&setup, &ctx).expect("study");
        let pts = vec![[0.0, 0.0, 0.0]];
        let occ = vec![(0.3, st.xis[0], [0.0; 6])];
        let mut sv = Vec::new();
        eval_points(&tape, &ctx, &pts, &mut sv);
        assert!(sv[0] > 0.0, "centroid at origin must be in air for ring ({r_mid_v}, {half_t_v})");
        let got = st.solid_sample_pts(&tape, 1.0, &pts, &occ);
        let p = got[0].unwrap_or_else(|| panic!("must find a solid fallback point for ring ({r_mid_v}, {half_t_v})"));
        eval_points(&tape, &ctx, &[p], &mut sv);
        assert!(sv[0] <= 0.0, "fallback point {p:?} must be solid, got {}", sv[0]);
        assert!(p.iter().all(|c| c.abs() <= 0.125 + 1e-12), "fallback point {p:?} left the sample box");
    }
}

#[test]
fn pieces_of_borrows_confirmed_solid_material_when_a_sample_has_no_solid_point() {
    let (shape, setup) = half_space();
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).expect("study");
    // Sample 0 (x = 0, all air) and sample 1 (x = 0.75, solid) in one piece.
    let mut pts = vec![[0.75, 0.0, 0.0]; 64];
    pts[0] = [0.0, 0.0, 0.0];
    let mut occ = vec![(0.0, [0.0; 3], [0.0; 6]); 64];
    occ[0] = (0.2, st.xis[0], [0.0; 6]);
    occ[1] = (1.0, st.xis[1], [0.0; 6]);
    let kept = st.pieces_of(&shape, [0, 0, 0], 0, [0, 0, 0], 1.0, &pts, &occ, 0b11);
    assert_eq!(kept.len(), 1);
    assert!(!kept[0].unconfirmed_material);
    assert_eq!(kept[0].thin & PROPERTY, 0);
    assert!((kept[0].coef - 10.0).abs() < 1e-12, "pieces_of read air material: got {}", kept[0].coef);
}

#[test]
fn pieces_of_marks_unconfirmed_piece_unresolved_instead_of_reading_air() {
    let (shape, setup) = half_space();
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).expect("study");
    // Sample 0 (x = 0, all air) and sample 3 (x = 0.75, solid) in separate pieces.
    let mut pts = vec![[0.75, 0.0, 0.0]; 64];
    pts[0] = [0.0, 0.0, 0.0];
    let mut occ = vec![(0.0, [0.0; 3], [0.0; 6]); 64];
    occ[0] = (0.2, st.xis[0], [0.0; 6]);
    occ[3] = (1.0, st.xis[3], [0.0; 6]);
    let kept = st.pieces_of(&shape, [2, 2, 2], MAX_DEPTH, [0, 0, 0], 1.0, &pts, &occ, 0b1001);
    assert_eq!(kept.len(), 2);
    let unconf = kept.iter().find(|c| c.mask == 0b0001).expect("unconfirmed piece");
    let conf = kept.iter().find(|c| c.mask == 0b1000).expect("confirmed piece");

    assert!(!conf.unconfirmed_material);
    assert_eq!(conf.thin & PROPERTY, 0);
    assert!((conf.coef - 10.0).abs() < 1e-12, "confirmed piece coef mismatch: {}", conf.coef);

    assert!(unconf.unconfirmed_material, "unconfirmed piece must set unconfirmed_material");
    assert_ne!(unconf.thin & PROPERTY, 0, "unconfirmed piece must set thin & PROPERTY");
    assert_eq!(unconf.resolved & PROPERTY, 0, "unconfirmed piece must not set resolved & PROPERTY");
    assert!((unconf.coef - 999.0).abs() > 1.0, "unconfirmed piece read air coefficient: {}", unconf.coef);

    // Though the solid half-space's `material_held` holds, `refine` must keep PROPERTY, and
    // `left_at_floor` and `settle` (even below `MIN_FRACTION`) must report it unresolved.
    let (refined, _, _, _, _) = super::super::classify::refine(&st, vec![unconf.clone()], &[], Default::default()).expect("refine");
    assert_eq!(refined.len(), 1);
    assert_ne!(refined[0].thin & PROPERTY, 0, "refine/material_held must not clear PROPERTY on unconfirmed piece");
    let left = super::super::classify::left_at_floor(&st, &refined);
    assert!(left.iter().any(|&(_, bits)| bits & PROPERTY != 0), "left_at_floor must report PROPERTY for unconfirmed piece");
    let mut solid_cell = conf.clone();
    solid_cell.idx = [1, 1, 1];
    solid_cell.level = 0;
    solid_cell.sub = [0; 3];
    solid_cell.frac = 1.0;
    solid_cell.mask = crate::cells::ALL;
    solid_cell.moments = None;
    let settled = super::super::settle::settle(&st, vec![solid_cell, refined[0].clone()], false, false, &[], &[]).expect("settle");
    assert!(settled.unresolved.material_left.is_some(), "settle must report unconfirmed sliver in material_left");

    // No sample in the whole cell confirmed solid.
    let mut occ_alone = vec![(0.0, [0.0; 3], [0.0; 6]); 64];
    occ_alone[0] = (0.2, st.xis[0], [0.0; 6]);
    let alone = st.pieces_of(&shape, [2, 2, 2], 0, [0, 0, 0], 1.0, &pts, &occ_alone, 0b0001);
    assert_eq!(alone.len(), 1);
    assert!(alone[0].unconfirmed_material);
    assert_ne!(alone[0].thin & PROPERTY, 0);
    assert_eq!(alone[0].resolved & PROPERTY, 0);
    assert!((alone[0].coef - 999.0).abs() > 1.0, "all-unconfirmed cell read air coefficient: {}", alone[0].coef);
}

#[test]
fn tilted_material_jump_must_reach_the_solid() {
    let ctx = Ctx::new(0.0, vec![]);
    let count = |offset, slope| {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let sum = g.bin(BinOp::Add, x, y);
        let face = g.constant(0.4);
        let shape = g.bin(BinOp::Sub, sum, face);
        let (two, slope) = (g.constant(2.0), g.constant(slope));
        let (u, v) = (g.bin(BinOp::Mul, two, x), g.bin(BinOp::Mul, slope, y));
        let sum = g.bin(BinOp::Add, u, v);
        let offset = g.constant(offset);
        let jump = g.bin(BinOp::Sub, sum, offset);
        let (low, high) = (g.constant(10.0), g.constant(999.0));
        let coef = g.select(jump, low, high);
        let setup = Setup::heat(Arc::new(Tape::new(&g, shape)), Arc::new(Tape::new(&g, coef)), None, [-1.0; 3], [1.0; 3], 0.1);
        let study = Study::new(&setup, &ctx).unwrap();
        (0..10)
            .filter(|&i| {
                let x = i as f64 / 10.0;
                let y = 0.3 - x;
                let b = [interval::I::new(x, x + 0.1), interval::I::new(y, y + 0.1), interval::I::new(0.0, 0.1)];
                let range = study.solid_fields(b).unwrap()[0];
                assert!(range.contains(10.0));
                range.contains(999.0)
            })
            .count()
    };
    assert_eq!(count(0.8 - 1e-10, 2.0), 10);
    // Equality selects the high branch, even if only the boundary reaches it.
    assert_eq!(count(0.8, 2.0), 10);
    // Tilting the switch back into the first two cells must retain both materials.
    assert!(count(0.81, 2.04) >= 2);
    assert_eq!(count(0.81, 2.0), 0);
}
