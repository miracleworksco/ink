use super::*;
use ink_ext as ink;

#[test]
fn bar_in_tension() {
    let s = solve(BAR, "pull", 1.0);
    let (u, (_, vm, _)) = (s.value_at([40.0, 0.0, 0.0]).unwrap(), s.field_at([0.0, 0.0, 0.0]).unwrap());
    assert!((vm - 10.0).abs() < 0.1, "stress {vm}");
    assert!((u[0] - 0.8975).abs() < 0.015, "u(40) = {}", u[0]);
    assert!(u[1].abs() < 0.01 && u[2].abs() < 0.01, "spurious bending {u:?}");
    assert!(imbalance(&s) < 1e-6);
}

/// Turned by a hair, the bar has a line from its hold that runs along its own face, shown in neither the part nor the
/// air at any length: halved down to a rounding it took a billion pieces, and the solve never ended.
#[test]
fn a_line_from_a_hold_along_the_parts_own_face_ends() {
    let study = |far: &str| {
        let turned = |f: &str| format!("(move (rotate-x (rotate-y (rotate-z {f} 3e-5deg) 5e-4deg) 5e-7deg) -0.5 -4.00000002 -4)");
        let far = if far.is_empty() { String::new() } else { format!("(temperature warm {} {far})", turned("(- 0.4 x)")) };
        format!(
            "(study s (shape {}) (heat (k 167W/m/K)) (source q (power 5W) (region {})) (temperature cold {} 25degC) {far})",
            turned("(box-bounds -2 9 0 2.5 0 3)"),
            turned("(- x)"),
            turned("(+ x 0)")
        )
    };
    let hottest = |far: &str| solve(&study(far), "s", 1.0).max_nodal().unwrap().value;
    // By hand, q L^2 / 2 k.
    let by_hand = 25.0 + 5.0 * 9.0 / (2.0 * 0.167 * 2.5 * 3.0);
    assert!((hottest("") - by_hand).abs() < 1e-3, "{} C against {by_hand} C", hottest(""));
    // Another hold across a cell from it is still seen: one at its value holds, one at another is refused.
    assert!(hottest("25degC") < 25.1);
    let err = solve_err(&study("50degC"), Some(1.0));
    assert!(err.contains("hold the part at different values"), "{err}");
}

#[test]
fn the_solvers_precision_is_a_floor_only_for_what_it_is_derived_for() {
    let bar = held_bar("(- x 0.998)").replace("(elastic (E 68900MPa) (nu 0.33))", "(elastic (E 68900MPa) (nu 0.33) (density 2700kg/m3))");
    let precision = |claim: &str| format!("{:?}", checks(&format!("{bar}\n(require c {claim})")).remove(0).1).contains("solver's precision");
    assert!(precision("(max-displacement s < 1mm)"));
    assert!(!precision("(compliance s < 100N*mm)"));
    let modal = bar.replace("(load tip (force 0 0 -10N) (region (- 19.5 x)))", "(modes 1)");
    assert!(!format!("{:?}", checks(&format!("{modal}\n(require f (min-frequency s > 1Hz))")).remove(0).1).contains("solver's precision"));
}

#[test]
fn a_block_hold_reads_alike_either_side_of_a_cell_plane() {
    let tip = |x: f64| {
        let src = format!(
            "(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (max (- x {x}) (- y 0.45) (- z 0.45)))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))"
        );
        solve(&src, "s", 0.1).max_nodal().unwrap().value
    };
    let (below, above) = (tip(1.2 - 1e-6), tip(1.2 + 1e-6));
    assert!((below / above - 1.0).abs() < 1e-5, "{below} below, {above} above");
}

