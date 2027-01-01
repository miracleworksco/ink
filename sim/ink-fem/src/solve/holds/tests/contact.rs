//! Contact holds: per-trace masks, films over held faces, subsumed facets and wedge normals.

use super::*;

#[test]
fn mixed_axis_mask_traces_preserve_per_trace_traction_and_solve() {
    // x held over 99.5% of cell 0, whose y = 0 face gets both (x, y, z) and (y, z)-only
    // traces: unioning their masks would drop the y-only trace (own < MIN_FRACTION).
    let ctx = Ctx::new(0.0, vec![]);
    let shape = tagged_box([0.0, 0.0, 0.0], [2.0, 1.0, 1.0], 0.0);
    let x_vol = field_fix("x_vol", plane_x_le(0.995, 1.0));
    let xy_face = support("xy_face", face(&shape, [0.0, -1.0, 0.0]), [true; 3]);
    let pull_tape = {
        let mut gt = Graph::new();
        let p = gt.constant(-10.0);
        Arc::new(Tape::new(&gt, p))
    };
    let pull = Load { name: "pull".into(), region: face(&shape, [0.0, 1.0, 0.0]), total: [0.0; 3], total_t: None, pressure: Some(pull_tape), torque: None };
    let setup = make_setup(Physics::Elastic { nu: 0.0 }, shape, 1000.0, [-0.5, -0.5, -0.5], [2.5, 1.5, 1.5], 1.0, vec![x_vol, xy_face], vec![pull]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
    let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let mut holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let mixed_cell = holds
        .held_parts
        .iter()
        .find(|p| p.fix == 1 && p.traces.iter().any(|t| t.p[0][0] != 0.0 && t.p[1][1] != 0.0) && p.traces.iter().any(|t| t.p[0][0] == 0.0 && t.p[1][1] != 0.0))
        .expect("expected a cell with both (x,y,z) and (y,z)-only traces")
        .cell;
    let face_part = holds.held_parts.iter().find(|p| p.fix == 1 && p.cell == mixed_cell).unwrap();
    let yz_area_before: f64 = face_part.traces.iter().filter(|t| t.p[0][0] == 0.0 && t.p[1][1] != 0.0).map(|t| t.w).sum();
    assert!(yz_area_before > 0.9, "expected yz-only area > 0.9 in mixed cell, got {yz_area_before}");

    let _hc = crate::solve::held::held_cells(&st, &cells, &mut holds).unwrap();
    let face_part_after = holds.held_parts.iter().find(|p| p.fix == 1 && p.cell == mixed_cell).expect("face fix part after held_cells");
    let yz_wt_after: f64 = face_part_after.traces.iter().filter(|t| t.p[0][0] == 0.0 && t.p[1][1] != 0.0).map(|t| t.wt).sum();
    assert!((yz_wt_after - yz_area_before).abs() < 1e-9, "y-only traces must not be dropped or lose weight: {yz_wt_after} vs {yz_area_before}");

    let sol = crate::solve(&setup, &ctx).unwrap();
    let uy_top = sol.value_at([0.5, 0.99, 0.5]).unwrap()[1];
    let uy_bot = sol.value_at([0.5, 0.01, 0.5]).unwrap()[1];
    assert!((uy_top - 0.01).abs() < 5e-4, "top uy {uy_top} vs 0.01");
    assert!(uy_bot.abs() < 5e-4, "bottom uy {uy_bot} vs 0.0");
}

#[test]
fn film_overlapping_held_temperature_face_preserves_held_temp_and_balance() {
    // A film over the whole surface overlapping a held face: interior T unchanged, reactions
    // balance, and the O(h) weak-BC shift shrinks on refinement.
    let ctx = Ctx::new(0.0, vec![]);
    let shape = tagged_box([0.0, -1.0, -1.0], [4.0, 1.0, 1.0], 0.0);
    let run = |h: f64, overlap: bool| {
        let held_face = temperature("hot_face", face(&shape, [-1.0, 0.0, 0.0]), 100.0);
        let film = film("film", RegionSel::Field(if overlap { plane_x_le(10.0, 1.0) } else { plane_x_ge(0.05, 1.0) }), 20.0, 0.005);
        let setup = make_setup(Physics::Heat, shape.clone(), 0.1, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], h, vec![held_face, film], vec![]);
        crate::solve(&setup, &ctx).unwrap()
    };
    let sol_coarse = run(0.5, true);
    let sol_no_overlap = run(0.5, false);
    let sol_fine = run(0.25, true);

    for x in [0.5, 2.0, 3.95] {
        let t_ov = sol_coarse.value_at([x, 0.0, 0.0]).unwrap()[0];
        let t_no = sol_no_overlap.value_at([x, 0.0, 0.0]).unwrap()[0];
        assert!((t_ov - t_no).abs() < 0.1, "at x={x}: overlap T={t_ov} drifted from non-overlap T={t_no}");
    }
    let err_coarse = (100.0 - sol_coarse.value_at([0.0, 0.0, 0.0]).unwrap()[0]).abs();
    let err_fine = (100.0 - sol_fine.value_at([0.0, 0.0, 0.0]).unwrap()[0]).abs();
    assert!(err_fine < 0.6 * err_coarse, "expected held-face overlap error to shrink on refinement: coarse={err_coarse}, fine={err_fine}");
    assert!(err_fine < 1.2, "fine held face temperature error too large: {err_fine}");

    for sol in [&sol_coarse, &sol_fine] {
        let r_face = sol.report.reactions[0].1[0];
        let r_film = sol.report.reactions[1].1[0];
        assert!((r_face + r_film).abs() < 1e-7 * r_face.abs(), "thermal reaction imbalance: {r_face} + {r_film}");
    }
}

