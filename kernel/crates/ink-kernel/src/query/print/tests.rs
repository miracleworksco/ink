use super::super::empty::BOXES;
use super::*;
use ink_core::graph::{BinOp, Graph, UnOp, Var};

fn box_node(g: &mut Graph, cx: f64, cy: f64, cz: f64, sx: f64, sy: f64, sz: f64) -> u32 {
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let axis = |g: &mut Graph, v: u32, c: f64, h: f64| {
        let c = g.constant(c);
        let h = g.constant(h);
        let d = g.sub(v, c);
        let a = g.un(UnOp::Abs, d);
        g.sub(a, h)
    };
    let dx = axis(g, x, cx, 0.5 * sx);
    let dy = axis(g, y, cy, 0.5 * sy);
    let dz = axis(g, z, cz, 0.5 * sz);
    let m = g.max(dx, dy);
    g.max(m, dz)
}

fn const_tape(v: f64) -> Arc<Tape> {
    let mut g = Graph::new();
    let n = g.constant(v);
    Arc::new(Tape::new(&g, n))
}

/// A part on a bed at 0, at slope 1 with a lookdown of `height`.
fn on_bed(g: &Graph, part: u32, height: f64, bridge: Option<BridgeQuery>) -> PrintSpec {
    PrintSpec { shape: Arc::new(Tape::new(g, part)), region: None, exclude: None, bed: const_tape(0.0), slope: const_tape(1.0), height: const_tape(height), bridge }
}

#[test]
fn flush_and_sub_ulp_gap_bridge_holds_while_physical_gap_fails() {
    let ctx = Ctx::new(0.0, vec![]);
    let make = |roof_cz: f64| {
        let mut g = Graph::new();
        let w1 = box_node(&mut g, -5.0, 0.0, 2.5, 2.0, 12.0, 5.0);
        let w2 = box_node(&mut g, 5.0, 0.0, 2.5, 2.0, 12.0, 5.0);
        let roof = box_node(&mut g, 0.0, 0.0, roof_cz, 12.0, 12.0, 0.8);
        let w = g.min(w1, w2);
        let part = g.min(w, roof);
        on_bed(&g, part, 1.0, Some(BridgeQuery { dirs: vec![[const_tape(1.0), const_tape(0.0)]], span: const_tape(10.0), step: const_tape(0.8), fail_on_unbridged: true }))
    };
    let p_flush = prove_print(&make(5.4), &ctx, [-7.0, -7.0, -1.0], [7.0, 7.0, 7.0], None, 0.05, 32768);
    assert_eq!(p_flush.verdict, Verdict::Proven);
    let p_nano = prove_print(&make(5.4), &ctx, [-7.0, -7.0, -1.0], [7.0, 7.0, 7.0], None, 1e-5, 32768);
    assert_eq!(p_nano.verdict, Verdict::Proven);

    let p_gap = prove_print(&make(5.55), &ctx, [-7.0, -7.0, -1.0], [7.0, 7.0, 7.0], None, 0.05, 32768);
    assert!(matches!(p_gap.verdict, Verdict::Disproven { .. }), "{p_gap:?}");
}

#[test]
fn tolerance_never_lies_across_gap_threshold() {
    let ctx = Ctx::new(0.0, vec![]);
    let run = |gap: f64, tol: f64| {
        let mut g = Graph::new();
        let lo = box_node(&mut g, 0.0, 0.0, 1.0, 10.0, 10.0, 2.0);
        let hi = box_node(&mut g, 0.0, 0.0, 2.5 + gap, 10.0, 10.0, 1.0);
        let part = g.min(lo, hi);
        let spec = on_bed(&g, part, 1.0, None);
        prove_print(&spec, &ctx, [-6.0, -6.0, -1.0], [6.0, 6.0, 5.0], None, tol, BOXES).verdict
    };
    assert!(matches!(run(0.02, 0.05), Verdict::Proven));
    assert!(matches!(run(0.15, 0.05), Verdict::Disproven { .. }));
    assert!(matches!(run(0.002, 0.0005), Verdict::Disproven { .. }));
    assert!(matches!(run(1e-12, 0.0005), Verdict::Proven));
}

#[test]
fn cone_at_45_holds_and_46_fails_at_tight_tolerance() {
    let ctx = Ctx::new(0.0, vec![]);
    let run = |k: f64, tol: f64| {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let (x2, y2) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y));
        let s = g.add(x2, y2);
        let r = g.un(UnOp::Sqrt, s);
        let four = g.constant(4.0);
        let kc = g.constant(k);
        let kz = g.bin(BinOp::Mul, kc, z);
        let rad = g.add(four, kz);
        let cone = g.sub(r, rad);
        let z0 = g.neg(z);
        let six = g.constant(6.0);
        let z6 = g.sub(z, six);
        let slab = g.max(z0, z6);
        let part = g.max(cone, slab);
        let spec = on_bed(&g, part, 1.0, None);
        prove_print(&spec, &ctx, [-12.0, -12.0, -1.0], [12.0, 12.0, 7.0], None, tol, BOXES).verdict
    };
    assert_eq!(run(1.0, 0.05), Verdict::Proven);
    let k46 = 46f64.to_radians().tan();
    assert!(matches!(run(k46, 0.01), Verdict::Disproven { .. }));
}

