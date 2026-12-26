use super::survey::{BISECTIONS, Bent, MOST, Survey, creased_about, midpoint};
use super::*;
use ink_core::graph;

fn l_bracket_solve(shape: Arc<Tape>, arm_len: f64, h: f64, judge: f64) -> Solution {
    use crate::{Boundary, Fix, Held, Load, Physics, RegionSel, Setup, solve};
    use ink_core::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let (c15, c_tip) = (g.constant(15.0), g.constant(arm_len - 3.0));
    let fix_reg = g.bin(BinOp::Sub, c15, z);
    let load_reg = g.bin(BinOp::Sub, c_tip, x);
    let e_c = g.constant(200_000.0);
    let setup = Setup {
        physics: Physics::Elastic { nu: 0.3 },
        shape: shape.clone(),
        coef: Arc::new(Tape::new(&g, e_c)),
        coef_const: Some(200_000.0),
        nu: None,
        strength: None,
        body: None,
        fixes: vec![Fix {
            boundary: Boundary::Support,
            name: "top".into(),
            region: RegionSel::Field(Arc::new(Tape::new(&g, fix_reg))),
            dofs: [true, true, true],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        loads: vec![Load {
            name: "tip".into(),
            region: RegionSel::Field(Arc::new(Tape::new(&g, load_reg))),
            total: [0.0, 0.0, -50.0],
            total_t: None,
            pressure: None,
            torque: None,
        }],
        lo: [0.0, -4.0, -4.0],
        hi: [arm_len, 4.0, 18.0],
        h,
        pressure_grid: judge,
        tol: 1e-8,
        support_margin: crate::SUPPORT_MARGIN_MM,
        modes: 0,
        density: None,
        transient: None,
        split_as: (h > judge).then_some(judge),
        both_ways: false,
    };
    let ctx = Ctx::new(0.0, Vec::new());
    let mut sol = solve(&setup, &ctx).expect("l-bracket solves");
    let margin = crate::crease_margin(crate::SUPPORT_MARGIN_MM, judge);
    sol.attach(Arc::new(Corners::new(shape, ctx, None, judge, margin)));
    sol
}

fn l_bracket(g: &mut graph::Graph, arm_len: f64) -> graph::NodeId {
    use ink_core::graph::{BinOp, Graph, UnOp, Var};
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let box_at = |g: &mut Graph, cx: f64, cy: f64, cz: f64, hx: f64, hy: f64, hz: f64| {
        let (cx, cy, cz) = (g.constant(cx), g.constant(cy), g.constant(cz));
        let (hx, hy, hz) = (g.constant(hx), g.constant(hy), g.constant(hz));
        let ox = g.bin(BinOp::Sub, x, cx);
        let oy = g.bin(BinOp::Sub, y, cy);
        let oz = g.bin(BinOp::Sub, z, cz);
        let ax = g.un(UnOp::Abs, ox);
        let ay = g.un(UnOp::Abs, oy);
        let az = g.un(UnOp::Abs, oz);
        let dx = g.bin(BinOp::Sub, ax, hx);
        let dy = g.bin(BinOp::Sub, ay, hy);
        let dz = g.bin(BinOp::Sub, az, hz);
        let dxy = g.bin(BinOp::Max, dx, dy);
        g.bin(BinOp::Max, dxy, dz)
    };
    let arm = box_at(g, 0.5 * arm_len, 0.0, 0.0, 0.5 * arm_len, 4.0, 4.0);
    let upright = box_at(g, 4.0, 0.0, 7.0, 4.0, 4.0, 11.0);
    g.bin(BinOp::Min, arm, upright)
}

fn l_bracket_shape(arm_len: f64) -> Arc<Tape> {
    let mut g = graph::Graph::new();
    let root = l_bracket(&mut g, arm_len);
    Arc::new(Tape::new(&g, root))
}

fn round_joint_shape(k: f64) -> Arc<Tape> {
    use ink_core::graph::{BinOp, Graph, UnOp, Var};
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let r = g.constant(3.5);
    let y2 = g.bin(BinOp::Mul, y, y);
    let z2 = g.bin(BinOp::Mul, z, z);
    let yz2 = g.bin(BinOp::Add, y2, z2);
    let ryz = g.un(UnOp::Sqrt, yz2);
    let cyl_x_r = g.bin(BinOp::Sub, ryz, r);
    let c10 = g.constant(10.0);
    let ox = g.bin(BinOp::Sub, x, c10);
    let ax = g.un(UnOp::Abs, ox);
    let cyl_x_l = g.bin(BinOp::Sub, ax, c10);
    let cyl_x = g.bin(BinOp::Max, cyl_x_r, cyl_x_l);
    let c8 = g.constant(8.0);
    let dx = g.bin(BinOp::Sub, x, c8);
    let dx2 = g.bin(BinOp::Mul, dx, dx);
    let dxy2 = g.bin(BinOp::Add, dx2, y2);
    let rxy = g.un(UnOp::Sqrt, dxy2);
    let cyl_z_r = g.bin(BinOp::Sub, rxy, r);
    let c9 = g.constant(9.0);
    let oz = g.bin(BinOp::Sub, z, c9);
    let az = g.un(UnOp::Abs, oz);
    let cyl_z_l = g.bin(BinOp::Sub, az, c9);
    let cyl_z = g.bin(BinOp::Max, cyl_z_r, cyl_z_l);
    // Polynomial smooth min: min(a, b) - max(k - |a - b|, 0)^2 / 4k.
    let kc = g.constant(k);
    let zero = g.constant(0.0);
    let inv4k = g.constant(1.0 / (4.0 * k));
    let delta = g.bin(BinOp::Sub, cyl_x, cyl_z);
    let diff = g.un(UnOp::Abs, delta);
    let rem = g.bin(BinOp::Sub, kc, diff);
    let h = g.bin(BinOp::Max, rem, zero);
    let h2 = g.bin(BinOp::Mul, h, h);
    let blend = g.bin(BinOp::Mul, h2, inv4k);
    let joined = g.bin(BinOp::Min, cyl_x, cyl_z);
    let root = g.bin(BinOp::Sub, joined, blend);
    Arc::new(Tape::new(&g, root))
}

#[test]
fn cross_grid_sharing_skips_redundant_surveys_and_agrees_on_sharp_and_round_corners() {
    let judge = 1.0;
    let margin = crate::crease_margin(crate::SUPPORT_MARGIN_MM, judge);
    let cases = [("sharp", l_bracket_shape(20.0), 20.0, true), ("near-miss round", round_joint_shape(1.5), 20.0, false)];
    for (label, shape, arm_len, expect_corner) in cases {
        let s1 = l_bracket_solve(shape.clone(), arm_len, 1.0, judge);
        let s2 = l_bracket_solve(shape.clone(), arm_len, 2.0, judge);
        let s4 = l_bracket_solve(shape.clone(), arm_len, 4.0, judge);

        let mut u1 = s1.clone();
        let mut u2 = s2.clone();
        let mut u4 = s4.clone();
        for u in [&mut u1, &mut u2, &mut u4] {
            u.attach(Arc::new(Corners::new_unshared(shape.clone(), Ctx::new(0.0, Vec::new()), None, judge, margin)));
        }

        let (c1, p1) = (s1.loaded_corner(), s1.max_cell_scalar().expect("s1 stress"));
        let (c2, p2) = (s2.loaded_corner(), s2.max_cell_scalar().expect("s2 stress"));
        let (c4, p4) = (s4.loaded_corner(), s4.max_cell_scalar().expect("s4 stress"));

        assert_eq!(c1.is_some(), expect_corner, "{label} h=1 corner: {c1:?}");
        assert_eq!(c2.is_some(), expect_corner, "{label} h=2 corner: {c2:?}");
        assert_eq!(c4.is_some(), expect_corner, "{label} h=4 corner: {c4:?}");

        let g1 = s1.corners.as_ref().unwrap().geometry(&s1);
        let g2 = s2.corners.as_ref().unwrap().geometry(&s2);
        let g4 = s4.corners.as_ref().unwrap().geometry(&s4);

        assert!(Arc::ptr_eq(&g2.surface, &g4.surface), "{label}: 2 mm and 4 mm grids did not share Surface");
        let calls1 = g1.creased_calls.load(Ordering::Relaxed);
        let calls2 = g2.creased_calls.load(Ordering::Relaxed);
        let calls4 = g4.creased_calls.load(Ordering::Relaxed);
        assert!(calls1 > 0, "{label}: expected h=1 to survey candidates");
        assert_eq!(calls4, 0, "{label}: h=4 should make 0 creased_about calls via shared Surface, made {calls4}");
        if !expect_corner {
            assert!(calls2 < calls1, "{label}: expected h=2 ({calls2}) to reuse h=1 ({calls1}) creased_about results");
        }

        for (h_label, shared_corner, shared_peak, shared_geo, unshared_sol) in [("h=1", c1, p1, g1, &u1), ("h=2", c2, p2, g2, &u2), ("h=4", c4, p4, g4, &u4)] {
            let unshared_corner = unshared_sol.loaded_corner();
            let unshared_peak = unshared_sol.max_cell_scalar().expect("unshared stress");
            let unshared_geo = unshared_sol.corners.as_ref().unwrap().geometry(unshared_sol);

            assert!(!Arc::ptr_eq(&shared_geo.surface, &unshared_geo.surface), "{label} {h_label}: unshared reused shared Surface");
            assert!(unshared_geo.creased.is_none(), "{label} {h_label}: unshared used CreasedCache");
            assert!(unshared_geo.creased_calls.load(Ordering::Relaxed) > 0, "{label} {h_label}: expected unshared to call creased_about directly");

            assert_eq!(
                shared_corner.map(|p| p.map(f64::to_bits)),
                unshared_corner.map(|p| p.map(f64::to_bits)),
                "{label} {h_label} loaded_corner mismatch: {shared_corner:?} vs {unshared_corner:?}"
            );
            assert!(shared_peak.value.is_finite() && shared_peak.value > 0.0, "{label} {h_label} expected finite positive peak, got {}", shared_peak.value);
            assert_eq!(shared_peak.value.to_bits(), unshared_peak.value.to_bits(), "{label} {h_label} peak value mismatch: {} vs {}", shared_peak.value, unshared_peak.value);
            assert_eq!(
                shared_peak.at.map(f64::to_bits),
                unshared_peak.at.map(f64::to_bits),
                "{label} {h_label} peak location mismatch: {:?} vs {:?}",
                shared_peak.at,
                unshared_peak.at
            );

            let sf_all = shared_geo.found.lock().expect("shared corners");
            let uf_all = unshared_geo.found.lock().expect("unshared corners");
            assert_eq!(sf_all.len(), uf_all.len(), "{label} {h_label} candidate count mismatch");
            for (c, (s_slot, u_slot)) in sf_all.iter().zip(uf_all.iter()).enumerate() {
                match (s_slot, u_slot) {
                    (None, None) => {}
                    (Some(None), Some(None)) => {}
                    (Some(Some(sf)), Some(Some(uf))) => {
                        assert_eq!(sf.crease.at.map(f64::to_bits), uf.crease.at.map(f64::to_bits), "{label} {h_label} cand {c} at");
                        assert_eq!(sf.crease.along.map(f64::to_bits), uf.crease.along.map(f64::to_bits), "{label} {h_label} cand {c} along");
                        assert_eq!((sf.crease.lo.to_bits(), sf.crease.hi.to_bits()), (uf.crease.lo.to_bits(), uf.crease.hi.to_bits()), "{label} {h_label} cand {c} bounds");
                        assert_eq!(&sf.near[..], &uf.near[..], "{label} {h_label} cand {c} near");
                        assert_eq!(&sf.close[..], &uf.close[..], "{label} {h_label} cand {c} close");
                    }
                    (a, b) => panic!("{label} {h_label} cand {c} mismatch: shared={} unshared={}", a.is_some(), b.is_some()),
                }
            }
        }
    }
}

#[test]
fn shared_surface_does_not_leak_surveyed_corners_into_another_solve_s_mask() {
    let judge = 1.0;
    let arm_len = 22.0;
    let shape = l_bracket_shape(arm_len);
    let s2 = l_bracket_solve(shape.clone(), arm_len, 2.0, judge);
    let s4 = l_bracket_solve(shape.clone(), arm_len, 4.0, judge);

    assert!(s2.loaded_corner().is_some(), "2 mm grid finds sharp corner");
    let g2 = s2.corners.as_ref().unwrap().geometry(&s2);
    let g4 = s4.corners.as_ref().unwrap().geometry(&s4);
    assert!(Arc::ptr_eq(&g2.surface, &g4.surface), "2 mm and 4 mm grids share Surface");

    assert!(g4.found.lock().expect("corners").iter().all(Option::is_none));
    assert!(!s4.left.0.lock().expect("left out").mask.any());

    let peak_shared = s4.max_cell_scalar().expect("s4 peak");
    let mut s4_fresh = s4.clone();
    let margin = crate::crease_margin(crate::SUPPORT_MARGIN_MM, judge);
    s4_fresh.attach(Arc::new(Corners::new_unshared(shape, Ctx::new(0.0, Vec::new()), None, judge, margin)));
    let peak_fresh = s4_fresh.max_cell_scalar().expect("s4 fresh peak");
    let g4_fresh = s4_fresh.corners.as_ref().unwrap().geometry(&s4_fresh);
    assert!(!Arc::ptr_eq(&g4.surface, &g4_fresh.surface));
    assert!(g4_fresh.creased.is_none());
    assert!(g4_fresh.creased_calls.load(Ordering::Relaxed) > 0);
    assert_eq!(peak_shared.value.to_bits(), peak_fresh.value.to_bits());
    assert_eq!(peak_shared.at.map(f64::to_bits), peak_fresh.at.map(f64::to_bits));
}

#[test]
fn nonnegative_exterior_zero_step_does_not_hide_sharp_corner() {
    use ink_core::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let bracket = l_bracket(&mut g, 20.0);
    let (x, z) = (g.var(Var::X), g.var(Var::Z));
    let c82 = g.constant(8.2);
    let c42 = g.constant(4.2);
    let c0 = g.constant(0.0);
    let c01 = g.constant(0.1);
    let sx = g.bin(BinOp::Sub, c82, x);
    let sz = g.bin(BinOp::Sub, c42, z);
    let cond = g.bin(BinOp::Max, sx, sz);
    let ghost = g.select(cond, c0, c01);
    let root = g.bin(BinOp::Min, bracket, ghost);
    let shape = Arc::new(Tape::new(&g, root));
    let ctx = Ctx::new(0.0, Vec::new());
    assert!(creased_about(&shape, &ctx, [8.0, 0.0, 4.0], 1.5, 0.125), "zero-only exterior step hid the sharp corner at (8, 0, 4)");
}

fn radius_of(f: impl Fn(&mut graph::Graph, graph::NodeId, graph::NodeId) -> graph::NodeId, p: V3) -> Option<f64> {
    let mut g = graph::Graph::new();
    let (x, y) = (g.var(graph::Var::X), g.var(graph::Var::Y));
    let root = f(&mut g, x, y);
    let ctx = Ctx::new(0.0, Vec::new());
    surface_radius(&Arc::new(Tape::new(&g, root)), &ctx, p, 1.5, 0.125).map(|r| r.1)
}

fn bore(g: &mut graph::Graph, x: graph::NodeId, y: graph::NodeId, c: [f64; 2], r: f64) -> graph::NodeId {
    let (cx, cy) = (g.constant(c[0]), g.constant(c[1]));
    let (dx, dy) = (g.sub(x, cx), g.sub(y, cy));
    let (dx2, dy2) = (g.un(graph::UnOp::Square, dx), g.un(graph::UnOp::Square, dy));
    let d2 = g.add(dx2, dy2);
    let d = g.un(graph::UnOp::Sqrt, d2);
    let rr = g.constant(r);
    g.sub(rr, d)
}

#[test]
fn a_surface_reads_its_zero_set_s_radius_whatever_its_field() {
    let plain = radius_of(|g, x, y| bore(g, x, y, [0.0, 0.0], 1.0), [0.0, 1.0, 0.0]);
    let damped = radius_of(
        |g, x, y| {
            let f = bore(g, x, y, [0.0, 0.0], 1.0);
            let (one, k) = (g.constant(1.0), g.constant(1e6));
            let f2 = g.un(graph::UnOp::Square, f);
            let kf2 = g.mul(k, f2);
            let den = g.add(one, kf2);
            g.bin(graph::BinOp::Div, f, den)
        },
        [0.0, 1.0, 0.0],
    );
    let cubed = radius_of(
        |g, x, y| {
            let f = bore(g, x, y, [0.0, 0.0], 1.0);
            let f2 = g.mul(f, f);
            g.mul(f2, f)
        },
        [0.0, 1.0, 0.0],
    );
    for r in [plain, damped, cubed] {
        assert!(r.is_some_and(|r| (r - 1.0).abs() < 0.03), "{plain:?} {damped:?} {cubed:?}");
    }
}

#[test]
fn a_crease_turning_its_normal_over_a_thousandth_of_a_radian_reads_no_radius() {
    let read = |a: f64| {
        radius_of(
            |g, x, y| {
                let k = g.constant(a);
                let ax = g.mul(k, x);
                let tilted = g.sub(y, ax);
                g.min(y, tilted)
            },
            [0.0, 0.0, 0.0],
        )
    };
    for a in [1.0, 0.1, 0.01, 0.002] {
        assert!(read(a).is_some_and(|r| r == 0.0), "{a}: {:?}", read(a));
    }
    assert!(read(0.0005).is_some_and(|r| r > 1.45), "{:?}", read(0.0005));
}

fn plane(g: &mut graph::Graph, n: V3, o: f64) -> graph::NodeId {
    let v = [graph::Var::X, graph::Var::Y, graph::Var::Z].map(|v| g.var(v));
    let mut s = g.constant(-o);
    for a in 0..3 {
        let k = g.constant(n[a]);
        let t = g.mul(k, v[a]);
        s = g.add(s, t);
    }
    s
}

fn rounded_corner(up: V3, along: V3, round: f64, step: Option<f64>, field: usize) -> Arc<Tape> {
    let mut g = graph::Graph::new();
    let (floor, wall) = (plane(&mut g, up, 0.0), plane(&mut g, v3::scale(along, -1.0), 0.0));
    let mut f = g.min(floor, wall);
    if round > 0.0 {
        let k = round / 0.85;
        let (d, kk, zero, q) = (g.sub(floor, wall), g.constant(k), g.constant(0.0), g.constant(0.25 / k));
        let ad = g.un(graph::UnOp::Abs, d);
        let t = g.sub(kk, ad);
        let h = g.max(t, zero);
        let h2 = g.un(graph::UnOp::Square, h);
        let e = g.mul(h2, q);
        f = g.sub(f, e);
    }
    if let Some(back) = step {
        let second = plane(&mut g, along, -back);
        f = g.min(f, second);
    }
    let root = written_as(&mut g, f, field);
    Arc::new(Tape::new(&g, root))
}

/// `f` itself, 1000 times it, or its cube: one zero set.
fn written_as(g: &mut graph::Graph, f: graph::NodeId, field: usize) -> graph::NodeId {
    match field {
        0 => f,
        1 => {
            let k = g.constant(1000.0);
            g.mul(k, f)
        }
        _ => {
            let f2 = g.mul(f, f);
            g.mul(f2, f)
        }
    }
}

fn round_over_floor(round: f64, b: f64) -> f64 {
    let k = round / 0.85;
    if b < k { k + b - 2.0 * (k * b).sqrt() } else { 0.0 }
}

#[test]
fn a_sharp_corner_beside_a_round_is_found_from_the_round_and_the_round_alone_is_none() {
    let ctx = Ctx::new(0.0, Vec::new());
    let tilted = v3::unit([0.3, 1.0, 0.2]);
    for (up, along) in [([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]), (tilted, v3::unit(v3::cross(tilted, [0.1, 0.2, 1.0])))] {
        let across = v3::cross(up, along);
        for (cell, round, gap, field) in
            [1.0, 0.37].into_iter().flat_map(|c| [1.0, 1.5, 2.5].into_iter().flat_map(move |r| [0.5, 1.0].into_iter().flat_map(move |g| (0..3).map(move |f| (c, r, g, f)))))
        {
            let back = round * cell / 0.85 + gap * cell;
            let (beside, alone) = (rounded_corner(up, along, round * cell, Some(back), field), rounded_corner(up, along, round * cell, None, field));
            for (from, off) in [0.2, 0.6, 1.0].into_iter().flat_map(|t| [[0.0, 0.0, 0.0], [0.033, 0.021, -0.19], [-0.069, 0.039, 0.31]].map(|o| (t, o))) {
                let b = back - from * cell;
                let on = v3::add(v3::scale(along, -b), v3::scale(up, round_over_floor(round * cell, b)));
                let p = (0..3).fold(on, |p, a| v3::add(p, v3::scale([along, up, across][a], off[a] * cell)));
                let said = format!("a round of {round} cells, the corner {gap} past it, on {cell} mm cells, field {field}, from {from} cells off by {off:?}");
                assert!(creased_about(&beside, &ctx, p, 1.5 * cell, cell / 8.0), "not found: {said}");
                assert!(!creased_about(&alone, &ctx, p, 1.5 * cell, cell / 8.0), "the round alone: {said}");
            }
        }
    }
}

#[test]
fn a_crease_where_walls_two_cells_thick_meet_is_found() {
    let ctx = Ctx::new(0.0, Vec::new());
    let tilted = v3::unit([0.3, 1.0, 0.2]);
    for (up, along) in [([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]), (tilted, v3::unit(v3::cross(tilted, [0.1, 0.2, 1.0])))] {
        for (cell, thick) in [(1.0, 2.0), (1.0, 3.0), (0.37, 2.0)] {
            let mut g = graph::Graph::new();
            let t = thick * cell;
            let (top, under) = (plane(&mut g, up, 0.0), plane(&mut g, v3::scale(up, -1.0), t));
            let (face, back) = (plane(&mut g, v3::scale(along, -1.0), 0.0), plane(&mut g, along, t));
            let (floor, wall) = (g.max(top, under), g.max(face, back));
            let wall = g.max(wall, under);
            let root = g.min(floor, wall);
            let shape = Arc::new(Tape::new(&g, root));
            for from in [0.2, 0.6, 1.0] {
                for (on, side) in [(v3::scale(along, -from * cell), "floor"), (v3::scale(up, from * cell), "wall")] {
                    assert!(creased_about(&shape, &ctx, on, 1.5 * cell, cell / 8.0), "{thick} cells thick on {cell} mm cells, from the {side} {from} cells off");
                }
            }
        }
    }
}

#[test]
fn heights_asked_together_from_their_lines_middles_are_each_line_s_own_read_whole() {
    let alone = |s: &Survey, (q, nrm, u, r): (V3, V3, V3, f64)| -> f64 {
        let pts: Vec<V3> = (-16..=16).map(|k| v3::add(v3::add(q, v3::scale(u, r)), v3::scale(nrm, 8.0 * r * k as f64 / 16.0))).collect();
        let sg = s.inside(&pts);
        let Some(k) = (0..16).map(|k| if sg[16] { 16 + k } else { 15 - k }).find(|&k| sg[k] != sg[k + 1]) else { return if sg[16] { 8.0 * r } else { -8.0 * r } };
        let (mut a, mut b) = (pts[k], pts[k + 1]);
        for _ in 0..24 {
            let m = v3::scale(v3::add(a, b), 0.5);
            if s.inside(&[m])[0] == sg[k] { a = m } else { b = m }
        }
        v3::dot(v3::sub(v3::scale(v3::add(a, b), 0.5), q), nrm)
    };
    let ctx = Ctx::new(0.0, Vec::new());
    let (mut middle, mut off, mut rising, mut falling) = (0, 0, 0, 0);
    for (depth, field) in [(0.7, 0), (0.7, 2), (9.0, 0), (0.2, 1)] {
        let mut g = graph::Graph::new();
        let (floor, left, right, bottom) =
            (plane(&mut g, [0.0, 1.0, 0.0], 0.0), plane(&mut g, [1.0, 0.0, 0.0], 0.5), plane(&mut g, [-1.0, 0.0, 0.0], 0.5), plane(&mut g, [0.0, -1.0, 0.0], depth));
        let sides = g.max(left, right);
        let groove = g.max(sides, bottom);
        let cut = g.un(graph::UnOp::Neg, groove);
        let f = g.max(floor, cut);
        let root = written_as(&mut g, f, field);
        let s = Survey::about(&Arc::new(Tape::new(&g, root)), &ctx, [0.0; 3], 1.5, 0.125);
        let up = [0.0, 1.0, 0.0];
        let lines: Vec<(V3, V3, V3, f64)> = [[-0.8, 0.0, 0.1], [-0.56, 0.0, 0.0], [-0.3, -depth, 0.2], [0.1, -depth, 0.0]]
            .into_iter()
            .flat_map(|q| (0..8).map(move |k| std::f64::consts::PI * k as f64 / 4.0).flat_map(move |th| [0.09, 0.28, 0.5625].map(move |r| (q, up, [th.cos(), 0.0, th.sin()], r))))
            .collect();
        let together = s.heights(&lines);
        for (&l, h) in lines.iter().zip(together) {
            assert_eq!(h.to_bits(), alone(&s, l).to_bits(), "depth {depth}, field {field}, {l:?}: {h} for {}", alone(&s, l));
            match h {
                h if h == 8.0 * l.3 => rising += 1,
                h if h == -8.0 * l.3 => falling += 1,
                h if h.abs() < l.3 / 2.0 => middle += 1,
                _ => off += 1,
            }
        }
    }
    assert!(middle > 20 && off > 20 && rising > 2 && falling > 2, "{middle} {off} {rising} {falling}");
}

#[test]
fn a_survey_reading_only_its_most_bent_points_in_full_finds_what_reading_all_does() {
    let ctx = Ctx::new(0.0, Vec::new());
    let tilted = v3::unit([0.3, 1.0, 0.2]);
    let mut shapes: Vec<(Arc<Tape>, V3, f64)> = vec![(l_bracket_shape(20.0), [8.0, 0.0, 4.0], 1.0), (round_joint_shape(1.5), [8.0, 0.0, 4.0], 1.0)];
    for (up, along) in [([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]), (tilted, v3::unit(v3::cross(tilted, [0.1, 0.2, 1.0])))] {
        for (round, step, field) in [(0.0, None, 0), (1.5, None, 1), (1.0, Some(1.7), 2), (0.5, Some(1.2), 0)] {
            shapes.push((rounded_corner(up, along, round, step, field), v3::scale(v3::add(up, v3::scale(along, -1.0)), 0.2), 1.0));
        }
    }
    let (mut points, mut cut, mut far, mut within_reach) = (0, 0, 0, 0);
    for (shape, near, cell) in shapes {
        for off in [[0.0, 0.0, 0.0], [0.4, -0.3, 0.2], [-0.7, 0.5, -0.1], [0.1, 0.9, 0.6]] {
            let p = v3::add(near, v3::scale(off, cell));
            let (reach, step) = (1.5 * cell, cell / 8.0);
            let s = Survey::about(&shape, &ctx, p, reach, step);
            for sloped_only in [true, false] {
                let (most, whole) = (s.bending_most(p, reach, sloped_only), s.bending(p, reach, sloped_only, usize::MAX));
                let bits = |b: &Bent| (b.at.map(f64::to_bits), b.normal.map(|n| n.map(f64::to_bits)), b.bend.to_bits(), b.along.map(f64::to_bits));
                assert_eq!(most.iter().map(bits).collect::<Vec<_>>(), whole.iter().map(bits).collect::<Vec<_>>(), "{p:?}, sloped only {sloped_only}");
                let sloped: Vec<(V3, V3)> = most.iter().filter_map(|b| b.normal.map(|n| (b.at, n))).collect();
                points += sloped.len();
            }
            let (found, normals) = s.surface_near(p, reach);
            let ends: Vec<(V3, V3, bool)> = (0..64)
                .map(|j| {
                    let a = v3::add(p, v3::scale([(j % 4) as f64 - 1.5, (j / 4 % 4) as f64 - 1.5, (j / 16) as f64 - 1.5], 0.8 * reach));
                    let b = v3::add(a, [0.0, -0.3 * reach, 0.1 * reach]);
                    (a, b, s.inside(&[a])[0])
                })
                .collect();
            let mut whole = ends.clone();
            let all: Vec<usize> = (0..whole.len()).collect();
            for _ in 0..BISECTIONS {
                s.halve(&mut whole, &all);
            }
            let whole: Vec<V3> = whole.iter().map(midpoint).filter(|&q| v3::norm(v3::sub(q, p)) <= reach).collect();
            (far, within_reach) = (far + ends.len() - whole.len(), within_reach + whole.len());
            let within = s.cross_within(ends, p, reach);
            assert_eq!(within.iter().map(|q| q.map(f64::to_bits)).collect::<Vec<_>>(), whole.iter().map(|q| q.map(f64::to_bits)).collect::<Vec<_>>(), "{p:?}");
            let sloped: Vec<(V3, V3)> = found.iter().zip(&normals).filter_map(|(&q, n)| n.map(|n| (q, n))).collect();
            cut += s.concave_most(&sloped, s.d, 8, MOST, 0).iter().filter(|b| b.is_none()).count();
        }
    }
    assert!(points > 100 && cut > 100 && far > 100 && within_reach > 100, "{points} read, {cut} cut short, {far} crossings out of reach, {within_reach} in");
}

#[test]
fn the_tightest_concave_surface_within_reach_is_found() {
    let r = radius_of(
        |g, x, y| {
            let b = bore(g, x, y, [1.0, -0.9], 0.6);
            g.max(y, b)
        },
        [0.0, 0.0, 0.0],
    );
    assert!(r.is_some_and(|r| (r - 0.6).abs() < 0.03), "{r:?}");
}

#[test]
fn subnormal_von_mises_and_loaded_corner_over_do_not_underflow() {
    let tiny = 2.0f64.powi(-538);
    let want = 3.0f64.sqrt() * tiny;
    let vm_pure = crate::von_mises(&[0.0, 0.0, 0.0, tiny, 0.0, 0.0]);
    assert!(vm_pure > 0.0 && ((vm_pure - want) / want).abs() < 1e-12, "pure shear {vm_pure:e} vs {want:e}");
    let vm_hydro = crate::von_mises(&[1.0, 1.0, 1.0, tiny, 0.0, 0.0]);
    assert!(vm_hydro > 0.0 && ((vm_hydro - want) / want).abs() < 1e-12, "hydrostatic + shear {vm_hydro:e} vs {want:e}");
    let huge = 2.0f64.powi(600);
    assert_eq!(crate::von_mises(&[huge, 0.0, 0.0, 0.0, 0.0, 0.0]), huge);

    // Corner cell carries subnormal pure shear 2^-538 in nominal and rate while a remote cell
    // carries 2^-526 (ratio ~ 2^-12 >> LOAD_FLOOR = 1e-9): loaded_corner_over must flag the corner.
    let shape = l_bracket_shape(20.0);
    let base = l_bracket_solve(shape, 20.0, 2.0, 2.0);
    let corner_at = base.loaded_corner().expect("l-bracket has a sharp corner");
    let corner_cell = (0..base.cells.len())
        .filter(|&i| base.cells[i].frac > 0.0 && base.near_support[i] == NO_FIX)
        .min_by(|&a, &b| {
            let da = v3::norm(v3::sub(base.cell_center(a), corner_at));
            let db = v3::norm(v3::sub(base.cell_center(b), corner_at));
            da.total_cmp(&db)
        })
        .expect("corner cell");
    let remote_cell = (0..base.cells.len())
        .filter(|&i| base.cells[i].frac > 0.0 && base.near_support[i] == NO_FIX)
        .max_by(|&a, &b| {
            let da = v3::norm(v3::sub(base.cell_center(a), corner_at));
            let db = v3::norm(v3::sub(base.cell_center(b), corner_at));
            da.total_cmp(&db)
        })
        .expect("remote cell");
    let mut nom = base.clone();
    nom.u.fill(0.0);
    nom.surface_points = Default::default();
    nom.cell_field.fill([0.0; 6]);
    nom.cell_field[corner_cell] = [0.0, 0.0, 0.0, tiny, 0.0, 0.0];
    nom.cell_field[remote_cell] = [2.0f64.powi(-526), 0.0, 0.0, 0.0, 0.0, 0.0];
    nom.attach(base.corners.clone().unwrap());
    let mut rate = nom.clone();
    rate.cell_field.fill([0.0; 6]);
    rate.cell_field[corner_cell] = [0.0, 0.0, 0.0, tiny, 0.0, 0.0];
    rate.attach(base.corners.clone().unwrap());

    let found = nom.loaded_corner_over(&[(1.0, &rate)]).expect("aligned solutions");
    assert!(found.is_some(), "subnormal 2^-538 corner shear must not underflow to zero");
}

#[test]
fn loads_over_refuses_mismatched_read_locations_and_yields() {
    let shape = l_bracket_shape(20.0);
    let nom = l_bracket_solve(shape, 20.0, 2.0, 2.0);
    assert!(!nom.surface_points.is_empty());

    // 1. Same slice length, different surface read location `at`.
    let mut moved_pt = nom.clone();
    Arc::make_mut(&mut moved_pt.surface_points)[0].1[0] += 0.25;
    moved_pt.attach(nom.corners.clone().unwrap());
    assert!(nom.loaded_corner_over(&[(1.0, &moved_pt)]).is_err(), "shifted surface read location must be rejected");

    // 2. Same slice length and location, different laminate yield strength.
    let mut nom_lam = nom.clone();
    let mut rate_lam = nom.clone();
    let ci = (0..nom.cells.len()).find(|&i| nom.cells[i].frac > 0.0).expect("solid cell");
    let make_lam = |y: [f64; 2]| Box::new(crate::laminate::Laminate { n: [0.0, 0.0, 1.0], a: (200_000.0, 0.3), b: (100_000.0, 0.3), fa: 0.5, d: Some(0.0), yields: Some(y) });
    nom_lam.cells[ci].lam = Some(make_lam([250.0, 150.0]));
    rate_lam.cells[ci].lam = Some(make_lam([250.0, 999.0]));
    nom_lam.attach(nom.corners.clone().unwrap());
    rate_lam.attach(nom.corners.clone().unwrap());
    assert!(nom_lam.loaded_corner_over(&[(1.0, &rate_lam)]).is_err(), "mismatched laminate yield must be rejected");

    // 3. Swapped node indices on a solid non-laminate cell must be rejected.
    let solid_ci = (0..nom.cells.len()).find(|&i| nom.cells[i].frac > 0.0 && nom.cells[i].lam.is_none()).expect("solid non-laminate cell");
    let mut swapped_nodes = nom.clone();
    swapped_nodes.cells[solid_ci].nodes.swap(0, 1);
    swapped_nodes.attach(nom.corners.clone().unwrap());
    assert!(nom.loaded_corner_over(&[(1.0, &swapped_nodes)]).is_err(), "swapped cell node indices must be rejected");
}

#[test]
fn outward_von_mises_bounds_flag_subnormal_min_positive_corner_shear() {
    let q = f64::from_bits(1); // 2^-1074
    let (vm_lo, vm_hi) = crate::von_mises_bounds(&[0.0, 0.0, 0.0, 2.0 * q, 0.0, 0.0]);
    // Exact von Mises is 2 * sqrt(3) * q ~= 3.464 * q; nearest binary64 rounds down to 3 * q.
    assert_eq!(crate::von_mises(&[0.0, 0.0, 0.0, 2.0 * q, 0.0, 0.0]), 3.0 * q);
    assert!(vm_lo <= 3.0 * q && vm_hi >= 4.0 * q, "expected outward bounds around 3.464q, got [{vm_lo:e}, {vm_hi:e}]");

    // Also sanity-check bounds on zero, hydrostatic + subnormal, and opposite-sign f64::MAX.
    assert_eq!(crate::von_mises_bounds(&[0.0; 6]), (0.0, 0.0));
    let (h_lo, h_hi) = crate::von_mises_bounds(&[1.0, 1.0, 1.0, 2.0 * q, 0.0, 0.0]);
    assert!(h_lo <= 3.0 * q && h_hi >= 4.0 * q, "hydrostatic + 2q shear: [{h_lo:e}, {h_hi:e}]");
    let (big_lo, big_hi) = crate::von_mises_bounds(&[f64::MAX, -f64::MAX, 0.0, 0.0, 0.0, 0.0]);
    assert!(big_lo >= f64::MAX && big_hi.is_infinite(), "overflow normal diff: [{big_lo:e}, {big_hi:e}]");

    // Corner cell pure shear 2q, remote cell uniaxial 3.2e9 * q, strain denominator 2^-100:
    // exact share is 2*sqrt(3)/3.2e9 ~= 1.083e-9 > 1e-9, while rounded 3q/3.2e9q = 9.375e-10 < 1e-9.
    let shape = l_bracket_shape(20.0);
    let base = l_bracket_solve(shape, 20.0, 2.0, 2.0);
    let corner_at = base.loaded_corner().expect("l-bracket has a sharp corner");
    let corner_cell = (0..base.cells.len())
        .filter(|&i| base.cells[i].frac > 0.0 && base.near_support[i] == NO_FIX)
        .min_by(|&a, &b| {
            let da = v3::norm(v3::sub(base.cell_center(a), corner_at));
            let db = v3::norm(v3::sub(base.cell_center(b), corner_at));
            da.total_cmp(&db)
        })
        .expect("corner cell");
    let remote_cell = (0..base.cells.len())
        .filter(|&i| base.cells[i].frac > 0.0 && base.near_support[i] == NO_FIX)
        .max_by(|&a, &b| {
            let da = v3::norm(v3::sub(base.cell_center(a), corner_at));
            let db = v3::norm(v3::sub(base.cell_center(b), corner_at));
            da.total_cmp(&db)
        })
        .expect("remote cell");
    let denom = 2.0f64.powi(-100);
    let mut nom = base.clone();
    nom.u.fill(0.0);
    nom.surface_points = Default::default();
    nom.cell_field.fill([0.0; 6]);
    for c in &mut nom.cells {
        c.coef = denom;
        c.mult = 1.0;
    }
    nom.cell_field[corner_cell] = [0.0, 0.0, 0.0, 2.0 * q, 0.0, 0.0];
    nom.cell_field[remote_cell] = [3_200_000_000.0 * q, 0.0, 0.0, 0.0, 0.0, 0.0];
    nom.attach(base.corners.clone().unwrap());

    let mut rate = nom.clone();
    rate.cell_field.fill([0.0; 6]);
    rate.attach(base.corners.clone().unwrap());

    let found = nom.loaded_corner_over(&[(1.0, &rate)]).expect("aligned solutions");
    assert!(found.is_some(), "outward-rounded von Mises bounds must flag 2q corner shear above LOAD_FLOOR");
}

/// Two boxes met flush are one: their faces read 0 with no slope where they meet, which was taken for air, and the
/// slit of no width found there for a sharp corner that load passes.
#[test]
fn boxes_met_flush_have_no_corner_between_them() {
    use ink_core::graph::{BinOp, Graph, UnOp, Var};
    let mut g = Graph::new();
    let at = [g.var(Var::X), g.var(Var::Y), g.var(Var::Z)];
    // A box's exact distance, sqrt(|max(d, 0)|^2) + min(max d, 0): no slope on its faces.
    let mut exact = |ctr: [f64; 3], half: [f64; 3]| {
        let zero = g.constant(0.0);
        let d: Vec<_> = (0..3)
            .map(|a| {
                let (c, h) = (g.constant(ctr[a]), g.constant(half[a]));
                let off = g.bin(BinOp::Sub, at[a], c);
                let off = g.un(UnOp::Abs, off);
                g.bin(BinOp::Sub, off, h)
            })
            .collect();
        let mut sum = zero;
        for &d in &d {
            let out = g.bin(BinOp::Max, d, zero);
            let sq = g.bin(BinOp::Mul, out, out);
            sum = g.bin(BinOp::Add, sum, sq);
        }
        let far = g.un(UnOp::Sqrt, sum);
        let most = g.bin(BinOp::Max, d[0], d[1]);
        let most = g.bin(BinOp::Max, most, d[2]);
        let deep = g.bin(BinOp::Min, most, zero);
        g.bin(BinOp::Add, far, deep)
    };
    let (a, b, step) = (exact([-2.0, 0.0, 0.0], [2.0, 1.0, 1.0]), exact([2.0, 0.0, 0.0], [2.0, 1.0, 1.0]), exact([2.0, 0.0, 0.0], [2.0, 5.0, 1.0]));
    let (one, stepped) = (g.bin(BinOp::Min, a, b), g.bin(BinOp::Min, a, step));
    let ctx = Ctx::new(0.0, Vec::new());
    let creased = |root| creased_about(&Arc::new(Tape::new(&g, root)), &ctx, [0.0, 1.0, 0.0], 0.375, 0.03125);
    assert!(!creased(one), "a flat face, whole across the seam");
    assert!(creased(stepped), "a step's inside corner beside it");
}