#[test]
fn contact_partial_corner_and_curved_subsumed_facets_keep_free_pieces() {
    let ctx = Ctx::new(0.0, vec![]);

    // A z = 2 facet with centroid inside `top_part` (x <= 1.60) extends past it: cutting
    // before corner classification must keep the free x > 1.60 contact area.
    let box_shape = tagged_box([0.0, 0.0, 0.0], [2.0, 2.0, 2.0], 0.0);
    let top_part_tape = {
        let mut g = Graph::new();
        let (x, z) = (g.var(Var::X), g.var(Var::Z));
        let c199 = g.constant(1.99);
        let c160 = g.constant(1.60);
        let dz = g.bin(BinOp::Sub, c199, z);
        let dx = g.bin(BinOp::Sub, x, c160);
        let root = g.bin(BinOp::Max, dz, dx);
        Arc::new(Tape::new(&g, root))
    };
    let floor_tape = {
        let mut g = Graph::new();
        let y = g.var(Var::Y);
        let c = g.constant(0.5);
        let root = g.bin(BinOp::Sub, y, c);
        Arc::new(Tape::new(&g, root))
    };
    for (label, uz) in [("corner_differs", -0.01), ("leave_corner_same", 0.0)] {
        let mut top_part = support("top_part", RegionSel::Field(top_part_tape.clone()), [false, false, true]);
        top_part.value[2] = Held::Number(uz);
        let floor = normal_contact("floor", RegionSel::Field(floor_tape.clone()));
        let setup = make_setup(Physics::Elastic { nu: 0.0 }, box_shape.clone(), 1000.0, [-0.5, -0.5, -0.5], [2.5, 2.5, 2.5], 1.0, vec![top_part, floor], vec![]);
        let st = Study::new(&setup, &ctx).unwrap();
        let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
        let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
        let mut surf = Surfaces::new(&st, &cells);
        let holds = hold_fixes(&st, &cells, &mut surf).unwrap();
        let (facets, samples) = surf.sampled(&st, false);
        let w = setup.fixes[1].region.on_surface(&ctx, facets, samples, st.h);
        let has_straddling_centroid_corner = facets
            .iter()
            .zip(&w)
            .any(|(fc, &(reg, q))| reg > 0.0 && fc.normal[2] > 0.9 && eval::eval_point(&top_part_tape, &ctx, q) < 0.0 && fc.corners.iter().any(|c| c[0] > 1.61));
        assert!(has_straddling_centroid_corner, "{label}: test must include a facet whose centroid is inside top_part while extending past x = 1.60");

        let mut top_free_area = 0.0;
        let mut straddle_free_pts = 0usize;
        for part in holds.held_parts.iter().filter(|p| p.fix == 1) {
            let (ctr, size) = place(&st.grid, &cells.classified[part.cell]);
            for t in part.traces.iter().filter(|t| t.n[2] > 0.9) {
                let p = at_xi(ctr, size, t.xi);
                assert!(p[0] >= 1.59, "{label}: corner region inside top_part emitted a trace at {p:?}");
                top_free_area += t.w;
                if p[0] > 1.60 && p[0] < 1.75 {
                    straddle_free_pts += 1;
                }
            }
        }
        assert!(straddle_free_pts > 0, "{label}: expected uncovered traces from the straddling facet in x in (1.60, 1.75)");
        assert!((top_free_area - 0.20).abs() < 2e-2, "{label}: uncovered z=2 contact area {top_free_area} vs 0.20");
        if uz != 0.0 {
            let fixes: Vec<&str> = st.s.fixes.iter().map(|f| f.name.as_str()).collect();
            assert!(
                holds.notes.iter().any(|n| {
                    let text = n.render(&[], &fixes, &[], None);
                    text.contains("contact 'floor' leaves") && text.contains("'top_part'")
                }),
                "{label}: expected corner note: {:?}",
                holds.notes
            );
        } else {
            assert!(holds.notes.is_empty(), "{label}: LeaveCorner must not emit a differing-value note: {:?}", holds.notes);
        }
    }

    // A curved facet whose centroid normal is subsumed by an x-only fix: off-centroid points
    // still keep y-projected traces.
    let cyl_shape = {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let x2 = g.bin(BinOp::Mul, x, x);
        let y2 = g.bin(BinOp::Mul, y, y);
        let r2 = g.bin(BinOp::Add, x2, y2);
        let r = g.un(UnOp::Sqrt, r2);
        let c1 = g.constant(1.0);
        let dr = g.bin(BinOp::Sub, r, c1);
        let az = g.un(UnOp::Abs, z);
        let c05 = g.constant(0.5);
        let dz = g.bin(BinOp::Sub, az, c05);
        let root = g.bin(BinOp::Max, dr, dz);
        Arc::new(Tape::new(&g, root))
    };
    let all_vol = {
        let mut g = Graph::new();
        let c = g.constant(-1.0);
        Arc::new(Tape::new(&g, c))
    };
    let side_contact_tape = {
        let mut g = Graph::new();
        let (x, z) = (g.var(Var::X), g.var(Var::Z));
        let c05 = g.constant(0.5);
        let dx = g.bin(BinOp::Sub, c05, x);
        let az = g.un(UnOp::Abs, z);
        let c03 = g.constant(0.3);
        let dz = g.bin(BinOp::Sub, az, c03);
        let root = g.bin(BinOp::Max, dx, dz);
        Arc::new(Tape::new(&g, root))
    };
    let x_vol = field_fix("x_vol", all_vol);
    let cyl_contact = normal_contact("cyl_contact", RegionSel::Field(side_contact_tape));
    let cyl_setup = make_setup(Physics::Elastic { nu: 0.0 }, cyl_shape.clone(), 1000.0, [-1.25, -1.25, -0.75], [1.75, 1.75, 0.75], 1.0, vec![x_vol, cyl_contact], vec![]);
    let cst = Study::new(&cyl_setup, &ctx).unwrap();
    let (ccur, _, _, _) = crate::solve::classify::classify(&cst).unwrap();
    let ccells = crate::solve::settle::settle(&cst, ccur, false, false, &[], &[]).unwrap();
    let mut csurf = Surfaces::new(&cst, &ccells);
    // Centroid on y = 0 (normal exactly +x), 4 of 6 quadrature points off it.
    let a = 0.25f64;
    let corners = [[a.cos(), -a.sin(), -0.2], [a.cos(), a.sin(), -0.2], [1.0, 0.0, 0.2]];
    let n_tri = v3::cross(v3::sub(corners[1], corners[0]), v3::sub(corners[2], corners[0]));
    let n_len = v3::norm(n_tri);
    let sym_facet = Facet {
        at: std::array::from_fn(|k| (corners[0][k] + corners[1][k] + corners[2][k]) / 3.0),
        normal: n_tri.map(|v| v / n_len),
        area: 0.5 * n_len,
        corners,
        rise: [0.0; 6],
        step: 0.5,
    };
    assert!(sym_facet.at[1].abs() < 1e-15, "symmetric facet centroid must lie on y = 0");
    csurf.facets = Some(vec![sym_facet]);
    let cholds = hold_fixes(&cst, &ccells, &mut csurf).unwrap();
    let (cfacets, csamples) = csurf.sampled(&cst, false);
    let cw = cyl_setup.fixes[1].region.on_surface(&ctx, cfacets, csamples, cst.h);
    assert_eq!(cw.len(), 1);
    assert!((cw[0].0 - 1.0).abs() < 1e-12, "symmetric curved facet must be fully inside contact region");
    let nq = surface_normals(&cyl_shape, &ctx, &[cw[0].1])[0].expect("centroid normal");
    assert!(nq[1].abs() < 1e-12 && nq[2].abs() < 1e-12, "centroid normal must be axis-aligned +x (subsumed): {nq:?}");
    let mut traced_area = 0.0;
    let mut off_axis_traces = 0usize;
    for part in cholds.held_parts.iter().filter(|p| p.fix == 1) {
        let (ctr, size) = place(&cst.grid, &ccells.classified[part.cell]);
        for t in &part.traces {
            traced_area += t.w;
            off_axis_traces += 1;
            assert!(t.p[0][0].abs() < 1e-12 && (t.p[1][1] - 1.0).abs() < 1e-12, "x-held curved contact must project onto y alone: {:?}", t.p);
            let p = at_xi(ctr, size, t.xi);
            assert!(p[1].abs() > 1e-3, "only off-y=0 quadrature points should emit y-projected traces, got {p:?}");
        }
    }
    assert!(off_axis_traces > 0, "curved facet with axis-aligned centroid must emit y-projected traces at off-centroid quadrature points");
    assert!(traced_area > 0.5 * sym_facet.area, "curved contact area dropped: {traced_area} vs {}", sym_facet.area);
}