#[test]
fn rotated_flush_bridge_holds_and_round_hole_fails_along_axis() {
    let ctx = Ctx::new(0.0, vec![]);
    let ang = 30f64.to_radians();
    let (ca, sa) = (ang.cos(), ang.sin());
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let (c_n, s_n) = (g.constant(ca), g.constant(sa));
    let xca = g.bin(BinOp::Mul, x, c_n);
    let ysa = g.bin(BinOp::Mul, y, s_n);
    let u = g.add(xca, ysa);
    let xsa = g.bin(BinOp::Mul, x, s_n);
    let yca = g.bin(BinOp::Mul, y, c_n);
    let v = g.sub(yca, xsa);
    let rot_box = |g: &mut Graph, cu: f64, cv: f64, cz: f64, su: f64, sv: f64, sz: f64| {
        let axis = |g: &mut Graph, var: u32, center: f64, half: f64| {
            let c = g.constant(center);
            let h = g.constant(half);
            let d = g.sub(var, c);
            let a = g.un(UnOp::Abs, d);
            g.sub(a, h)
        };
        let du = axis(g, u, cu, 0.5 * su);
        let dv = axis(g, v, cv, 0.5 * sv);
        let dz = axis(g, z, cz, 0.5 * sz);
        let m = g.max(du, dv);
        g.max(m, dz)
    };
    let w1 = rot_box(&mut g, -5.0, 0.0, 2.5, 2.0, 12.0, 5.0);
    let w2 = rot_box(&mut g, 5.0, 0.0, 2.5, 2.0, 12.0, 5.0);
    let roof = rot_box(&mut g, 0.0, 0.0, 5.4, 12.0, 12.0, 0.8);
    let w = g.min(w1, w2);
    let part = g.min(w, roof);
    let spec = on_bed(&g, part, 1.0, Some(BridgeQuery { dirs: vec![[const_tape(ca), const_tape(sa)]], span: const_tape(10.0), step: const_tape(0.8), fail_on_unbridged: true }));
    let r_rot = prove_print(&spec, &ctx, [-10.0, -10.0, -1.0], [10.0, 10.0, 7.0], None, 0.05, 32768);
    assert_eq!(r_rot.verdict, Verdict::Proven);

    let mut g2 = Graph::new();
    let blk = box_node(&mut g2, 0.0, 0.0, 5.0, 14.0, 10.0, 10.0);
    let (x2, z2) = (g2.var(Var::X), g2.var(Var::Z));
    let five = g2.constant(5.0);
    let dz = g2.sub(z2, five);
    let xx = g2.un(UnOp::Square, x2);
    let zz = g2.un(UnOp::Square, dz);
    let s2 = g2.add(xx, zz);
    let rad = g2.un(UnOp::Sqrt, s2);
    let r_hole = g2.constant(1.5);
    let cyl = g2.sub(rad, r_hole);
    let neg_cyl = g2.neg(cyl);
    let part2 = g2.max(blk, neg_cyl);
    let spec2 = PrintSpec {
        shape: Arc::new(Tape::new(&g2, part2)),
        region: None,
        exclude: None,
        bed: const_tape(0.0),
        slope: const_tape(1.0),
        height: const_tape(1.0),
        bridge: Some(BridgeQuery {
            dirs: vec![[const_tape(1.0), const_tape(0.0)], [const_tape(0.0), const_tape(1.0)]],
            span: const_tape(10.0),
            step: const_tape(0.8),
            fail_on_unbridged: false,
        }),
    };
    let r_hole_res = prove_print(&spec2, &ctx, [-8.0, -6.0, -1.0], [8.0, 6.0, 11.0], None, 0.05, BOXES);
    assert!(matches!(r_hole_res.verdict, Verdict::Unknown { .. }));
    let mut spec2_fail = spec2;
    spec2_fail.bridge.as_mut().unwrap().fail_on_unbridged = true;
    let r_hole_fail = prove_print(&spec2_fail, &ctx, [-8.0, -6.0, -1.0], [8.0, 6.0, 11.0], None, 0.05, BOXES);
    assert!(matches!(r_hole_fail.verdict, Verdict::Disproven { .. }));
}

