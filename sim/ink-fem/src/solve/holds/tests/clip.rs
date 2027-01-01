//! Film, face and contact holds clipped to cells and landed over absorbed slivers.

use super::*;

#[test]
fn film_facets_clip_to_cells_and_land_over_absorbed_slivers_with_exact_area() {
    // x in [4.0, 4.014] is a sliver absorbed into its neighbour; y, z = +-1.2 lie off the cell planes.
    let shape = tagged_box([0.0, -1.2, -1.2], [4.014, 1.2, 1.2], 0.0);
    let ctx = Ctx::new(0.0, vec![]);
    let h_film = 0.001; // 1000 W/(m^2 K) in W/(mm^2 K)
    let ambient = 120.0;
    let cold = temperature("cold", RegionSel::Field(plane_x_le(0.1, 1.0)), 20.0);
    let side_film = film("side", face(&shape, [0.0, 1.0, 0.0]), ambient, h_film);
    let setup = make_setup(Physics::Heat, shape.clone(), 0.1, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], 0.5, vec![cold, side_film], vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
    let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    assert!(!cells.slivers.taken.is_empty(), "expected x in [4.0, 4.014] slivers to be absorbed");
    assert!(cells.slivers.left.is_empty(), "expected no dropped slivers");

    let mut surf = Surfaces::new(&st, &cells);
    let holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let (facets, samples) = surf.conforming_sampled(&st);
    let active_area: f64 = facets.iter().zip(setup.fixes[1].region.on_surface(&ctx, facets, samples, st.h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| f.area * w.0).sum();
    let film_clamps: Vec<&Clamp> = holds.clamps.iter().filter(|cl| cl.fix == 1).collect();
    let clamped_area: f64 = film_clamps.iter().map(|cl| cl.vol).sum();
    let total_kh: f64 = film_clamps.iter().flat_map(|cl| cl.t.kh.iter()).sum();
    let total_gu: f64 = film_clamps.iter().flat_map(|cl| cl.t.gu.iter()).sum();
    assert!((clamped_area - active_area).abs() < 1e-11 * active_area, "film area conservation: {clamped_area} vs {active_area}");
    assert!((total_kh - h_film * active_area).abs() < 1e-11 * h_film * active_area, "conductance conservation: {total_kh} vs {}", h_film * active_area);
    assert!(
        (total_gu - h_film * ambient * active_area).abs() < 1e-11 * h_film * ambient * active_area,
        "ambient flux conservation: {total_gu} vs {}",
        h_film * ambient * active_area
    );
    // Exact 1st and 2nd moments for a linear T across cell planes and absorbed slivers.
    let lin_t = |p: V3| 1.0 + 2.0 * p[0] - 3.0 * p[1] + 4.0 * p[2];
    let mut want_m1 = [0.0; 3];
    let mut want_t2 = 0.0;
    for (f, w) in facets.iter().zip(setup.fixes[1].region.on_surface(&ctx, facets, samples, st.h)).filter(|(_, w)| w.0 > 0.0) {
        for (pt, wt) in six_points(f) {
            let wt = wt * w.0;
            for a in 0..3 {
                want_m1[a] += wt * pt[a];
            }
            let tv = lin_t(pt);
            want_t2 += wt * tv * tv;
        }
    }
    let mut got_m1 = [0.0; 3];
    let mut got_t2 = 0.0;
    for cl in &film_clamps {
        let (ctr, size) = place(&st.grid, &cells.classified[cl.cell]);
        let corners: [V3; 8] = std::array::from_fn(|k| at_xi(ctr, size, crate::element::signs(k)));
        let tv: [f64; 8] = corners.map(lin_t);
        for i in 0..8 {
            for a in 0..3 {
                got_m1[a] += cl.t.gu[i] * corners[i][a] / (h_film * ambient);
            }
            for j in 0..8 {
                got_t2 += tv[i] * cl.t.kh[i * 8 + j] * tv[j] / h_film;
            }
        }
    }
    for a in 0..3 {
        assert!((got_m1[a] - want_m1[a]).abs() < 1e-10 * active_area.max(1.0), "axis {a} flux centroid mismatch: {} vs {}", got_m1[a], want_m1[a]);
    }
    assert!((got_t2 - want_t2).abs() < 1e-10 * want_t2, "linear-field film quadratic energy mismatch: {got_t2} vs {want_t2}");
    // The geometry must exercise both: points on taken slivers, in their own cells, and a
    // 1-point facet rule's 2nd-moment error.
    let classified_at = |idx: [i64; 3]| cells.classified_at(&st, idx);
    let finest = cells.classified.iter().map(|c| c.level).max().unwrap_or(0);
    let mut sliver_pts = 0usize;
    for &(_, ci, p) in holds.film_points.iter().filter(|&&(fi, _, p)| fi == 1 && p[0] > 4.0) {
        sliver_pts += 1;
        assert!(cells.slivers.taken.contains_key(&crate::solve::classify::key(&cells.classified[ci])), "side-face point {p:?} must lie in a taken sliver's own cell");
    }
    assert!(sliver_pts > 0, "expected film quadrature points over taken slivers x > 4.0");
    let mut old_t2 = 0.0;
    for (f, w) in facets.iter().zip(setup.fixes[1].region.on_surface(&ctx, facets, samples, st.h)).filter(|(_, w)| w.0 > 0.0) {
        if let Some((ci, xi)) = crate::occupancy::surface_cell(&cells.classified, &classified_at, &st.grid, finest, w.1, f.normal, &|_| true) {
            let area = f.area * w.0;
            let (ctr, size) = place(&st.grid, &cells.classified[ci]);
            let t_at: f64 = (0..8).map(|k| shape_n(k, xi) * lin_t(at_xi(ctr, size, crate::element::signs(k)))).sum();
            old_t2 += area * t_at * t_at;
        }
    }
    assert!((old_t2 - want_t2).abs() > 1e-4 * want_t2, "test case must show quadratic-energy error under 1-point rule: old={old_t2}, want={want_t2}");

    let measure_partial = |scale: f64| -> f64 {
        let f = film("partial", RegionSel::Field(plane_x_ge(1.37, scale)), ambient, h_film);
        let s = make_setup(Physics::Heat, shape.clone(), 0.1, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], 0.5, vec![f], vec![]);
        let st = Study::new(&s, &ctx).unwrap();
        let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
        let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
        let mut surf = Surfaces::new(&st, &cells);
        let holds = hold_fixes(&st, &cells, &mut surf).unwrap();
        holds.clamps.iter().filter(|cl| cl.fix == 0).map(|cl| cl.vol).sum()
    };
    // Scales stay above `RegionSel::on_surface`'s tie, 1e-9 * h.
    let base = measure_partial(1.0);
    for scale in [1e-4, 1e4, 1e90] {
        let got = measure_partial(scale);
        assert!((got - base).abs() < 1e-9 * base, "scale {scale:e}: partial film area {got} vs {base}");
    }

    let end_film = film("end", face(&shape, [1.0, 0.0, 0.0]), ambient, h_film);
    let cold2 = temperature("cold", RegionSel::Field(plane_x_le(0.1, 1.0)), 20.0);
    let end_setup = make_setup(Physics::Heat, shape, 0.1, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], 0.5, vec![cold2, end_film], vec![]);
    let sol = crate::solve(&end_setup, &ctx).unwrap();
    let r0 = sol.report.reactions[0].1[0];
    let r1 = sol.report.reactions[1].1[0];
    assert!((r0 + r1).abs() < 1e-7 * r1.abs(), "heat imbalance: {r0} + {r1}");
    let area = sol.report.fix_footprints[1].as_ref().unwrap().area;
    let want_q = 100.0 / ((4.014 - 0.1) / (0.1 * 2.4 * 2.4) + 1.0 / (h_film * area));
    assert!((r1 / want_q - 1.0).abs() < 1e-3, "1D heat flux {r1} vs {want_q}");
    let t_mid = sol.value_at([3.99, 0.0, 0.0]).unwrap()[0];
    let t_edge = sol.value_at([3.99, 1.18, 1.18]).unwrap()[0];
    assert!((t_edge - t_mid).abs() < 2e-2 * (t_mid - 20.0), "off-grid end face temperature drift: mid={t_mid}, edge={t_edge}");
}

