use super::*;
use ink_ext as ink;

#[test]
fn the_smoothers_estimate_reaches_what_a_few_cells_carry() {
    let src = "(body b (shape (move (box 20 2 2) 10 0 0)))
(study s (shape (shape-of b)) (elastic (E 68900MPa) (nu 0.33))
  (fix wall (- (len2 x z) 1.37)) (load tip (force 0 0 -10N) (region (- 19.5 x))))";
    let n = solve(src, "s", 0.5).report.iterations;
    assert!(n <= 16, "{n} iterations");
    let sliver = "(def bar (move (box 20 2 2) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix fx (- x 1.199999) (dofs x) (support))
  (fix fy (- 1.2 x) (dofs y) (support))
  (fix fz (- x 1.2) (dofs z) (support))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))";
    let sol = solve(sliver, "s", 0.3);
    assert!(sol.report.converged && sol.report.iterations <= 25, "{} iterations", sol.report.iterations);
}

#[test]
fn a_pressure_lands_whole_on_a_face_whose_edge_cells_are_thin() {
    let src = "(def bar (move (box 20 2 2) 10 -0.95 -0.95))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.4))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))";
    let f = solve(src, "s", 0.25).report.applied[0].1[0].abs();
    assert!((f / 40.0 - 1.0).abs() < 5e-5, "{f} N for 40");
}

#[test]
fn a_face_crossing_a_cells_plane_reads_alike_either_side() {
    for d in [-0.005, 0.0, 0.001, 0.005, 0.01, 0.014, 0.016, 0.02] {
        let src = format!(
            "(def bar (max (- (abs (- x 10)) 10) (- (abs y) 1) (- z {}) (- -1 z)))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.5))
  (load tip (pressure -10MPa) (region (- 19.999 x))))",
            1.0 + d
        );
        let v = solve(&src, "s", 0.5).max_nodal().unwrap().value;
        assert!((v / 0.185 - 1.0).abs() < 1e-3, "top face {d} past the plane: {v} for 0.185");
    }
}

#[test]
fn a_column_buckles_alike_as_its_side_crosses_a_cells_plane() {
    let factor = |d: f64| {
        let src = format!(
            "(def bar (max (- 0 x) (- x 20) (- -1 y) (- y {}) (- -1 z) (- z 1)))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- x 1.4))
  (load tip (force -1N 0 0) (region (- 19.5 x))))",
            1.0 + d
        );
        solve(&src, "s", 0.5).report.buckle.expect("a buckling analysis").factor
    };
    let (on, sliver, kept) = (factor(0.0), factor(0.005), factor(0.016));
    let by_width = on + (kept - on) * 0.005 / 0.016;
    assert!((sliver / by_width - 1.0).abs() < 5e-4, "{sliver} with the side 0.005 past, {by_width} by its width ({on} on the plane, {kept} at 0.016)");
}

#[test]
fn a_pressed_end_takes_no_force_sideways() {
    let src = "(def bar (max (- 0 x) (- x 20) (- -1 y) (- y 1.012) (- -1 z) (- z 1)))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.4))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))";
    let s = solve(src, "s", 0.5);
    let (f, v) = (s.report.applied[0].1, s.max_nodal().unwrap().value);
    assert!(f[1].abs() < 1e-9 * f[0].abs() && f[2].abs() < 1e-9 * f[0].abs(), "{f:?}");
    assert!((v / 0.186 - 1.0).abs() < 2e-4, "{v} for 0.186");
}

#[test]
fn a_bars_weight_is_its_fixs_to_carry_slivers_and_all() {
    let src = "(def bar (max (- (abs (- x 10)) 10) (- (abs y) 1.01) (- z 1.01) (- -1 z)))
(study s (shape bar) (elastic (E 1000MPa) (nu 0) (density 2000kg/m3))
  (fix wall (- x 1.5))
  (gravity 0 0 -9.81m/s2))";
    let s = solve(src, "s", 0.5);
    let (weight, carried) = (2000e-9 * 9.81 * 20.0 * 2.02 * 2.01, s.report.reactions.iter().find(|r| r.0 == "wall").unwrap().1[2]);
    assert!((carried / weight - 1.0).abs() < 1e-8, "{carried} N carried of {weight}");
}

#[test]
fn a_pressure_on_a_wedges_faces_lands_whole() {
    let src = "(def part (max (- 0 y) (- (* 0.984807753012208 y) (* 0.17364817766693033 x)) (- x 8) (- (abs z) 1.5)))
(study s (shape part) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- 7 x))
  (load slope (pressure 1MPa) (region (face part (normal -0.17364817766693033 0.984807753012208 0))))
  (load base (pressure 1MPa) (region (face part (normal 0 -1 0)))))";
    let sol = solve(src, "s", 0.5);
    let f = sol.report.applied.iter().find(|a| a.0 == "base").unwrap().1[1];
    assert!((f / 24.0 - 1.0).abs() < 1e-3, "{f} N for 24");
    let check = |sol: &sim::Solution, load: &str, want: [f64; 3]| {
        let f = sol.report.applied.iter().find(|a| a.0 == load).unwrap().1;
        for d in 0..3 {
            assert!((f[d] - want[d]).abs() < 1e-3, "{load}: {f:?} N for {want:?}");
        }
    };
    check(&sol, "slope", [24.0 * 10.0f64.to_radians().tan(), -24.0, 0.0]);

    let src = "(def part (max (- 0.03 y) (- (* 0.8660254037844386 (- y 0.03)) (* 0.5 (- x 0.07))) (- x 8.07) (- (abs (- z 1.61)) 1.5)))