#[test]
fn a_file_given_import_dirs_loads_with_the_distributions_forms() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sim-import-dirs");
    let (lib, away) = (dir.join("lib"), dir.join("away"));
    for d in [lib.join("parts"), away.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(lib.join("parts/block.ink"), "(import \"std\")\n(def block (move (box 4 4 4) 2 0 0))\n").unwrap();
    let model = away.join("model.ink");
    std::fs::write(
        &model,
        "(import \"std\")\n(import \"parts/block.ink\" as p)
(study s (shape p.block) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 0.5))
  (load tip (pressure -10MPa) (region (face p.block (normal 1 0 0)))))\n",
    )
    .unwrap();
    let mut d = ink::load_file_importing(&model, &[], std::slice::from_ref(&lib)).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = d.ctx(&[], 0.0).unwrap();
    let (sol, _, _) = sim::run_study(&mut d, &ctx, "s", Some(0.5), 1e-9).unwrap();
    assert!(sol.report.converged && sol.max_nodal().unwrap().value > 0.0);
    assert!(ink::load_file(&model).is_err(), "the directory is given to no plain load");
}

#[test]
fn a_holds_curved_piece_reads_alike_whatever_scale_it_is_written_at() {
    let tip = |hold: &str| {
        let src = format!(
            "(def bar (move (box 4 4 4) 2 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall {hold})
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))"
        );
        solve(&src, "s", 0.2).max_nodal().unwrap().value
    };
    let bore = |k: &str| format!("(max (* {k} (- (len2 y z) 1.5)) (- x 1.23))");
    let ball = |k: &str| format!("(min (* {k} (- (len2 (len2 (- x 0.4) y) z) 1.3)) (- x 0.25))");
    for (region, plain) in [(&bore as &dyn Fn(&str) -> String, 0.031148), (&ball, 0.031770)] {
        let at_one = tip(&region("1"));
        assert!((at_one - plain).abs() < 1e-5, "{at_one}");
        for k in ["0.001", "1000"] {
            let scaled = tip(&region(k));
            assert!((scaled / at_one - 1.0).abs() < 1e-6, "{}: {scaled} against {at_one}", region(k));
        }
    }
}

#[test]
fn a_holds_piece_far_from_a_distances_scale_leaves_the_models_numbers_in_range() {
    let claims = |k: &str| {
        checks(&format!(
            "(def bar (move (box 4 4 4) 2 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (max (* {k} (- (len2 y z) 1.5)) (- x 1.23)))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))
(require stiff (max-displacement s < 1 (excluding buckling)))
(require big (volume bar > 10))"
        ))
    };
    let plain = claims("1");
    assert!(plain.iter().all(|c| c.1.status == ink::claims::Status::Holds), "{plain:?}");
    for k in ["(* 1e100 2)", "(* 1e-100 0.2)"] {
        let c = claims(k);
        assert!(c.iter().all(|c| c.1.status == ink::claims::Status::Holds), "{k}: {c:?}");
    }
}

#[test]
fn a_hold_reads_alike_whatever_scale_its_faces_fields_are_written_at() {
    let tip = |hold: &str| {
        let src = format!(
            "(def bar (move (box 4 4 4) 2 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall {hold})
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))"
        );
        solve(&src, "s", 0.2).max_nodal().unwrap().value
    };
    let plain = tip("(max (- x 1.23) (- y 0.37) (- z 0.33))");
    assert!((plain - 0.10327).abs() < 1e-5, "{plain}");
    for hold in ["(max (- x 1.23) (* 1000 (- y 0.37)) (* 1000 (- z 0.33)))", "(max (* 1000 (- x 1.23)) (- y 0.37) (- z 0.33))"] {
        let scaled = tip(hold);
        assert!((scaled / plain - 1.0).abs() < 1e-9, "{hold}: {scaled} against {plain}");
    }
}