#[test]
fn clamped_endpoint_overhang_never_falsely_holds() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let one = g.constant(1.0);
    let two = g.constant(2.0);
    let two_z = g.bin(BinOp::Mul, two, z);
    let one_mx = g.sub(one, x);
    let ramp = g.sub(one_mx, two_z);
    let blk = box_node(&mut g, 0.0, 0.0, 1.0, 4.0, 4.0, 2.0);
    let part = g.max(blk, ramp);
    let spec = on_bed(&g, part, 1.5, None);
    let proof = prove_print(&spec, &ctx, [-3.0, -3.0, -1.0], [3.0, 3.0, 3.0], None, 1.0 / 16.0, BOXES);
    assert!(matches!(proof.verdict, Verdict::Disproven { .. }), "{proof:?}");

    let mut g2 = Graph::new();
    let (x2, z2) = (g2.var(Var::X), g2.var(Var::Z));
    let ax = g2.un(UnOp::Abs, x2);
    let k = g2.constant(0.18);
    let kax = g2.bin(BinOp::Mul, k, ax);
    let apex = g2.constant(1.2);
    let roof_z = g2.sub(apex, kax);
    let under = g2.sub(roof_z, z2);
    let top = g2.sub(z2, apex);
    let tent_z = g2.max(under, top);
    let outer = box_node(&mut g2, 0.0, 0.0, 0.75, 10.0, 4.0, 1.5);
    let tent = g2.max(outer, tent_z);
    let spec2 = on_bed(&g2, tent, 1.0, None);
    let p2 = prove_print(&spec2, &ctx, [-6.0, -3.0, -1.0], [6.0, 3.0, 3.0], None, 0.05, BOXES);
    assert!(matches!(p2.verdict, Verdict::Disproven { .. }), "{p2:?}");

    let mut g3 = Graph::new();
    let (x3, z3) = (g3.var(Var::X), g3.var(Var::Z));
    let half = g3.constant(0.5);
    let roof_cut = g3.sub(z3, half);
    let off = g3.constant(0.5 + 0.5 * 0.18);
    let xpz = g3.add(x3, z3);
    let zmx = g3.sub(z3, x3);
    let side_r = g3.sub(xpz, off);
    let side_l = g3.sub(zmx, off);
    let tent_sides = g3.max(side_r, side_l);
    let tent_cav = g3.max(roof_cut, tent_sides);
    let neg_tent_cav = g3.neg(tent_cav);
    let stock = box_node(&mut g3, 0.0, 0.0, 1.5, 10.0, 10.0, 3.0);
    let part3 = g3.max(stock, neg_tent_cav);
    let spec3 = on_bed(&g3, part3, 1.0, None);
    let p3 = prove_print(&spec3, &ctx, [-6.0, -6.0, -1.0], [6.0, 6.0, 4.0], None, 0.05, BOXES);
    assert!(!matches!(p3.verdict, Verdict::Proven), "tent-018 cavity must never hold: {p3:?}");
}

#[test]
fn stopped_includes_timed_out_witness_hunt() {
    let mk = |ended, hunt| PrintProof { verdict: Verdict::Unknown { cells: 1, volume: 1.0, ended, cell: None, attained: None, hunt }, tol: 0.05, res: 0.05, exact: false };
    assert!(mk(Ended::Stopped, None).stopped());
    assert!(mk(Ended::Finest, Some(search::Hunt { cells: 10, stopped: search::HuntEnd::Time })).stopped());
    assert!(!mk(Ended::Finest, Some(search::Hunt { cells: 10, stopped: search::HuntEnd::Cap })).stopped());
    assert!(!mk(Ended::Limit, None).stopped());
}

#[test]
fn spatially_varying_height_refines_before_rejecting() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let blk = box_node(&mut g, 0.0, 0.0, 1.0, 10.0, 10.0, 2.0);
    let one = g.constant(1.0);
    let z = g.var(Var::Z);
    let h_expr = g.add(one, z);
    let spec = PrintSpec {
        shape: Arc::new(Tape::new(&g, blk)),
        region: None,
        exclude: None,
        bed: const_tape(0.0),
        slope: const_tape(1.0),
        height: Arc::new(Tape::new(&g, h_expr)),
        bridge: None,
    };
    let proof = prove_print(&spec, &ctx, [-500.0; 3], [500.0; 3], None, 0.05, BOXES);
    assert_eq!(proof.verdict, Verdict::Proven, "{proof:?}");
}

