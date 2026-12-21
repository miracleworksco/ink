use super::held::held_cells;
use super::*;
use crate::{Boundary, Load};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::tape::Tape;
use std::sync::Arc;

impl Setup {
    pub(super) fn heat(shape: Arc<Tape>, coef: Arc<Tape>, coef_const: Option<f64>, lo: V3, hi: V3, h: f64) -> Self {
        Setup {
            shape,
            coef,
            coef_const,
            nu: None,
            strength: None,
            density: None,
            body: None,
            physics: Physics::Heat,
            lo,
            hi,
            h,
            pressure_grid: h,
            tol: 1e-9,
            support_margin: 0.0,
            split_as: None,
            fixes: vec![],
            loads: vec![],
            modes: 0,
            transient: None,
            both_ways: false,
        }
    }
}

/// Solid where x >= 0.5; coefficient 999 in air, 10 in solid.
pub(super) fn half_space() -> (Arc<Tape>, Setup) {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let c_half = g.constant(0.5);
    let shape_node = g.bin(BinOp::Sub, c_half, x);
    let cond = g.bin(BinOp::Sub, x, c_half);
    let c_air = g.constant(999.0);
    let c_solid = g.constant(10.0);
    let coef_node = g.select(cond, c_air, c_solid);
    let shape = Arc::new(Tape::new(&g, shape_node));
    let coef = Arc::new(Tape::new(&g, coef_node));
    (shape.clone(), Setup::heat(shape, coef, None, [-1.0; 3], [1.0; 3], 1.0))
}

/// Heat in a 4 x 2 x 2 box, held at 0 in region `fix` and heated by 1 in region `heat`.
fn box_study(h: f64, fix: impl FnOnce(&mut Graph, [NodeId; 3]) -> NodeId, load: &str, heat: impl FnOnce(&mut Graph, [NodeId; 3]) -> NodeId) -> Setup {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
    let (c2, c1) = (g.constant(2.0), g.constant(1.0));
    let (dx, dy, dz) = (g.bin(BinOp::Sub, ax, c2), g.bin(BinOp::Sub, ay, c1), g.bin(BinOp::Sub, az, c1));
    let dxy = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, dxy, dz);
    let shape = Arc::new(Tape::new(&g, root));
    let one = Arc::new(Tape::new(&g, c1));
    let fix = fix(&mut g, [x, y, z]);
    let heat = heat(&mut g, [x, y, z]);
    Setup {
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "cold".into(),
            region: RegionSel::Field(Arc::new(Tape::new(&g, fix))),
            dofs: [true, false, false],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        loads: vec![Load { name: load.into(), region: RegionSel::Field(Arc::new(Tape::new(&g, heat))), total: [1.0, 0.0, 0.0], total_t: None, pressure: None, torque: None }],
        ..Setup::heat(shape, one, Some(1.0), [-2.0, -1.0, -1.0], [2.0, 1.0, 1.0], h)
    }
}

#[test]
fn solve_checked_caps_threads_on_a_small_grid() {
    let plus_one = |g: &mut Graph, [x, ..]: [NodeId; 3]| {
        let c1 = g.constant(1.0);
        g.bin(BinOp::Add, x, c1)
    };
    let one_less = |g: &mut Graph, [x, ..]: [NodeId; 3]| {
        let c1 = g.constant(1.0);
        g.bin(BinOp::Sub, c1, x)
    };
    let setup = box_study(1.0, plus_one, "hot", one_less);
    let ctx = Ctx::new(0.0, vec![]);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let (sol, threads) = pool.install(|| solve_checked_threads(&setup, &ctx)).unwrap();
    assert!(sol.report.converged, "{:?}", sol.report);
    assert_eq!(threads, 1);
}

#[test]
fn perpendicular_clamp_and_load_edges_share_by_product() {
    let past = |a: usize, at: f64| {
        move |g: &mut Graph, v: [NodeId; 3]| {
            let c = g.constant(at);
            g.bin(BinOp::Sub, v[a], c)
        }
    };
    let setup = box_study(0.5, past(2, -0.6), "q", past(0, -1.43));
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (classified, said, missed_at, missed) = classify(&st).unwrap();
    let (split, short, _, _, _) = refine(&st, classified, &[], missed.branches).unwrap();
    let cells = settle(&st, split, short, said, &missed.taken, &missed.apart).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let mut holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let mut held = held_cells(&st, &cells, &mut holds).unwrap();
    let mut joined = connect(&st, &cells, &holds, &held, missed_at);
    let (mut sys, mut f, f_held_abs, mesh) = assemble(&st, &cells, &holds, &mut held, &joined.keep, true).unwrap();
    let model = Model { st: &st, cells: &cells, holds: &holds, lent: &held.lent, mesh: &mesh };
    let (mut f_loads, mut f_loads_abs) = (vec![0.0; f.len()], vec![0.0; f.len()]);
    let (l, _) =
        loads(&model, &mut sys, &mut f, &mut f_loads, &f_held_abs, &mut f_loads_abs, &mut surf, &mut joined.incomplete, (joined.dropped_cells, joined.dropped_volume)).unwrap();
    // z < -0.6 is exactly 0.4 / 2.0 = 0.2 of the bar's cross-section.
    assert!((l.held_load[0][0] - 0.2).abs() < 1e-12, "held_load = {}", l.held_load[0][0]);
    let free_sum: f64 = f.iter().sum();
    assert!((free_sum - 0.8).abs() < 1e-12, "free_sum = {free_sum}");
}

