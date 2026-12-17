use super::*;
use ink_ext as ink;

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_nearly_incompressible_material_keeps_its_poissons_ratio() {
    for nu in ["0.4999", "0.49"] {
        let src = format!(
            "(study pull (shape (box 10 4 4)) (elastic (E 2000MPa) (nu {nu}) (yield 40MPa))
  (fix left (+ x 4)) (load right (force 100N 0 0) (region (- 4 x))) (res 1))
(require stress-safe (max-stress pull < 1MPa))
(require deflection-safe (max-displacement pull < 0.00001))"
        );
        for (name, c) in checks(&src) {
            assert!(c.status == ink::claims::Status::Fails && c.accuracy.is_none(), "nu {nu}, {name}: {c:?}");
            let v = measured(&c).unwrap();
            if name == "stress-safe" {
                assert!(v > 6.0 && v < 8.0, "nu {nu}: stress {v}");
            }
        }
    }
}

#[test]
fn stress_with_no_cell_beyond_the_support_margin_is_no_measurement() {
    let src = |margin: &str| {
        format!(
            "(study pull (shape (box 2 2 2)) (elastic (E 2000MPa) (nu 0.3) (yield 40MPa))
  (fix left (+ x 0.5)) (load right (force 40N 0 0) (region (- 0.5 x))) (res 0.5) {margin})
(require stress-safe (max-stress pull < 1MPa))
(require yield-safe (min-safety-factor pull > 10))"
        )
    };
    for (name, c) in checks(&src("")) {
        assert_eq!(c.status, ink::claims::Status::Unknown, "{name}: {c:?}");
        assert!(measured(&c).is_err_and(|m| m.contains("support margin")), "{name}: {c:?}");
    }
    for (name, c) in checks(&src("(support-margin 0)")) {
        assert!(c.status != ink::claims::Status::Holds && c.accuracy.is_none(), "{name}: {c:?}");
        let v = measured(&c).unwrap();
        assert!(if name == "stress-safe" { v > 5.0 && v < 12.0 } else { v > 3.3 && v < 8.0 }, "{name}: {v}");
    }
}

fn strip(force: &str, claims: &str) -> String {
    format!(
        "(body strip (shape (move (box 105 10 1) 47.5 0 0.5)))
(study tip (shape (shape-of strip)) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
  (fix wall (- x 0)) (load end (force {force}) (region (- 99 x))) (res 1))
{claims}"
    )
}