#[test]
fn a_thin_lip_beyond_a_holds_face_reads_its_stretch() {
    let bar = |c: f64, lip: f64, res: f64| {
        let l = c + lip;
        format!(
            "(def bar (move (box {l} 4 4) {} 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x {c}))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res {res}))",
            l / 2.0
        )
    };
    let (c, lip, res) = (1.234, 0.01, 0.2);
    let sol = solve(&bar(c, lip, res), "s", res);
    assert!(!sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))), "{:?}", sol.report.incomplete);
    let work = sol.report.energy;
    assert!((work / (1.6 * lip) - 1.0).abs() < 0.01, "{work} against {}", 1.6 * lip);
    for (c, lip, res, claim) in [
        (1.2, 0.004, 0.2, "(require work (compliance s < 0.004N*mm))"),
        (1.2, 0.004, 0.1, "(require work (compliance s < 0.004N*mm))"),
        (1.234, 0.004, 0.2, "(require work (compliance s < 0.004N*mm))"),
        (1.194, 0.01, 0.2, "(require work (compliance s > 0.02N*mm))"),
        (20.000001, 0.003999, 0.5, "(require disp (max-displacement s < 0.00003mm))"),
        (20.000001, 0.003999, 0.5, "(require work (compliance s < 0.004N*mm))"),
    ] {
        let src = bar(c, lip, res);
        let sol = solve(&src, "s", res);
        assert!(
            sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))),
            "c {c}, lip {lip}, res {res}: expected Incomplete::Held, got {:?}",
            sol.report.incomplete
        );
        let ck = checks(&format!("{src}\n{claim}")).remove(0).1;
        assert_eq!(ck.status, ink::claims::Status::Unknown, "c {c}, lip {lip}, res {res}: {:?} at {:?}", ck.status, measured(&ck));
    }
    let film = "(def bar (move (box 20.004 4 4) 10.002 0 0))
(study s (shape bar) (heat (k 1W/m/K))
  (temperature cold (- x 20.000001) 20degC)
  (convection tip (face bar (normal 1 0 0)) (coefficient 100W/m2/K) (ambient 100degC)) (res 0.5))
(require hot (max-temperature s < 25degC))";
    assert!(solve(film, "s", 0.5).report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))));
    assert_eq!(checks(film).remove(0).1.status, ink::claims::Status::Unknown);

    let force = "(def bar (move (box 20.004 4 4) 10.002 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 20.000001))
  (load tip (force 160N 0 0) (region (- 19.9 x))) (res 0.5))
(require disp (max-displacement s < 0.00003mm))";
    assert!(solve(force, "s", 0.5).report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))));
    assert_eq!(checks(force).remove(0).1.status, ink::claims::Status::Unknown);
}

#[test]
fn a_thin_lips_face_is_read_through_a_cell_with_free_material() {
    let src = "(def bar (move (box 20.2 4 4) 10.1 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 20))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))
(require d (max-displacement s < 1000mm))";
    let (v, lo, hi) = claim_band(&checks(src).remove(0).1).unwrap();
    assert!(lo <= 0.002 && 0.002 <= hi && hi - lo < 0.001, "{v} in [{lo}, {hi}] against 0.002");
}

#[test]
fn a_volume_load_on_a_thin_lip_is_caught_beside_a_face_fix_or_across_refinement() {
    let side = "(fix side (face bar (normal 0 1 0)) (dofs x y) (support))";
    let corner = "(max (- 3.9 x) (- 1.9 y))";
    for (end, e, fixes, region, dropped) in [
        (4.004, "1000MPa", format!("{side} (fix wall (- x 4.000001) (dofs x z) (support))"), corner, false),
        (4.004, "1000MPa", format!("{side} (fix wall (- x 4.000001) (support))"), corner, true),
        (4.001, "(select (- x 4.0005) 1000MPa 1001MPa)", "(fix wall (- x 4.000001))".to_string(), "(- 3.9 x)", true),
    ] {
        let src = format!(
            "(def bar (move (box {end} 4 4) {} 0 0))
(study s (shape bar) (elastic (E {e}) (nu 0))
  {fixes} (load tip (force 160N 0 0) (region {region})) (res 0.5))
(require disp (max-displacement s < 0.00003mm))",
            end / 2.0
        );
        let sol = solve(&src, "s", 0.5);
        assert_eq!(sol.report.sliver_volume > 1e-9, dropped, "{fixes}: {} mm³ dropped", sol.report.sliver_volume);
        assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))), "{:?}", sol.report.incomplete);
        let ck = checks(&src).remove(0).1;
        assert_eq!(ck.status, ink::claims::Status::Unknown, "{ck:?}");
    }
}