(study s (shape part) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- 7 x))
  (load slope (pressure 1MPa) (region (face part (normal -0.5 0.8660254037844386 0))))
  (load base (pressure 1MPa) (region (face part (normal 0 -1 0)))))";
    let sol = solve(src, "s", 0.5);
    check(&sol, "base", [0.0, 24.0, 0.0]);
    check(&sol, "slope", [24.0 * 30.0f64.to_radians().tan(), -24.0, 0.0]);

    let src = "(def part (max (- 0.03 x) (- 0.07 y) (- 0.11 z) (- (* 0.5773502691896258 (+ x y z)) 3.5853451716676)))
(study s (shape part) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- (len3 x y z) 1.5))
  (load slope (pressure 1MPa) (region (face part (normal 0.5773502691896258 0.5773502691896258 0.5773502691896258)))))";
    check(&solve(src, "s", 0.5), "slope", [-18.0; 3]);
}

#[test]
fn a_round_bars_material_is_its_own() {
    let src = "(def part (max (- (len2 (- y 0.21) (- z 0.07)) 1.03) (- (abs (- x 5.03)) 5)))
(study s (shape part) (heat (k 0.2W/m/K)) (temperature cold (- x 0.4) 20degC)
  (source q (power 0.01W) (region (- x 1000))))";
    let (v, truth) = (solve(src, "s", 0.5).report.volume, std::f64::consts::PI * 1.03 * 1.03 * 10.0);
    assert!((v / truth - 1.0).abs() < 5e-4, "{v} mm^3 for {truth}");
}

fn warmed(shape: &str, cold: f64) -> String {
    format!(
        "(def part {shape})
(study s (shape part) (heat (k 0.2W/m/K)) (temperature cold (- x {cold}) 20degC)
  (source q (power 0.01W) (region (- x 1000))))"
    )
}

fn material_off(src: &str, res: f64, truth: f64) -> (f64, f64) {
    let r = solve(src, "s", res).report;
    assert_eq!(r.cells_refined, 0, "cells split");
    (r.volume / truth - 1.0, (r.volume + r.sliver_volume) / truth - 1.0)
}

#[test]
fn a_curved_parts_material_is_its_own_wherever_it_lies_in_the_cells() {
    let pi = std::f64::consts::PI;
    for (dx, dy, dz) in [(0.21, 0.07, 0.13), (0.03, 0.26, 0.41), (0.37, 0.44, 0.02)] {
        let parts = [
            ("a ball", format!("(move (sphere 3.07) {} {dy} {dz})", 3.0 + dx), 4.0 / 3.0 * pi * 3.07f64.powi(3)),
            ("a cylinder", format!("(move (cylinder-x 3.07 10) {} {dy} {dz})", 5.0 + dx), pi * 3.07 * 3.07 * 10.0),
            ("a rod", format!("(move (cylinder-x 1.03 10) {} {dy} {dz})", 5.0 + dx), pi * 1.03 * 1.03 * 10.0),
            (
                "a plate with a hole",
                format!("(subtract (move (box 10 6 2) {} {dy} {dz}) (move (cylinder-z 1.53 10) {} 0.3 0))", 5.0 + dx, 5.4 + dx),
                120.0 - pi * 1.53 * 1.53 * 2.0,
            ),
        ];
        for (name, shape, truth) in parts {
            let (held, all) = material_off(&warmed(&shape, 0.4 + dx), 0.5, truth);
            assert!(all.abs() < 5e-5 && held.abs() < 5e-4, "{name} at {dx} {dy} {dz}: {all:e} with what is left out, {held:e} without");
        }
    }
}

#[test]
fn a_flat_parts_material_is_its_own_at_any_tilt() {
    let parts = [
        ("a box off the planes", "(move (box 6 4 3) 3.21 0.07 0.13)", 72.0, 1e-9),
        ("a box turned about z", "(rotate-z (move (box 20 2 2) 10 0 0) 30)", 80.0, 2e-5),
        ("a box turned about z and x", "(rotate-x (rotate-z (move (box 20 2 2) 10.03 0.11 0.07) 30) 20)", 80.0, 2e-5),
    ];
    for (name, shape, truth, bound) in parts {
        for res in [0.5, 0.25] {
            let (held, all) = material_off(&warmed(shape, 0.6), res, truth);
            assert!(all.abs() < bound && held.abs() < 5e-4, "{name} on {res} mm cells: {all:e} with what is left out, {held:e} without");
        }
    }
}