#[test]
fn the_peak_stress_and_its_claims_are_read_at_the_surface() {
    let src = strip("0 0 -1N", "(require safe (min-safety-factor tip > 10))\n(require low (max-stress tip < 20MPa))");
    let s = solve(&src, "tip", 1.0);
    let p = s.max_cell_scalar().unwrap();
    let beam = 6.0 * (99.5 - p.at[0]) / 10.0;
    assert!((p.value - beam).abs() < 0.03 * beam, "peak {} at {:?}, beam theory {beam}", p.value, p.at);
    let (_, probe, _) = s.field_at_point(p.at).unwrap();
    assert!((probe - p.value).abs() < 1e-9 * p.value, "the probe there reads {probe}, the peak {}", p.value);
    for (name, c) in checks(&src.replace("(res 1)", "(res 0.5)")) {
        assert_eq!(c.status, ink::claims::Status::Fails, "{name}: {:?}", measured(&c));
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_hole_s_concentration_is_read_at_its_edge() {
    // Kirsch/Heywood Kt = 3.02 at d/W = 0.1 -> 30.2 MPa.
    let src = "(body plate (shape (subtract (move (box 120 60 2) 0 0 1) (cylinder-z 3 10))))
(study pull (shape (shape-of plate)) (elastic (E 200000MPa) (nu 0.3))
  (fix left (+ x 58) (dofs x))
  (fix ly (max (+ x 58) (- (abs y) 1)) (dofs y))
  (fix lz (+ x 58) (dofs z))
  (load right (force 1200N 0 0) (region (- 58 x))))";
    let s = solve(src, "pull", 1.0);
    let p = s.max_cell_scalar().unwrap();
    assert!((p.value - 30.23).abs() < 0.12 * 30.23, "peak {} at {:?}", p.value, p.at);
    assert!((v3_norm2(p.at) - 3.0).abs() < 0.1, "at the hole's edge: {:?}", p.at);
    let (_, probe, _) = s.field_at_point([0.0, 3.0, 1.0]).unwrap();
    assert!((probe - p.value).abs() < 0.05 * probe, "probe at the edge {probe}, peak {}", p.value);
}

fn v3_norm2(p: [f64; 3]) -> f64 {
    p[0].hypot(p[1])
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_claim_that_counting_the_support_margin_would_change_is_unknown() {
    let src = "(body beam (shape (move (box 105 10 10) 47.5 0 0)))
(study near (shape (shape-of beam)) (elastic (E 200000MPa) (nu 0.3))
  (fix wall (- x 0)) (load close (force 0 0 -1000N) (region (max (- 1 x) (- x 2)))) (res 1))
(study inside (shape (shape-of beam)) (elastic (E 200000MPa) (nu 0.3))
  (fix wall (- x 0)) (load lost (force 0 0 -1000N) (region (+ x 1))) (load tip (force 0 0 -1N) (region (- 99 x))) (res 1))
(require near-ok (max-stress near < 15MPa))
(require near-left-out (max-stress near < 15MPa (excluding support-margin)))";
    let c = checks(src);
    let (m, why) = metric_evidence(&c[0].1);
    let ex = m.excluded.iter().find(|e| e.key == "support-margin").expect("the margin's peak");
    assert!(c[0].1.status == ink::claims::Status::Unknown && ex.value > 15.0 && ex.what.contains("within 2 mm of fix 'wall'"), "{:?}", c[0].1);
    let (why, how) = why.expect("why it is undecided");
    assert!(why.contains("the verdict is fails") && how.contains("model the support's contact") && how.contains("(excluding support-margin)"), "{why} / {how}");
    let (m, why) = metric_evidence(&c[1].1);
    assert!(c[1].1.status == ink::claims::Status::Unknown && why.is_some_and(|w| w.0.contains("three grids moving apart")), "{:?}", c[1].1);
    assert!(m.warnings.iter().any(|w| w.contains("leaving out") && w.contains("on purpose")), "{:?}", m.warnings);
    let near = solve(src, "near", 1.0);
    assert!(near.report.warnings.iter().any(|w| w.contains("load 'close': 100% of it lies within the support margin")), "{:?}", near.report.warnings);
    let inside = solve(src, "inside", 1.0);
    let w = &inside.report.warnings;
    assert!(w.len() == 1 && w[0].contains("load 'lost': 100% of it lies inside a fix's region"), "{w:?}");
    let refused = load(&format!("{src}\n(require typo (max-stress near < 15MPa (excluding margin)))")).err().expect("refused");
    assert!(refused.message.contains("leaves out nothing called margin"), "{}", refused.message);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_symmetry_plane_has_no_support_margin() {
    // Kirsch/Heywood Kt = 3.02 at d/W = 0.1 -> 30.2 MPa at (0, 3).
    let src = "(body plate (shape (max (subtract (move (box 120 60 4) 0 0 2) (cylinder-z 3 20)) (neg x) (neg y))))
(study pull (shape (shape-of plate)) (elastic (E 200000MPa) (nu 0.3))
  (mirror symx x 0)
  (mirror symy y 0)
  (fix pad (max (- 50 x) (- y 5) (- z 0.01)) (dofs z) (support))
  (load right (force 1200N 0 0) (region (- 58 x)))
  (res 0.5))
(require peak (max-stress pull < 25MPa))";
    let s = solve(src, "pull", 0.5);
    assert_eq!(s.plane_holds, [true, true, false]);
    let p = s.max_cell_scalar().unwrap();
    assert!((p.value - 30.23).abs() < 0.06 * 30.23 && p.at[0] < 0.5 && (v3_norm2(p.at) - 3.0).abs() < 0.3, "peak {} at {:?}", p.value, p.at);
    let c = checks(src);
    assert!(c[0].1.status == ink::claims::Status::Unknown && grid_error(&c[0].1).is_some_and(|e| e > measured(&c[0].1).unwrap() - 25.0), "{:?}", c[0].1);
    for dofs in ["x y", "x z"] {
        let s = solve(&src.replace("(mirror symx x 0)", &format!("(fix symx (- x 0.01) (dofs {dofs}))")), "pull", 1.0);
        assert!(!s.plane_holds[0], "(dofs {dofs})");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_claim_on_a_part_its_loads_buckle_is_unknown() {
    let claims = "(require ok (min-safety-factor tip > 1))\n(require checked (min-safety-factor tip > 1 (excluding buckling)))";
    let c = checks(&strip("-1000N 0 0", claims).replace("(res 1)", "(res 0.25)"));
    let (m, why) = metric_evidence(&c[0].1);
    assert!(c[0].1.status == ink::claims::Status::Unknown && m.excluded.iter().any(|e| e.key == "buckling"), "{:?}", c[0].1);
    assert!(why.is_some_and(|w| w.0.contains("estimated linear buckling factor") && w.1.contains("stiffen the part")), "{why:?}");
    assert_eq!(c[1].1.status, ink::claims::Status::Holds, "{:?}", c[1].1);
    let pulled = checks(&strip("1000N 0 0", claims).replace("(res 1)", "(res 0.25)"));
    assert!(pulled.iter().all(|c| c.1.status == ink::claims::Status::Holds), "{pulled:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_thin_region_takes_the_whole_face_it_lies_under() {
    let src = |d: f64, r: f64| {
        format!(
            "(body bar (shape (move (box 100 10 10) 50 0 0)))
(study s (shape (shape-of bar)) (elastic (E 200000MPa) (nu 0.3))
  (fix wall (- x 1)) (load p (pressure 1MPa) (region (- (- 100 {d}) x))) (res {r}))"
        )
    };
    for (d, r) in [(0.001, 1.0), (0.01, 1.0), (0.01, 0.3), (0.1, 1.0), (0.5, 1.0)] {
        let s = solve(&src(d, r), "s", r);
        let f = s.report.applied.iter().find(|a| a.0 == "p").unwrap().1;
        assert!((f[0] + 100.0).abs() < 0.2 && f[1].abs() < 1e-3 && f[2].abs() < 1e-3, "d {d}, cells {r}: {f:?}");
    }
    assert!(study_error(&src(-0.001, 1.0)).contains("load 'p' (a pressure) touches none of the part's surface"));
}

#[test]
fn a_thin_convection_region_cools_the_whole_face() {
    let src = |d: f64| {
        format!(
            "(body slab (shape (move (box 10 20 20) 5 0 0)))
(study s (shape (shape-of slab)) (heat (k 0.2W/m/K))
  (convection faces (- (- 5 {d}) (abs (- x 5))) (coefficient 50W/m2/K) (ambient 20degC))
  (source gen (power 1W) (region (- (abs (- x 5)) 10))))"
        )
    };
    for (d, r) in [(0.001, 1.0), (0.01, 1.0), (0.01, 0.5)] {
        let s = solve(&src(d), "s", r);
        let (centre, face) = (s.value_at([5.0, 0.0, 0.0]).unwrap()[0], s.value_at([0.0, 0.0, 0.0]).unwrap()[0]);
        assert!((centre - 60.625).abs() < 0.5 && (face - 45.0).abs() < 0.5, "d {d}, cells {r}: centre {centre}, face {face}");
    }
    assert!(study_error(&src(-0.001)).contains("convection 'faces' touches none of the part's surface"));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_thin_wall_off_the_grid_reads_its_surface_stress() {
    let src = "(body strip (shape (move (box 105 10 0.7) 47.5 0 0.5)))
(study tip (shape (shape-of strip)) (elastic (E 200000MPa) (nu 0.3))
  (fix wall (- x 0)) (load end (force 0 0 -1N) (region (- 99 x))))";
    for r in [0.5, 0.25] {
        let p = solve(src, "tip", r).max_cell_scalar().unwrap();
        let beam = 6.0 * (99.5 - p.at[0]) / (10.0 * 0.49);
        assert!((p.value - beam).abs() < 0.05 * beam, "cells {r}: peak {} at {:?}, beam theory {beam}", p.value, p.at);
    }
}

#[test]
fn a_modulus_no_material_has_is_refused_with_its_unit() {
    let src =
        |e: &str| format!("(body b (shape (box 10 10 10)))\n(study s (shape (shape-of b)) (elastic (E {e}) (nu 0.3)) (fix f (+ x 4)) (load l (force 1N 0 0) (region (- x 4))))");
    let refused = |e: &str| load(&src(e)).err().expect("refused").message;
    assert!(refused("200e9").contains("is a bare number"));
    let e = refused("200e9MPa");
    assert!(e.contains("stiffer than any material"), "{e}");
    assert!(refused("0").contains("not positive"));
    assert!(refused("1e-9MPa").contains("softer than any solid"));
    solve(&src("200GPa"), "s", 1.0);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn every_static_solve_finds_its_buckling_load() {
    let found = |force: &str| {
        let s = solve(&strip(force, ""), "tip", 0.5);
        (s.report.buckle.as_ref().and_then(|b| b.answer()), s.report.warnings)
    };
    for (force, euler) in [("-1000N 0 0", 41.5 / 1000.0), ("-30N 0 0", 41.5 / 30.0), ("-15N 0 0", 41.5 / 15.0)] {
        let (factor, warnings) = found(force);
        assert!(factor.is_some_and(|(_, f)| (f / euler - 1.0).abs() < 0.05), "{force}: {factor:?}");
        assert_eq!(warnings.iter().any(|w| w.starts_with("buckles")), euler < 1.0, "{force}: {warnings:?}");
    }
    for force in ["1000N 0 0", "0 0 -1N"] {
        let (factor, warnings) = found(force);
        assert!(factor.is_some_and(|(low, _)| low == 100.0) && !warnings.iter().any(|w| w.contains("buckl")), "{force}: {factor:?} {warnings:?}");
    }
    let c = checks(&strip("-30N 0 0", "(require ok (min-safety-factor tip > 1))").replace("(res 1)", "(res 0.25)"));
    assert_eq!(c[0].1.status, ink::claims::Status::Holds, "{:?}", c[0].1);
    let claims = "(require two (min-safety-factor tip > 2))\n(require five (min-safety-factor tip > 5))\n(require five-strength (min-safety-factor tip > 5 (excluding buckling)))";
    let c = checks(&strip("-15N 0 0", claims).replace("(res 1)", "(res 0.25)"));
    assert_eq!(c[0].1.status, ink::claims::Status::Holds, "{:?}", c[0].1);
    assert!(c[1].1.status == ink::claims::Status::Unknown && undecided(&c[1].1).contains("buckle"), "{:?}", c[1].1);
    assert_eq!(c[2].1.status, ink::claims::Status::Holds, "{:?}", c[2].1);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_claim_holds_only_where_coarser_grids_agree() {
    // Peterson finite-width Kt -> 30.1 MPa peak.
    let src = "(body plate (shape (subtract (box 100 50 5) (cylinder-z 2 20))) (attr material \"steel\"))
(study def (shape (shape-of plate)) (elastic (material steel))
  (fix wall (+ x 49)) (load pull (force 2500N 0 0) (region (- 49 x))) (res 1))
(require peak (max-stress def < 25MPa (excluding support-margin)))
(require sf (min-safety-factor def > 9 (excluding support-margin)))";
    for (name, c) in checks(src) {
        assert_eq!(c.status, ink::claims::Status::Unknown, "{name}: {c:?}");
        assert!(undecided(&c).contains("cells of 2 mm cannot see the part") && undecided(&c).contains("refine (res r) to 0.34"), "{name}: {}", undecided(&c));
    }
    let bar = format!("{BAR}\n(require low (max-stress pull < 15MPa))");
    let (_, c) = &checks(&bar)[0];
    assert_eq!(c.status, ink::claims::Status::Holds, "{c:?}");
}

#[test]
fn a_part_too_thin_for_the_coarser_grids_is_checked_on_finer_ones() {
    let src = "(body bar (shape (move (box 100 3 3) 50 0 0)) (attr material \"steel\"))
(study bend (shape (shape-of bar)) (elastic (material steel))
  (fix root (- x 1)) (load tip (force 0 0 -10N) (region (- 99 x))) (res 2))
(require stiff (max-displacement bend < 50))";
    let (_, c) = &checks(src)[0];
    assert_eq!(c.status, ink::claims::Status::Holds, "{c:?}");
    let ink::claims::Evidence::Metric { measured, estimate, .. } = &c.evidence else { panic!("{c:?}") };
    assert!(measured.res == Some(1.0) && measured.finest == Some(0.5), "{c:?}");
    assert!(estimate.as_ref().is_some_and(|e| e.contains("three grids close, not in order")), "{estimate:?}");
    let (v, lo, hi) = claim_band(c).unwrap();
    assert!(lo <= 2.3748 && 2.3748 <= hi, "{v} in [{lo}, {hi}]");
    let (_, c) = &checks(&src.replace("(res 2)", "(res 1)"))[0];
    assert_eq!(c.status, ink::claims::Status::Holds, "{c:?}");
    assert!(estimate.as_ref().is_some_and(|e| ["2", "1", "4"].iter().all(|h| words(e).contains(h))), "{estimate:?}");
}

const SLIT: &str = "(body bar (shape (subtract (move (box 100 10 10) 50 0 0) (move (box 0.4 20 9) 20.2 0 0.5))) (attr material \"steel\"))
(study def (shape (shape-of bar)) (elastic (material steel))
  (fix root (- x 1)) (load tip (force 0 0 -100N) (region (- 99 x))))
(require sf (min-safety-factor def > 2))
(require stiff (max-displacement def < 0.5))
(require loose (max-displacement def < 1))";

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_slit_whose_hinge_lies_inside_a_cell_opens() {
    for h in [1.004, 0.502] {
        let s = solve(SLIT, "def", h);
        let tip = -s.value_at([99.5, 0.0, 0.0]).unwrap()[2];
        assert!(s.report.thin_left.is_none() && s.report.cells_refined > 0, "{h} mm: {:?}", s.report.warnings);
        assert!(tip > 0.95 * 4.33 && tip < 1.05 * 5.69, "{h} mm: tip {tip}");
    }
    for (name, c) in checks(SLIT) {
        if name == "sf" {
            let ink::claims::Evidence::Metric { measured, .. } = &c.evidence else { panic!("{c:?}") };
            assert!(
                matches!(c.status, ink::claims::Status::Unknown | ink::claims::Status::Fails)
                    && (c.status != ink::claims::Status::Unknown || undecided(&c).contains("grid"))
                    && measured.excluded.iter().any(|e| e.key == "sharp-corners")
                    && !undecided(&c).contains("sharp inside corner"),
                "{name}: {c:?}"
            );
        } else {
            assert_eq!(c.status, ink::claims::Status::Fails, "{name}: {c:?}");
        }
    }
    let elastic = SLIT.replace("-100", "-1").replace("(require sf (min-safety-factor def > 2))\n", "").replace("< 0.5", "< 0.01");
    let (name, c) = &checks(&elastic)[0];
    assert!(name == "stiff" && c.status == ink::claims::Status::Fails, "{name}: {c:?}");
}

#[test]
fn a_thin_ligament_keeps_its_bending_in_a_cut_cell() {
    let src = "(body bar (shape (subtract (move (box 20 4 4) 10 0 0) (move (box 0.4 8 3.95) 5.2 0 0.025))) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -0.00001N) (region (- 19 x))))";
    let tip = |s: &sim::Solution| -s.value_at([19.5, 0.0, 0.0]).unwrap()[2];
    let split = solve(src, "s", 0.5);
    assert!(split.report.cells_refined > 0, "{:?}", split.report.warnings);
    assert!(split.report.thin_left.is_some() || tip(&split) > 5e-5 && tip(&split) < 2e-4, "{}", tip(&split));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_sheet_across_the_axes_bends_as_one_along_them() {
    let sheet = |turn: f64| {
        let (s, c) = (turn.to_radians().sin(), turn.to_radians().cos());
        format!(
            "(def part (rotate-x (move (box 8 1 0.05) 4 0 0) {turn}))
(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1)) (load tip (force 0 {}N {}N) (region (- 7 x))))",
            1e-5 * s,
            -1e-5 * c
        )
    };
    let tip = |turn: f64| solve(&sheet(turn), "s", 0.5).max_nodal().unwrap().value;
    let (along, across) = (tip(0.0), tip(45.0));
    assert!(across > 0.5 * along && across < 1.5 * along, "along {along}, turned {across}");
}

#[test]
fn a_coarsest_grid_split_to_the_next_s_cells_is_checked_one_grid_finer() {
    use ink::claims::Status::{Holds, Unknown};
    // A 4 mm bar at res 1 is read on cells of 1, 2 and 2 mm (4 split to 2), no three; on 0.5, 1 and 2 none splits.
    let src = "(import \"std\")
(study s (shape (min (move (box 60 4 4) 10 0 0) (move (box 8 6 6) 16 0 0))) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
 (fix hold (- (abs x) 1)) (load tip (force 0 0 -100N) (region (- 39 x))) (res 1))
(require lt-x (max-stress s < 1000MPa (excluding sharp-corners)))
(require stiff (max-displacement s < 0.4))
(require near (max-displacement s < 0.385))";
    let (coarse, fine) = (checks(src), checks(&src.replace("(res 1)", "(res 0.5)")));
    for ((name, c), (_, asked_finer)) in coarse.iter().zip(&fine) {
        assert_eq!(c.status, if name == "near" { Unknown } else { Holds }, "{name}: {c:?}");
        let m = metric_evidence(c).0;
        assert!(m.res == Some(0.5) && m.finest.is_none(), "{name}: {c:?}");
        assert_eq!(claim_band(c), claim_band(asked_finer), "{name}: as asked at res 0.5");
    }
    // The finer three's grid error decides as any three's does.
    assert!(undecided(&coarse[2].1).contains("its grid error is about") && undecided(&coarse[2].1).contains("more than its margin"), "{:?}", coarse[2].1);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn grids_split_to_the_same_cells_check_no_claim() {
    let src = "(body bar (shape (subtract (move (box 20 4 4) 10 0 0) (move (box 0.4 8 3.95) 5.1 0 0.025))) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -0.00001N) (region (- 19 x))) (res 0.5))
(require stiff (max-displacement s < 0.00008))";
    let (_, c) = &checks(src)[0];
    assert_ne!(c.status, ink::claims::Status::Holds, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_coarsest_grid_that_misses_a_hinge_checks_no_claim() {
    let disp = "(body bar (shape (move (subtract (move (box 20 4 4) 10 0 0) (move (box 0.4 8 3.9) 4.9 0 0.05)) 0 0 0.09)) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -0.00001N) (region (- 19 x))) (res 0.5))
(require stiff (max-displacement s < 1.2e-05))";
    let stress = "(body bar (shape (subtract (move (box 20 4 4) 10 0 0) (move (box 0.4 8 3.2) 5.1 0 0.4))) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -0.00001N) (region (- 19 x))) (res 0.5))
(require strong (max-stress s < 0.00027MPa))";
    for src in [disp, stress] {
        let (name, c) = &checks(src)[0];
        assert_ne!(c.status, ink::claims::Status::Holds, "{name}: {c:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn thin_material_is_found_wherever_the_samples_fall() {
    let bar = |slit: &str, dz: f64| {
        format!(
            "(body bar (shape (move (subtract (move (box 20 4 4) 10 0 0) (move (box 0.4 8 3.95) {slit} 0 0.025)) 0 0 {dz})) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -0.00001N) (region (- 19 x))))"
        )
    };
    for (slit, dz) in [("5.1", 0.04), ("5.0", 0.0)] {
        let s = solve(&bar(slit, dz), "s", 0.5);
        let tip = s.max_nodal().unwrap().value;
        let said = s.report.thin_left.is_some();
        assert!(said || tip > 4e-5, "slit at {slit}, moved {dz}: {tip} mm, split {}, {:?}", s.report.cells_refined, s.report.warnings);
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn material_thinner_than_the_floor_is_decided_only_beside_resolved_material() {
    let part = |shape: &str, load: &str, claim: &str| {
        format!(
            "(body part (shape (min (move (box 4 6 6) 2 0 0) {shape})) (attr material \"steel\"))
(study s (shape (shape-of part)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -1e-5N) (region {load})) (res 0.5))
(require a {claim})"
        )
    };
    let status = |src: &str| checks(src).remove(0).1.status;
    for fin in ["(move (box 20 1 0.05) 10 0 0)", "(rotate-x (move (box 21 1 0.05) 13.5 0 0) 45)"] {
        let src = part(fin, "(- 19 x)", "(max-displacement s < 1)");
        assert_eq!(status(&src), ink::claims::Status::Unknown, "{fin}");
    }
    let wedge = "(max (move (box 20 1 1) 10 0 0) (- (abs z) (* 0.03125 (- 20 x))))";
    assert_eq!(status(&part(wedge, "(- 15 x)", "(max-displacement s < 1)")), ink::claims::Status::Unknown);
    let stub = "(move (box 4.1 4 0.05) 2.05 0 3.025)";
    let src = part(stub, "(max (- 3.5 x) (- x 4))", "(max-displacement s < 1e-6)").replace("(res 0.5)", "(res 0.25)");
    assert_eq!(status(&src), ink::claims::Status::Holds);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn split_cells_carry_a_uniform_strain_exactly() {
    let src = "(body bar (shape (subtract (box 100 10 10) (move (box 10 0.4 9) 0 1.124 0.5))))
(study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0.3))
  (fix a (+ x 49.5) (dofs x) (move (* 0.001 x) 0 0)) (fix b (- x 49.5) (dofs x) (move (* 0.001 x) 0 0)))";
    let s = solve(src, "pull", 1.004);
    assert!(s.report.cells_refined > 0 && s.report.thin_left.is_none(), "{:?}", s.report.warnings);
    for p in [[3.0, 1.0, 3.0], [3.0, 1.5, 3.0], [0.3, 0.9, -3.9], [0.3, 1.4, -4.2], [-4.0, 1.3, -4.1]] {
        let (u, (sigma, _, _)) = (s.value_at(p).unwrap(), s.field_at_point(p).unwrap());
        assert!((u[0] - 0.001 * p[0]).abs() < 1e-8 && (sigma[0] - 1.0).abs() < 1e-5, "{p:?}: u {u:?}, stress {sigma:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_gap_the_cells_glue_shut_decides_no_claim() {
    for h in [2.0, 4.0] {
        let s = solve(SLIT, "def", h);
        assert!(s.report.glued.is_none() && s.report.cells_refined > 0 && s.report.thin_left.is_some(), "{h} mm: {:?}", s.report.warnings);
    }
    let s = solve(&SLIT.replace("(box 0.4 20 9)", "(box 0.05 20 9)"), "def", 2.0);
    let g = s.report.glued.unwrap_or_else(|| panic!("no gap found glued: {:?}", s.report.warnings));
    assert!(g.0 >= 2 && g.2 < 0.1 && (g.1[0] - 20.2).abs() < 0.5 && g.1[2] > -4.0, "{g:?}");
    assert!(s.report.warnings.iter().any(|w| w.contains("glued shut") && w.contains("split to")), "{:?}", s.report.warnings);
    let slot = "(body beam (shape (max (box 100 10 10) (neg (max (- (abs z) 0.3) (neg x))))))
      (study tip (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0))
        (fix wall (+ x 49.5)) (load tip (force 0 0 -10N) (region (- 49 x))))";
    assert!(solve(slot, "tip", 1.0).report.glued.is_none());
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_bar_cut_through_by_a_hairline_gap_decides_no_claim() {
    let src = "(body bar (shape (subtract (move (box 20 8 8) 10 0 0) (move (box 0.01 16 16) 5.01 0 0))) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -1N) (region (- 19 x))) (res 1))
(require stiff (max-displacement s < 0.1))
(require strong (min-safety-factor s > 2))";
    for (name, c) in checks(src) {
        assert_eq!(c.status, ink::claims::Status::Unknown, "{name}: {c:?}");
    }
    let g = solve(src, "s", 1.0).report.glued.expect("the gap is found");
    assert!((g.1[0] - 5.01).abs() < 0.3, "{g:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_bar_cut_through_by_a_hair_holds_no_claim_and_flush_pieces_still_decide() {
    let study = |part: &str| {
        format!(
            "(def part {part})
(study s (shape part) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -1N) (region (- 19 x))) (res 1))
(require stiff (max-displacement s < 0.1))
(require strong (min-safety-factor s > 2))"
        )
    };
    let bar = "(move (box 20 4 4) 10 0 0)";
    let mut parts: Vec<String> = Vec::new();
    for w in ["0.001", "0.0001", "0.000001"] {
        parts.push(format!("(subtract {bar} (move (box {w} 40 40) 5.01 0 0))"));
        parts.push(format!("(smooth-union (subtract {bar} (move (box {w} 40 40) 5.01 0 0)) (move (box 1 1 1) 1 0 0) 0.1)"));
        parts.push(format!("(smooth-union (move (box 10 4 4) 5 0 0) (move (box 10 4 4) (+ 15 {w}) 0 0) {w})"));
    }
    for half in ["0.0005", "0.00005", "5e-07"] {
        parts.push(format!("(subtract {bar} (/ (- (abs (- (+ x (* 0.3 y) (* 0.2 z)) 5.01)) {half}) 1.063014581))"));
    }
    parts.push("(min (move (box 10 4 4) 5 0 0) (move (box 10 4 4) 15.000001 0 0))".into());
    for part in &parts {
        for (name, c) in checks(&study(part)) {
            assert_ne!(c.status, ink::claims::Status::Holds, "{part} {name}: {c:?}");
        }
    }
    for (name, c) in checks(&study("(min (move (box 10 4 4) 5 0 0) (move (box 10 4 4) 15 0 0))")) {
        assert_eq!(c.status, ink::claims::Status::Holds, "flush {name}: {c:?}");
    }
    let posts = "(def posts (min (move (box 2 2 6) -3 -2 3) (move (box 2 2 6) -3 2 3) (move (box 2 2 6) 3 -2 3) (move (box 2 2 6) 3 2 3)))
(study s (shape (min posts (box 12 8 2))) (elastic (material steel)) (fix root (- z -0.5)) (load tip (force 0 0 -1N) (region (- 5 z))) (res 0.25))
(require stiff (max-displacement s < 0.1))";
    assert_eq!(checks(posts)[0].1.status, ink::claims::Status::Holds, "posts");
}

#[test]
fn a_sharp_corner_beside_a_round_its_cells_resolve_leaves_stress_claims_unknown() {
    use ink::claims::Status::{Holds, Unknown};
    let part = |rib: &str| {
        format!(
            "(import \"std\")
(def rounded (smooth-union (move (box 30 100 4) 0 0 -2) (move (box 8 100 24) 15 0 2) 3.5))
(def rib (move (box 2 100 3) 6 0 0.5))
(study s (shape (max {rib} (- (abs y) 5))) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
 (fix root (+ x 14)) (load tip (force 1N 0 0) (region (- 12 z))) (res 1))
(require lt (max-stress s < 1000MPa))
(require sf (min-safety-factor s > 0.001))"
        )
    };
    for (name, c) in checks(&part("(min rounded rib)")) {
        assert!(c.status == Unknown && undecided(&c).contains("sharp inside corner"), "square {name}: {c:?}");
    }
    for (name, c) in checks(&part("(smooth-union rounded rib 3.5)")) {
        assert_eq!(c.status, Holds, "rounded {name}: {c:?}");
    }
    for (name, c) in checks(&part("rounded")) {
        assert!(!undecided(&c).contains("sharp inside corner"), "no rib {name}: {c:?}");
    }
}

#[test]
fn a_sharp_corner_no_load_passes_holds_no_claim_back_and_one_load_passes_is_left_out_beyond_its_margin() {
    use ink::claims::Status::{Holds, Unknown};
    let part = |bar: f64, hold: f64, block: f64, at: f64| {
        format!(
            "(import \"std\")
(def block (move (box 8 {block} {block}) {} 0 0))
(study s (shape (min (move (box 60 {bar} {bar}) 10 0 0) block)) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
 (fix hold (- (abs x) {hold})) (load tip (force 0 0 -100N) (region (- 39 x))) (res 0.5))
(require lt (max-stress s < 1000MPa))
(require sf (min-safety-factor s > 0.001))
(require lt-x (max-stress s < 1000MPa (excluding sharp-corners)))",
            at + 4.0 * at.signum()
        )
    };
    for (name, c) in checks(&part(8.0, 3.0, 12.0, -12.0)) {
        assert_eq!(c.status, Holds, "behind the hold {name}: {c:?}");
    }
    for (name, c) in checks(&part(4.0, 1.0, 6.0, 12.0)) {
        if name == "lt-x" {
            assert_eq!(c.status, Holds, "left out {name}: {c:?}");
        } else {
            assert!(c.status == Unknown && undecided(&c).contains("sharp inside corner") && undecided(&c).contains("that load passes"), "loaded {name}: {c:?}");
        }
    }
}

#[test]
fn the_stress_just_past_a_loaded_corner_s_margin_is_read_on_coarse_cells() {
    let src = "(study s (shape (min (move (box 20.3 12 12) 10.15 0 0) (move (box 20 4 4) 30.3 0 0))) (elastic (E 200000MPa) (nu 0.3))
 (fix hold (- x 1)) (load tip (force 0 0 -100N) (region (- 39.3 x))) (res 2))";
    let (mut d, ctx) = doc_ctx(src);
    let sol = sim::run_study(&mut d, &ctx, "s", Some(2.0), 1e-9).unwrap().0;
    let margin = sol.crease_margin().expect("its corners attached by its solve");
    assert_eq!(margin, 4.0);
    let peak = sol.max_cell_scalar().unwrap().value;
    let at = |x: f64| sol.field_at_point([x, 0.0, 1.99]).unwrap().1;
    let (past, within) = (at(20.3 + margin + 0.1), at(20.3 + 0.5 * margin));
    assert!(peak > 0.97 * past && peak < within, "peak {peak}: {past} just past the margin, {within} within it");
}

#[test]
fn a_sharp_corner_load_passes_in_a_soft_or_lightly_loaded_part_holds_no_claim_and_one_no_load_strains_none() {
    use ink::claims::Status::{Holds, Unknown};
    let part = |material: &str, light: &str| {
        format!(
            "(import \"std\")
(def beam (move (box 60 4 4) 10 0 0))
(def clip (min (move (box 60 4 4) 10 20 0) (move (box 8 6 6) 16 20 0)))
(study s (shape (min beam clip)) (elastic {material})
 (fix hold (- (abs x) 1)) (load main (force 0 0 -300N) (region (max (- 39 x) (- y 10)))) (load light (force 0 0 {light}) (region (max (- 39 x) (- 10 y)))) (res 0.5))
(require lt (max-stress s < 2000MPa))
(require sf (min-safety-factor s > 0.1))
(require lt-x (max-stress s < 2000MPa (excluding sharp-corners)))"
        )
    };
    let steel = "(E 200000MPa) (nu 0.3) (yield 250MPa)";
    let plastic = "(E (* 1MPa (select (- y 10) 200000 100))) (nu 0.3) (yield (* 1MPa (select (- y 10) 250 0.01)))";
    for material in [steel, plastic] {
        for (name, c) in checks(&part(material, "-0.005N")) {
            if name == "lt-x" {
                assert_eq!(c.status, Holds, "left out {name}: {c:?}");
            } else {
                let at = undecided(&c);
                assert!(c.status == Unknown && at.contains("sharp inside corner") && at.contains("that load passes"), "{material} {name}: {c:?}");
            }
        }
    }
    let mut unloaded = part(steel, "0N").replace("-300N", "0N");
    unloaded = unloaded.replace("(require lt-x (max-stress s < 2000MPa (excluding sharp-corners)))", "");
    for (name, c) in checks(&unloaded) {
        assert!(!undecided(&c).contains("that load passes"), "no load {name}: {c:?}");
    }
}

#[test]
fn a_laminate_s_stiff_layer_hides_no_loaded_steel_corner_beside_it() {
    for (bend, strength) in [("0.05N", ""), ("0.00001N", "(yield (* 1MPa (select (- y 10) 250 (select (+ z 1.13) 1 100000))))")] {
        let src = format!(
            "(import \"std\")
(def beam (min (move (box 60 4 4) 10 0 0) (move (box 8 6 6) 16 0 0)))
(def pad (move (box 60 4 4) 10 20 0))
(study s (shape (min beam pad)) (elastic (E (* 1MPa (select (- y 10) 200000 (select (+ z 1.13) 1 200000)))) (nu 0.3) {strength})
 (fix hold (- (abs x) 1)) (load bend (force 0 0 -{bend}) (region (max (- 39 x) (- y 10)))) (load pull (force 50000N 0 0) (region (max (- 39 x) (- 10 y) (- -0.5 z)))) (res 0.5))"
        );
        let (mut d, ctx) = doc_ctx(&src);
        let sol = sim::run_study(&mut d, &ctx, "s", Some(0.5), 1e-9).unwrap().0;
        let at = sol.loaded_corner();
        assert!(at.is_some_and(|p| p[1].abs() < 4.0 && ((p[0] - 12.0).abs() < 1.0 || (p[0] - 20.0).abs() < 1.0)), "{strength}: {at:?}");
    }
}

#[test]
fn corners_and_shallow_grooves_glue_no_gap() {
    let shapes = [
        "(min (move (box 60 10 10) 30 0 0) (move (box 10 10 40) 5 0 20))",
        "(max (move (box 60 10 20) 30 0 0) (neg (- (* 0.966 (abs (- x 30))) (* 0.259 z))))",
        "(max (move (box 60 10 10) 30 0 0) (neg (max (- (abs (- x 30.2)) 0.2) (- 4 z))))",
    ];
    for shape in shapes {
        let src = format!(
            "(body part (shape {shape}) (attr material \"steel\"))
(study def (shape (shape-of part)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -10N) (region (- 59 x))))"
        );
        for h in [2.0, 4.0] {
            assert!(solve(&src, "def", h).report.glued.is_none(), "{shape} at {h} mm: {:?}", solve(&src, "def", h).report.glued);
        }
    }
}

#[test]
fn filleted_clamp_bracket_converges_and_settles_safety_factor() {
    let src = "(import \"std\")
(def bracket (max (smooth-union (move (box 32 100 8) 16 0 4) (move (box 8 100 28) 4 0 14) 3.5) (- (abs y) 6)))
(def fillet-zone (max (- (abs (- x 9.5)) 4) (- (abs (- z 9.5)) 4) (- (abs y) 7)))
(study pull (shape bracket)
  (elastic (E 2300MPa) (nu 0.36) (yield 51MPa))
  (fix base (- 24 z))
  (load tip (force 0 0 -180N) (region (- x 26)))
  (refine fillet-zone 0.1875)
  (res 0.75))
(require strong (min-safety-factor pull > 2))";
    let res = checks(src);
    let (_, c) = res.iter().find(|(n, _)| n == "strong").expect("strong claim");
    assert_eq!(c.status, ink::claims::Status::Holds, "filleted bracket must settle Holds: {c:?}");
}