#[test]
fn a_volume_load_on_a_sliver_beyond_an_untraced_hold_is_unsettled() {
    for (end, wall, load, region, claims) in [
        (4.003, 3.999, "0.001N", "(- 4.001 x)", "(require bogus (max-displacement s > 0.01mm))\n(require true-ok (max-displacement s < 0.001mm))"),
        (4.003, 3.999, "0.001N", "(max (- 3.9991 x) (- x 3.9998))", "(require small (max-displacement s < 0.001mm (excluding buckling)))"),
        (4.003, 3.999999, "0.001N", "(max (- 3.9 x) (- 1.9 y))", "(require bogus (max-displacement s > 0.001mm))"),
        (4.004, 3.999999, "160N", "(max (- 3.9 x) (- 1.9 y))", "(require bogus (max-displacement s > 100mm (excluding buckling)))"),
    ] {
        let src = format!(
            "(def bar (move (box {end} 4 4) {} 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix side (face bar (normal 0 1 0)) (dofs x y) (support))
  (fix wall (- x {wall}) (dofs x z) (support))
  (load tip (force {load} 0 0) (region {region})) (res 0.5))
{claims}",
            end / 2.0
        );
        let sol = try_solve(&src, "s", Some(0.5)).unwrap();
        assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))), "{wall}, {load}: {:?}", sol.report.incomplete);
        for (_, c) in checks(&src) {
            assert_eq!(c.status, ink::claims::Status::Unknown, "{wall}, {load}: {c:?}");
        }
    }
}

#[test]
fn a_loaded_lip_beyond_a_partial_hold_is_unsettled() {
    for (side, load, res, upper, lower) in
        [(1, "(gravity 9.81m/s2 0 0)", 0.5, "5e-5", "1e-5"), (-1, "(load top (force 100N 0 0) (region (face bar (normal 0 1 0))))", 0.125, "0.01", "1e-3")]
    {
        let src = format!(
            "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0) (density 7850kg/m3))
  (fix side (face bar (normal 0 {side} 0)) (dofs x y) (support))
  (fix wall (- x 3.999) (dofs x z) (support))
  {load} (res {res}))
(require too-far (max-displacement s > {upper}mm (excluding buckling)))
(require small (max-displacement s < {lower}mm (excluding buckling)))"
        );
        for (_, claim) in checks(&src) {
            assert_eq!(claim.status, ink::claims::Status::Unknown, "{load}: {claim:?}");
        }
    }
}

#[test]
fn a_side_face_shear_on_a_lip_in_the_holds_cell_is_unsettled() {
    for (end, wall, axes, force, res) in [
        (4.003, 4.0, "x z", "100N 0 0", 0.5),
        (4.003, 4.000001, "x z", "0 0 100N", 0.25),
        (4.014, 4.0, "x z", "0 0 100N", 0.5),
        (4.014, 4.000001, "x", "100N 0 0", 0.25),
        (4.003, 4.002, "x z", "100N 0 0", 0.5),
        (4.003, 4.002, "x z", "0 0 100N", 0.25),
        (4.014, 4.008, "x z", "100N 0 0", 0.5),
        (4.014, 4.008, "x z", "0 0 100N", 0.25),
        (4.003, 3.98, "x z", "0 0 100N", 0.5),
        (4.0, 3.95, "x z", "100N 0 0", 0.5),
        (4.0, 3.98, "x z", "0 0 100N", 0.5),
        (4.0, 3.99, "x z", "100N 0 0", 0.5),
        (4.0, 3.997, "x z", "100N 0 0", 0.5),
    ] {
        let src = format!(
            "(def bar (move (box {end} 4 4) {} 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix side (face bar (normal 0 -1 0)) (dofs x y) (support))
  (fix wall (- x {wall}) (dofs {axes}) (support))
  (load top (force {force}) (region (face bar (normal 0 1 0)))) (res {res}))
(require moves (max-displacement s > 1e-7mm (excluding buckling)))
(require zero (max-displacement s < 1e-9mm (excluding buckling)))",
            end / 2.0
        );
        let sol = solve(&src, "s", res);
        assert!(
            sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("load 'top'")),
            "{end}, {wall}, {axes}, {force}, {res}: {:?}",
            sol.report.incomplete
        );
        for (_, claim) in checks(&src) {
            assert_eq!(claim.status, ink::claims::Status::Unknown, "{end}, {wall}, {axes}, {force}, {res}: {claim:?}");
        }
    }
}