#[test]
fn face_fix_clips_to_cells_and_lands_over_absorbed_slivers_with_exact_reaction() {
    // x in [4.0, 4.014] is absorbed; the y = -1.2 face fix spans cell planes and the sliver.
    let shape = tagged_box([0.0, -1.2, -1.2], [4.014, 1.2, 1.2], 0.0);
    let ctx = Ctx::new(0.0, vec![]);
    let face_fix = support("bottom", face(&shape, [0.0, -1.0, 0.0]), [true; 3]);
    let mut gt = Graph::new();
    let top_p = gt.constant(-10.0);
    let load = Load { name: "pull".into(), region: face(&shape, [0.0, 1.0, 0.0]), total: [0.0; 3], total_t: None, pressure: Some(Arc::new(Tape::new(&gt, top_p))), torque: None };
    let setup = make_setup(Physics::Elastic { nu: 0.0 }, shape.clone(), 1000.0, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], 0.5, vec![face_fix], vec![load]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
    let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    assert!(!cells.slivers.taken.is_empty(), "expected x in [4.0, 4.014] slivers to be absorbed");
    assert!(cells.slivers.left.is_empty(), "expected no dropped slivers");

    let mut surf = Surfaces::new(&st, &cells);
    let holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let (facets, samples) = surf.sampled(&st, false);
    let active_area: f64 = facets.iter().zip(setup.fixes[0].region.on_surface(&ctx, facets, samples, st.h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| f.area * w.0).sum();
    let traced_area: f64 = holds.held_parts.iter().filter(|p| p.fix == 0).flat_map(|p| &p.traces).map(|t| t.w).sum();
    assert!((traced_area - active_area).abs() < 1e-11 * active_area, "face fix area conservation: {traced_area} vs {active_area}");
    let taken = |ci: usize| cells.slivers.taken.contains_key(&crate::solve::classify::key(&cells.classified[ci]));
    let sliver_traces: usize = holds.held_parts.iter().filter(|p| p.fix == 0 && taken(p.cell)).map(|p| p.traces.len()).sum();
    assert!(sliver_traces > 0, "expected face fix traces on taken slivers' own cells");

    let sol = crate::solve(&setup, &ctx).unwrap();
    let applied = sol.report.applied[0].1;
    let react = sol.report.reactions[0].1;
    let err = v3::norm(v3::add(applied, react)) / v3::norm(applied);
    assert!(err < 1e-7, "face fix reaction imbalance {err:e}: applied={applied:?}, react={react:?}");
    let uy_mid = sol.value_at([2.0, 1.2, 0.0]).unwrap()[1];
    let uy_sliver = sol.value_at([3.99, 1.2, 0.0]).unwrap()[1];
    assert!((uy_mid - 0.024).abs() < 1e-4, "mid uy {uy_mid} vs 0.024");
    assert!((uy_sliver - 0.024).abs() < 2e-4, "sliver-edge uy {uy_sliver} vs 0.024");

    let cold = temperature("cold", RegionSel::Field(plane_x_le(0.1, 1.0)), 20.0);
    let hot_face = temperature("hot", face(&shape, [1.0, 0.0, 0.0]), 120.0);
    let heat_setup = make_setup(Physics::Heat, shape, 0.1, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], 0.5, vec![cold, hot_face], vec![]);
    let hsol = crate::solve(&heat_setup, &ctx).unwrap();
    let hr0 = hsol.report.reactions[0].1[0];
    let hr1 = hsol.report.reactions[1].1[0];
    assert!((hr0 + hr1).abs() < 1e-7 * hr1.abs(), "thermal face fix imbalance: {hr0} + {hr1}");
    let want_cond = 0.1 * (2.4 * 2.4) * 100.0 / (4.014 - 0.1);
    assert!((hr1 / want_cond - 1.0).abs() < 1e-2, "1D conduction {hr1} vs {want_cond}");
    let want_t = 20.0 + 100.0 * (3.99 - 0.1) / (4.014 - 0.1);
    let ht_mid = hsol.value_at([3.99, 0.0, 0.0]).unwrap()[0];
    let ht_off = hsol.value_at([3.99, 0.9, 0.0]).unwrap()[0];
    assert!((ht_mid - want_t).abs() < 0.5, "held face mid temp {ht_mid} vs {want_t}");
    assert!((ht_off - ht_mid).abs() < 1e-2 * (ht_mid - 20.0), "held face off-grid drift: mid={ht_mid}, off={ht_off}");

    let tilted = tagged_box([-1.7, -0.9, -0.9], [1.7, 0.9, 0.9], 15f64.to_radians());
    let n_tilted = [15f64.to_radians().cos(), 15f64.to_radians().sin(), 0.0];
    let tilted_fix = temperature("end_fix", face(&tilted, n_tilted), 100.0);
    let tilted_film = film("other_film", face(&tilted, n_tilted.map(|v| -v)), 20.0, 0.001);
    let t_setup = make_setup(Physics::Heat, tilted, 0.1, [-2.5, -2.5, -1.5], [2.5, 2.5, 1.5], 0.5, vec![tilted_fix, tilted_film], vec![]);
    let t_st = Study::new(&t_setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&t_st).unwrap();
    let t_cells = crate::solve::settle::settle(&t_st, cur, false, false, &[], &[]).unwrap();
    let mut t_surf = Surfaces::new(&t_st, &t_cells);
    let t_holds = hold_fixes(&t_st, &t_cells, &mut t_surf).unwrap();
    let (t_facets, t_samples) = t_surf.sampled(&t_st, false);
    let want_fix: f64 = t_facets.iter().zip(t_setup.fixes[0].region.on_surface(&ctx, t_facets, t_samples, t_st.h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| f.area * w.0).sum();
    let got_fix: f64 = t_holds.held_parts.iter().filter(|p| p.fix == 0).flat_map(|p| &p.traces).map(|t| t.w).sum();
    assert!((got_fix - want_fix).abs() < 1e-11 * want_fix, "tilted face fix area: {got_fix} vs {want_fix}");
    let (t_facets, t_samples) = t_surf.conforming_sampled(&t_st);
    let want_film: f64 = t_facets.iter().zip(t_setup.fixes[1].region.on_surface(&ctx, t_facets, t_samples, t_st.h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| f.area * w.0).sum();
    let got_film: f64 = t_holds.clamps.iter().filter(|cl| cl.fix == 1).map(|cl| cl.vol).sum();
    assert!((got_film - want_film).abs() < 1e-11 * want_film, "tilted film area: {got_film} vs {want_film}");
}

#[test]
fn contact_per_point_volume_projection_and_sharp_edge_normal() {
    // 45° box; with u_x = 0.01 x held, contact u . n = 0 forces u_y = -0.01 x at every
    // quadrature point, not the facet centroid's.
    let ctx = Ctx::new(0.0, vec![]);
    let angle = std::f64::consts::FRAC_PI_4;
    let shape = tagged_box([-1.0, -1.0, -0.5], [1.0, 1.0, 0.5], angle);
    let inv_s2 = std::f64::consts::FRAC_1_SQRT_2;
    let n_plus = [inv_s2, inv_s2, 0.0];

    let ux_tape = {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let k = g.constant(0.01);
        let root = g.bin(BinOp::Mul, k, x);
        Arc::new(Tape::new(&g, root))
    };
    let all_x = {
        let mut g = Graph::new();
        let c = g.constant(-1.0);
        Arc::new(Tape::new(&g, c))
    };
    let make_z_hold = || support("z_hold", RegionSel::Field(all_x.clone()), [false, false, true]);
    let mut x_vol = field_fix("x_vol", all_x.clone());
    x_vol.value[0] = Held::Field(ux_tape.clone());
    let make_contact = || normal_contact("contact", face(&shape, n_plus));
    let setup = make_setup(Physics::Elastic { nu: 0.0 }, shape.clone(), 1000.0, [-2.0, -2.0, -1.0], [2.0, 2.0, 1.0], 0.5, vec![make_z_hold(), x_vol, make_contact()], vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
    let cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let (facets, samples) = surf.sampled(&st, false);
    let active_area: f64 = facets.iter().zip(setup.fixes[2].region.on_surface(&ctx, facets, samples, st.h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| f.area * w.0).sum();
    let traced_area: f64 = holds.held_parts.iter().filter(|p| p.fix == 2).flat_map(|p| &p.traces).map(|t| t.w).sum();
    assert!((traced_area - active_area).abs() < 1e-4 * active_area, "contact area mismatch: {traced_area} vs {active_area}");
    let mut checked = 0usize;
    for part in holds.held_parts.iter().filter(|p| p.fix == 2) {
        let (ctr, size) = place(&st.grid, &cells.classified[part.cell]);
        for t in &part.traces {
            checked += 1;
            let p = at_xi(ctr, size, t.xi);
            assert!(v3::dot(t.n, n_plus) > ON_SURFACE, "contact trace normal flipped near edge: {:?}", t.n);
            assert!(t.p[0][0].abs() < 1e-12 && (t.p[1][1] - 1.0).abs() < 1e-12 && t.p[2][2].abs() < 1e-12, "expected y-only projector, got {:?}", t.p);
            let want_uy = -0.01 * p[0];
            assert!((t.v[1] - want_uy).abs() < 1e-10, "at p={p:?}: expected v[1]={want_uy}, got {}", t.v[1]);
        }
    }
    assert!(checked > 0);
    let sol = crate::solve(&setup, &ctx).unwrap();
    for x in [0.3, 0.7, 1.1] {
        let y = std::f64::consts::SQRT_2 - x - 0.02;
        let u = sol.value_at([x, y, 0.0]).unwrap();
        assert!((u[0] - 0.01 * x).abs() < 1e-4, "u_x at ({x},{y}): {} vs {}", u[0], 0.01 * x);
        assert!((u[1] - (-0.01 * x)).abs() < 2e-4, "u_y at ({x},{y}): {} vs {}", u[1], -0.01 * x);
    }

    // Near sharp edges, points keep the facet's own normal and lose no area.
    let box_shape = tagged_box([0.0, -1.0, -1.0], [2.0, 1.0, 1.0], 0.0);
    let box_contact = normal_contact("top_contact", face(&box_shape, [0.0, 1.0, 0.0]));
    let box_setup = make_setup(Physics::Elastic { nu: 0.0 }, box_shape, 1000.0, [-0.5, -1.5, -1.5], [2.5, 1.5, 1.5], 0.5, vec![box_contact], vec![]);
    let bst = Study::new(&box_setup, &ctx).unwrap();
    let (bcur, _, _, _) = crate::solve::classify::classify(&bst).unwrap();
    let bcells = crate::solve::settle::settle(&bst, bcur, false, false, &[], &[]).unwrap();
    let mut bsurf = Surfaces::new(&bst, &bcells);
    let bholds = hold_fixes(&bst, &bcells, &mut bsurf).unwrap();
    let (bfacets, bsamples) = bsurf.sampled(&bst, false);
    let b_active: f64 = bfacets.iter().zip(box_setup.fixes[0].region.on_surface(&ctx, bfacets, bsamples, bst.h)).filter(|(_, w)| w.0 > 0.0).map(|(f, w)| f.area * w.0).sum();
    let b_traced: f64 = bholds.held_parts.iter().filter(|p| p.fix == 0).flat_map(|p| &p.traces).map(|t| t.w).sum();
    assert!((b_traced - b_active).abs() < 1e-11 * b_active, "sharp-edge contact must conserve area: {b_traced} vs {b_active}");
    for t in bholds.held_parts.iter().filter(|p| p.fix == 0).flat_map(|p| &p.traces) {
        assert!(t.n[1] > ON_SURFACE, "sharp-edge contact trace normal flipped: {:?}", t.n);
    }

    // x <= 0.7 splits contact facets: y-only projector inside, full normal outside.
    let mut x_half = field_fix("x_half", plane_x_le(0.7, 1.0));
    x_half.value[0] = Held::Field(ux_tape);
    let setup_straddle =
        make_setup(Physics::Elastic { nu: 0.0 }, shape.clone(), 1000.0, [-2.0, -2.0, -1.0], [2.0, 2.0, 1.0], 0.5, vec![make_z_hold(), x_half, make_contact()], vec![]);
    let st2 = Study::new(&setup_straddle, &ctx).unwrap();
    let (cur2, _, _, _) = crate::solve::classify::classify(&st2).unwrap();
    let cells2 = crate::solve::settle::settle(&st2, cur2, false, false, &[], &[]).unwrap();
    let mut surf2 = Surfaces::new(&st2, &cells2);
    let holds2 = hold_fixes(&st2, &cells2, &mut surf2).unwrap();
    let (mut inside_ct, mut outside_ct) = (0usize, 0usize);
    for part in holds2.held_parts.iter().filter(|p| p.fix == 2) {
        let (ctr, size) = place(&st2.grid, &cells2.classified[part.cell]);
        for t in &part.traces {
            let p = at_xi(ctr, size, t.xi);
            if p[0] < 0.69 {
                inside_ct += 1;
                assert!(t.p[0][0].abs() < 1e-12 && (t.p[1][1] - 1.0).abs() < 1e-12, "inside straddle at {p:?}: {:?}", t.p);
                assert!((t.v[1] - (-0.01 * p[0])).abs() < 1e-10, "inside straddle v[1] at {p:?}: {}", t.v[1]);
            } else if p[0] > 0.71 {
                outside_ct += 1;
                assert!((t.p[0][0] - 0.5).abs() < 1e-6 && (t.p[1][1] - 0.5).abs() < 1e-6, "outside straddle at {p:?}: {:?}", t.p);
            }
        }
    }
    assert!(inside_ct > 0 && outside_ct > 0, "expected straddling traces on both sides: inside={inside_ct}, outside={outside_ct}");
}

/// A film's terms are summed cell by cell as its points land, not held to be sorted: one clamp a
/// cell, in the cells' order. Of the points themselves, only those in a cell keeping free material
/// beside a hold are read again (`connect`), and only those are kept past the held cells.
#[test]
fn a_films_points_are_summed_as_they_land_and_kept_only_beside_a_hold() {
    let shape = tagged_box([0.0, -1.2, -1.2], [4.014, 1.2, 1.2], 0.0);
    let ctx = Ctx::new(0.0, vec![]);
    let cold = temperature("cold", RegionSel::Field(plane_x_le(0.1, 1.0)), 20.0);
    let side_film = film("side", face(&shape, [0.0, 1.0, 0.0]), 120.0, 0.001);
    let setup = make_setup(Physics::Heat, shape.clone(), 0.1, [-0.5, -1.5, -1.5], [4.5, 1.5, 1.5], 0.5, vec![cold, side_film], vec![]);
    let st = Study::new(&setup, &ctx).unwrap();
    let (cur, _, _, _) = crate::solve::classify::classify(&st).unwrap();
    let mut cells = crate::solve::settle::settle(&st, cur, false, false, &[], &[]).unwrap();
    let mut surf = Surfaces::new(&st, &cells);
    let mut holds = hold_fixes(&st, &cells, &mut surf).unwrap();
    let film_cells: Vec<usize> = holds.clamps.iter().filter(|cl| cl.fix == 1).map(|cl| cl.cell).collect();
    assert!(film_cells.len() > 8 && film_cells.is_sorted_by(|a, b| a < b), "one clamp a cell, ascending: {film_cells:?}");
    // Every cell a point landed in has its clamp, and no other has.
    let mut landed: Vec<usize> = holds.film_points.iter().map(|p| p.1).collect();
    let points = landed.len();
    landed.sort_unstable();
    landed.dedup();
    assert_eq!(landed, film_cells);
    assert!(points > 4 * film_cells.len(), "{points} points over {} cells", film_cells.len());
    let held = crate::solve::held::held_cells_setup(&st, &mut cells, &mut holds).unwrap();
    assert!(!holds.film_points.is_empty() && holds.film_points.len() < points / 2, "{} of {points} points kept", holds.film_points.len());
    assert!(holds.film_points.iter().all(|p| held.free_material.contains_key(&p.1)));
    // All of them: those of every film cell keeping free material beside the cold end.
    let beside: Vec<usize> = film_cells.iter().copied().filter(|ci| held.free_material.contains_key(ci)).collect();
    let mut kept: Vec<usize> = holds.film_points.iter().map(|p| p.1).collect();
    kept.sort_unstable();
    kept.dedup();
    assert_eq!(kept, beside);
}
