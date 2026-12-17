use super::*;
use ink_ext as ink;

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_held_claims_band_covers_its_finest_reading_wherever_the_edge_falls() {
    let study = |shape: &str, wall: &str| match shape {
        "plate" => {
            format!("(study s (shape (move (box 20 10 1) 10 0 0)) (elastic (E 68900MPa) (nu 0.33) (yield 240MPa)) (fix wall {wall}) (load tip (force 0 0 -1N) (region (- 19.5 x)))")
        }
        _ => {
            format!("(study s (shape (move (box 20 2 2) 10 0 0)) (elastic (E 68900MPa) (nu 0.33) (yield 240MPa)) (fix wall {wall}) (load tip (force 0 0 -10N) (region (- 19.5 x)))")
        }
    };
    let free = [0.4, 0.2, 0.1, 0.05, 0.025, 2.5e-3, 2.5e-7, 0.0];
    let mut cases: Vec<(&str, String)> = Vec::new();
    for shape in ["bar", "plate"] {
        for tilt in [0.0, 1e-3] {
            cases.extend(free.iter().map(|f| (shape, format!("(- (+ x (* {tilt} y)) {})", 1.0 - f * 0.5))));
        }
    }
    cases.extend(free.iter().map(|f| ("cylinder", format!("(- (len2 x z) {})", 1.5 - f * 0.5))));
    let (mut unknown, mut read) = (0, 0);
    for (shape, wall) in &cases {
        let s = study(shape, wall);
        let claims = if *shape == "bar" { "(require d (max-displacement s < 1000mm))\n(require st (max-stress s < 1000MPa))" } else { "(require d (max-displacement s < 1000mm))" };
        let (coarse, finest) = if *shape == "plate" { ([1.0, 0.5], 0.25) } else { ([2.0, 0.25], 0.125) };
        let fine: Vec<(String, f64)> = checks(&format!("{s} (res {finest}))\n{claims}")).into_iter().map(|(n, c)| (n, claim_band(&c).unwrap().0)).collect();
        for res in coarse {
            for (name, c) in checks(&format!("{s} (res {res}))\n{claims}")) {
                let truth = fine.iter().find(|f| f.0 == name).unwrap().1;
                match claim_band(&c) {
                    Ok((v, lo, hi)) => {
                        read += 1;
                        assert!(lo <= truth && truth <= hi, "{shape} {wall}, (res {res}): {name} {v} in [{lo}, {hi}] against {truth}");
                    }
                    Err(e) => {
                        unknown += 1;
                        assert!(c.status == ink::claims::Status::Unknown, "{shape} {wall}, (res {res}): {name} {:?} ({e}) and not unknown", c.status);
                    }
                }
            }
        }
    }
    eprintln!("{read} claims read, {unknown} unknown");
    let (mut unknown, mut read) = (0, 0);
    let mut exact = |what: &str, src: String, truth: f64| {
        for (_, c) in checks(&src) {
            match claim_band(&c) {
                Ok((v, lo, hi)) => {
                    read += 1;
                    assert!(lo <= truth && truth <= hi, "{what}: {v} in [{lo}, {hi}] against {truth}");
                }
                Err(e) => {
                    unknown += 1;
                    assert!(c.status == ink::claims::Status::Unknown, "{what}: {:?} ({e}) and not unknown", c.status);
                }
            }
        }
    };
    for (long, edges) in [(20.0, &[0.05, 0.1, 0.13, 1.0, 1.25][..]), (6.0, &[0.05, 0.1, 0.13][..])] {
        for res in [0.1, 0.2, 0.4] {
            for &x0 in edges {
                let bar = |physics: &str, hold: &str, load: &str, claim: &str| {
                    format!("(def bar (move (box {long} 2 2) {} 0 0))\n(study s (shape bar) {physics} {hold} {load} (res {res}))\n(require c {claim})", long / 2.0)
                };
                let pull = bar(
                    "(elastic (E 1000MPa) (nu 0))",
                    &format!("(fix wall (- x {x0}))"),
                    "(load tip (pressure -10MPa) (region (face bar (normal 1 0 0))))",
                    "(max-displacement s < 1000mm)",
                );
                exact(&format!("bar {long} pulled, held at {x0}, (res {res})"), pull, 0.01 * (long - x0));
                if long == 20.0 {
                    let heat = bar(
                        "(heat (k 0.2W/m/K))",
                        &format!("(temperature cold (- x {x0}) 20degC)"),
                        &format!("(source end (power 1mW) (region (- {} x)))", long - 0.5),
                        "(max-temperature s < 1000degC)",
                    );
                    exact(&format!("bar heated, held at {x0}, (res {res})"), heat, 20.0 + 1.25 * (long - 0.5 - x0) + 1.25 * 0.25);
                }
            }
        }
    }
    eprintln!("against the exact: {read} claims read, {unknown} unknown");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_hold_slab_claims_band_holds_its_truth_or_says_why() {
    let slabs = [
        (5.1619, 0.0174),
        (5.3255, 0.0131),
        (5.2679, 0.0385),
        (5.029, 0.0648),
        (5.0187, 0.0494),
        (5.0349, 0.014),
        (5.2123, 0.2104),
        (5.0619, 0.0228),
        (5.3137, 0.3283),
        (5.2886, 0.0431),
        (5.4881, 0.0119),
        (5.4292, 0.0291),
        (5.0721, 0.0154),
        (5.1542, 0.2022),
        (5.0904, 0.0852),
        (5.3195, 0.0394),
        (5.2739, 0.0126),
        (5.0298, 0.0214),
        (5.3402, 0.0483),
        (5.1571, 0.0865),
        (5.2266, 0.0302),
        (5.3972, 0.1313),
        (5.122, 0.083),
        (5.2626, 0.2513),
        (5.3647, 0.0289),
        (5.4901, 0.0154),
        (5.2091, 0.1627),
        (5.076, 0.0606),
        (5.0196, 0.1173),
        (5.3823, 0.0826),
        (5.4377, 0.0318),
        (5.3476, 0.0893),
        (5.2899, 0.0537),
        (5.42, 0.3247),
        (5.237, 0.1155),
        (5.0303, 0.1326),
        (5.3236, 0.3881),
        (5.411, 0.0285),
        (5.1929, 0.1174),
        (5.0113, 0.0548),
        (5.084, 0.0154),
        (5.0295, 0.1695),
        (5.0647, 0.0249),
        (5.1955, 0.2479),
        (5.0403, 0.0523),
        (5.2747, 0.2591),
        (5.4096, 0.2412),
        (5.1392, 0.0462),
        (5.1794, 0.2598),
        (5.4789, 0.0174),
        (5.0881, 0.0235),
        (5.1167, 0.0597),
        (5.2946, 0.0263),
        (5.002, 0.0468),
        (5.1846, 0.0806),
        (5.4765, 0.1273),
        (5.2577, 0.0973),
        (5.3381, 0.0122),
        (5.4498, 0.177),
        (5.4373, 0.1891),
        (5.1962, 0.0435),
        (5.0518, 0.1035),
        (5.0311, 0.0128),
        (5.1044, 0.0182),
        (5.17, 0.0121),
        (5.0001, 0.0175),
        (5.0507, 0.0382),
        (5.0128, 0.2506),
        (5.307, 0.0173),
        (5.1261, 0.036),
        (5.1821, 0.0157),
        (5.4245, 0.3881),
        (5.233, 0.0594),
        (5.0429, 0.0146),
        (5.1713, 0.0265),
        (5.4144, 0.0181),
        (5.0115, 0.3323),
        (5.2641, 0.0172),
        (5.2716, 0.011),
        (5.2641, 0.3678),
        (5.4317, 0.13),
        (5.1306, 0.0386),
        (5.0835, 0.1718),
        (5.2663, 0.1764),
        (5.1648, 0.0227),
        (5.4058, 0.3766),
        (5.4263, 0.1949),
        (5.4092, 0.1527),
        (5.1134, 0.0673),
        (5.1778, 0.0111),
        (5.014, 0.028),
        (5.1296, 0.1282),
        (5.4783, 0.0519),
        (5.4685, 0.3809),
        (5.4775, 0.0383),
        (5.1102, 0.0231),
        (5.0984, 0.0212),
        (5.312, 0.2757),
        (5.4202, 0.0585),
        (5.3265, 0.1903),
        (5.0424, 0.114),
        (5.4549, 0.1785),
        (5.3751, 0.0582),
        (5.0893, 0.1831),
        (5.1663, 0.1911),
        (5.4858, 0.043),
        (5.2007, 0.3272),
        (5.3624, 0.0187),
        (5.0635, 0.0175),
        (5.4524, 0.1952),
        (5.0731, 0.2101),
        (5.4902, 0.1126),
        (5.1752, 0.0755),
        (5.0655, 0.0105),
        (5.4854, 0.1095),
        (5.2633, 0.3117),
        (5.2169, 0.2482),
        (5.4131, 0.0218),
        (5.1259, 0.0294),
        (5.1203, 0.0868),
        (5.1297, 0.0468),
        (5.0655, 0.2858),
        (5.1769, 0.0541),
        (5.2917, 0.2798),
        (5.2103, 0.294),
        (5.2508, 0.0709),
        (5.2618, 0.0107),
        (5.2201, 0.0196),
        (5.002, 0.19),
        (5.0862, 0.0572),
        (5.3626, 0.0777),
        (5.163, 0.0675),
        (5.2777, 0.1798),
        (5.0531, 0.0788),
        (5.1242, 0.0277),
        (5.3861, 0.0649),
        (5.2809, 0.1644),
        (5.4562, 0.0512),
        (5.3063, 0.0644),
        (5.2561, 0.1283),
    ];
    let (mut read, mut unknown, mut refused) = (0, 0, 0);
    for (c, w) in slabs {
        let src = format!(
            "(def bar (move (box 20 4 4) 10 0 0))\n(study s (shape bar) (elastic (E 1000MPa) (nu 0)) (fix wall (- (abs (- x {c})) {w})) (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))\n(require d (max-displacement s < 1000mm))"
        );
        let truth = 0.01 * (20.0 - c - w);
        let mut v = toleranced(&src, &[]).unwrap();
        match ink::claims::run_asserts(&mut v, None, false, ink::claims::ClaimOptions::default()) {
            Err(e) => {
                refused += 1;
                assert!(e.message.contains("holds a slab of the part thinner than its cells resolve"), "c {c}, w {w}: {}", e.message);
            }
            Ok(r) => match claim_band(&r.asserts[0].check) {
                Ok((x, lo, hi)) => {
                    read += 1;
                    assert!(lo <= truth && truth <= hi, "c {c}, w {w}: {x} in [{lo}, {hi}] against {truth}");
                }
                Err(e) => {
                    unknown += 1;
                    assert!(r.asserts[0].check.status == ink::claims::Status::Unknown, "c {c}, w {w}: {e}");
                }
            },
        }
    }
    eprintln!("{read} read, {unknown} unknown, {refused} refused");
    assert!(read >= 60, "expected at least 60 of 140 random hold slabs to settle, got {read} read, {unknown} unknown, {refused} refused");
}

#[test]
fn a_cell_two_regions_hold_is_free_outside_both() {
    let src = |plane: &str| {
        format!(
            "(body p (shape (move (box 40 1 10) 20 0.5 0)))
(study plate (shape (shape-of p)) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (- x 0.5)) (fix plane {plane} (dofs y))
  (load tip (force 0 0 -10N) (region (- 39.5 x))))"
        )
    };
    let s = solve(&src("(- y 0.25)"), "plate", 1.0);
    let tip = s.max_nodal().unwrap().value;
    let apart = solve(&src("(max (- y 0.25) (- 0.5 x))"), "plate", 1.0).max_nodal().unwrap().value;
    assert!((1.18..1.29).contains(&tip) && (tip / apart - 1.0).abs() < 1e-8 && imbalance(&s) < 1e-6, "{tip}, {apart} with the plane apart");
}