#[test]
fn contact_60_deg_wedge_keeps_selected_face_normal_across_quadrature_points() {
    let ctx = Ctx::new(0.0, vec![]);
    // 60° wedge: face A y <= 1 and face B (sqrt(3)/2, 1/2) . p <= 1.
    let s3_2 = 0.5 * 3.0f64.sqrt();
    let n_a = [0.0, 1.0, 0.0];
    let n_b = [s3_2, 0.5, 0.0];
    let wedge_shape = {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let c1 = g.constant(1.0);
        let cm2 = g.constant(-2.0);
        let c05 = g.constant(0.5);
        let fa = g.bin(BinOp::Sub, y, c1);
        let k1 = g.constant(n_b[0]);
        let k2 = g.constant(n_b[1]);
        let kx = g.bin(BinOp::Mul, k1, x);
        let ky = g.bin(BinOp::Mul, k2, y);
        let s = g.bin(BinOp::Add, kx, ky);
        let fb = g.bin(BinOp::Sub, s, c1);
        let fl = g.bin(BinOp::Sub, cm2, x);
        let fbot = g.bin(BinOp::Sub, cm2, y);
        let az = g.un(UnOp::Abs, z);
        let fz = g.bin(BinOp::Sub, az, c05);
        let m1 = g.bin(BinOp::Max, fa, fb);
        let m2 = g.bin(BinOp::Max, m1, fl);
        let m3 = g.bin(BinOp::Max, m2, fbot);
        let root = g.bin(BinOp::Max, m3, fz);
        let tagged = g.tag("wedge", root);
        Arc::new(Tape::new(&g, tagged))
    };

    // A point in face B's region near the edge, facet tilted with dot(n_B, fc.normal) > ON_SURFACE,
    // must recover n_A.
    let edge_x = 1.0 / 3.0f64.sqrt();
    let tilt = 14.4f64.to_radians();
    let tilted_n = [tilt.sin(), tilt.cos(), 0.0];
    assert!(v3::dot(n_b, tilted_n) > 0.69 && v3::dot(n_b, tilted_n) < 0.71, "expected dot ≈ 0.699, got {}", v3::dot(n_b, tilted_n));
    let fc_tilted = Facet {
        at: [edge_x - 0.1, 1.0, 0.0],
        normal: tilted_n,
        area: 0.05,
        corners: [[edge_x - 0.25, 1.0, -0.1], [edge_x + 0.02, 0.99, 0.0], [edge_x - 0.25, 1.0, 0.1]],
        rise: [0.0; 6],
        step: 0.25,
    };
    let p_in_b = [edge_x + 0.01, 0.999, 0.0];
    let n_pt = surface_normals(&wedge_shape, &ctx, &[p_in_b])[0];
    assert!(n_pt.is_some_and(|n| v3::dot(n, n_b) > 0.999), "probe point must lie in face B's Voronoi region: {n_pt:?}");
    for face_normal in [Some(n_a), None] {
        let got = contact_normal_at(&wedge_shape, &ctx, p_in_b, fc_tilted.at, n_pt, Some(n_a), &fc_tilted, face_normal);
        assert!(v3::dot(got, n_a) > 0.999, "face_normal={face_normal:?}: expected n_A={n_a:?}, got {got:?}");
    }

    // Tilted past RIM toward B, with no face normal, and a 1/3 step on the crease: still A.
    let tilt_b = 36.6f64.to_radians();
    let fc_near_b = Facet { normal: [tilt_b.sin(), tilt_b.cos(), 0.0], ..fc_tilted };
    assert!(v3::dot(n_a, fc_near_b.normal) < RIM && v3::dot(n_b, fc_near_b.normal) > RIM);
    let got = contact_normal_at(&wedge_shape, &ctx, p_in_b, fc_near_b.at, n_pt, Some(n_a), &fc_near_b, None);
    assert!(v3::dot(got, n_a) > 0.999, "60 deg wedge tag-only tilt must keep n_A={n_a:?}, got {got:?}");
    let p_bis = [edge_x + 0.02, 1.0 - 0.02 * 3.0f64.sqrt(), 0.0];
    let q_bis = [edge_x - 0.04, 1.0 + 0.04 * 3.0f64.sqrt(), 0.0];
    let n_pt_bis = surface_normals(&wedge_shape, &ctx, &[p_bis])[0];
    let fc_on_a = Facet { at: q_bis, normal: n_a, ..fc_tilted };
    let got_bis = contact_normal_at(&wedge_shape, &ctx, p_bis, q_bis, n_pt_bis, Some(n_a), &fc_on_a, None);
    assert!(v3::dot(got_bis, n_a) > 0.999, "60 deg wedge edge-bisector probe must keep n_A={n_a:?}, got {got_bis:?}");

    // Coarse bore facet: n_pt is within RIM of fc.normal but not n_q; the exact radial n_pt stays.
    let bore_shape = {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let xx = g.bin(BinOp::Mul, x, x);
        let yy = g.bin(BinOp::Mul, y, y);
        let r2 = g.bin(BinOp::Add, xx, yy);
        let r = g.un(UnOp::Sqrt, r2);
        let one = g.constant(1.0);
        let f = g.bin(BinOp::Sub, one, r);
        Arc::new(Tape::new(&g, f))
    };
    let fc_bore =
        Facet { at: [0.8, -0.2, 1.0 / 3.0], normal: [-1.0, 0.0, 0.0], area: 0.6, corners: [[0.8, -0.6, 0.0], [0.8, 0.6, 0.0], [0.8, -0.6, 1.0]], rise: [0.0; 6], step: 0.5 };
    let n_q_bore = surface_normals(&bore_shape, &ctx, &[fc_bore.at])[0].unwrap();
    let p_bore = six_points(&fc_bore).map(|(p, _)| p).max_by(|a, b| a[1].total_cmp(&b[1])).unwrap();
    let n_pt_bore = surface_normals(&bore_shape, &ctx, &[p_bore])[0].unwrap();
    assert!(v3::dot(n_pt_bore, fc_bore.normal) > RIM && v3::dot(n_pt_bore, n_q_bore) < RIM);
    let got_bore = contact_normal_at(&bore_shape, &ctx, p_bore, fc_bore.at, Some(n_pt_bore), Some(n_q_bore), &fc_bore, None);
    assert!(v3::dot(got_bore, n_pt_bore) > 0.999999, "coarse bore must preserve exact radial n_pt={n_pt_bore:?}, got {got_bore:?}");

    // A strip CUT_DEPTH misses, cut by x < 0.20: the finer `region_cut` keeps the free area.
    let (strip_tape, fix_tape) = {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let c15 = g.constant(0.15);
        let c22 = g.constant(0.22);
        let lo = g.bin(BinOp::Sub, c15, x);
        let hi = g.bin(BinOp::Sub, x, c22);
        let strip = g.bin(BinOp::Max, lo, hi);
        let t_strip = Tape::new(&g, strip);
        let mut g2 = Graph::new();
        let x2 = g2.var(Var::X);
        let c20 = g2.constant(0.20);
        let hold = g2.bin(BinOp::Sub, x2, c20);
        let t_fix = Tape::new(&g2, hold);
        (t_strip, t_fix)
    };
    let tri =
        Facet { at: [1.0 / 3.0, 1.0 / 3.0, 0.0], normal: [0.0, 0.0, 1.0], area: 0.5, corners: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], rise: [0.0; 6], step: 0.5 };
    let (mut coarse_in, mut coarse_out) = (Vec::new(), Vec::new());
    facet_cut_tape(&tri, &strip_tape, &ctx, &|p| p, CUT_DEPTH, &mut coarse_in, &mut coarse_out);
    assert!(coarse_in.is_empty(), "premise: CUT_DEPTH=3 misses 0.15..0.22 strip");
    let refined = region_cut(&strip_tape, &ctx, &tri, 0.07 * (1.0 - 0.185), &|p| p, 1e-9).unwrap().0;
    let mut free_area = 0.0;
    for piece in &refined {
        let (mut within, mut without) = (Vec::new(), Vec::new());
        facet_cut_tape(piece, &fix_tape, &ctx, &|p| p, CUT_DEPTH, &mut within, &mut without);
        free_area += without.iter().map(|p| p.area).sum::<f64>();
    }
    let expected_free = 0.02 * (1.0 - 0.21); // integral_{0.20}^{0.22} (1 - x) dx = 0.0158
    assert!((free_area - expected_free).abs() < 1e-6, "narrow strip free area lost: got {free_area}, expected {expected_free}");
    let fix_219 = {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let c219 = g.constant(0.219);
        let hold = g.bin(BinOp::Sub, x, c219);
        Tape::new(&g, hold)
    };
    let mut sliver_area = 0.0;
    for piece in &refined {
        let (mut within, mut without) = (Vec::new(), Vec::new());
        facet_cut_tape(piece, &fix_219, &ctx, &|p| p, CUT_DEPTH, &mut within, &mut without);
        sliver_area += without.iter().map(|p| p.area).sum::<f64>();
    }
    let expected_sliver = 0.001 * (1.0 - 0.2195);
    assert!((sliver_area - expected_sliver).abs() < 1e-6, "0.219..0.220 free sliver lost: got {sliver_area}, expected {expected_sliver}");

    let contact = normal_contact("face_a", face(&wedge_shape, n_a));
    let setup = make_setup(Physics::Elastic { nu: 0.0 }, wedge_shape.clone(), 1000.0, [-2.5, -2.5, -1.0], [2.5, 1.5, 1.0], 0.5, vec![contact], vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
    let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let mut count = 0usize;
    for t in holds.held_parts.iter().filter(|p| p.fix == 0).flat_map(|p| &p.traces) {
        count += 1;
        assert!(v3::dot(t.n, n_a) > 0.999, "60 deg wedge face A trace picked up adjacent normal: {:?}", t.n);
        assert!(t.p[0][0].abs() < 1e-10 && (t.p[1][1] - 1.0).abs() < 1e-10, "expected y-only contact projector on face A, got {:?}", t.p);
    }
    assert!(count > 0, "expected contact traces on face A of 60 deg wedge");
}