#[test]
fn a_side_face_film_on_a_thermal_lip_is_unsettled() {
    for (wall, res) in [(4.000001, 0.5), (4.000001, 0.25), (3.98, 0.5)] {
        let src = format!(
            "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) (heat (k 0.1W/m/K))
  (temperature wall (- x {wall}) 20degC)
  (convection top (face bar (normal 0 1 0)) (coefficient 10000W/m2/K) (ambient 120degC)) (res {res}))
(require hot (max-temperature s > 25degC))
(require cold (max-temperature s < 20.1degC))"
        );
        let sol = solve(&src, "s", res);
        assert!(
            sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("film 'top'")),
            "{wall}, {res}: {:?}",
            sol.report.incomplete
        );
        for (_, claim) in checks(&src) {
            assert_eq!(claim.status, ink::claims::Status::Unknown, "{wall}, {res}: {claim:?}");
        }
    }
}

#[test]
fn a_side_face_pressure_on_a_lip_is_unsettled_when_its_normal_is_held() {
    for wall in [4.002, 3.98, 4.0] {
        let src = format!(
            "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x {wall}))
  (load top (pressure -10MPa) (region (face bar (normal 0 1 0)))) (res 0.5))
(require moves (max-displacement s > 1e-5mm (excluding buckling)))"
        );
        let sol = solve(&src, "s", 0.5);
        assert!(
            sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("load 'top'")),
            "{wall}: {:?}",
            sol.report.incomplete
        );
        assert_eq!(checks(&src).remove(0).1.status, ink::claims::Status::Unknown, "{wall}");
    }
}

#[test]
fn a_side_face_load_or_source_on_a_dropped_lip_is_unsettled() {
    for (kind, action) in [("load", "(force 100N 0 0)"), ("load", "(force 0 0 100N)"), ("source", "(power 10W)")] {
        for wall in [4.0, 4.000001] {
            let (physics, fix, claims) = if kind == "source" {
                (
                    "(heat (k 0.1W/m/K))",
                    format!("(temperature wall (- x {wall}) 20degC)"),
                    "(require hot (max-temperature s > 20.1degC))\n(require cold (max-temperature s < 20.01degC))",
                )
            } else {
                (
                    "(elastic (E 1000MPa) (nu 0))",
                    format!("(fix wall (- x {wall}))"),
                    "(require moves (max-displacement s > 1e-7mm (excluding buckling)))\n(require zero (max-displacement s < 1e-9mm (excluding buckling)))",
                )
            };
            for res in [0.5, 0.25] {
                let src = format!(
                    "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) {physics}
  {fix}
  ({kind} top {action} (region (face bar (normal 0 1 0)))) (res {res}))
{claims}"
                );
                let sol = solve(&src, "s", res);
                assert!(sol.report.sliver_volume > 1e-9, "{action}, {wall}, {res}: {:?}", sol.report);
                let by = format!("{kind} 'top'");
                assert!(
                    sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains(&by)),
                    "{action}, {wall}, {res}: {:?}",
                    sol.report.incomplete
                );
                for (_, claim) in checks(&src) {
                    assert_eq!(claim.status, ink::claims::Status::Unknown, "{action}, {wall}, {res}: {claim:?}");
                }
            }
        }
    }
}

