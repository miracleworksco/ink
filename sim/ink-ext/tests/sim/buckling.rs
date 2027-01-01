use super::*;
use ink_ext as ink;

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_modal_study_with_a_symmetry_plane_decides_no_least_frequency() {
    let src = "(body full (shape (move (box 100 10 2) 50 0 0)) (attr material \"steel\"))
(body half (shape (move (box 100 10 1) 50 0 0.5)) (attr material \"steel\"))
(study fullm (shape (shape-of full)) (elastic (material steel)) (fix root (- x 0.5)) (modes 2) (res 0.5))
(study halfm (shape (shape-of half)) (elastic (material steel)) (fix root (- x 0.5)) (mirror sym z 0) (modes 2) (res 0.5))
(require f-full (min-frequency fullm > 300Hz))
(require f-half (min-frequency halfm > 300Hz))";
    let c = checks(src);
    assert!(c[0].1.status == ink::claims::Status::Fails && (measured(&c[0].1).unwrap() / 164.7 - 1.0).abs() < 0.05, "{:?}", c[0]);
    assert_eq!(c[1].1.status, ink::claims::Status::Unknown, "{:?}", c[1]);
    assert!(undecided(&c[1].1).contains("antisymmetric about the plane of symmetry 'sym'"), "{}", undecided(&c[1].1));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_buckling_member_decides_no_displacement_claim() {
    let src = "(body s (shape (move (box 100 10 1) 50 0 0)) (attr material \"steel\"))
(study push (shape (shape-of s)) (elastic (material steel))
  (fix root (- x 0.5)) (load end (force -2000N 0 0) (region (- 99 x))) (res 0.25))
(require short (max-displacement push < 0.2))";
    let (_, c) = &checks(src)[0];
    assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    assert!(undecided(c).contains("buckle"), "{}", undecided(c));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_rod_on_a_squeezed_block_has_its_buckle_found() {
    for press in [0.0, 1000.0, 5000.0, 20000.0] {
        let src = format!(
            "(def part (min (move (box 10 10 10) 5 5 0) (move (box 30 1.5 1.5) 25.0 5 0)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- y 0.5))
  (load press (force 0 -{press}N 0) (region (- 9.5 y))) (load push (force -462.638N 0 0) (region (- 39.5 x))))"
        );
        let s = solve(&src, "s", 0.5);
        let b = s.report.buckle.as_ref().unwrap_or_else(|| panic!("pressed {press}: no buckling analysis: {:?}", s.report.warnings));
        assert!(b.failure.is_none() && b.low < 0.55 && b.factor > 0.45, "pressed {press}: {b:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_rod_and_a_post_out_of_one_block_have_the_rods_buckle_found() {
    for press in [0.0, 500.0, 1000.0, 1500.0] {
        let src = format!(
            "(def part (min (move (box 10 10 10) 5 5 0) (min (move (box 30 1.5 1.5) 25.0 5 0) (move (box 4 20 4) 5 20 0))))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- y 0.5))
  (load pb (force 0 -{press}N 0) (region (- 29.5 y))) (load push (force -462.6N 0 0) (region (- 39.5 x))))"
        );
        let s = solve(&src, "s", 0.25);
        let b = s.report.buckle.as_ref().unwrap_or_else(|| panic!("post pressed {press}: no buckling analysis: {:?}", s.report.warnings));
        assert!(b.failure.is_none() && b.low < 0.55 && b.factor > 0.45, "post pressed {press}: {b:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn rods_in_line_through_thick_blocks_buckle_as_one_column() {
    let cases: [(&str, f64, &str); 5] = [
        (
            "chain3_x",
            0.5005,
            r#"(def part (min (min (min (min (move (box 30 1.5 1.5) 15.0 0 0) (move (box 10 10 10) 35.0 0 0)) (move (box 30 1.5 1.5) 55.0 0 0)) (move (box 10 10 10) 75.0 0 0)) (move (box 30 1.5 1.5) 95.0 0 0)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- x 0.5))
  (load push (force -42.1N 0 0) (region (- 109.5 x))) (res 0.5))"#,
        ),
        (
            "chain3_x15",
            0.6668,
            r#"(def part (min (min (min (min (move (box 30 1.5 1.5) 15.0 0 0) (move (box 10 10 10) 35.0 0 0)) (move (box 30 1.5 1.5) 55.0 0 0)) (move (box 10 10 10) 75.0 0 0)) (move (box 30 1.5 1.5) 95.0 0 0)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- x 0.5))
  (load push (force -31.6N 0 0) (region (- 109.5 x))) (res 0.5))"#,
        ),
        (
            "ladder_x",
            0.5000,
            r#"(def part (min (min (min (min (min (min (min (min (move (box 25 1.5 1.5) 12.5 -4 0) (move (box 25 1.5 1.5) 12.5 4 0)) (move (box 25 1.5 1.5) 45.5 -4 0)) (move (box 25 1.5 1.5) 45.5 4 0)) (move (box 25 1.5 1.5) 78.5 -4 0)) (move (box 25 1.5 1.5) 78.5 4 0)) (move (box 8 12 10) 29.0 0 0)) (move (box 8 12 10) 62.0 0 0)) (move (box 8 12 10) 95.0 0 0)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- x 0.5))
  (load push (force -103.8N 0 0) (region (- 98.5 x))) (res 0.5))"#,
        ),
        (
            "boss_x",
            0.4998,
            r#"(def part (min (move (box 70 1.5 1.5) 35.0 0 0) (move (box 6 14 14) 35.0 0 0)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- x 0.5))
  (load push (force -94.3N 0 0) (region (- 69.5 x))) (res 0.5))"#,
        ),
        (
            "chain2s_x15",
            0.6669,
            r#"(def part (min (min (move (box 30 1.5 1.5) 15.0 0 0) (move (box 10 10 10) 35.0 0 0)) (move (box 30 1.5 1.5) 55.0 0 0)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 1000MPa)) (fix base (- x 0.5))
  (load push (force -75.2N 0 0) (region (- 69.5 x))) (res 0.5))"#,
        ),
    ];
    for (name, factor, src) in cases {
        let res: f64 = src.split("(res ").nth(1).and_then(|r| r.split(')').next()).and_then(|r| r.parse().ok()).expect("a res");
        let s = solve(src, "s", res);
        let b = s.report.buckle.as_ref().unwrap_or_else(|| panic!("{name}: no buckling analysis: {:?}", s.report.warnings));
        assert!(b.failure.is_none() && b.low < 1.0 && (b.factor / factor - 1.0).abs() < 0.1, "{name}: {b:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_box_beams_flange_and_a_strip_column_have_their_buckling_loads_found() {
    // Flange plate buckling: 4 pi^2 E / (12 (1 - nu^2)) (t/b)^2 = 32.9 MPa at E = 2100 MPa.
    let beam = |f: f64| {
        format!(
            "(body beam (shape (subtract (move (box 120 20 20) 60 0 0) (move (box 114 17.6 17.6) 60 0 0))) (attr material \"petg\"))
(study bend (shape (shape-of beam)) (elastic (material petg)) (fix root (- x 1)) (load end (force 0 0 {}N) (region (- 117 x))))",
            -f
        )
    };
    let factor = |s: &sim::Solution| s.report.buckle.as_ref().and_then(|b| b.answer()).map(|a| a.1);
    let (heavy, light) = (factor(&solve(&beam(150.0), "bend", 0.6)), factor(&solve(&beam(30.0), "bend", 0.6)));
    let stiffness_ratio = ink::materials::lookup("petg").unwrap()["E"].as_f64().unwrap() / 2100.0;
    assert!(
        heavy.zip(light).is_some_and(|(h, l)| h > 1.0 && h / stiffness_ratio > 1.5 && h / stiffness_ratio < 2.5 && (l / h / 5.0 - 1.0).abs() < 0.02),
        "{heavy:?} {light:?} (E/reference E: {stiffness_ratio})"
    );
    let strip = "(body s (shape (move (box 100 10 1) 50 0 0)) (attr material \"steel\"))
(study push (shape (shape-of s)) (elastic (material steel)) (fix root (- x 0.5)) (load end (force -2000N 0 0) (region (- 99 x))))";
    let s = solve(strip, "push", 0.25);
    assert!(factor(&s).is_some_and(|f| (f / 0.0206 - 1.0).abs() < 0.1) && s.report.warnings.iter().any(|w| w.starts_with("buckles")), "{:?}", s.report.warnings);
}

fn buckling_factor(src: &str, study: &str) -> f64 {
    let c = checks(&format!("{src}\n(require b (min-buckling-factor {study} > 1e6))")).remove(0).1;
    measured(&c).unwrap_or_else(|e| panic!("no factor: {e}: {c:?}"))
}

fn column(ends: &str, force: f64) -> String {
    format!(
        "(body c (shape (move (box 100 4 4) 50 0 0)))
(study push (shape (shape-of c)) (elastic (E 200000MPa) (nu 0.3))
  {ends} (load end (force {}N 0 0) (region (- 99 x))) (res 1))",
        -force
    )
}

const EULER: f64 = std::f64::consts::PI * std::f64::consts::PI * 200000.0 * 256.0 / 12.0;

#[test]
fn a_pinned_column_buckles_at_eulers_load() {
    let src = column("(fix base (- x 0.01) (pivot (at 0 0 0) (axis 0 1 0))) (fix top (- 99.99 x) (slide 1 0 0) (pivot (at 100 0 0) (axis 0 1 0)))", 1000.0);
    let f = buckling_factor(&src, "push");
    let want = EULER / 100f64.powi(2) / 1000.0;
    eprintln!("pinned-pinned: {f} against {want}");
    assert!((f / want - 1.0).abs() < 0.05, "{f} against {want}");
    let (_, c) = &checks(&format!("{src}\n(require margin (min-buckling-factor push > 3))"))[0];
    assert_eq!(c.status, ink::claims::Status::Holds, "{c:?}");
    let (d, ctx) = doc_ctx(&format!("{src}\n(def bow (study-field push displacement-z (mode 1)))"));
    let t = tape(&d, "bow");
    let what = t.grids.first().and_then(|g| g.source()).map(|s| s.what.clone()).unwrap_or_default();
    let factor: f64 = what.split("factor ").nth(1).and_then(|r| r.split(',').next()).and_then(|v| v.trim().parse().ok()).unwrap_or(f64::NAN);
    assert!(what.contains("buckling mode 1: factor") && (factor / want - 1.0).abs() < 0.02 && what.ends_with("1 mm peak"), "{what}");
    let at = |x: f64| ink::eval::eval_point(&t, &ctx, [x, 0.0, 0.0]);
    let mid = at(50.0);
    assert!((mid.abs() - 1.0).abs() < 0.05 && (at(20.0) / mid - (0.2 * std::f64::consts::PI).sin()).abs() < 0.05, "{mid}, {}", at(20.0));
    let e = format!("{:?}", load(&format!("{src}\n(def m2 (study-field push displacement-z (mode 2)))")).err().expect("no mode 2"));
    assert!(e.contains("first buckling mode only"), "{e}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_column_with_split_cells_buckles_as_its_plain_twin() {
    let plain = column("(fix base (- x 0.01) (pivot (at 0 0 0) (axis 0 1 0))) (fix top (- 99.99 x) (slide 1 0 0) (pivot (at 100 0 0) (axis 0 1 0)))", 1000.0);
    let slit = plain.replace("(shape (move (box 100 4 4) 50 0 0))", "(shape (subtract (move (box 100 4 4) 50 0 0) (move (box 10 0.4 4) 7 0.12 1.016)))");
    assert!(solve(&slit, "push", 1.0).report.cells_refined > 0);
    let (f, f0) = (buckling_factor(&slit, "push"), buckling_factor(&plain, "push"));
    assert!(f <= 1.002 * f0 && f > 0.97 * f0, "slit {f}, plain {f0}");
}

#[test]
fn a_cantilevered_column_buckles_at_eulers_load() {
    let src = column("(fix base (- x 0.01))", 300.0);
    let f = buckling_factor(&src, "push");
    let want = EULER / 200f64.powi(2) / 300.0;
    eprintln!("fixed-free: {f} against {want}");
    assert!((f / want - 1.0).abs() < 0.05, "{f} against {want}");
}

#[test]
fn a_column_built_in_at_both_ends_buckles_at_eulers_load() {
    let src = column("(fix base (- x 0.01)) (fix top (- 99.99 x) (slide 1 0 0))", 3000.0);
    let f = buckling_factor(&src, "push");
    let want = EULER / 50f64.powi(2) / 3000.0;
    eprintln!("fixed-fixed: {f} against {want}");
    assert!((f / want - 1.0).abs() < 0.05, "{f} against {want}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_plate_pressed_in_its_plane_buckles_at_its_critical_stress() {
    let free = "(body p (shape (move (box 40 40 1) 20 20 0.5)))
(study press (shape (shape-of p)) (elastic (E 200000MPa) (nu 0.3))
  (fix left-edge (face p (normal -1 0 0)) (dofs z)) (fix right-edge (face p (normal 1 0 0)) (dofs z))
  (fix near-edge (face p (normal 0 -1 0)) (dofs z)) (fix far-edge (face p (normal 0 1 0)) (dofs z))
  (load left (pressure 200MPa) (region (- x 0.01))) (load right (pressure 200MPa) (region (- 39.99 x))) (res 0.5))";
    let c = checks(&format!("{free}\n(require b (min-buckling-factor press > 1))")).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    assert!(measured(&c).unwrap_err().contains("free rigid rotation"), "{c:?}");
    let guided = free.replace("(load left", "(fix guide-x (- (abs (- x 20)) 0.5) (dofs x) (support)) (fix guide-y (- (abs (- y 20)) 0.5) (dofs y) (support)) (load left");
    let f = buckling_factor(&guided, "press");
    let d = 200000.0 / (12.0 * (1.0 - 0.09));
    let want = 4.0 * std::f64::consts::PI.powi(2) * d / 1600.0 / 200.0;
    eprintln!("plate: {f} against {want}");
    assert!((f / want - 1.0).abs() < 0.05, "{f} against {want}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_thin_tube_pressed_along_its_axis_buckles_near_the_classical_stress() {
    let area = 2.0 * std::f64::consts::PI * 20.0;
    let src = format!(
        "(body t (shape (move (subtract (cylinder-z 20.5 60) (cylinder-z 19.5 61)) 0 0 30)))
(study push (shape (shape-of t)) (elastic (E 200000MPa) (nu 0.3))
  (fix base (- z 0.01)) (fix top (- 59.99 z) (slide 0 0 1) (rigid)) (load end (force 0 0 {}N) (region (- 59 z))) (res 0.5))",
        -2000.0 * area
    );
    let f = buckling_factor(&src, "push");
    let want = 200000.0 / (20.0 * (3.0 * (1.0 - 0.09f64)).sqrt()) / 2000.0;
    eprintln!("tube: {f} against {want}");
    assert!((f / want - 1.0).abs() < 0.07, "{f} against {want}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_buckling_margin_holds_only_where_its_factor_is_resolved() {
    let src = column("(fix base (- x 0.01))", 0.03).replace("(res 1)", "(res 0.25)");
    let (_, c) = &checks(&format!("{src}\n(require b (min-buckling-factor push > 36000))"))[0];
    assert_eq!(c.status, ink::claims::Status::Fails, "{c:?}");
    assert!(measured(c).is_ok_and(|f| (f / 35500.0 - 1.0).abs() < 0.02), "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_bar_in_tension_has_its_buckling_factor_bounded_by_what_was_checked() {
    let src = "(body bar (shape (box 100 10 10)))
(study pull (shape (shape-of bar)) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
  (fix wall (+ x 49.5)) (load pull (force 10000N 0 0) (region (- 49 x))) (res 1))
(require margin (min-buckling-factor pull > 3))
(require huge (min-buckling-factor pull > 1e6))
(require small (min-buckling-factor pull < 10))
(require strong (min-safety-factor pull > 1.5))
(require weak (min-safety-factor pull > 3))";
    use ink::claims::Status::{Fails, Holds, Unknown};
    let c = checks(src);
    for ((name, c), want) in c.iter().zip([Holds, Unknown, Fails, Holds, Fails]) {
        assert_eq!(c.status, want, "{name}: {c:?}");
    }
    assert!(undecided(&c[1].1).contains("eigensolve search"), "{:?}", c[1].1);
    for (name, c) in &c[..3] {
        assert!(measured(c).is_ok_and(|v| v == f64::INFINITY), "{name}: {c:?}");
        let j = ink::lang::answer::check_json(c, &[]);
        assert!(j["value"].as_str().is_some_and(|v| v.starts_with("at least ")), "{name}: {j}");
        assert!(j["band"]["low"].as_f64() == Some(100.0), "{name}: {j}");
        assert!(j.get("at").is_none_or(|a| a.is_null()), "{name}: {j}");
    }
    assert!(measured(&c[3].1).is_ok_and(|v| (2.0..3.0).contains(&v)), "{:?}", c[3].1);
    let (mut d, ctx) = doc_ctx(src);
    let (setup, _, _) = ink::sim::study_setup(&mut d, &ctx, "pull", None, 1e-9).unwrap();
    let r = ink::sim::solve(&setup, &ctx).unwrap().report;
    assert!(r.buckle.as_ref().is_some_and(|b| b.factor == f64::INFINITY && b.low == 100.0), "{:?}", r.buckle);
    assert!(r.warnings.iter().all(|w| !w.contains("buckl")), "{:?}", r.warnings);
}

fn soft_pull(clamp: f64, nu: f64) -> String {
    format!(
        "(def bar (box 12 4 4))
(study pull (shape bar) (elastic (E 1MPa) (nu {nu})) (fix wall (+ x {clamp}))
  (load tip (pressure -0.625MPa) (region (face bar (normal 1 0 0)))) (res 1))
(require short (max-displacement pull < 0.000001))
(require stable (min-buckling-factor pull > 1e6))"
    )
}

#[test]
fn a_part_with_no_compressed_cell_has_no_buckle_and_needs_no_search() {
    let src = soft_pull(5.5, 0.0);
    for res in [0.5, 1.0, 2.0] {
        let b = solve(&src, "pull", res).report.buckle.expect("a buckling analysis");
        assert!(b.failure.is_none() && b.iterations == 0 && b.factor == f64::INFINITY && b.low > 1e6, "{res}: {b:?}");
    }
    let b = solve(&soft_pull(5.0, 0.0), "pull", 0.5).report.buckle.expect("a buckling analysis");
    assert!(b.failure.is_none() && b.iterations == 0 && b.factor == f64::INFINITY && b.low > 1e6, "thick clamp: {b:?}");
    use ink::claims::Status::Holds;
    let c = checks(&src);
    assert_eq!(c[0].1.status, ink::claims::Status::Fails, "{:?}", c[0].1);
    assert!(measured(&c[0].1).is_ok_and(|v| (v - 7.1875).abs() < 0.01), "{:?}", c[0].1);
    assert_eq!(c[1].1.status, Holds, "{:?}", c[1].1);
}

/// The search ends short of its tolerance, and the part is shown stable at a hundred times its load all the same: it
/// stretches 0.625 / 1 of its free 11 mm, 6.875, less what the clamp keeps from thinning, and that no buckle spoils.
#[test]
fn a_small_compressed_region_is_answered_though_its_search_ends_short() {
    let src = soft_pull(5.0, 0.3);
    let s = solve(&src, "pull", 0.5);
    let b = s.report.buckle.as_ref().expect("a buckling analysis");
    assert!(b.iterations >= 100 && b.failure.is_none() && b.low == 100.0 && b.factor > 100.0, "{b:?}");
    assert!(b.stalled && b.factor.is_finite() && s.mode(1).is_none(), "{b:?}");
    assert!(s.mode_extent(1).is_none());
    let c = checks(&src);
    assert_eq!(c[0].1.status, ink::claims::Status::Fails, "{:?}", c[0].1);
    assert!(measured(&c[0].1).is_ok_and(|v| (6.7..6.875).contains(&v)), "{:?}", c[0].1);
    // The bounds on this grid do not settle the factor across grids.
    assert_eq!(c[1].1.status, ink::claims::Status::Unknown, "{:?}", c[1].1);
}

#[test]
fn a_pulled_bar_held_over_a_thin_slab_has_no_spurious_buckle_while_pushed_still_buckles() {
    // Pinned thin-slab repro: 20x4x4 bar, nu=0, pulled 10 MPa,
    // held over thin slab x = 5.002 +- 0.0468 straddling the x = 5.0 cell plane at res 0.5.
    let pulled = |fixes: &str| {
        format!(
            "(body bar (shape (move (box 20 4 4) 10 0 0)))
(study s (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))
  {fixes}
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))"
        )
    };
    let truth = (20.0 - (5.002 + 0.0468)) * 10.0 / 1000.0;
    for fixes in [
        "(fix wall (- (abs (- x 5.002)) 0.0468))",
        "(fix wx (- (abs (- x 5.002)) 0.0468) (dofs x)) (fix wy (- (abs (- x 5.002)) 0.0468) (dofs y)) (fix wz (- (abs (- x 5.002)) 0.0468) (dofs z))",
    ] {
        let sol = solve(&pulled(fixes), "s", 0.5);
        let d = sol.max_nodal().expect("nodal displacement").value;
        assert!((d / truth - 1.0).abs() < 1e-5, "{fixes}: got {d}, truth {truth}");
        let b = sol.report.buckle.as_ref().expect("a buckling analysis");
        assert!(b.failure.is_none() && b.iterations == 0 && b.factor == f64::INFINITY && b.low > 1e6, "{fixes}: {b:?}");
    }
    // Companion pushed bar held over the exact same split thin slab must still catch its Euler buckle.
    let pushed = "(body bar (shape (move (box 80 2 2) 40 0 0)))
(study s (shape (shape-of bar)) (elastic (E 200000MPa) (nu 0))
  (fix wall (- (abs (- x 5.002)) 0.0468))
  (load tip (pressure 50MPa) (region (face bar (normal 1 0 0)))) (res 0.5))";
    let l = 80.0 - (5.002 + 0.0468);
    let expected = (std::f64::consts::PI.powi(2) * 200_000.0 * (16.0 / 12.0) / (4.0 * l * l)) / (50.0 * 4.0);
    let sol = solve(pushed, "s", 0.5);
    let b = sol.report.buckle.as_ref().expect("a buckling analysis");
    assert!(b.failure.is_none() && b.low < 1.0 && (b.factor / expected - 1.0).abs() < 0.08, "pushed thin slab: {b:?} against {expected}");
    let (_, c) = &checks(&format!("{pushed}\n(require d (max-displacement s < 1000mm))"))[0];
    assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    assert!(undecided(c).contains("buckle"), "{}", undecided(c));
}