#[test]
fn a_sheets_feather_lying_flush_on_a_plate_is_no_glued_gap() {
    let src = "(def sheets (redistance (max (move (box 7.8 9.6 7.8) -17.1 -8.1 -15.1) (gyroid 12)) (res 0.3)))
(def plates (max (box 36 36 36) (- 16 (abs z))))
(def piece (max (min (lattice-fill (box 36 36 32) sheets 1.5) plates) (move (box 2 3 3.5) -17 -8 -16.25)))
(study s (shape piece) (elastic (E 1700MPa) (nu 0.4) (density 1000kg/m3))
  (fix bottom (- z -17)) (gravity 0 0 -9.81m/s2))";
    let r = solve(src, "s", 0.5).report;
    assert!(r.cells_refined > 0 && !r.warnings.iter().any(|w| w.contains("glued shut")), "{:?}", r.warnings);
}

#[test]
fn a_bars_material_is_all_counted_where_its_edge_cell_is_a_sliver() {
    let src = "(def bar (move (box 20 2 2) 10 -0.9 -0.95))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.4))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))";
    let v = solve(src, "s", 0.5).report.volume;
    assert!((v / 80.0 - 1.0).abs() < 1e-6, "{v} mm^3 for 80");
}

#[test]
fn a_prescribed_move_entirely_in_a_sliver_loads_the_bar() {
    let s = solve(SLIVER_END, "s", 0.5);
    let want = 1000.0 * 4.0 * 0.001 / (10.004 - 0.1);
    let r = &s.report.reactions;
    assert!((r[1].1[0] / want - 1.0).abs() < 1e-4 && imbalance(&s) < 1e-7, "{r:?} against {want} N");
    assert!((s.report.volume - 40.056).abs() < 1e-9 && s.report.sliver_volume < 1e-9);

    let conflict = SLIVER_END.strip_suffix(')').unwrap().to_owned() + " (fix other (- 10.008 x) (dofs x) (move 0.002 0 0)))";
    let err = solve_err(&conflict, Some(0.5));
    assert!(err.contains("contradict") && err.contains("'top'") && err.contains("'other'"), "{err}");
}

#[test]
fn a_temperature_in_a_sliver_conducts_from_its_actual_edge() {
    let src = "(def bar (move (box 10.014 2 2) 5.007 0 0))
(study s (shape bar) (heat (k 100W/m/K))
  (temperature cold (- x 0.1) 20degC)
  (temperature hot (- 10.004 x) 120degC))";
    let s = solve(src, "s", 0.5);
    let want = 0.1 * 4.0 * 100.0 / (10.004 - 0.1);
    let r = &s.report.reactions;
    assert!((r[1].1[0] / want - 1.0).abs() < 1e-4 && imbalance(&s) < 1e-7, "{r:?} against {want} W");
    assert!((s.report.volume - 40.056).abs() < 1e-9 && s.report.sliver_volume < 1e-9);

    let film = src.replace("(temperature hot (- 10.004 x) 120degC)", "(convection tip (face bar (normal 1 0 0)) (coefficient 1000W/m2/K) (ambient 120degC))");
    let s = solve(&film, "s", 0.5);
    let area = s.report.fix_footprints[1].as_ref().unwrap().area;
    assert!((area / 4.0 - 1.0).abs() < 0.005, "{area} mm² against 4");
    let want = 100.0 / ((10.014 - 0.1) / (0.1 * 4.0) + 1.0 / (0.001 * area));
    let r = &s.report.reactions;
    assert!((r[1].1[0] / want - 1.0).abs() < 1e-4 && imbalance(&s) < 1e-7, "{r:?} against {want} W");
    assert!((s.report.volume - 40.056).abs() < 1e-9 && s.report.sliver_volume < 1e-9);
}

#[test]
fn a_free_flank_sliver_beside_a_clamp_can_carry_its_own_load() {
    let src = "(def bar (move (box 10 2.014 2) 5 1.007 1))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (max (- x 0.4) (- y 2)))
  (load flank (force 0 0.1N 0) (region (max (- x 0.3) (- 2 y)))))";
    let s = solve(src, "s", 0.5);
    assert!((s.report.volume - 40.28).abs() < 1e-9 && (s.report.clamped_volume - 1.6).abs() < 1e-9, "{:?}", s.report);
    assert!(s.value_at([0.25, 2.007, 1.0]).unwrap()[1] > 0.0);
    assert!(imbalance(&s) < 1e-7);
}