#[test]
fn a_side_face_load_on_a_dropped_lip_beside_a_nearly_wholly_held_cell_is_unsettled() {
    let elastic = "(elastic (E 1000MPa) (nu 0)) (fix wall (- x 3.9999999999))";
    let thermal = "(heat (k 0.1W/m/K)) (temperature wall (- x 3.9999999999) 20degC)";
    let face = "(face bar (normal 0 1 0))";
    let zero = "(require zero (max-displacement s < 1e-9mm (excluding buckling)))";
    let cold = "(require cold (max-temperature s < 20.01degC))";
    for (physics, action, by, claim) in [
        (elastic, format!("(load top (force 0 0 100N) (region {face}))"), "load 'top'", zero),
        (thermal, format!("(source top (power 10W) (region {face}))"), "source 'top'", cold),
        (thermal, format!("(convection top {face} (coefficient 10000W/m2/K) (ambient 120degC))"), "film 'top'", cold),
        (elastic, format!("(load top (torque 0 0 100N*mm) (region {face}))"), "load 'top'", zero),
    ] {
        let src = format!(
            "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) {physics} {action} (res 0.5))
{claim}"
        );
        let check = checks(&src).remove(0).1;
        assert_eq!(check.status, ink::claims::Status::Unknown, "{action}: {check:?}");
        let sol = solve(&src, "s", 0.5);
        assert!(sol.report.sliver_volume > 1e-9, "{action}: {:?}", sol.report);
        assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains(by)), "{action}: {:?}", sol.report.incomplete);
    }
}

#[test]
fn a_partial_hold_keeps_its_axes_held_under_transverse_pressure() {
    for wall in [3.999, 4.0, 4.000001] {
        let src = format!(
            "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix side (face bar (normal 0 -1 0)) (dofs x y) (support))
  (fix wall (- x {wall}) (dofs x z) (support))
  (load top (pressure -10MPa) (region (face bar (normal 0 1 0)))) (res 0.5))"
        );
        let s = solve(&src, "s", 0.5);
        assert!(!s.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))), "{wall}: {:?}", s.report.incomplete);
        let ux = s.value_at([4.0, 2.0, 0.0]).unwrap()[0];
        let max = s.max_nodal().unwrap().value;
        assert!(ux.abs() < 1e-5 && (max - 0.02954).abs() < 0.0003, "{wall}: u_x = {ux} mm on the plane, max displacement {max} mm");
    }
}

#[test]
fn a_face_selected_load_on_a_dropped_lip_is_unsettled() {
    let src = "(def bar (move (box 4.003 4 4) 2.0015 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 4))
  (load tip (force 0 0 0.001N) (region (face bar (normal 1 0 0)))) (res 0.5))
(require stiffness (max-displacement s < 0.001mm))";
    let sol = solve(src, "s", 0.5);
    assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))), "{:?}", sol.report.incomplete);
    assert_eq!(checks(src).remove(0).1.status, ink::claims::Status::Unknown);
}

#[test]
fn a_thin_one_axis_hold_holds_under_a_pressure_across_it() {
    for t in [0.01, 0.02, 0.029, 0.031] {
        let two = format!(
            "(def blk (move (box 6 6 6) 3 3 3))
(study s (shape blk) (elastic (E 1000MPa) (nu 0))
  (mirror mz z 0) (fix fx (- x {t}) (dofs x) (support)) (fix fy (- y {t}) (dofs y) (support))
  (load px (pressure -10MPa) (region (face blk (normal 1 0 0)))) (load py (pressure -7MPa) (region (face blk (normal 0 1 0)))) (res 1))"
        );
        let truth = ((10.0f64 * (6.0 - t)).powi(2) + (7.0f64 * (6.0 - t)).powi(2)).sqrt() / 1000.0;
        let v = solve(&two, "s", 1.0).max_nodal().unwrap().value;
        assert!((v - truth).abs() < 1e-5 * truth, "two layers t={t}: {v} against {truth}");
    }
    let src = "(def blk (move (box 6 6 6) 3 3 3))
(study s (shape blk) (elastic (E 1000MPa) (nu 0))
  (mirror mz z 0) (mirror my y 0) (fix fx (- x 0.02) (dofs x) (support))
  (load px (pressure -10MPa) (region (face blk (normal 1 0 0)))) (load py (pressure -7MPa) (region (face blk (normal 0 1 0)))) (res 0.5))
(require d (max-displacement s < 1000mm))";
    let sol = solve(src, "s", 1.0);
    let ux_far = sol.value_at([5.999, 5.999, 3.0]).unwrap()[0];
    let ux_layer = sol.value_at([0.001, 5.999, 3.0]).unwrap()[0];
    assert!((ux_far - 0.05979).abs() < 1e-5 * 0.05979, "ux_far {ux_far} against 0.05979");
    assert!((ux_layer - -0.00019).abs() < 1e-6, "ux_layer {ux_layer} against -0.00019");
    let truth = ((10.0f64 * 5.98).powi(2) + (7.0f64 * 6.0).powi(2)).sqrt() / 1000.0;
    let (v, lo, hi) = claim_band(&checks(src).remove(0).1).unwrap();
    assert!(lo <= truth && truth <= hi && (v - truth).abs() < 1e-4 * truth, "{v} in [{lo}, {hi}] against {truth}");
}