#[test]
fn unit_dir_bounds_handles_extreme_scales() {
    for s in [1e200, 1e-200, 1e300, 1e-300, 1e-315] {
        let (dir, err) = unit_dir_bounds(I::point(s), I::point(s)).expect("extreme diagonal normalizes");
        assert!((dir[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12, "{s}: {dir:?}");
        assert!((dir[1] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12, "{s}: {dir:?}");
        assert!(err < 1e-12, "{s}: err={err}");
    }
    assert!(unit_dir_bounds(I::new(-1.0, 1.0), I::new(-1.0, 1.0)).is_none());
}

#[test]
fn metre_scale_bridge_holds() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let outer = box_node(&mut g, 0.0, 0.0, 150.0, 1000.0, 400.0, 300.0);
    let hole = box_node(&mut g, 0.0, 0.0, 100.0, 600.0, 500.0, 200.0);
    let nhole = g.neg(hole);
    let part = g.max(outer, nhole);
    let spec =
        on_bed(&g, part, 50.0, Some(BridgeQuery { dirs: vec![[const_tape(1e200), const_tape(0.0)]], span: const_tape(600.0), step: const_tape(200.0), fail_on_unbridged: true }));
    let proof = prove_print(&spec, &ctx, [-600.0, -300.0, -10.0], [600.0, 300.0, 350.0], None, 0.5, BOXES);
    assert_eq!(proof.verdict, Verdict::Proven, "{proof:?}");
}

#[test]
fn on_bed_block_holds_outright_while_gapped_uses_tolerance() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let blk = box_node(&mut g, 0.0, 0.0, 1.0, 12.0, 12.0, 2.0);
    let spec = on_bed(&g, blk, 1.0, None);
    let p_exact = prove_print(&spec, &ctx, [-8.0, -8.0, -1.0], [8.0, 8.0, 4.0], None, 0.05, BOXES);
    assert_eq!(p_exact.verdict, Verdict::Proven);
    assert!(p_exact.exact, "plain block resting cleanly on bed must hold outright: {p_exact:?}");

    let mut g2 = Graph::new();
    let lifted = box_node(&mut g2, 0.0, 0.0, 1.02, 12.0, 12.0, 2.0);
    let spec2 = on_bed(&g2, lifted, 1.0, None);
    let p_tol = prove_print(&spec2, &ctx, [-8.0, -8.0, -1.0], [8.0, 8.0, 4.0], None, 0.05, BOXES);
    assert_eq!(p_tol.verdict, Verdict::Proven);
    assert!(!p_tol.exact, "block lifted 0.02 mm off bed must hold to accuracy, not outright: {p_tol:?}");
}

#[test]
fn clamp_vec_norm_uses_outward_rounded_bound() {
    use super::shifts::clamp_vec_norm;
    let eps = 2.0f64.powi(-27);
    let v = clamp_vec_norm([1.0, eps, 0.0], 1.0).expect("clamps near-boundary direction");
    assert!(v[0] < 1.0, "true norm sqrt(1 + 2^-54) > 1 must be shrunk strictly inside unit ball: {v:?}");
    let s2 = ink_core::interval::add_o(ink_core::interval::mul_o(I::point(v[0]), I::point(v[0])), ink_core::interval::mul_o(I::point(v[1]), I::point(v[1])));
    assert!(s2.hi <= 1.0, "outward-rounded squared norm must not exceed 1: {s2:?}");
    let v_tiny = clamp_vec_norm([1.0, 1e-200, 0.0], 1.0).expect("clamps tiny transverse component");
    assert!(v_tiny[0] < 1.0, "tiny nonzero transverse component still makes true norm > 1: {v_tiny:?}");
    let v_huge = clamp_vec_norm([1e300, 1e300, 0.0], 1.0).expect("clamps huge vector without overflow");
    assert!(v_huge[0].hypot(v_huge[1]) <= 1.0);
}

#[test]
fn oppose_given_handles_huge_u_without_midpoint_overflow() {
    use super::implies::{MapP, oppose_given};
    let ctx = Ctx::new(0.0, vec![]);
    let l = 2.0f64.powi(1023);
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let c_thresh = g.constant(1.75 * l);
    let thresh = g.add(z, c_thresh);
    let neg2 = g.constant(-2.0);
    let c_phi = g.constant((19.0 / 16.0) * l);
    let phi_hi = g.add(z, c_phi);
    let phi = g.select(thresh, neg2, phi_hi);
    let nz = g.neg(z);
    let c_psi = g.constant((75.0 / 64.0) * l);
    let psi_hi = g.sub(nz, c_psi);
    let psi = g.select(thresh, neg2, psi_hi);
    let f_b = g.constant(-1.0);
    let t_f = Tape::new(&g, f_b);
    let t_phi = Tape::new(&g, phi);
    let t_psi = Tape::new(&g, psi);
    let b = [I::point(0.0), I::point(0.0), I::point(0.0)];
    let map = MapP::sweep([0.0, 0.0, -1.0], 0.75 * l, 1.5 * l);
    assert!(!oppose_given(&t_f, &t_phi, &t_psi, &ctx, b, map, [0.0; 3], [0.0; 3]), "gap on (-19L/16, -75L/64) must never be accepted via midpoint overflow");
}