#[test]
fn a_guide_leaves_the_sliver_beyond_it_free_to_carry_axial_load() {
    let src = "(def bar (move (box 10 2.014 2) 5 1.007 1))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.4)) (fix guide (- y 2) (dofs y) (support))
  (load tip (pressure -1MPa) (region (face bar (normal 1 0 0)))))";
    let s = solve(src, "s", 0.5);
    assert!((s.report.volume - 40.28).abs() < 1e-9 && s.report.sliver_volume < 1e-9, "{:?}", s.report);
    assert!(!s.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_))), "{:?}", s.report.incomplete);
    let u = s.value_at([9.0, 1.0, 1.0]).unwrap()[0];
    assert!((u / 0.0076 - 1.0).abs() < 0.002, "axial displacement {u}");
}

#[test]
fn a_volume_guide_stays_bounded_as_its_free_flank_thins() {
    let bar = |eps: f64, nu: f64, elastic: &str, wall: f64, rest: &str| {
        format!(
            "(def bar (move (box 10 {} 2) 5 {} 1))
(study s (shape bar) (elastic (E {elastic}) (nu {nu}) (density 7850kg/m3))
  (fix wall (- x {wall})) (fix guide (- y 2) (dofs y) (support))
  {rest} (res 0.5))",
            2.0 + eps,
            1.0 + eps / 2.0
        )
    };
    for nu in [0.0, 0.3] {
        let static_bar = |eps| bar(eps, nu, "1000MPa", 1.4, "(load tip (pressure -1MPa) (region (face bar (normal 1 0 0))))");
        let modes = |eps| bar(eps, nu, "200000MPa", 0.4, "(modes 3)");
        let displacement = |s: &sim::Solution| s.value_at([9.0, 1.0, 1.0]).unwrap()[0];
        let want_u = displacement(&solve(&static_bar(0.0), "s", 0.5));
        let want_hz = hz(&solve(&modes(0.0), "s", 0.5));
        for eps in [0.014, 3e-8, 1e-9, 3e-10, 1e-11] {
            let s = solve(&static_bar(eps), "s", 0.5);
            let got = displacement(&s);
            assert!((got / want_u - 1.0).abs() < 0.002, "nu {nu}, eps {eps}: {got} mm vs {want_u} mm");
            let modal = solve(&modes(eps), "s", 0.5);
            let got = hz(&modal);
            assert_eq!(got.len(), 3);
            assert!(got.iter().zip(&want_hz).all(|(a, b)| (a / b - 1.0).abs() < 0.002), "nu {nu}, eps {eps}: {got:?} Hz vs {want_hz:?} Hz");
            let volume = 40.0 + 20.0 * eps;
            for r in [&s.report, &modal.report] {
                assert!((r.volume - volume).abs() < 1e-10 && r.sliver_volume < 1e-10, "nu {nu}, eps {eps}: {} mm³ vs {volume}, dropped {}", r.volume, r.sliver_volume);
            }
        }
    }
}

#[test]
fn an_angled_volume_guide_converges_as_its_free_flank_thins() {
    for (angle, eps, want) in [(7.0_f64, 1e-3, None), (15.0, 1e-4, Some(0.05278)), (15.0, 1e-8, Some(0.05278)), (15.0, 1e-12, Some(0.05278))] {
        let (sin, cos) = angle.to_radians().sin_cos();
        let src = format!(
            "(def bar (rotate-z (move (box 10 {} 2) 5 {} 1) {angle}))
(study s (shape bar) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (- (+ (* x {cos}) (* y {sin})) 1.4))
  (fix guide (- (- (* y {cos}) (* x {sin})) 2) (dofs x y) (support))
  (load tip (force 0 0 10N) (region (- 9 (+ (* x {cos}) (* y {sin}))))) (res 0.5))",
            2.0 + eps,
            1.0 + eps / 2.0
        );
        let sol = try_solve(&src, "s", Some(0.5)).unwrap_or_else(|e| panic!("{angle}°, eps {eps}: {e:?}"));
        assert!(sol.report.converged, "{angle}°, eps {eps}: {:?}", sol.report);
        let got = sol.max_nodal().unwrap().value;
        assert!(got.is_finite() && got > 0.0, "{angle}°, eps {eps}: {got} mm");
        if let Some(want) = want {
            assert!((got - want).abs() < 0.00015, "{angle}°, eps {eps}: {got} mm against {want} mm");
        }
    }
}

#[test]
fn a_sliver_of_another_material_is_kept_on_its_own_field() {
    let src = "(def bar (move (box 10 2.014 2) 5 1.007 1))
(study s (shape bar) (elastic (E (select (- y 2) 1000MPa 1500MPa)) (nu 0))
  (fix wall (- x 0.4)) (load tip (force 1N 0 0) (region (- 9.5 x))))";
    let s = solve(src, "s", 0.5);
    assert!((s.report.volume - 40.28).abs() < 1e-9 && s.report.sliver_volume < 1e-12, "{:?}", s.report);
    let (inner, flank) = (1000.0 * 4.0, 1500.0 * 0.028);
    let (want, centroid) = (8.6 / (inner + flank), (inner * 1.0 + flank * 2.007) / (inner + flank));
    let u = s.value_at([9.0, centroid, 1.0]).unwrap()[0];
    assert!((u / want - 1.0).abs() < 2e-4 && imbalance(&s) < 1e-7, "{u} mm against {want}; imbalance {}", imbalance(&s));
}