#[test]
fn rigid_lift_and_free_support_inner_cancellation_stay_bounded_in_rhs_abs() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
    let (c2, c1) = (g.constant(2.0), g.constant(1.0));
    let (dx, dy, dz) = (g.bin(BinOp::Sub, ax, c2), g.bin(BinOp::Sub, ay, c1), g.bin(BinOp::Sub, az, c1));
    let dxy = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, dxy, dz);
    let shape = Arc::new(Tape::new(&g, root));
    let e_c = g.constant(1000.0);
    let wall = g.bin(BinOp::Add, x, c1); // x < -1
    let c0 = g.constant(0.0);
    let h = 2.0f64.powi(54);
    let c_pos = g.constant(h);
    let c_neg = g.constant(-h);
    // Antisymmetric prescribed x-displacement on y: cancels to 0 in `moved` on the free x-translation mode.
    let cancel_move = g.select(y, c_pos, c_neg);
    let ctx = Ctx::new(0.0, vec![]);

    // 1. Static `|K| * |lift|` catches rigid-body cancellation where `K * lift` cancels across element rows.
    let rigid_setup = Setup {
        physics: Physics::Elastic { nu: 0.3 },
        shape: shape.clone(),
        coef: Arc::new(Tape::new(&g, e_c)),
        coef_const: Some(1000.0),
        nu: None,
        strength: None,
        body: None,
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "wall".into(),
            region: RegionSel::Field(Arc::new(Tape::new(&g, wall))),
            dofs: [true, true, true],
            value: [Held::Number(1e6), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        loads: vec![],
        lo: [-2.0, -1.0, -1.0],
        hi: [2.0, 1.0, 1.0],
        h: 1.0,
        pressure_grid: 1.0,
        tol: 1e-8,
        support_margin: 0.0,
        modes: 0,
        density: None,
        transient: None,
        split_as: None,
        both_ways: false,
    };
    let st = Study::new(&rigid_setup, &ctx).unwrap();
    let (classified, said, missed_at, missed) = classify(&st).unwrap();
    let (split, short, _, _, _) = refine(&st, classified, &[], missed.branches).unwrap();
    let cells = settle(&st, split, short, said, &missed.taken, &missed.apart).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let mut holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let mut held = held_cells(&st, &cells, &mut holds).unwrap();
    let joined = connect(&st, &cells, &holds, &held, missed_at);
    let (sys, _, _, _mesh) = assemble(&st, &cells, &holds, &mut held, &joined.keep, true).unwrap();
    // Rigid x-translation vector of amplitude 1e6 on every node: K_elastic * x cancels on interior free DOFs.
    let mut uniform_x = vec![0.0; sys.ndofs];
    for n in 0..sys.ndofs / 3 {
        uniform_x[n * 3] = 1e6;
    }
    let mut ax = vec![0.0; sys.ndofs];
    let mut ax_abs = vec![0.0; sys.ndofs];
    sys.apply(&uniform_x, &mut ax);
    sys.apply_abs(&uniform_x, &mut ax_abs);
    let free_end_dof = (0..sys.ndofs / 3).find(|&n| ax[n * 3].abs() < 1e-3 && ax_abs[n * 3] > 1e6).map(|n| n * 3);
    assert!(free_end_dof.is_some(), "expected K*x cancellation on free nodes where |K|*|x| stays large");

    // 2. Free-support inner cancellation: `moved` cancels +H and -H to 0, yet `free_supports` records the scale in `f_abs`.
    let free_setup = Setup {
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "slide".into(),
            region: RegionSel::Field(Arc::new(Tape::new(&g, wall))),
            dofs: [true, true, true],
            value: [Held::Field(Arc::new(Tape::new(&g, cancel_move))), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![crate::Motion { at: [0.0; 3], v: [1.0, 0.0, 0.0], omega: [0.0; 3] }],
            rigid: false,
        }],
        ..rigid_setup
    };
    let _ = c0;
    let st2 = Study::new(&free_setup, &ctx).unwrap();
    let (classified2, said2, missed_at2, missed2) = classify(&st2).unwrap();
    let (split2, short2, _, _, _) = refine(&st2, classified2, &[], missed2.branches).unwrap();
    let cells2 = settle(&st2, split2, short2, said2, &missed2.taken, &missed2.apart).unwrap();
    let mut surf2 = Surfaces::new(&st2, &cells2);
    let mut holds2 = hold_fixes(&st2, &cells2, &mut surf2).unwrap();
    let mut held2 = held_cells(&st2, &cells2, &mut holds2).unwrap();
    let joined2 = connect(&st2, &cells2, &holds2, &held2, missed_at2);
    let (mut sys2, mut f2, mut f_abs2, mesh2) = assemble(&st2, &cells2, &holds2, &mut held2, &joined2.keep, true).unwrap();
    let model2 = Model { st: &st2, cells: &cells2, holds: &holds2, lent: &held2.lent, mesh: &mesh2 };
    let freed = free_supports(&model2, &mut sys2, &mut f2, &mut f_abs2).unwrap();
    assert!(!freed.is_empty());
    let f_abs_max = f_abs2.iter().copied().fold(0.0_f64, f64::max);
    assert!(f_abs_max >= h, "free_supports must track uncancelled inner moved scale, got {f_abs_max}");
}