#[test]
fn a_clamp_holds_the_same_held_again_or_as_three_fixes_of_one_axis() {
    let tip = |fixes: &str| {
        let src = format!("(def bar (box 20 2 2))\n(study s (shape bar) (elastic (E 1000MPa) (nu 0.3)) {fixes} (load tip (force 0 0 -1N) (region (- 9.5 x))))");
        solve(&src, "s", 0.5).max_nodal().unwrap().value
    };
    let alone = tip("(fix clamp (+ x 8.75))");
    for fixes in ["(fix clamp (+ x 8.75)) (fix again (+ x 8.75) (dofs y))", "(fix cx (+ x 8.75) (dofs x)) (fix cy (+ x 8.75) (dofs y)) (fix cz (+ x 8.75) (dofs z))"] {
        let t = tip(fixes);
        assert!((t / alone - 1.0).abs() < 1e-8, "{fixes}: {t}, alone {alone}");
    }
}

#[test]
fn two_fixes_turning_on_one_pivot_match_one_fix_and_settle() {
    let src = |fixes: &str| {
        format!(
            "(def bar (box 20 2 2))\n(study s (shape bar) (elastic (E 1000MPa) (nu 0.3)) {fixes}
  (fix floor (max (+ z 0.75) (- -8.75 x)) (dofs z) (support)) (fix guide (- 9 x) (dofs y) (support)) (load mid (force 0 -1N 0) (region (- (abs x) 0.5))) (res 0.5))
(require stiff (max-displacement s < 1))"
        )
    };
    let one_src = src("(fix pxy (+ x 8.75) (dofs x y) (pivot (at -10 0 0) (axis 0 0 1)) (rigid))");
    let two_src = src("(fix px (+ x 8.75) (dofs x) (pivot (at -10 0 0) (axis 0 0 1)) (rigid)) (fix py (+ x 8.75) (dofs y) (pivot (at -10 0 0) (axis 0 0 1)) (rigid))");
    let (s_one, s_two) = (solve(&one_src, "s", 0.5), solve(&two_src, "s", 0.5));
    assert!(s_two.report.incomplete.is_empty(), "{:?}", s_two.report.incomplete);
    let (d_one, d_two) = (s_one.max_nodal().unwrap().value, s_two.max_nodal().unwrap().value);
    // Two independent pivots couple across shared material via elastic shear (0.05856 vs 0.05847 mm for one rigid DOF).
    assert!((d_one / 0.0585 - 1.0).abs() < 0.01 && (d_two / d_one - 1.0).abs() < 2e-3 && d_two > d_one, "one {d_one}, two {d_two}");
    assert!((s_two.report.energy / s_one.report.energy - 1.0).abs() < 2e-3, "energy one {}, two {}", s_one.report.energy, s_two.report.energy);
    assert!(imbalance(&s_two) < 1e-6 && moment_imbalance(&s_two) < 1e-6, "balance {} {}", imbalance(&s_two), moment_imbalance(&s_two));
    // Sum of px + py reactions matches combined pxy reaction (force and moment).
    let r_one = s_one.report.reactions[0].1;
    let r_two: [f64; 3] = std::array::from_fn(|d| s_two.report.reactions[0].1[d] + s_two.report.reactions[1].1[d]);
    assert!((0..3).all(|d| (r_one[d] - r_two[d]).abs() < 1e-3), "reactions one {r_one:?}, two {r_two:?}");
    let (_, one) = &checks(&one_src)[0];
    let (_, two) = &checks(&two_src)[0];
    assert!(one.status == ink::claims::Status::Holds && (measured(one).unwrap() / 0.0585 - 1.0).abs() < 0.01, "{one:?}");
    assert!(two.status == ink::claims::Status::Holds && (measured(two).unwrap() / measured(one).unwrap() - 1.0).abs() < 1e-2, "{two:?}");
}