#[test]
fn a_sliver_of_another_material_carries_what_acts_on_its_face() {
    let bar = "(def bar (move (box 10 2.014 2) 5 1.007 1))";
    let pressed = format!(
        "{bar}
(study s (shape bar) (elastic (E (select (- y 2) 1000MPa 1500MPa)) (nu 0))
  (fix wall (- x 0.4)) (load tip (pressure -1MPa) (region (face bar (normal 1 0 0)))))"
    );
    let s = solve(&pressed, "s", 0.5);
    let wall = s.report.reactions[0].1[0];
    assert!((wall / -4.028 - 1.0).abs() < 1e-6 && imbalance(&s) < 1e-7, "{wall} N against -4.028");
    let (inner, flank) = (1000.0 * 4.0, 1500.0 * 0.028);
    let (want, centroid) = (8.6 * 4.028 / (inner + flank), (inner * 1.0 + flank * 2.007) / (inner + flank));
    let u = s.value_at([9.0, centroid, 1.0]).unwrap()[0];
    assert!((u / want - 1.0).abs() < 1e-3, "{u} mm against {want}");
    let heated = format!(
        "{bar}
(study s (shape bar) (heat (k (select (- y 2) 0.1W/m/K 0.2W/m/K)))
  (temperature cold (- x 0.4) 20degC) (source q (power 0.001W) (region (- 9.5 x))))"
    );
    let s = solve(&heated, "s", 0.5);
    assert!((s.report.volume - 40.28).abs() < 1e-9 && s.report.sliver_volume < 1e-12, "{:?}", s.report);
    let want = 8.6 * 0.001 / (1e-4 * 4.0 + 2e-4 * 0.028);
    for y in [1.0, 2.007] {
        let rise = s.value_at([9.0, y, 1.0]).unwrap()[0] - 20.0;
        assert!((rise / want - 1.0).abs() < 1e-3, "y {y}: {rise} K against {want}");
    }
    assert!((s.report.reactions[0].1[0] / -0.001 - 1.0).abs() < 1e-6, "{:?}", s.report.reactions);
}

#[test]
fn a_sliver_beside_another_piece_in_its_cell_keeps_to_its_own_material() {
    let src = "(def a (move (box 10 2.0015 2) 5 1.00075 1))
(def b (move (box 10 2 2) 5 3.04 1))
(study s (shape (min a b)) (elastic (E 1000MPa) (nu 0))
  (fix wa (max (- x 0.4) (- y 2.02))) (fix wb (max (- x 0.4) (- 2.02 y)))
  (load pa (force 1N 0 0) (region (max (- 9.5 x) (- y 2.02))))
  (load pb (force 2N 0 0) (region (max (- 9.5 x) (- 2.02 y)))))";
    let s = solve(src, "s", 0.5);
    assert!((s.report.volume - 80.03).abs() < 1e-9 && s.report.sliver_volume < 1e-12, "{:?}", s.report);
    let r = &s.report.reactions;
    assert!((r[0].1[0] + 1.0).abs() < 1e-6 && (r[1].1[0] + 2.0).abs() < 1e-6 && imbalance(&s) < 1e-7, "{r:?}");
    let (a, b) = (8.6 / 4003.0, 2.0 * 8.6 / 4000.0);
    for (y, want) in [(1.0, a), (2.001, a), (3.0, b), (2.05, b)] {
        let u = s.value_at([9.0, y, 1.0]).unwrap()[0];
        assert!((u / want - 1.0).abs() < 1e-2, "y {y}: {u} mm against {want}");
    }
}

#[test]
fn a_sliver_beside_a_coarser_cell_is_kept() {
    let src = "(def bar (min (move (box 10 2.005 2) 5 1.0025 1) (move (box 0.1 1 2) 5.05 2.5 1)))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 0.4)) (load tip (force 1N 0 0) (region (- 9.5 x))))";
    let s = solve(src, "s", 0.5);
    assert!(s.report.refine_depth > 0, "{:?}", s.report);
    assert!((s.report.volume - 40.299).abs() < 1e-5 && s.report.sliver_volume < 1e-12, "{:?}", s.report);
    let u = s.value_at([9.0, 1.0025, 1.0]).unwrap()[0];
    assert!((u / (8.6 / 4010.0) - 1.0).abs() < 1e-3 && imbalance(&s) < 1e-7, "{u} mm against {}", 8.6 / 4010.0);
}