#[test]
fn per_dof_exact_rhs_catches_overlapping_patch_cancellation_and_exact_zeros() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
    let (c5, c1) = (g.constant(5.0), g.constant(1.0));
    let (dx, dy, dz) = (g.bin(BinOp::Sub, ax, c5), g.bin(BinOp::Sub, ay, c1), g.bin(BinOp::Sub, az, c1));
    let dxy = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, dxy, dz);
    let shape = Arc::new(Tape::new(&g, root));
    let one = Arc::new(Tape::new(&g, c1));
    let wall = {
        let c = g.constant(-4.0);
        g.bin(BinOp::Sub, x, c)
    };
    let slab = |g: &mut Graph, lo: f64, hi: f64| {
        let (a, b) = (g.constant(lo), g.constant(hi));
        let l = g.bin(BinOp::Sub, a, x);
        let r = g.bin(BinOp::Sub, x, b);
        g.bin(BinOp::Max, l, r)
    };
    let pair = |g: &mut Graph, a: (f64, f64), b: (f64, f64)| {
        let s1 = slab(g, a.0, a.1);
        let s2 = slab(g, b.0, b.1);
        let u = g.bin(BinOp::Min, s1, s2);
        Arc::new(Tape::new(g, u))
    };
    // Patch 1: x in [0, 1]; patch 2: [-2, -1]; patch 3: [2, 3]; patch 4: [4, 5].
    let p1_2 = pair(&mut g, (-2.0, -1.0), (0.0, 1.0));
    let p1_3 = pair(&mut g, (0.0, 1.0), (2.0, 3.0));
    let p1_4 = pair(&mut g, (0.0, 1.0), (4.0, 5.0));
    let p1_3_4 = {
        let (s1, s3, s4) = (slab(&mut g, 0.0, 1.0), slab(&mut g, 2.0, 3.0), slab(&mut g, 4.0, 5.0));
        let s13 = g.bin(BinOp::Min, s1, s3);
        let u = g.bin(BinOp::Min, s13, s4);
        Arc::new(Tape::new(&g, u))
    };
    let p1_node = slab(&mut g, 0.0, 1.0);
    let p1_only = Arc::new(Tape::new(&g, p1_node));
    let p4_node = slab(&mut g, 4.0, 5.0);
    let p4_only = Arc::new(Tape::new(&g, p4_node));
    let wall_tape = Arc::new(Tape::new(&g, wall));
    let ctx = Ctx::new(0.0, vec![]);

    let make_setup = |loads: Vec<Load>| Setup {
        physics: Physics::Heat,
        shape: shape.clone(),
        coef: one.clone(),
        coef_const: Some(1.0),
        nu: None,
        strength: None,
        body: None,
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "wall".into(),
            region: RegionSel::Field(wall_tape.clone()),
            dofs: [true, false, false],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        loads,
        lo: [-5.0, -1.0, -1.0],
        hi: [5.0, 1.0, 1.0],
        h: 1.0,
        pressure_grid: 1.0,
        tol: 1e-9,
        support_margin: 0.0,
        modes: 0,
        density: None,
        transient: None,
        split_as: None,
        both_ways: false,
    };

    // 1. Equal and opposite loads on one region: an exact zero proves nothing once each total was
    // rounded over its region, so it is flagged with net 0.
    let exact_zero = solve(
        &make_setup(vec![
            Load { name: "pos".into(), region: RegionSel::Field(p1_only.clone()), total: [100.0, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "neg".into(), region: RegionSel::Field(p1_only), total: [-100.0, 0.0, 0.0], total_t: None, pressure: None, torque: None },
        ]),
        &ctx,
    )
    .unwrap();
    assert!(exact_zero.report.rhs_dof_abs > 0.0 && exact_zero.report.rhs_dof_net == 0.0, "({}, {})", exact_zero.report.rhs_dof_abs, exact_zero.report.rhs_dof_net);

    // 1b. 9007199254740994 over 2 patches and -13510798882111492 over 3 sharing patch 1: the true
    // per-patch net is -1/3, but both totals round to +-4503599627370497 per patch and the
    // nodal sums cancel exactly. This must not read as a clean zero.
    let rounded = solve(
        &make_setup(vec![
            Load { name: "two".into(), region: RegionSel::Field(p1_2.clone()), total: [9007199254740994.0, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "three".into(), region: RegionSel::Field(p1_3_4), total: [-13510798882111492.0, 0.0, 0.0], total_t: None, pressure: None, torque: None },
        ]),
        &ctx,
    )
    .unwrap();
    assert!(rounded.report.rhs_dof_abs > 0.0 && rounded.report.rhs_dof_net == 0.0, "({}, {})", rounded.report.rhs_dof_abs, rounded.report.rhs_dof_net);

    // 2. Overlapping +H (patch 1+2), +1 (patch 1+4), -H (patch 1+3) plus +H on patch 4 with H = 2^60:
    // every source support has net peak ~ H (hiding it from rhs_source_abs/net), while rhs_dof sees net == 0!
    let h60 = (1u64 << 60) as f64;
    let swamped = solve(
        &make_setup(vec![
            Load { name: "a".into(), region: RegionSel::Field(p1_2.clone()), total: [h60, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "c".into(), region: RegionSel::Field(p1_4.clone()), total: [1.0, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "b".into(), region: RegionSel::Field(p1_3.clone()), total: [-h60, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "d".into(), region: RegionSel::Field(p4_only.clone()), total: [h60, 0.0, 0.0], total_t: None, pressure: None, torque: None },
        ]),
        &ctx,
    )
    .unwrap();
    assert!(
        swamped.report.rhs_source_abs <= 4.0 * swamped.report.rhs_source_net,
        "extension peaks should blind rhs_source_abs/net, got ({}, {})",
        swamped.report.rhs_source_abs,
        swamped.report.rhs_source_net
    );
    assert!(
        swamped.report.rhs_dof_abs > 0.0 && swamped.report.rhs_dof_net == 0.0,
        "expected exact_net != 0 with binary64 f == 0, got ({}, {})",
        swamped.report.rhs_dof_abs,
        swamped.report.rhs_dof_net
    );

    // 3. Same overlap with H = 1e14: binary64 rounds patch 1 to noisy ~1.0, ratio > 1e12.
    let noisy = solve(
        &make_setup(vec![
            Load { name: "a".into(), region: RegionSel::Field(p1_2), total: [1e14, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "c".into(), region: RegionSel::Field(p1_4), total: [1.0, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "b".into(), region: RegionSel::Field(p1_3), total: [-1e14, 0.0, 0.0], total_t: None, pressure: None, torque: None },
            Load { name: "d".into(), region: RegionSel::Field(p4_only), total: [1e14, 0.0, 0.0], total_t: None, pressure: None, torque: None },
        ]),
        &ctx,
    )
    .unwrap();
    assert!(
        noisy.report.rhs_source_abs <= 4.0 * noisy.report.rhs_source_net,
        "extension peaks should blind rhs_source_abs/net, got ({}, {})",
        noisy.report.rhs_source_abs,
        noisy.report.rhs_source_net
    );
    assert!(
        noisy.report.rhs_dof_abs > 1e12 * noisy.report.rhs_dof_net,
        "expected huge per-DOF cancellation ratio, got ({}, {})",
        noisy.report.rhs_dof_abs,
        noisy.report.rhs_dof_net
    );
}

#[test]
fn lifted_support_tag_follows_the_net_lifted_support_term() {
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
    let (c2, c1) = (g.constant(2.0), g.constant(1.0));
    let (dx, dy, dz) = (g.bin(BinOp::Sub, ax, c2), g.bin(BinOp::Sub, ay, c1), g.bin(BinOp::Sub, az, c1));
    let dxy = g.bin(BinOp::Max, dx, dy);
    let root = g.bin(BinOp::Max, dxy, dz);
    let e = g.constant(1000.0);
    let wall_node = g.bin(BinOp::Add, x, c1); // x < -1
    let near_node = {
        let half = g.constant(0.5);
        g.bin(BinOp::Add, x, half) // x < -0.5
    };
    let (wall, near) = (Arc::new(Tape::new(&g, wall_node)), Arc::new(Tape::new(&g, near_node)));
    let setup = |loads: Vec<Load>| Setup {
        physics: Physics::Elastic { nu: 0.3 },
        shape: Arc::new(Tape::new(&g, root)),
        coef: Arc::new(Tape::new(&g, e)),
        coef_const: Some(1000.0),
        nu: None,
        strength: None,
        body: None,
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "wall".into(),
            region: RegionSel::Field(wall.clone()),
            dofs: [true, true, true],
            value: [Held::Number(1e-3), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        loads,
        lo: [-2.0, -1.0, -1.0],
        hi: [2.0, 1.0, 1.0],
        h: 0.5,
        pressure_grid: 0.5,
        tol: 1e-9,
        support_margin: 0.0,
        modes: 0,
        density: None,
        transient: None,
        split_as: None,
        both_ways: false,
    };
    let ctx = Ctx::new(0.0, vec![]);

    // Unloaded, the moved wall's interior rows carry its penalty term `f_held`, which `K * lift`
    // cancels to rounding: there the supports are no source, though the unlifted RHS tags them.
    let moved = solve(&setup(vec![]), &ctx).unwrap();
    let (f, b, tags, lifted) = (moved.rhs(), moved.rhs_lifted(), moved.rhs_source(), moved.rhs_lifted_source());
    assert!(!b.is_empty() && b.len() == f.len() && lifted.len() == f.len() && tags.len() == f.len());
    let mut dropped = 0;
    for i in 0..f.len() {
        assert!(lifted[i] <= 1, "row {i}: an unloaded lifted RHS has no source but the supports, got tag {}", lifted[i]);
        match (tags[i], lifted[i]) {
            (1, 0) => {
                dropped += 1;
                assert!(b[i].abs() <= 1e-10 * f[i].abs(), "row {i}: untagged lifted term {} is no rounding of {}", b[i], f[i]);
            }
            (_, 1) => assert!(b[i].abs() > 0.5e-12 * f[i].abs() && b[i] != 0.0, "row {i}: tagged lifted term {} is rounding of {}", b[i], f[i]),
            _ => {}
        }
    }
    assert!(dropped > 0, "some held rows must cancel to rounding once lifted");
    assert!(lifted.contains(&1), "the move's coupling onto its neighbours is a source");

    // A load on the wall's rows where its lifted term survives is a genuine overlap of two sources.
    let load = Load { name: "push".into(), region: RegionSel::Field(near), total: [1.0, 0.0, 0.0], total_t: None, pressure: None, torque: None };
    let loaded = solve(&setup(vec![load]), &ctx).unwrap();
    assert!(loaded.rhs_lifted_source().contains(&crate::solution::RHS_SOURCE_MULTI), "load and lifted support overlap on held rows");
}

/// An 8 x 6 x 2 block held along z alone by a pad whose top lies a quarter into its 0.4 mm cells (and on
/// x and y by two small stops), loaded on top: the pad leaves a lip of sliver cut cells.
fn lip_block() -> Setup {
    let mut g = Graph::new();
    let v = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
    // max over axes of |v - centre| - half: a box.
    let block = |g: &mut Graph, centre: [f64; 3], half: [f64; 3]| -> NodeId {
        let d: Vec<NodeId> = (0..3)
            .map(|a| {
                let c = g.constant(centre[a]);
                let off = g.bin(BinOp::Sub, v[a], c);
                let abs = g.un(UnOp::Abs, off);
                let h = g.constant(half[a]);
                g.bin(BinOp::Sub, abs, h)
            })
            .collect();
        let xy = g.bin(BinOp::Max, d[0], d[1]);
        g.bin(BinOp::Max, xy, d[2])
    };
    let part = block(&mut g, [0.0, 0.0, 1.0], [4.0, 3.0, 1.0]);
    let pad = block(&mut g, [0.0, 0.0, 0.1], [3.0, 2.0, 0.4]);
    let locator = block(&mut g, [-2.5, -1.5, 0.2], [1.0, 1.0, 0.5]);
    let stop = block(&mut g, [2.5, 1.5, 0.2], [1.0, 1.0, 0.5]);
    let top = block(&mut g, [0.0, 0.0, 2.0], [1.5, 1.5, 0.5]);
    let e = g.constant(68_900.0);
    let tape = |n: NodeId| Arc::new(Tape::new(&g, n));
    let fix = |name: &str, region: NodeId, dofs: [bool; 3]| Fix {
        boundary: Boundary::Unspecified,
        name: name.into(),
        region: RegionSel::Field(tape(region)),
        dofs,
        value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
        film: None,
        normal: false,
        free: vec![],
        rigid: false,
    };
    Setup {
        physics: Physics::Elastic { nu: 0.33 },
        shape: tape(part),
        coef: tape(e),
        coef_const: Some(68_900.0),
        nu: None,
        strength: None,
        body: None,
        fixes: vec![fix("base", pad, [false, false, true]), fix("locator", locator, [true, true, false]), fix("stop", stop, [true, false, false])],
        loads: vec![Load { name: "top".into(), region: RegionSel::Field(tape(top)), total: [2.0, 1.0, -20.0], total_t: None, pressure: None, torque: None }],
        lo: [-4.0, -3.0, 0.0],
        hi: [4.0, 3.0, 2.0],
        h: 0.4,
        pressure_grid: 0.4,
        tol: 1e-9,
        support_margin: 0.0,
        modes: 0,
        density: None,
        transient: None,
        split_as: None,
        both_ways: false,
    }
}

/// The lip's sliver cells have local motions neither the Chebyshev-Jacobi smoother nor the trilinear
/// coarse grid reaches: without their block solves (multigrid::patch) this took 230 iterations, with them 13.
#[test]
fn a_lip_left_by_a_pad_held_along_one_axis_converges_in_a_few_cycles() {
    let sol = solve_checked(&lip_block(), &Ctx::new(0.0, vec![])).unwrap();
    assert!(sol.report.converged && sol.report.iterations <= 30, "{} iterations, residual {:e}", sol.report.iterations, sol.report.residual);
}

#[test]
fn a_patch_sweep_in_parallel_is_the_serial_one_to_the_bit_and_solves_each_block() {
    let setup = lip_block();
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (classified, said, missed_at, missed) = classify(&st).unwrap();
    let (split, short, _, _, _) = refine(&st, classified, &[], missed.branches).unwrap();
    let cells = settle(&st, split, short, said, &missed.taken, &missed.apart).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let mut holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let mut held = held_cells(&st, &cells, &mut holds).unwrap();
    let joined = connect(&st, &cells, &holds, &held, missed_at);
    let (sys, _, _, mesh) = assemble(&st, &cells, &holds, &mut held, &joined.keep, true).unwrap();
    let mg = Multigrid::build(&sys, &mesh.final_idx).unwrap();
    let patches = mg.fine_patches().expect("the lip's sliver cells");
    let colours = patches.colours();
    // Colours of more than one patch, theirs sharing no node (their rows' couplings: `color`).
    assert!(colours.iter().any(|c| c.len() >= 4), "{:?}", colours.iter().map(|c| c.len()).collect::<Vec<_>>());
    for c in &colours {
        let mut nodes: Vec<u32> = c.iter().flatten().copied().collect();
        let all = nodes.len();
        nodes.sort_unstable();
        nodes.dedup();
        assert_eq!(nodes.len(), all);
    }
    let n = sys.ndofs;
    let wave = |k: f64| -> Vec<f64> { (0..n).map(|i| (i as f64 * k).sin()).collect() };
    let (b, x0) = (wave(0.731), wave(1.37));
    let sweeps = |par_from: usize| {
        let mut x = x0.clone();
        patches.sweep_from(&sys, [&b[..]], &mut [&mut x[..]], true, par_from);
        patches.sweep_from(&sys, [&b[..]], &mut [&mut x[..]], false, par_from);
        x
    };
    let serial = sweeps(usize::MAX);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build().unwrap();
    let parallel = pool.install(|| sweeps(1));
    assert!(serial != x0 && serial.iter().zip(&parallel).all(|(a, b)| a.to_bits() == b.to_bits()));
    // After a forward sweep, the last colour's blocks are solved: their dofs keep no residual.
    let mut x = x0.clone();
    patches.sweep_from(&sys, [&b[..]], &mut [&mut x[..]], true, 1);
    let (mut kx, mut kx0) = (vec![0.0; n], vec![0.0; n]);
    sys.applies_precond([&x[..]], [&mut kx[..]]);
    sys.applies_precond([&x0[..]], [&mut kx0[..]]);
    let scale = kx0.iter().zip(&b).map(|(k, b)| (k - b).abs()).fold(0.0, f64::max);
    for &node in colours.last().unwrap().iter().flatten() {
        for d in 0..3 {
            let i = node as usize * 3 + d;
            assert!((b[i] - kx[i]).abs() <= 1e-9 * scale, "dof {i}: residual {} of {scale}", b[i] - kx[i]);
        }
    }
    // Full V-cycle with patches active stays symmetric positive-definite for PCG.
    let (u, v) = (wave(0.731), wave(1.37));
    let (mut bu, mut bv) = (vec![0.0; n], vec![0.0; n]);
    let mut scratch = mg.scratch::<1>(&sys);
    mg.vcycle_into(&sys, &u, &mut bu, &mut scratch);
    mg.vcycle_into(&sys, &v, &mut bv, &mut scratch);
    let dot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(x, y)| x * y).sum() };
    let (ubv, vbu, ubu, vbv) = (dot(&u, &bv), dot(&v, &bu), dot(&u, &bu), dot(&v, &bv));
    assert!(ubu > 0.0 && vbv > 0.0, "V-cycle not positive: u·Bu={ubu:e}, v·Bv={vbv:e}");
    let denom = ubu.abs().max(vbv.abs()).max(1e-30);
    assert!((ubv - vbu).abs() <= 1e-11 * denom, "V-cycle not symmetric: u·Bv={ubv:e}, v·Bu={vbu:e}");
}

#[test]
fn sparse_lowrank_keeps_untouched_sliver_patches_and_symmetric_vcycle() {
    let setup = lip_block();
    let ctx = Ctx::new(0.0, vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (classified, said, missed_at, missed) = classify(&st).unwrap();
    let (split, short, _, _, _) = refine(&st, classified, &[], missed.branches).unwrap();
    let cells = settle(&st, split, short, said, &missed.taken, &missed.apart).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let mut holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let mut held = held_cells(&st, &cells, &mut holds).unwrap();
    let joined = connect(&st, &cells, &holds, &held, missed_at);
    let (mut sys, _, _, mesh) = assemble(&st, &cells, &holds, &mut held, &joined.keep, true).unwrap();
    let n = sys.ndofs;
    // Add a sparse positive low-rank term touching only the first 2 nodes (leaving almost all sliver cells untouched).
    let mut g = vec![0.0; n];
    for i in 0..6.min(n) {
        g[i] = 1.0 + 0.1 * i as f64;
    }
    sys.lowrank.push(1e3, g);
    let mg = Multigrid::build(&sys, &mesh.final_idx).unwrap();
    let patches = mg.fine_patches().expect("untouched sliver cells still get patches");
    for c in patches.colours() {
        for nodes in c {
            assert!(nodes.iter().all(|&nd| nd >= 2), "patch touched a low-rank node: {nodes:?}");
        }
    }
    let wave = |k: f64| -> Vec<f64> { (0..n).map(|i| (i as f64 * k).sin()).collect() };
    let (u, v) = (wave(0.731), wave(1.37));
    let (mut bu, mut bv) = (vec![0.0; n], vec![0.0; n]);
    let mut scratch = mg.scratch::<1>(&sys);
    mg.vcycle_into(&sys, &u, &mut bu, &mut scratch);
    mg.vcycle_into(&sys, &v, &mut bv, &mut scratch);
    let dot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(x, y)| x * y).sum() };
    let (ubv, vbu, ubu, vbv) = (dot(&u, &bv), dot(&v, &bu), dot(&u, &bu), dot(&v, &bv));
    assert!(ubu > 0.0 && vbv > 0.0, "V-cycle not positive: u·Bu={ubu:e}, v·Bv={vbv:e}");
    let denom = ubu.abs().max(vbv.abs()).max(1e-30);
    assert!((ubv - vbu).abs() <= 1e-11 * denom, "V-cycle not symmetric: u·Bv={ubv:e}, v·Bu={vbu:e}");
}

#[test]
fn warm_started_multigrid_solve_matches_cold_solve_in_fewer_iterations() {
    let make = |h: f64| {
        box_study(
            h,
            |g, [x, _, _]| {
                let c = g.constant(-1.9);
                g.bin(BinOp::Sub, x, c)
            },
            "end",
            |g, [x, _, _]| {
                let c = g.constant(1.9);
                g.bin(BinOp::Sub, c, x)
            },
        )
    };
    let ctx = Ctx::new(0.0, vec![]);
    let fine = solve_checked(&make(0.2), &ctx).unwrap();
    let cold = solve_checked(&make(0.25), &ctx).unwrap();
    let (warm, _) = solve_from_with_hints((&make(0.25)).into(), &ctx, None, None, None, Some(&fine)).unwrap();
    assert!(warm.report.converged && cold.report.converged);
    assert!(warm.report.iterations < cold.report.iterations, "warm={} cold={}", warm.report.iterations, cold.report.iterations);
    let max_diff = warm.u.iter().zip(&cold.u).map(|(a, b)| (a - b).abs()).fold(0.0_f64, f64::max);
    let scale = cold.u.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
    assert!(max_diff <= 1e-8 * scale, "warm vs cold diff = {:e}", max_diff / scale);
}

#[test]
fn uniform_timed_holds_matches_full_reassembly_path() {
    let make = |spatial_dummy: bool| {
        let mut g = Graph::new();
        let (x, y, z, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z), g.var(Var::T));
        let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
        let (c2, c1) = (g.constant(2.0), g.constant(1.0));
        let (dx, dy, dz) = (g.bin(BinOp::Sub, ax, c2), g.bin(BinOp::Sub, ay, c1), g.bin(BinOp::Sub, az, c1));
        let dxy = g.bin(BinOp::Max, dx, dy);
        let root = g.bin(BinOp::Max, dxy, dz);
        let shape = Arc::new(Tape::new(&g, root));
        let cond = Arc::new(Tape::new(&g, c1));
        let rho_c = g.constant(2700.0);
        let density = Arc::new(Tape::new(&g, rho_c));
        let c_neg = g.constant(-1.9);
        let fix_node = g.bin(BinOp::Sub, x, c_neg);
        let fix_reg = Arc::new(Tape::new(&g, fix_node));
        let c10 = g.constant(10.0);
        let mut val_node = g.bin(BinOp::Mul, t, c10);
        if spatial_dummy {
            let eps = g.constant(1e-15);
            let dummy = g.bin(BinOp::Mul, x, eps);
            val_node = g.bin(BinOp::Add, val_node, dummy);
        }
        let val_tape = Arc::new(Tape::new(&g, val_node));
        let mut s = Setup::heat(shape, cond, Some(1.0), [-2.0, -1.0, -1.0], [2.0, 1.0, 1.0], 1.0);
        s.density = Some(density);
        s.transient = Some(crate::Transient { duration: 4.0, steps: 8, initial: 0.0, capacity: 900.0 });
        s.fixes.push(Fix {
            boundary: Boundary::Unspecified,
            name: "end".into(),
            region: RegionSel::Field(fix_reg),
            dofs: [true, false, false],
            value: [Held::Field(val_tape), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        });
        s
    };
    let ctx = Ctx::new(0.0, vec![]);
    let fast = solve_checked(&make(false), &ctx).unwrap();
    let slow = solve_checked(&make(true), &ctx).unwrap();
    assert!(fast.report.converged && slow.report.converged);
    let max_diff = fast.u.iter().zip(&slow.u).map(|(a, b)| (a - b).abs()).fold(0.0_f64, f64::max);
    let scale = slow.u.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
    assert!(max_diff <= 1e-5 * scale, "uniform vs slow timed holds diff = {:e}", max_diff / scale);
}

#[test]
fn warm_key_for_ignores_resolution_dependent_clip_padding() {
    let mut g = Graph::new();
    let v = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
    let mk_box = |g: &mut Graph, lo: [f64; 3], hi: [f64; 3]| {
        let mut acc = None;
        for a in 0..3 {
            let l = g.constant(lo[a]);
            let h = g.constant(hi[a]);
            let under = g.bin(BinOp::Sub, l, v[a]);
            let over = g.bin(BinOp::Sub, v[a], h);
            let slab = g.bin(BinOp::Max, under, over);
            acc = Some(match acc {
                Some(prev) => g.bin(BinOp::Max, prev, slab),
                None => slab,
            });
        }
        acc.unwrap()
    };
    let raw_box = mk_box(&mut g, [-2.0, -1.0, -1.0], [2.0, 1.0, 1.0]);
    let raw_shape = Arc::new(Tape::new(&g, raw_box));
    let c_one = g.constant(1.0);
    let one = Arc::new(Tape::new(&g, c_one));
    let fix_node = {
        let c1 = g.constant(1.0);
        g.bin(BinOp::Add, v[0], c1)
    };
    let fix_reg = Arc::new(Tape::new(&g, fix_node));
    let mut make = |h: f64| {
        let clip = mk_box(&mut g, [-2.0 - 2.0 * h, -1.0 - 2.0 * h, -1.0 - 2.0 * h], [2.0 + 2.0 * h, 1.0 + 2.0 * h, 1.0 + 2.0 * h]);
        let clipped = g.bin(BinOp::Max, raw_box, clip);
        let shape = Arc::new(Tape::new(&g, clipped));
        let mut s = Setup::heat(shape, one.clone(), Some(1.0), [-2.0, -1.0, -1.0], [2.0, 1.0, 1.0], h);
        s.fixes.push(Fix {
            boundary: Boundary::Unspecified,
            name: "end".into(),
            region: RegionSel::Field(fix_reg.clone()),
            dofs: [true, false, false],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        });
        s
    };
    let ctx = Ctx::new(0.0, vec![]);
    let s1 = make(0.5);
    let s2 = make(1.0);
    // Without the unclipped shape override, different 2*h clip boxes produce different keys.
    assert_ne!(SetupRef::from(&s1).warm_key(&ctx), SetupRef::from(&s2).warm_key(&ctx));
    // With `warm_key_for(&ctx, Some(&raw_shape))`, both resolutions share the exact same warm key.
    assert_eq!(SetupRef::from(&s1).warm_key_for(&ctx, Some(&raw_shape)), SetupRef::from(&s2).warm_key_for(&ctx, Some(&raw_shape)));
}

#[test]
fn field_holds_block_prescreening_matches_exact_bar_solution() {
    // 4 x 2 x 2 box at h = 0.25 -> 16 x 8 x 8 = 1024 cells (>= 512 threshold for 8x8x8 block prescreening).
    // Fix x <= -1.0 is strictly inside blocks at x < -1, crossing at x = -1, and outside at x > -1.
    let fix_fn = |g: &mut Graph, [x, ..]: [NodeId; 3]| {
        let c1 = g.constant(1.0);
        g.bin(BinOp::Add, x, c1)
    };
    let load_fn = |g: &mut Graph, [x, ..]: [NodeId; 3]| {
        let c1 = g.constant(1.0);
        g.bin(BinOp::Sub, c1, x)
    };
    let ctx = Ctx::new(0.0, vec![]);
    let fine = solve_checked(&box_study(0.25, fix_fn, "hot", load_fn), &ctx).unwrap();
    let coarse = solve_checked(&box_study(0.5, fix_fn, "hot", load_fn), &ctx).unwrap();
    assert!(fine.report.converged && coarse.report.converged);
    // Total heat reaction on the fixed end must conserve the unit load to machine precision.
    let rx_fine = fine.report.reactions[0].1[0];
    let rx_coarse = coarse.report.reactions[0].1[0];
    assert!((rx_fine + 1.0).abs() < 1e-6, "fine reaction = {rx_fine}");
    assert!((rx_fine - rx_coarse).abs() < 1e-4, "fine={rx_fine} vs coarse={rx_coarse}");
}