#[test]
fn a_cubes_far_corner_reads_its_peak_however_its_faces_are_held() {
    let cube = |holds: &str| {
        format!(
            "(def blk (move (box 6 6 6) 3 3 3))
(study s (shape blk) (elastic (E 1000MPa) (nu 0))
  {holds}
  (load px (pressure -10MPa) (region (face blk (normal 1 0 0))))
  (load py (pressure -7MPa) (region (face blk (normal 0 1 0))))
  (load pz (pressure -4MPa) (region (face blk (normal 0 0 1)))) (res 0.5))
(require d (max-displacement s < 1000mm))"
        )
    };
    for (holds, truth) in [
        ("(fix fx (- x 0.02) (dofs x) (support)) (fix fy (- y 0.02) (dofs y) (support)) (fix fz (- z 0.02) (dofs z) (support))", 0.0768145),
        ("(mirror mx x 0) (mirror my y 0) (mirror mz z 0)", 0.0770714),
    ] {
        let (v, lo, hi) = claim_band(&checks(&cube(holds)).remove(0).1).unwrap();
        assert!(lo <= truth && truth <= hi && (v - truth).abs() < 1e-4 * truth, "{holds}: {v} in [{lo}, {hi}] against {truth}");
    }
}

#[test]
fn a_pulled_bars_compliance_holds_wherever_its_sides_fall_in_the_cells() {
    let src = "(def bar (move (box 20 2 2) 10 -0.95 -0.95))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.4))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))
(require c (compliance s < 1e9N*mm))";
    let (v, lo, hi) = claim_band(&checks(src).remove(0).1).unwrap();
    assert!(lo <= 7.44 && 7.44 <= hi, "{v} in [{lo}, {hi}] against 7.44");
}

#[test]
fn a_bars_edges_hold_their_material_wherever_they_fall_in_the_cells() {
    for (y, z) in [(0.1, 0.1), (0.2, 0.2), (0.25, 0.25), (0.05, 0.0)] {
        let src = format!(
            "(def bar (move (box 20 2 2) 10 {} {}))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.4))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))",
            y - 1.0,
            z - 1.0
        );
        let v = solve(&src, "s", 0.5).report.volume;
        assert!((v / 80.0 - 1.0).abs() < 1e-9, "sides {y}, {z} past: {v} mm^3 for 80");
    }
}

#[test]
fn a_pressed_faces_edge_moves_with_its_middle() {
    let src = "(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.2))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))";
    for res in [0.3, 0.6] {
        let s = solve(src, "s", res);
        let (edge, middle) = (s.max_nodal().unwrap().value, s.value_at([19.99, 0.0, 0.0]).unwrap()[0] * 18.8 / 18.79);
        assert!((edge / middle - 1.0).abs() < 1e-4 && (edge / 0.188 - 1.0).abs() < 5e-5, "cells of {res}: {edge} at the edge, {middle} in the middle, for 0.188");
    }
}