#[test]
fn overlapping_rigid_free_motion_and_fixed_value_fixes_balance_and_couple() {
    // 1. Mixed free-motion + fixed-value overlap on different axes (X slides rigidly, Y moved to 0.05 mm, Z held at 0):
    //    all 3 axes held by different fixes on shared material, with exact force and moment balance.
    let mixed = "(def bar (box 20 2 2))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix sx (+ x 8.75) (dofs x) (slide 1 0 0) (rigid))
  (fix my (+ x 8.75) (dofs y) (move 0 0.05 0))
  (fix fz (+ x 8.75) (dofs z))
  (fix stop (- 9 x) (dofs x) (support))
  (load push (force 2N -1N 0) (region (- (abs x) 0.5))) (res 0.5))";
    let combined = "(def bar (box 20 2 2))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix sxyz (+ x 8.75) (dofs x y z) (move 0 0.05 0) (slide 1 0 0) (rigid))
  (fix stop (- 9 x) (dofs x) (support))
  (load push (force 2N -1N 0) (region (- (abs x) 0.5))) (res 0.5))";
    let (sm, sc) = (solve(mixed, "s", 0.5), solve(combined, "s", 0.5));
    assert!(sm.report.incomplete.is_empty(), "{:?}", sm.report.incomplete);
    assert!((sm.max_nodal().unwrap().value / sc.max_nodal().unwrap().value - 1.0).abs() < 1e-6, "{} vs {}", sm.max_nodal().unwrap().value, sc.max_nodal().unwrap().value);
    assert!(imbalance(&sm) < 1e-6 && moment_imbalance(&sm) < 1e-6, "mixed balance {} {}", imbalance(&sm), moment_imbalance(&sm));
    // Sum of sx + my + fz reactions equals sxyz reaction.
    let r_sum: [f64; 3] = std::array::from_fn(|d| (0..3).map(|i| sm.report.reactions[i].1[d]).sum());
    let r_ref = sc.report.reactions[0].1;
    assert!((0..3).all(|d| (r_sum[d] - r_ref[d]).abs() < 1e-6), "reactions {r_sum:?} vs {r_ref:?}");

    // 2. Two rigid moving fixes sharing the SAME axis (X) on overlapping material:
    //    their free motions tie directly without stiffening free material, and reactions balance.
    let same_axis = "(def bar (box 20 2 2))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix p1 (+ x 8.75) (dofs x) (pivot (at -10 0 0) (axis 0 0 1)) (rigid))
  (fix p2 (+ x 9.0) (dofs x y) (pivot (at -10 0 0) (axis 0 0 1)) (rigid))
  (fix floor (max (+ z 0.75) (- -8.75 x)) (dofs z) (support))
  (fix guide (- 9 x) (dofs y) (support))
  (load mid (force 0 -1N 0) (region (- (abs x) 0.5))) (res 0.5))";
    let ss = solve(same_axis, "s", 0.5);
    assert!(ss.report.incomplete.is_empty() && ss.report.converged, "{:?}", ss.report);
    assert!(imbalance(&ss) < 1e-6 && moment_imbalance(&ss) < 1e-6, "same-axis balance {} {}", imbalance(&ss), moment_imbalance(&ss));
    // The two tied pivots turn by the same angle.
    let a1 = ss.report.free_motions[0].1[0].1;
    let a2 = ss.report.free_motions[1].1[0].1;
    assert!((a1 / a2 - 1.0).abs() < 1e-3, "tied pivot angles {a1} vs {a2}");

    // 3. Coupled rigid moving fixes with a symmetry mirror (exercises odd-sector buckling restriction).
    let mirrored = "(def bar (move (box 20 2 1) 0 0 0.5))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (mirror sym z 0)
  (fix px (+ x 8.75) (dofs x) (pivot (at -10 0 0) (axis 0 0 1)) (rigid))
  (fix py (+ x 8.75) (dofs y) (pivot (at -10 0 0) (axis 0 0 1)) (rigid))
  (fix guide (- 9 x) (dofs y) (support))
  (load mid (force 0 -0.5N 0) (region (- (abs x) 0.5))) (res 0.5))";
    let smir = solve(mirrored, "s", 0.5);
    assert!(smir.report.incomplete.is_empty() && smir.report.converged, "{:?}", smir.report);
    assert!(imbalance(&smir) < 1e-6 && moment_imbalance(&smir) < 1e-6);
    assert!(smir.report.buckle.as_ref().and_then(|b| b.answer()).is_some(), "{:?}", smir.report.buckle);
}