#[test]
fn a_sliver_reads_no_hold_across_a_gap() {
    let bars = |pull: &str| {
        format!(
            "(def a (move (box 10 2.0015 2) 5 1.00075 1))
(def b (move (box 10 2 2) 5 3.04 1))
(study s (shape (min a b)) (elastic (E 1000MPa) (nu 0))
  (fix wa (max (- x 0.435) (- y 2.02))) (fix wb (max (- 9.5 x) (- 2.02 y)))
  (load pa (force 1N 0 0) (region (max (- 9.5 x) (- y 2.02))))
  (load pb (force -{pull}N 0 0) (region (max (- x 0.4) (- 2.02 y)))))"
        )
    };
    let (gently, hard) = (solve(&bars("2"), "s", 0.5), solve(&bars("2000"), "s", 0.5));
    assert!((gently.report.volume - 80.03).abs() < 1e-9 && gently.report.sliver_volume < 1e-12, "{:?}", gently.report);
    for p in [[0.44, 2.001, 1.0], [0.6, 2.001, 1.0], [9.0, 1.0, 1.0], [9.0, 2.001, 1.0]] {
        let (a, b) = (gently.value_at(p).unwrap(), hard.value_at(p).unwrap());
        assert!((0..3).all(|d| (a[d] - b[d]).abs() < 1e-9 * 2.2e-3), "at {p:?}: {a:?} and {b:?}");
    }
    assert!((hard.report.reactions[0].1[0] + 1.0).abs() < 1e-6, "{:?}", hard.report.reactions);
}

#[test]
fn a_sliver_of_another_material_is_held_at_its_own_stiffness() {
    let bar = "(def bar (move (box 10 2.014 2) 5 1.007 1))";
    let pulled = format!(
        "{bar}
(study s (shape bar) (elastic (E (select (- y 2) 1000MPa 200000MPa)) (nu 0))
  (fix wall (- x 0.49)) (fix tip (- 9.5 x) (move 0.001 0 0)))"
    );
    let s = solve(&pulled, "s", 0.5);
    let (want, wall) = (0.001 * (1000.0 * 4.0 + 200000.0 * 0.028) / 9.01, s.report.reactions[0].1[0]);
    assert!((wall / -want - 1.0).abs() < 5e-3, "{wall} N against -{want}");
    let heated = format!(
        "{bar}
(study s (shape bar) (heat (k (select (- y 2) 0.2W/m/K 400W/m/K)))
  (temperature cold (- x 0.49) 20degC) (temperature hot (- 9.5 x) 30degC))"
    );
    let s = solve(&heated, "s", 0.5);
    let (want, cold) = (10.0 * (2e-4 * 4.0 + 0.4 * 0.028) / 9.01, s.report.reactions[0].1[0]);
    assert!((cold / -want - 1.0).abs() < 5e-3, "{cold} W against -{want}");
}

#[test]
fn a_sliver_on_a_mirror_is_held_on_it() {
    let src = "(def bar (move (box 10 2.014 2) 5 1.007 1))
(study s (shape bar) (elastic (E (select (- y 2) 1000MPa 200000MPa)) (nu 0.3))
  (mirror mz z 0) (fix wall (- x 0.4)) (load tip (force 0 0 -1N) (region (- 9.5 x))))";
    let s = solve(src, "s", 0.5);
    let w = s.value_at([9.0, 2.007, 0.0]).unwrap()[2];
    assert!(w.abs() < 1e-9 && imbalance(&s) < 1e-9, "{w} mm off the plane");
}

#[test]
fn a_slivers_weight_and_stiffness_are_its_materials() {
    let bar = "(def bar (move (box 10 2.014 2) 5 1.007 1))";
    let weighed = format!(
        "{bar}
(study s (shape bar) (elastic (E 1000MPa) (nu 0) (density (select (- y 2.03) 1000kg/m3 1000000kg/m3)))
  (fix wall (- x 0.4)) (gravity 9.81m/s2 0 0))"
    );
    let s = solve(&weighed, "s", 0.5);
    let (want, body) = (40.28e-9 * 1000.0 * 9.81, s.report.applied[0].1[0]);
    assert!((body / want - 1.0).abs() < 1e-9 && imbalance(&s) < 1e-9, "{body} N against {want}");
    let pulled = format!(
        "{bar}
(study s (shape bar) (elastic (E (select (- y 2) 1000MPa (select (- y 2.03) 1500MPa 100000MPa))) (nu 0))
  (fix wall (- x 0.4)) (load tip (force 1N 0 0) (region (- 9.5 x))))"
    );
    let s = solve(&pulled, "s", 0.5);
    let (inner, flank) = (1000.0 * 4.0, 1500.0 * 0.028);
    let (want, centroid) = (8.6 / (inner + flank), (inner * 1.0 + flank * 2.007) / (inner + flank));
    let u = s.value_at([9.0, centroid, 1.0]).unwrap()[0];
    assert!((u / want - 1.0).abs() < 2e-4, "{u} mm against {want}");
}

