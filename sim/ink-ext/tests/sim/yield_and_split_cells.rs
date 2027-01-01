use super::*;
use ink_ext as ink;

#[test]
fn a_factor_ink_solve_withholds_is_not_claimed_by_leaving_out_its_bound() {
    // A skin 0.05 mm thick, all of it in cells a tenth full. Pulled to 40 MPa, its factor is 15 / 40; the bar's own read is 50, and `> 3` held on it.
    let claims = |weak: f64| {
        checks(&format!(
            "(def part (move (box 5 1 2.1) 2.5 0 0.05))
(study s (shape part) (elastic (E (* 1MPa (select (- 1 z) 4000 2000))) (nu 0) (yield (* 1MPa (select (- 1 z) {weak} 1000))))
 (fix a (- x 0.001) (move (* 0.01 x) 0 0)) (fix b (- 4.999 x) (move (* 0.01 x) 0 0)) (res 0.5))
(require whole (min-safety-factor s > 3))
(require safe (min-safety-factor s > 3 (excluding support-margin yield-between-reads)))
(require unsafe (min-safety-factor s < 3 (excluding support-margin yield-between-reads)))"
        ))
    };
    for (name, c) in claims(15.0) {
        assert_eq!(c.status, ink::claims::Status::Unknown, "{name}: {c:?}");
        let (_, how) = metric_evidence(&c).1.unwrap();
        assert!(!how.contains("(excluding "), "{name}: {how}");
        let b = excluded_value(&c, "unread-material").unwrap();
        assert!((0.9 * 0.375..1.02 * 0.375).contains(&b), "{name}: {b}: {c:?}");
    }
    // One too strong to govern refuses nothing.
    for (name, c) in claims(1e4) {
        let want = if name == "unsafe" { ink::claims::Status::Fails } else { ink::claims::Status::Holds };
        assert_eq!(c.status, want, "{name}: {c:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_weak_strip_of_yield_is_read_or_left_undecided_wherever_it_lies() {
    let strip = |x: f64, w: f64, claim: &str| {
        format!(
            "(def part (box 40 10 10))\n\
             (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (select (max (- {x} x) (- x {})) 10 250))))\n\
             (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))) (res 2))\n{claim}",
            x + w
        )
    };
    let bar = |x: f64, claim: &str| strip(x, 0.2, claim);
    for (x, w) in [(1.17, 0.05), (1.1, 0.02)] {
        let (name, c) = &checks(&strip(x, w, "(require safe (min-safety-factor s > 2))"))[0];
        assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("yield-between-reads"), "strip {w} at {x}: {name}: {c:?}");
    }
    for x in [0.3, 0.7, 1.1, 1.45] {
        let (name, c) = &checks(&bar(x, "(require safe (min-safety-factor s > 2))"))[0];
        assert_ne!(c.status, ink::claims::Status::Holds, "strip at {x}: {name}: {c:?}");
        if c.status == ink::claims::Status::Unknown {
            assert!(format!("{c:?}").contains("yield-between-reads"), "strip at {x}: {c:?}");
        } else {
            assert!(measured(c).is_ok_and(|v| (0.9..1.1).contains(&v)), "strip at {x}: {c:?}");
        }
        let (name, c) = &checks(&bar(x, "(require safe (min-safety-factor s > 0.5))"))[0];
        assert_ne!(c.status, ink::claims::Status::Fails, "strip at {x}: {name}: {c:?}");
    }
    let (name, c) = &checks(&bar(0.3, "(require safe (min-safety-factor s > 2))").replace("(select (max (- 0.3 x) (- x 0.5)) 10 250)", "250"))[0];
    assert_eq!(c.status, ink::claims::Status::Holds, "{name}: {c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_weak_strip_in_bending_or_by_a_fix_is_bounded_by_the_stress_over_its_cell() {
    let beam = |weak: f64, x0: &str, z0: f64, loads: &str| {
        format!(
            "(def part (move (box 100 10 10) 0 0 {z0}))\n\
             (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (select (max (- -39.95 x) {x0} (- (abs y) 3.95) (- 0.9 z) (- z 0.95)) {weak} 1000))))\n\
             (fix root (+ x 49)) {loads} (res 1))\n(require safe (min-safety-factor s > 1.5))\n(require unsafe (min-safety-factor s < 1.5))"
        )
    };
    let couple = beam(4.0, "(- x 39.95)", 0.5, "(load top (force 1000N 0 0) (region (max (- 49 x) (- 4.5 z)))) (load bottom (force -1000N 0 0) (region (max (- 49 x) (+ z 3.5))))");
    let tip = beam(10.0, "-1", 0.0, "(load tip (force 0 0 -100N) (region (- 49 x)))");
    let margin = "(def part (box 40 10 10))\n\
         (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (select (max (- -17.9 x) (- x -17.88)) 10 250))))\n\
         (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))) (res 1))\n\
         (require safe (min-safety-factor s > 2))\n(require unsafe (min-safety-factor s < 2))"
        .to_string();
    for (case, src, truth, key) in [("couple", couple, 0.82, "yield-between-reads"), ("tip", tip, 0.975, "yield-between-reads"), ("margin", margin, 1.0, "support-margin")] {
        for (name, c) in checks(&src) {
            let want = if name == "safe" { ink::claims::Status::Holds } else { ink::claims::Status::Fails };
            assert_ne!(c.status, want, "{case}: {name}: {c:?}");
            let b = excluded_value(&c, key).unwrap_or_else(|| measured(&c).unwrap());
            assert!(b > 0.0 && b <= truth * 1.02, "{case}: {name}: bound {b} against {truth}: {c:?}");
        }
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_yield_gradients_bound_closes_on_its_factor_as_the_cells_shrink() {
    let src = "(def part (box 40 10 10))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (- 250 (* 2 x))))) (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))))";
    let yield_at = |p: &[[f64; 3]]| p.iter().map(|p| 250.0 - 2.0 * p[0]).collect::<Vec<_>>();
    let mixed = |b: &[([f64; 3], [f64; 3])]| b.iter().map(|b| Some(sim::MixedCell { least: 250.0 - 2.0 * b.1[0], stiffest: 200000.0 / 1.3 })).collect::<Vec<_>>();
    let bounds: Vec<f64> = [2.0, 1.0, 0.5]
        .into_iter()
        .map(|res| {
            let s = solve(src, "s", res);
            assert!(s.max_cell_ratio(&yield_at, &mixed).is_err(), "res {res}: a value from cells not of one material");
            1.0 / s.ratio_between_reads(false, &mixed).unwrap().value
        })
        .collect();
    assert!(bounds.iter().all(|b| (b / 21.0 - 1.0).abs() < 0.05) && (bounds[2] - bounds[1]).abs() <= (bounds[1] - bounds[0]).abs() + 1e-9, "{bounds:?}");
    let claims = format!(
        "{}\n(require away (min-safety-factor s > 19 (excluding support-margin)))\n(require high (min-safety-factor s > 22 (excluding support-margin)))",
        src.replace("(region (- 19 x))))", "(region (- 19 x))) (res 0.5))")
    );
    for (name, c) in checks(&claims) {
        let want = if name == "away" { ink::claims::Status::Holds } else { ink::claims::Status::Unknown };
        assert_eq!(c.status, want, "{name}: {c:?}");
    }
}

#[test]
fn a_soft_weak_skin_is_not_read_with_its_cells_stiffness() {
    let src = "(def part (box 100 10 10))
(def skin (max (- 4.9 y) (- y 5.5) (- 4 z) (- z 4.8) (- (abs x) 40)))
(study s (shape part) (elastic (E (* 1MPa (select skin 200 200000))) (nu 0.3) (yield (* 1MPa (select skin 25 250)))) (fix root (+ x 49))
 (load top (force 1000N 0 0) (region (max (- 49 x) (- 4 z)))) (load bottom (force -1000N 0 0) (region (max (- 49 x) (+ z 4)))) (res 1))
(require safe (min-safety-factor s > 1))
(require unsafe (min-safety-factor s < 1))";
    for (name, c) in checks(src) {
        let wrong = if name == "safe" { ink::claims::Status::Fails } else { ink::claims::Status::Holds };
        assert_ne!(c.status, wrong, "{name}: {c:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_cells_yield_bound_counts_where_it_varies_with_its_grid_error_and_never_unmakes_a_fail() {
    let pull = |yield_: &str, claims: &str| {
        format!(
            "(def part (box 40 10 10))\n(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa {yield_})))\n\
             (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))) (res 1))\n{claims}"
        )
    };
    let block = pull("(select (max (- 5 x) (- x 10)) 10 (- 250 (* 2 x)))", "(require safe (min-safety-factor s > 2))\n(require unsafe (min-safety-factor s < 2))");
    for (name, c) in checks(&block) {
        let want = if name == "safe" { ink::claims::Status::Fails } else { ink::claims::Status::Holds };
        assert_eq!(c.status, want, "{name}: {c:?}");
    }
    let core = "(def part (move (box 100 10 10) 0 0 0.5))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (select (max (- -39.95 x) (- x 39.95) (- (abs y) 3.95) (- 0.05 z) (- z 0.95)) 4 1000))))
 (fix root (+ x 49)) (load top (force 1000N 0 0) (region (max (- 49 x) (- 4.5 z)))) (load bottom (force -1000N 0 0) (region (max (- 49 x) (+ z 3.5)))) (res 1))
(require safe (min-safety-factor s > 1.5))";
    let hole = "(def part (max (box 40 20 4) (- 3 (sqrt (+ (* x x) (* y y))))))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (select (max (- 0.10 x) (- x 0.12)) 60 250)))) (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))) (res 1))
(require safe (min-safety-factor s > 1.5))";
    for (case, src) in [("core", core), ("hole", hole)] {
        let (name, c) = &checks(src)[0];
        assert_ne!(c.status, ink::claims::Status::Holds, "{case}: {name}: {c:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_yield_whose_bound_reaches_zero_leaves_its_cells_unknown_not_unread() {
    let bar = |yield_: &str, claims: &str| {
        format!(
            "(def part (box 40 10 10))\n(def sx (max 0 (- 1 (/ (abs (- x 0.5)) 4))))\n(def blend (- (* 3 sx sx) (* 2 sx sx sx)))\n\
             (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa {yield_}))) (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))) (res 1))\n{claims}"
        )
    };
    let dip = "(- 250 (* 240 blend))";
    for (src, safe, unsafe_) in [
        (bar(&format!("(select (- 10 x) 50 {dip})"), "(require safe (min-safety-factor s > 3))"), "safe", "(require unsafe (min-safety-factor s < 3))"),
        (bar(dip, "(require safe (min-safety-factor s > 2))"), "safe", "(require unsafe (min-safety-factor s < 2))"),
    ] {
        let src = format!("{src}\n{unsafe_}");
        for (name, c) in checks(&src) {
            let wrong = if name == safe { ink::claims::Status::Holds } else { ink::claims::Status::Fails };
            assert_ne!(c.status, wrong, "{name}: {c:?}");
        }
    }
}

fn slit_bar(x: f64, t: f64, dz: f64, r: Option<f64>, res: f64, claim: &str) -> String {
    let cut = match r {
        None => format!("(move (box 0.4 8 {}) {x} 0 {})", 4.0 - t, t / 2.0),
        Some(r) => format!("(min (move (box 0.4 8 4) {x} 0 {}) (- (len2 (- x {x}) (- z {})) {r}))", -2.0 + t + r + 2.0, -2.0 + t + r),
    };
    format!(
        "(body bar (shape (move (subtract (move (box 20 4 4) 10 0 0) {cut}) 0 0 {dz})) (attr material \"steel\"))
(study s (shape (shape-of bar)) (elastic (material steel)) (fix root (- x 1)) (load tip (force 0 0 -0.00001N) (region (- 19 x))) (res {res}))
{claim}"
    )
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_ligament_thinner_than_a_cell_is_split_or_said() {
    let claims = [
        (5.1, 0.125, 0.03, None, "(require stiff (max-displacement s < 7.5e-6))"),
        (5.1, 0.1, 0.09, None, "(require stiff (max-displacement s < 1.43e-5))"),
        (5.1, 0.05, 0.09, Some(0.2), "(require stiff (max-displacement s < 3.7e-5))"),
    ];
    for (x, t, dz, r, claim) in claims {
        let (name, c) = &checks(&slit_bar(x, t, dz, r, 0.5, claim))[0];
        assert_ne!(c.status, ink::claims::Status::Holds, "ligament {t} at {x}, moved {dz}: {name}: {c:?}");
    }
    let solves =
        [(5.1, 0.09, 0.06, 0.5, 2.0e-5), (5.1, 0.1, 0.09, 0.5, 1.544e-5), (4.9, 0.1, 0.09, 0.5, 1.544e-5), (5.1, 0.2, 0.03, 0.5, 2.26e-6), (5.0, 0.05, 0.0, 0.25, 9.88e-5)];
    for (x, t, dz, res, reference) in solves {
        let s = solve(&slit_bar(x, t, dz, None, res, ""), "s", res);
        let tip = s.max_nodal().unwrap().value;
        let said = s.report.thin_left.is_some();
        assert!(said || (tip / reference - 1.0).abs() < 0.33, "ligament {t} at {x}, moved {dz}, {res} mm: {tip} against {reference}, {:?}", s.report.warnings);
    }
}

fn fin_at(t: f64, dz: f64, study: &str) -> String {
    format!("(def part (min (move (box 4 6 6) 2 0 0) (move (box 20 1 {t}) 10 0 {dz})))\n{study}")
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_thin_fins_displacement_stress_and_temperature_hold_no_claim_short_of_them() {
    let elastic = |t: f64, dz: f64, claim: &str| {
        fin_at(t, dz, &format!("(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1)) (load tip (force 0 0 -2.5e-06N) (region (- 19 x))) (res 0.5))\n{claim}"))
    };
    for dz in [0.0, 0.1, 0.13] {
        let heat = fin_at(
            0.1,
            dz,
            "(study s (shape part) (heat (k 50W/m/K)) (temperature base (- x 1) 20degC) (source tip (power 0.00025W) (region (- 19 x))) (res 0.5))\n(require cool (max-temperature s < 20.5degC))",
        );
        for src in [elastic(0.1, dz, "(require stiff (max-displacement s < 1.6e-4))"), elastic(0.2, dz, "(require strong (max-stress s < 0.0027187MPa))"), heat] {
            let (name, c) = &checks(&src)[0];
            assert_ne!(c.status, ink::claims::Status::Holds, "dz {dz}: {name}: {c:?}");
        }
    }
}

#[test]
fn a_wall_thinner_than_two_cells_is_split_wherever_it_lies() {
    let src = "(body plate (shape (max (- (abs x) 5) (- (abs y) 5) (- 0.4 z) (- z 1.9))) (attr material \"steel\"))
(study s (shape (shape-of plate)) (elastic (material steel)) (fix root (+ x 4)) (load tip (force 0 0 -1N) (region (- x 4))))";
    let r = solve(src, "s", 1.0).report;
    assert_eq!(r.cells_refined, r.cells_cut + r.cells_full, "{} cut and {} full cells, {} of them split", r.cells_cut, r.cells_full, r.cells_refined);
}

#[test]
fn split_cells_read_as_native_cells_their_size() {
    // Lame bore von Mises: 15.50 MPa.
    let src = "(def r (len2 x y))
(body ring (shape (max (tag bore (- 10 r)) (- r 11.5) (neg z) (- z 1.5))))
(study s (shape (shape-of ring)) (elastic (E 200000MPa) (nu 0))
 (fix sz (- z 0.001) (dofs z)) (fix py (max (- 10.5 x) (- (abs y) 0.5)) (dofs y)) (fix px (max (- 10.5 y) (- (abs x) 0.5)) (dofs x))
 (load inside (pressure 2MPa) (region (face bore))))";
    let (split, native) = (solve(src, "s", 1.0), solve(src, "s", 0.5));
    let (a, b) = (&split.report, &native.report);
    assert_eq!((a.cells_cut, a.cells_full, a.nodes), (b.cells_cut, b.cells_full, b.nodes), "split {a:?}\nnative {b:?}");
    assert!((a.volume - b.volume).abs() < 1e-9 * b.volume, "{} against {}", a.volume, b.volume);
    let (x, y) = (split.max_cell_scalar().unwrap().value, native.max_cell_scalar().unwrap().value);
    assert!((x - y).abs() < 0.01 * y, "split {x}, native {y}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_sliver_beside_split_cells_is_split_as_they_are() {
    // Lame bore von Mises: 7.37 MPa (nu = 0).
    let src = "(def r (len2 x y))
(body ring (shape (max (tag bore (- 10 r)) (- r 14) (neg z) (- z 0.189) (neg x) (neg y))))
(study s (shape (shape-of ring)) (elastic (E 200000MPa) (nu 0))
 (fix sx (- x 0.001) (dofs x)) (fix sy (- y 0.001) (dofs y)) (fix sz (- z 0.001) (dofs z))
 (load inside (pressure 2MPa) (region (face bore))))";
    let peak = solve(src, "s", 0.5).max_cell_scalar().unwrap().value;
    assert!(peak < 1.3 * 7.37, "{peak} against 7.37");
}

#[test]
fn a_bar_whose_length_is_no_whole_number_of_cells_reads_its_end() {
    let src = "(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0)) (fix wall (face bar (normal -1 0 0)))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.3))
(require d (max-displacement s < 1000mm))";
    let c = checks(src).remove(0).1;
    let (v, e) = (measured(&c).unwrap(), grid_error(&c).unwrap_or(0.0));
    assert!((v - 0.2).abs() <= e, "{v} +- {e} against 0.2: {c:?}");
    let slab = |steps: usize| {
        let src = format!(
            "(def slab (move (box 10.3 4.1 3.7) 6.28 0.37 -0.41))
(study s (shape slab) (heat (k 2.5W/m/K) (density 2000kg/m3) (capacity 900J/kg/K))
  (convection hot (face slab (normal 1 0 0)) (coefficient 500W/m2/K) (ambient 100degC))
  (convection hot2 (face slab (normal -1 0 0)) (coefficient 500W/m2/K) (ambient 100degC))
  (transient (duration 15s) (steps {steps}) (initial 20degC)) (res 0.7))
(require q (max-temperature s < 67.5degC))"
        );
        checks(&src).remove(0).1
    };
    let c = slab(480);
    let (v, e) = (measured(&c).unwrap(), grid_error(&c).unwrap_or(0.0));
    assert!(c.status != ink::claims::Status::Holds && (v - 68.04).abs() <= e, "the slab's faces reach 68.04 C: {v} +- {e}: {c:?}");
    // By the slab's series, 60 backward steps reach 67.947 C. What they miss of 68.042 is in the band, not the grids.
    let c = slab(60);
    let (v, e) = (measured(&c).unwrap(), grid_error(&c).unwrap_or(0.0));
    assert!(c.status != ink::claims::Status::Holds && (v - 67.947).abs() <= e, "60 steps take the slab's faces to 67.947 C: {v} +- {e}: {c:?}");
    let band = metric_evidence(&c).0.band.as_ref().unwrap();
    assert!((band.low..=band.high).contains(&68.042), "the slab's faces reach 68.042 C: {band:?}");
}

#[test]
fn a_peak_temperature_is_read_in_the_cell_its_point_lies_in() {
    let src = "(def bar (move (box 7.3 2.2 1.9) 3.65 0 0))
(study s (shape bar) (heat (k 0.5W/m/K))
  (convection air (- x 0.0001) (coefficient 200W/m2/K) (ambient 20degC))
  (source q (power 0.01W) (region (- 6.3 x))))";
    for res in [0.7, 1.4] {
        let peak = solve(src, "s", res).max_nodal().unwrap();
        assert!((peak.value - 64.4976).abs() < 0.3 && peak.at[0] > 7.0, "on {res} mm cells: {peak:?} against 64.4976 at x = 7.3");
    }
}

#[test]
fn bodies_joined_flush_off_grid_solve_without_hairline_while_a_slit_warns() {
    let flush = "(def joined (min (move (box 10 6 6) 5 0 0) (move (box 10 6 6) 15 0 0)))
(study s (shape joined) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (- x 0.5)) (load tip (force 0 0 -10N) (region (- 19 x))))";
    let sol = solve(flush, "s", 0.73);
    assert!(sol.report.thin_left.is_none(), "flush seam thin_left: {:?}", sol.report.thin_left);
    assert!(sol.report.glued.is_none(), "flush seam glued: {:?}", sol.report.glued);
    assert_eq!(sol.report.cells_refined, 0, "flush seam should not refine");
    assert!((sol.report.volume - 720.0).abs() < 0.05, "volume: {}", sol.report.volume);

    let tilted_flush = "(def joined (rotate-z (min (move (box 10 6 6) 5 0 0) (move (box 10 6 6) 15 0 0)) 25))
(study s (shape joined) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (- (rotate-z x 25) 0.5)) (load tip (force 0 0 -10N) (region (- 19 (rotate-z x 25)))))";
    let sol = solve(tilted_flush, "s", 0.73);
    assert!(sol.report.thin_left.is_none(), "tilted flush thin_left: {:?}", sol.report.thin_left);
    assert!(sol.report.glued.is_none(), "tilted flush glued: {:?}", sol.report.glued);
    assert!((sol.report.volume - 720.0).abs() < 0.05, "tilted volume: {}", sol.report.volume);

    let slit = "(def joined (min (move (box 10 6 6) 5 0 0) (move (box 10 6 6) 15.01 0 0)))
(study s (shape joined) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (- x 0.5)) (load tip (force 0 0 -10N) (region (- 19 x))))";
    let sol = solve(slit, "s", 0.73);
    assert!(sol.report.glued.is_some(), "real 0.01 mm slit must be caught as glued");
}

#[test]
fn multi_material_cut_cells_ignore_air_side_by_body_and_keep_real_skins() {
    let clean = "(body heater (shape (move (box 20 20 2) 0 0 11)) (attr material \"aluminum-6061\"))
(body post (shape (move (box 5 5 10) 0.3 0.3 5)) (attr material \"nylon-pa66\"))
(body base (shape (move (box 20 20 3) 0 0 -1.5)) (attr material \"petg\"))
(assembly root (instance heater heater) (instance post post) (instance base base))
(study thermal
  (shape (shape-of root))
  (heat (k (* 1W/m/K (by-body root k 0.2))))
  (convection air (- 0.5 z) (coefficient 10W/m2/K) (ambient 25degC))
  (source heat-in (power 2W) (region (shape-of root/heater))))";
    let sol = solve(clean, "thermal", 1.0);
    assert!(sol.report.material_left.is_none(), "air-side by-body flagged material_left: {:?}", sol.report.material_left);
    assert!(sol.report.interface_stepped.is_none(), "air-side by-body flagged stepped: {:?}", sol.report.interface_stepped);
    assert_eq!(sol.report.cells_refined, 0, "thick walls should not split: {}", sol.report.cells_refined);
    let flux = sol.max_cell_scalar().unwrap().value;
    assert!(flux < 0.5, "air-side aluminum k leaked into nylon cut cell: max_heat_flux = {flux}");

    let with_skin = "(body skin (shape (move (box 5 5 0.01) 0.3 0.3 0.005)) (attr material \"petg\") (attr k 0.001))
(body post (shape (move (box 5 5 10) 0.3 0.3 5.01)) (attr material \"nylon-pa66\"))
(body base (shape (move (box 20 20 3) 0 0 -1.5)) (attr material \"petg\"))
(assembly root (instance skin skin) (instance post post) (instance base base))
(study thermal
  (shape (shape-of root))
  (heat (k (* 1W/m/K (by-body root k 0.2))))
  (convection air (- 0.5 z) (coefficient 10W/m2/K) (ambient 25degC))
  (source heat-in (power 1W) (region (- 8 z))))";
    let sol = solve(with_skin, "thermal", 1.0);
    assert!(sol.report.material_left.is_some(), "real 0.01 mm insulating skin inside solid must be caught");
}

#[test]
fn hc4_solid_conditioning_never_hides_skins_behind_negative_sqrt_or_float_rounding() {
    let neg_sqrt_skin = "(def bar (move (box 0.8 0.8 10) -5 0 5))
(def part (max bar (- (sqrt x) 2)))
(study thermal
  (shape part)
  (heat (k (* 1W/m/K (select (- (abs (- z 5)) 0.01) 0.001 100))))
  (temperature cold (- z 0.5) 25degC)
  (source heat-in (power 0.5W) (region (- 9.5 z)))
  (res 1.0))
(require cool (max-temperature thermal < 100degC))";
    let sol = solve(neg_sqrt_skin, "thermal", 1.0);
    assert!(sol.report.material_left.is_some(), "0.02 mm skin behind (sqrt x) at x < 0 must be caught as material_left");
    let c = checks(neg_sqrt_skin).remove(0).1;
    assert_ne!(c.status, ink::claims::Status::Holds, "claim must not falsely pass with hidden skin: {c:?}");

    let rounding_skin = "(param p 0.1)
(param q 0.2)
(def bar (move (box 0.8 0.8 10) 3 0 5))
(def part (max bar (- (+ p q) 3)))
(study thermal
  (shape part)
  (heat (k (* 1W/m/K (select (- (abs (- z 5)) 0.01) 0.001 100))))
  (temperature cold (- z 0.5) 25degC)
  (source heat-in (power 0.5W) (region (- 9.5 z)))
  (res 1.0))
(require cool (max-temperature thermal < 100degC))";
    let sol = solve(rounding_skin, "thermal", 1.0);
    assert!(sol.report.material_left.is_some(), "0.02 mm skin behind rounded (+ p q) must be caught as material_left");
    let c = checks(rounding_skin).remove(0).1;
    assert_ne!(c.status, ink::claims::Status::Holds, "claim must not falsely pass with hidden skin: {c:?}");
}

#[test]
fn disconnected_sibling_piece_does_not_veto_cut_cell_laminate() {
    let model = |k2: f64| {
        format!(
            "(def bar1 (move (box 6 0.175 2) 3 -0.0625 1))
(def bar2 (move (box 6 0.175 2) 3 0.1875 1))
(study thermal
  (shape (min bar1 bar2))
  (heat (k (* 1W/m/K (select (- y 0.06) (select (- x 2.3) 1 100) {k2}))))
  (temperature cold (- x 0.2) 25degC)
  (source heat-in (power 0.05W) (region (max (- 5.8 x) (- y 0.06)))))"
        )
    };
    let s_two = solve(&model(100.0), "thermal", 1.0);
    let s_three = solve(&model(20.0), "thermal", 1.0);
    let t_two = s_two.value_at([5.5, -0.05, 1.0]).unwrap()[0];
    let t_three = s_three.value_at([5.5, -0.05, 1.0]).unwrap()[0];
    assert!((t_three - t_two).abs() < 1e-6 * (t_two - 25.0).abs(), "sibling piece with 3rd material altered bar 1's laminate temperature: two_mats={t_two}, three_mats={t_three}");
}

#[test]
fn unrelated_property_jump_in_air_near_tilted_face_does_not_flag_cut_cells() {
    let clipped = |k_expr: &str| {
        format!(
            "(def part (max (box 10 10 4) (- (+ x y) 0.4)))
(study thermal
  (shape part)
  (heat (k (* 1W/m/K {k_expr})))
  (temperature cold (- x -4.5) 25degC)
  (source heat-in (power 1W) (region (- 1.5 z)))
  (res 1.0))
(require cool (max-temperature thermal < 200degC))"
        )
    };
    let base = solve(&clipped("10"), "thermal", 1.0);
    assert!(base.report.material_left.is_none(), "uniform baseline material_left: {:?}", base.report.material_left);
    let base_t = base.max_nodal().unwrap().value;

    // Rescaled plane (`2x + 2y = 0.81`), flipped sign (`0.81 - 2x - 2y`), and a 1e-4 air gap
    // (`2x + 2y = 0.8002`): none share SSA nodes with `x + y - 0.4`, yet all lie wholly in air.
    for (name, k_expr) in [
        ("rescaled 0.81", "(select (- (+ (* 2 x) (* 2 y)) 0.81) 10 100)"),
        ("flipped 0.81", "(select (- 0.81 (+ (* 2 x) (* 2 y))) 100 10)"),
        ("tiny 1e-4 air gap", "(select (- (+ (* 2 x) (* 2 y)) 0.8002) 10 100)"),
    ] {
        let src = clipped(k_expr);
        let sol = solve(&src, "thermal", 1.0);
        assert!(sol.report.material_left.is_none(), "{name}: air-side jump flagged material_left: {:?}", sol.report.material_left);
        assert!(sol.report.interface_stepped.is_none(), "{name}: air-side jump flagged stepped: {:?}", sol.report.interface_stepped);
        assert_eq!(
            sol.report.cells_refined, base.report.cells_refined,
            "{name}: air-side jump caused spurious refinement ({} vs uniform {})",
            sol.report.cells_refined, base.report.cells_refined
        );
        let t = sol.max_nodal().unwrap().value;
        assert!((t - base_t).abs() <= 1e-9 * base_t.abs(), "{name}: air-side jump perturbed temperature ({t} vs {base_t})");
        let c = checks(&src).remove(0).1;
        assert_eq!(c.status, ink::claims::Status::Holds, "{name}: thermal claim should settle: {c:?}");
    }

    // Multi-constraint corner air jump: box `x <= 0.4, y <= 0.4` with jump `x + y = 0.81` in air past the corner.
    let corner_air = "(def part (move (box 10 10 4) -4.6 -4.6 0))
(study thermal
  (shape part)
  (heat (k (* 1W/m/K (select (- (+ x y) 0.81) 10 100))))
  (temperature cold (- x -9.0) 25degC)
  (source heat-in (power 1W) (region (- 1.5 z)))
  (res 1.0))";
    let sol_corner = solve(corner_air, "thermal", 1.0);
    assert!(sol_corner.report.material_left.is_none(), "corner air jump flagged material_left: {:?}", sol_corner.report.material_left);
    assert_eq!(sol_corner.report.cells_refined, 0, "corner air jump caused spurious refinement: {}", sol_corner.report.cells_refined);

    // Adversarial control 1: `2x + 2y = 0.79` lies 0.005 mm INSIDE the solid (`x + y <= 0.4`): must be caught!
    let inside_skin = clipped("(select (- (+ (* 2 x) (* 2 y)) 0.79) 10 100)");
    let sol_inside = solve(&inside_skin, "thermal", 1.0);
    assert!(sol_inside.report.material_left.is_some(), "0.005 mm tilted skin inside solid must be caught as material_left");

    // Adversarial control 2: non-parallel plane `x + 2y = 0.4` crossing the solid must NOT be clamped away!
    let crossing = clipped("(select (- (+ x (* 2 y)) 0.4) 10 100)");
    let sol_cross = solve(&crossing, "thermal", 1.0);
    assert!(
        sol_cross.report.material_left.is_some() || sol_cross.report.interface_stepped.is_some() || sol_cross.report.cells_refined > base.report.cells_refined,
        "oblique interface crossing solid must not be clamped away"
    );
}