#[test]
fn thin_hold_slabs_settle_soundly_for_tension_and_bending() {
    // Pulled bar held over thin slabs thinner than 2 cells (resolved cleanly across grids, truth inside band).
    for (c, w) in [(5.0196, 0.1173), (5.002, 0.19), (5.0115, 0.3323)] {
        let src = format!(
            "(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- (abs (- x {c})) {w}))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))
(require d (max-displacement s < 1000mm))"
        );
        let truth = 0.01 * (20.0 - c - w);
        let ck = checks(&src).remove(0).1;
        let (v, lo, hi) = claim_band(&ck).unwrap_or_else(|e| panic!("c {c}, w {w}: {e} ({ck:?})"));
        assert!(ck.status == ink::claims::Status::Holds && lo <= truth && truth <= hi, "c {c}, w {w}: {v} in [{lo}, {hi}] against {truth}");
    }
    // Bending cantilever (nu 0.3) held over a thin slab matches the one-sided clamp truth inside its band.
    let (c, w) = (5.08, 0.12);
    let bend = format!(
        "(def bar (move (box 20 2 2) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- (abs (- x {c})) {w}))
  (load tip (force 0 0 -1N) (region (- 19.5 x))) (res 0.5))
(require d (max-displacement s < 1000mm))"
    );
    let ref_src = format!(
        "(def bar (move (box 20 2 2) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- x {}))
  (load tip (force 0 0 -1N) (region (- 19.5 x))) (res 0.25))",
        c + w
    );
    let truth = solve(&ref_src, "s", 0.25).max_nodal().unwrap().value;
    let ck = checks(&bend).remove(0).1;
    let (v, lo, hi) = claim_band(&ck).unwrap_or_else(|e| panic!("bend: {e} ({ck:?})"));
    assert!(ck.status == ink::claims::Status::Holds && lo <= truth && truth <= hi, "bend: {v} in [{lo}, {hi}] against {truth}");
}