#[test]
fn a_lips_weight_beyond_a_hold_is_that_holds() {
    let bar = |fixes: &str, g: &str| {
        format!(
            "(def bar (move (box 10.014 2 2) 5.007 1 1))
(study s (shape bar) (elastic (E 1000MPa) (nu 0) (density 1000kg/m3))
  {fixes} (gravity {g}))"
        )
    };
    let wall = "(fix wall (max (- 8 x) (- x 10)))";
    let w = 40.056e-9 * 1000.0 * 9.81;
    let s = solve(&bar(wall, "9.81m/s2 0 0"), "s", 0.5);
    let body = s.report.applied[0].1[0];
    assert!((body / w - 1.0).abs() < 1e-9 && imbalance(&s) < 1e-9, "{body} N against {w}; {:?}", s.report.reactions);
    let s = solve(&bar(wall, "0 -9.81m/s2 0"), "s", 0.5);
    let turn = s.report.applied_moments[0][2];
    assert!((turn / (-w * 5.007) - 1.0).abs() < 1e-9 && moment_imbalance(&s) < 1e-9, "{turn} N mm against {}", -w * 5.007);
    let s = solve(&bar("(fix low (max (- 8 x) (- x 10) (- z 1))) (fix high (max (- 8 x) (- x 10) (- 1 z)))", "9.81m/s2 0 0"), "s", 0.5);
    let (body, held) = (s.report.applied[0].1[0], -s.report.reactions.iter().map(|r| r.1[0]).sum::<f64>());
    assert!((body / w - 1.0).abs() < 1e-9 && (held / w - 1.0).abs() < 1e-9 && moment_imbalance(&s) < 1e-9, "{body} N, held {held}, against {w}");
    let s = solve(&bar(&format!("{wall} (fix guide (- 9.9 x) (dofs y))"), "0 -9.81m/s2 0"), "s", 0.5);
    let (body, guide) = (s.report.applied[0].1[1], s.report.reactions[1].1[1]);
    assert!((body / -w - 1.0).abs() < 1e-9 && imbalance(&s) < 1e-9 && moment_imbalance(&s) < 1e-9, "{body} N against -{w}; {:?}", s.report.reactions);
    assert!(guide > 0.0, "{:?}", s.report.reactions);
    let reactions = |guide: &str| solve(&bar(&format!("{wall} (fix guide {guide} (dofs y))"), "0 -9.81m/s2 0"), "s", 0.5).report.reactions;
    let (near, far) = (reactions("(- x 1)"), reactions("(min (- x 1) (- 10.02 x))"));
    for (a, b) in near.iter().zip(&far) {
        assert!((a.1[1] - b.1[1]).abs() < 1e-9 * w, "{near:?} against {far:?}");
    }
}

#[test]
fn a_hold_beside_another_material_keeps_its_edge() {
    let heated = "(def bar (move (box 10 2 2) 5 1 1))
(study s (shape bar) (heat (k (select (- x 2) 0.2W/m/K 400W/m/K)))
  (temperature cold (- x 1.999) 20degC) (source q (power 1W) (region (- 9.5 x))))";
    let s = solve(heated, "s", 0.5);
    let t = s.value_at([9.0, 1.0, 1.0]).unwrap()[0];
    assert!((t - 26.25).abs() < 0.01 && (s.report.reactions[0].1[0] + 1.0).abs() < 1e-9, "{t} C; {:?}", s.report.reactions);
    let pulled = "(def bar (move (box 10 2 2) 5 1 1))
(study s (shape bar) (elastic (E (select (- x 2) 1000MPa 200000MPa)) (nu 0))
  (fix wall (- x 1.999)) (load tip (force 1N 0 0) (region (- 9.5 x))))";
    let s = solve(pulled, "s", 0.5);
    let (u, want) = (s.value_at([9.0, 1.0, 1.0]).unwrap()[0], 2.5e-7 + 8.75e-6 + 1.25e-7);
    assert!((u / want - 1.0).abs() < 1e-3 && imbalance(&s) < 1e-9, "{u} mm against {want}");
}

#[test]
fn a_hold_beside_a_laminate_a_guide_reaches_keeps_its_edge() {
    let pulled = |guide: &str| {
        format!(
            "(def bar (move (box 10 2 2) 5 1 1))
(study s (shape bar) (elastic (E (select (- x 2) 1000MPa (select (- x 2.03) 200000MPa 100000MPa))) (nu 0))
  (fix wall (- x 1.999)) {guide} (load tip (force 1N 0 0) (region (- 9.5 x))))"
        )
    };
    let want = 2.5e-7 + 3.75e-8 + 1.7425e-5 + 1.25e-7;
    for guide in ["", "(fix guide (- 2.01 x) (dofs y))"] {
        let s = solve(&pulled(guide), "s", 0.5);
        let u = s.value_at([9.0, 1.0, 1.0]).unwrap()[0];
        assert!((u / want - 1.0).abs() < 1e-3 && imbalance(&s) < 1e-9, "{guide}: {u} mm against {want}");
    }
}