#[test]
fn a_sum_of_runs_reads_their_sum_inside_held_material() {
    let study = |name: &str, force: &str| {
        format!("(study {name} (shape bar) (elastic (E 1000MPa) (nu 0.3)) (fix end (+ x 9.5)) (fix guide (+ x 8.75) (dofs y)) (load tip (force {force}) (region (- 9.5 x))))")
    };
    let src = format!("(def bar (box 20 2 2))\n{}\n{}", study("a", "1N 0 0"), study("b", "0 0 -1N"));
    let (a, b) = (solve(&src, "a", 0.5), solve(&src, "b", 0.5));
    let mut sum = a.clone();
    assert!(sum.set_sum(&[(1.0, &a), (2.0, &b)]));
    for n in 0..a.u.len() / 3 {
        let (s, x, y) = (sum.nodal(n), a.nodal(n), b.nodal(n));
        assert!((0..3).all(|d| (s[d] - x[d] - 2.0 * y[d]).abs() <= 1e-12 * (1.0 + s[d].abs())), "node {n}: {s:?}, the runs {x:?} and {y:?}");
    }
    for (combined, one, two) in [
        (&sum.report.applied_moments, &a.report.applied_moments, &b.report.applied_moments),
        (&sum.report.reaction_moments, &a.report.reaction_moments, &b.report.reaction_moments),
    ] {
        assert!(!combined.is_empty());
        for ((s, x), y) in combined.iter().zip(one).zip(two) {
            assert!((0..3).all(|d| (s[d] - x[d] - 2.0 * y[d]).abs() < 1e-10), "{s:?} against {x:?} + 2 * {y:?}");
        }
    }
}