#[test]
fn a_thin_layer_of_another_material_leaves_its_claims_unknown() {
    let skin = |step: &str| {
        format!(
            "(def bar (move (box 10 2.0015 2) 5 1.00075 1))
(study s (shape bar) (heat (k (select (- y {step}) 0.2W/m/K 400W/m/K)))
  (temperature cold (- x 0.4) 20degC) (source q (power 0.01W) (region (- 9.5 x))) (res 0.5))
(require hot (max-temperature s > 100degC))"
        )
    };
    let coat = "(def slab (move (box 8 2 2) 4 1 1))
(def coat (move (box 0.005 2 2) 8.0025 1 1))
(study s (shape (min slab coat)) (heat (k (select (- x 8) 1W/m/K 0.0001W/m/K)))
  (temperature cold (- x 0.4) 20degC)
  (convection hot (face coat (normal 1 0 0)) (coefficient 100W/m2/K) (ambient 120degC)) (res 0.5))
(require cool (max-temperature s < 100degC))";
    for src in [skin("2.0001"), skin("2.0008"), coat.to_string()] {
        let c = checks(&src).remove(0).1;
        assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    }
}

#[test]
fn a_guide_over_a_walls_edge_cell_leaves_the_walls_edge_where_it_is() {
    let src = "(def bar (move (box 20 2 2) 10.0 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 1.3))
  (fix g (- (abs (- x 1.3)) 0.3) (dofs y) (support))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))";
    let v = solve(src, "s", 0.5).max_nodal().unwrap().value;
    assert!((v / 0.187 - 1.0).abs() < 2e-3, "{v} against 0.187");
}

#[test]
fn a_wall_a_millionth_short_of_a_cell_plane_beside_a_guide_holds_its_bar() {
    for (cut, truth) in [(0.999999, 0.19), (0.996, 0.19004)] {
        let src = format!(
            "(def bar (move (box 20 2 2) 10.0 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x {cut}))
  (fix g (- 1 x) (dofs y) (support))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))"
        );
        for res in [1.0, 0.5, 0.25] {
            let v = solve(&src, "s", res).max_nodal().unwrap().value;
            assert!((v / truth - 1.0).abs() < 2e-3, "cut {cut}, res {res}: {v} against {truth}");
        }
    }
}

#[test]
fn a_column_on_a_held_floor_band_sinks_as_its_free_height_says() {
    for t in [0.01, 0.05] {
        let study = format!(
            "(body bar (shape (move (box 3.0 3.0 3.0) 1.5 1.5 1.5)))
(study s (shape (shape-of bar)) (elastic (E 1MPa) (nu 0) (density 7850kg/m3))
  (mirror mx x 0) (mirror my y 0) (fix floor (- z {t}) (dofs z) (support)) (gravity 0 0 -9.81m/s2) (res 0.3))"
        );
        let (v, lo, hi) = claim_band(&checks(&format!("{study}\n(require sinks (max-displacement s < 1mm))")).remove(0).1).unwrap();
        let truth = 7850.0 * 9.81e-9 * (3.0f64 - t).powi(2) / 2.0;
        assert!(lo <= truth && truth <= hi && (v / truth - 1.0).abs() < 1e-6, "t {t}: {v} in [{lo}, {hi}] against {truth}");
        let s = solve(&study, "s", 0.3);
        assert!(s.report.buckle.as_ref().is_some_and(|b| b.failure.is_none()), "t {t}: {:?}", s.report.buckle);
        let (weight, floor) = (7850.0 * 9.81e-9 * 27.0, s.report.reactions.iter().find(|r| r.0 == "floor").unwrap().1[2]);
        assert!((floor / weight - 1.0).abs() < 1e-6 && imbalance(&s) < 1e-6, "t {t}: the floor carries {floor} of {weight}; imbalance {}", imbalance(&s));
    }
}

#[test]
fn a_source_over_a_band_held_at_a_temperature_heats_nothing_beyond_it() {
    for t in [0.05, 0.1] {
        let bar = |power: f64, region: &str| {
            let src = format!(
                "(body bar (shape (move (box 3 1 1) 1.5 0 0)))
(study s (shape (shape-of bar)) (heat (k 0.5W/m/K))
  (temperature cold (- x {t}) 20degC) (source q (power {power}W) (region {region})))"
            );
            let s = solve(&src, "s", 0.3);
            (s.max_nodal().unwrap().value, s.report.reactions.iter().find(|r| r.0 == "cold").unwrap().1[0])
        };
        let (all, off) = (bar(0.01, "-1"), bar(0.01 * (3.0 - t) / 3.0, &format!("(- {t} x)")));
        let rise = 0.01 / 3.0 * (3.0 - t).powi(2) / (2.0 * 0.0005);
        assert!(((all.0 - off.0) / rise).abs() < 1e-6, "t {t}: {} heated all through, {} with the band left out", all.0, off.0);
        assert!((all.1 / -0.01 - 1.0).abs() < 1e-9, "t {t}: the fix takes {} W of 0.01", all.1);
    }
}