#[test]
fn a_held_temperature_conducts_its_flux_and_reads_as_held() {
    let src = "(body b (shape (rotate-z (move (box 10 10 10) 0 0 5) 20)))
(study hot (shape (shape-of b)) (heat (k 0.2W/m/K))
  (temperature base (- z 2.1) 100degC) (temperature top (- 7.9 z) 20degC))";
    let s = solve(src, "hot", 0.5);
    let q = s.report.reactions.iter().find(|r| r.0 == "base").unwrap().1[0];
    let want = 2e-4 * 100.0 * 80.0 / 5.8;
    assert!((q / want - 1.0).abs() < 0.005, "{q} W against {want}");
    let peak = s.max_nodal().unwrap().value;
    assert!((peak - 100.0).abs() < 1e-9, "{peak} C");
    for p in [[0.0, 0.0, 0.25], [0.0, 0.0, 1.9], [4.0, -3.0, 1.95]] {
        let t = s.value_at(p).unwrap()[0];
        assert!((t - 100.0).abs() < 1e-9, "{t} C at {p:?}");
    }
}

#[test]
fn a_claim_keeps_its_pressure_faces_on_comparison_grids() {
    let src = r#"(import "std")
(def bar (box 16 6 6))
(study pull (shape bar) (elastic (E 10000MPa) (nu 0)) (fix foot (+ x 7))
  (load end (pressure -1MPa) (region (face bar (normal 1 0 0)))) (res 1))"#;
    let (mut doc, ctx) = doc_ctx(src);
    for h in [1.0, 2.0, 0.5, 0.3] {
        let (setup, _, _) = sim::study_setup(&mut doc, &ctx, "pull", Some(h), 1e-9).unwrap();
        let sol = sim::solve(&setup, &ctx).unwrap();
        assert!((sol.report.applied[0].1[0] - 36.0).abs() < 1e-10, "cells {h}: {:?}", sol.report.applied);
    }
}
