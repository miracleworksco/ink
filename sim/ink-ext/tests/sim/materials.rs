use super::*;
use ink_ext as ink;

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_peak_on_a_curve_its_cells_do_not_resolve_is_unknown_until_they_do() {
    use ink::claims::Status::{Holds, Unknown};
    // CalculiX peak: 2.95 MPa.
    let bore = "(def part (max (box 80 40 4) (pow (- 1 (len2 x y)) 3)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
 (fix wall (+ x 39.9)) (load pull (force 160N 0 0) (region (- 39.9 x))) (res 1))
(require under (max-stress s < 2.9MPa))
(require over (max-stress s > 2.9MPa))";
    for (name, c) in checks(bore) {
        assert!(c.status == Unknown && undecided(&c).contains("curved to a radius of 0.99") && undecided(&c).contains("refine (res r) to 0.17"), "{name}: {c:?}");
    }
    // Peterson peak: 32.4 MPa. Settled as its undecided claims say: small cells about the hole's edge alone.
    let small = |res: &str| {
        format!(
            "(def part (max (box 16 8 2) (- 1 (len2 x y))))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
 (fix wall (+ x 7.9)) (load pull (force 160N 0 0) (region (- 7.9 x))) {res})
(require under (max-stress s < 60MPa (excluding support-margin)))
(require over (max-stress s > 20MPa (excluding support-margin)))"
        )
    };
    for (res, want) in [("(res 1)", Unknown), ("(res 0.0625) (refine (- (len2 (- (abs y) 1) x) 0.3) 0.03125)", Holds)] {
        for (name, c) in checks(&small(res)) {
            assert!(c.status == want && (want == Holds || undecided(&c).contains("refine (res r) to 0.17")), "{res}, {name}: {c:?}");
            let read = measured(&c).unwrap();
            assert!(want == Unknown || (read - 32.4).abs() < 0.02 * 32.4, "{res}, {name}: read {read} MPa");
        }
    }
    // The same cells with none smaller at the edge read the peak as well, 32.15 MPa, and held both claims till 2026-12-10.
    // Since then the coarsest of the claim's grids, 4 cells to the radius, reads 28.5 MPa where it read 30.2 (lower
    // there, and steadier from one size to the next). The three show 11 MPa of grid error, not 6, and with the read's
    // own 3 that is over the claim's margin of 12.
    for (name, c) in checks(&small("(res 0.0625)")) {
        let read = measured(&c).unwrap();
        assert!((read - 32.4).abs() < 0.02 * 32.4, "{name}: read {read} MPa");
        if name == "under" {
            assert_eq!(c.status, Holds, "{name}: {c:?}");
        } else {
            assert!(c.status == Unknown && undecided(&c).contains("converging faster than their elements can"), "{name}: {c:?}");
        }
    }
    let bar = format!("{BAR}\n(require under (max-stress pull < 12MPa (excluding support-margin)))\n(require over (max-stress pull > 7.5MPa (excluding support-margin)))");
    for (name, c) in checks(&bar) {
        assert_eq!(c.status, Holds, "{name}: {c:?}");
    }
    let s = solve(BAR, "pull", 4.0);
    for p in [[-48.0, 0.0, 0.0], [-42.0, 0.0, 0.0], [-36.6, -3.2, 3.2]] {
        let (_, vm, _) = s.field_at(p).unwrap();
        assert!((vm - 10.0).abs() < 1e-4, "{vm} MPa at {p:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_bonded_rings_safety_factor_is_not_decided_across_its_curved_interface() {
    // Lame bonded two-material ring: min safety factor 14.443.
    let src = "(def r (len2 x y))\n(def part (max (extrude-z (ring-2d 10 14) 0 4) (neg x) (neg y)))
(study s (shape part) (elastic (E (* 1MPa (select (- r 12) 200000 100000))) (nu 0) (yield (* 1MPa (select (- r 12) 250 50))))
 (fix sx (- x 0.001) (dofs x)) (fix sy (- y 0.001) (dofs y)) (fix sz (- z 0.001) (dofs z))
 (load inside (pressure 2MPa) (region (max (- r 10.05) (- 0.001 x) (- 0.001 y) (- 0.001 z) (- z 3.999)))) (res 0.25))
(require under (min-safety-factor s < 14.1541349454))
(require over (min-safety-factor s > 14.1541349454))";
    for (name, c) in checks(src) {
        let sf = measured(&c).unwrap();
        assert!(c.status == ink::claims::Status::Unknown && undecided(&c).contains("not flat along the cells") && (12.0..14.0).contains(&sf), "{name}: {sf}: {c:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn the_safety_factor_takes_each_materials_own_yield() {
    let study = |e: &str, nu: &str| {
        format!(
            "(body a (shape (move (box 50 10 10) 25 0 0)) (attr E 3500MPa) (attr nu 0.3) (attr yield 250MPa))
(body b (shape (move (box 50 10 10) 75 0 0)) (attr E 3500MPa) (attr nu 0.3) (attr yield 50MPa))
(assembly root (instance sa a) (instance pb b))
(study one (shape (shape-of root)) (elastic (E (* 1MPa {e})) (nu {nu}) (yield (by-body root yield)))
  (fix sx (- x 0.01) (dofs x)) (fix sy (- y -4.99) (dofs y)) (fix sz (- z -4.99) (dofs z))
  (load pull (force 4000N 0 0) (region (- 99 x))) (res 1))
(require sf (min-safety-factor one > 1.5))"
        )
    };
    let (_, c) = &checks(&study("3500", "0.3"))[0];
    let (sf, lo, hi) = claim_band(c).unwrap();
    assert!(c.status == ink::claims::Status::Fails && (sf - 1.25).abs() < 0.02 * 1.25 && lo <= 1.25 && 1.25 <= hi, "{sf} in [{lo}, {hi}]: {c:?}");
    let steel_pla = study("(select (- x 50) 200000 3500)", "(select (- x 50) 0.3 0.36)");
    let (_, c) = &checks(&steel_pla)[0];
    assert!(c.status == ink::claims::Status::Fails && grid_error(c).is_some() && measured(c).unwrap() < 1.25, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_material_layer_thinner_than_the_cells_is_split_to_or_left_undecided() {
    let heat = |lo: f64, hi: f64, lim: f64| {
        format!(
            "(def part (move (box 20 2 2) 10 0 0))
(def pad (max (- {lo} x) (- x {hi})))
(study hot (shape part) (heat (k (* 1W/m/K (select pad 0.2 200))))
 (temperature cold (- x 0.01) 20degC)
 (source chip (power 0.2W) (region (- 19 x))))
(require cool (max-temperature hot < {lim}degC))
(require warm (max-temperature hot > {lim}degC))"
        )
    };
    let truth = |t: f64| 20.0 + t / (0.2e-3 * 20.0) + (18.99 - t) / (0.2 * 20.0) + 0.125;
    use ink::claims::Status::{Fails, Holds, Unknown};
    let c = checks(&heat(9.07, 9.17, 35.0));
    let v = measured(&c[0].1).unwrap();
    assert!((v - truth(0.1)).abs() <= grid_error(&c[0].1).unwrap() && c[0].1.status == Fails && c[1].1.status == Holds, "{v}: {c:?}");
    for (lo, hi, lim) in [(9.07, 9.09, 27.0), (9.013, 9.053, 30.0)] {
        let (c, t) = (checks(&heat(lo, hi, lim)), hi - lo);
        assert!(c[0].1.status != Holds && c[1].1.status != Fails, "{t}: {c:?}");
        assert!(c[0].1.status != Unknown || format!("{c:?}").contains("not of one material"), "{t}: {c:?}");
    }
    let (_, c) = &checks(
        "(def part (box 40 10 10))
(def strip (max (- 0.1 z) (- z 0.3) (- (abs y) 4) (- (abs x) 15)))
(study s (shape part)
 (elastic (E (* 1MPa (select strip 600000 200000))) (nu 0.3) (yield (* 1MPa (select strip 25 250))))
 (fix root (+ x 19)) (load pull (force 1000N 0 0) (region (- 19 x))) (res 1))
(require safe (min-safety-factor s > 1.5))",
    )[0];
    assert!(c.status != Holds, "{c:?}");
    assert!(c.status == Unknown || (measured(c).unwrap() - 0.86).abs() < 0.1, "{c:?}");
}

#[test]
fn a_peak_on_an_edge_oblique_to_the_cells_is_read_on_the_edge() {
    let bar = |deg: f64, a: f64, z0: f64| {
        let (c, s) = (deg.to_radians().cos(), deg.to_radians().sin());
        let ctr = a;
        format!(
            "(def u (+ (* {c} (- y {ctr})) (* {s} (- z {ctr}))))
(def v (- (* {c} (- z {ctr})) (* {s} (- y {ctr}))))
(study s (shape (max (- (abs u) {h}) (- (abs v) {h}) (neg x) (- x 14))) (elastic (E 200000MPa) (nu 0))
 (fix a (- x 0.001) (move (* 1e-4 x (- z {z0})) 0 (* -5e-5 x x)))
 (fix b (- 13.999 x) (move (* 1e-4 x (- z {z0})) 0 (* -5e-5 x x))))",
            h = a / 2.0
        )
    };
    for (deg, a, z0, res) in [(37.0, 1.25, 1.25, 0.25), (37.0, 1.25, 1.25, 0.5), (36.0, 1.2, 1.2 + 0.5 * 1.2 * (36f64.to_radians().cos() + 36f64.to_radians().sin()), 0.5)] {
        let (c, s) = (f64::to_radians(deg).cos(), f64::to_radians(deg).sin());
        let edge = a / 2.0 * (c + s);
        let exact = 20.0 * ((a + edge - z0).abs()).max((a - edge - z0).abs());
        let (mut d, ctx) = doc_ctx(&bar(deg, a, z0));
        let sol = sim::run_study(&mut d, &ctx, "s", Some(res), 1e-9).unwrap().0;
        let (read, peak) = (sol.max_cell_scalar().unwrap(), sol.climbed_scalar().unwrap());
        assert!(
            (peak.value / exact - 1.0).abs() < 0.005 && read.value < 0.99 * exact,
            "{deg} deg, a {a}, z0 {z0}, res {res}: {} for {exact} at {:?}, read {}",
            peak.value,
            peak.at,
            read.value
        );
    }
}

#[test]
fn an_interface_a_cell_off_every_grids_planes_is_held_in_series_by_its_cell() {
    let src = "(def part (move (box 20 2 2) 10 0 0))
(study hot (shape part) (heat (k (* 1W/m/K (select (- x 10.03) 0.2 200))))
 (temperature cold (- x 0.01) 20degC)
 (source chip (power 0.2W) (region (- 19 x))) (res 0.1))
(require cool (max-temperature hot < 2526degC))";
    let (_, c) = &checks(src)[0];
    let v = measured(c).unwrap();
    let e = grid_error(c).unwrap_or(f64::INFINITY);
    assert!(c.status == ink::claims::Status::Fails && (v - 2527.3675).abs() < e && e < 0.1, "{v}: {c:?}");
    for res in [0.1, 0.2] {
        let t = solve(src, "hot", res).max_nodal().unwrap().value;
        assert!((t - 2527.3675).abs() < 1e-3, "cells {res}: {t} C");
    }
}

#[test]
fn a_hold_across_a_laminates_face_reads_its_materials_in_series() {
    for (res, within) in [(0.1, 1e-3), (0.2, 1e-3), (0.4, 0.03)] {
        let src = "(def part (move (box 20 2 2) 10 0 0))
(study hot (shape part) (heat (k (* 1W/m/K (select (- x 10.13) 0.2 200))))
 (temperature cold (- x 10.05) 20degC) (source chip (power 0.2W) (region (- 19 x))))";
        let t = solve(src, "hot", res).max_nodal().unwrap().value;
        assert!((t - 42.3425).abs() < within, "cells {res}: {t} C");
    }
}

fn pulled_bar(e: &str, yield_: &str, res: f64, claims: &str) -> String {
    format!(
        "(def part (max (neg x) (- x 24) (- (abs (- y 5)) 5) (- (abs (- z 5)) 5)))
(study s (shape part) (elastic (E (* 1MPa {e})) (nu 0) (yield (* 1MPa {yield_})))
 (fix a (- x 0.001) (move 0 0 0))
 (fix b (- 23.999 x) (move 0.01 0 0)) (res {res}))
{claims}"
    )
}

#[test]
fn bonded_bars_off_every_grids_planes_read_their_materials_in_series_and_in_parallel() {
    use ink::claims::Status::{Fails, Holds};
    let series = 0.01 / (16.44 / 200000.0 + 7.56 / 2000.0);
    let band = "(select (max (- 8.2 x) (- x 15.76)) 2000 200000)";
    let layer = |v: &str| format!("(select (- z 3.3) {v})");
    let res = 0.25;
    let c = checks(&pulled_bar(
        band,
        "250",
        res,
        "(require over (max-stress s > 2.3MPa (excluding support-margin)))\n(require under (max-stress s < 2.3MPa (excluding support-margin)))",
    ));
    let v = measured(&c[0].1).unwrap();
    assert!(c[0].1.status == Holds && c[1].1.status == Fails && (v / series - 1.0).abs() < 2e-5, "series, {res}: {v} for {series}: {c:?}");
    assert!(grid_error(&c[0].1).is_some_and(|e| e < 1e-4 * series), "series, {res}: {c:?}");
    let res = 0.25;
    let c = checks(&pulled_bar(
        &layer("2000 200000"),
        &layer("2 250"),
        res,
        "(require stress-over (max-stress s > 74MPa (excluding support-margin)))
(require stress-under (max-stress s < 102MPa (excluding support-margin)))
(require sf-over (min-safety-factor s > 2.1 (excluding support-margin)))
(require sf-under (min-safety-factor s < 2.1 (excluding support-margin)))",
    ));
    let (stress, sf) = (measured(&c[0].1).unwrap(), measured(&c[2].1).unwrap());
    assert!((stress / (200000.0 * 0.01 / 24.0) - 1.0).abs() < 1e-3 && (sf / 2.4 - 1.0).abs() < 1e-3, "parallel, {res}: {stress} {sf}: {c:?}");
    let bound = excluded_value(&c[2].1, "yield-between-reads").unwrap();
    assert!((bound / 2.4 - 1.0).abs() < 1e-3, "parallel, {res}: bound {bound}");
    assert!(c.iter().all(|(name, c)| c.status == if name == "sf-under" { Fails } else { Holds }), "parallel, {res}: {c:?}");
}

#[test]
fn a_laminate_cell_is_bounded_by_each_sides_least_yield_not_its_samples() {
    let src = pulled_bar("(select (- z 3.3) 2000 200000)", "(select (- z 3.3) 2 250)", 0.25, "");
    let s = solve(&src, "s", 0.25);
    let mixed = |b: &[([f64; 3], [f64; 3])]| {
        b.iter()
            .map(|(lo, hi)| {
                let (soft, stiff, stripe) = (lo[2] < 3.3, hi[2] > 3.3, lo[2] < 3.34 && hi[2] > 3.31);
                let least = if soft {
                    2.0
                } else if stripe {
                    100.0
                } else {
                    250.0
                };
                (soft && stiff || stripe).then_some(sim::MixedCell { least, stiffest: if stiff { 200000.0 } else { 2000.0 } })
            })
            .collect::<Vec<_>>()
    };
    let factor = 1.0 / s.ratio_between_reads(false, &mixed).unwrap().value;
    assert!(factor <= 1.2 * (1.0 + 1e-3) && factor > 1.1, "{factor}");
}

#[test]
fn a_cell_not_of_one_material_is_bounded_by_its_stiffest() {
    let exact = 250.0 / (22000.0 * 0.01 / 24.0);
    for res in [0.5, 1.0, 2.0] {
        let (_, c) = &checks(&pulled_bar("(* 2000 (+ 1 z))", "250", res, "(require safe (min-safety-factor s > 20 (excluding support-margin)))"))[0];
        let bound = excluded_value(c, "yield-between-reads").unwrap();
        assert!(bound <= exact * (1.0 + 1e-4) && bound > 0.95 * exact, "{res}: {bound} for {exact}: {c:?}");
    }
}

fn bar_heat(k: &str, limit: f64) -> ink::claims::Check {
    let src = format!(
        "(def part (move (box 20 2 2) 10 0 0))
(study hot (shape part) (heat (k (* 1W/m/K {k})))
 (temperature cold (- x 0.01) 20degC)
 (source chip (power 0.2W) (region (- 19 x))) (res 0.2))
(require cool (max-temperature hot < {limit}degC))"
    );
    checks(&src).remove(0).1
}

#[test]
fn a_layer_is_not_taken_as_an_interface_by_another_body_of_its_material() {
    let c = bar_heat("(select (min (max (- 10.52 x) (- x 10.59)) (max (- 8.8 x) (- x 10.4))) 0.2 200)", 435.0);
    assert!(c.status != ink::claims::Status::Holds, "{c:?}");
    assert!(c.status != ink::claims::Status::Fails || (measured(&c).unwrap() - 441.96).abs() < 0.03 * 441.96, "{c:?}");
}

#[test]
fn a_layer_on_a_gentle_slope_is_not_taken_as_the_slope() {
    let c = bar_heat("(select (max (- 10.405 x) (- x 10.435)) 1 (+ 100 (* 6.366197723675814 (atan (/ (- x 10.42) 0.1)))))", 30.5);
    assert!(c.status != ink::claims::Status::Holds, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_smooth_property_with_a_least_value_inside_is_resolved() {
    let c = bar_heat("(+ 100 (/ (* (- x 10.1) (- x 10.1)) 10))", 70.0);
    assert!(c.status == ink::claims::Status::Holds && (measured(&c).unwrap() - 29.4517).abs() < 0.01 * 29.4517, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_film_in_a_cells_outer_part_is_not_hidden_by_what_varies_nearer_its_centre() {
    use ink::claims::Status::{Holds, Unknown};
    let film = "(max (- 10.01 x) (- x 10.03))";
    let v = "(min 200 (+ 2 (* 990 (abs (- x 10.2)))))";
    for (what, k, truth) in [
        ("beside a joint of two metals", format!("(select {film} 0.1 (select (- x 10.06) 200 150))"), 35.654),
        ("beside a thinner film of k 150", format!("(select {film} 0.1 (select (max (- 10.06 x) (- x 10.07)) 150 200))"), 34.868),
        ("on a graded dip", format!("(select {film} 0.1 {v})"), 35.232),
    ] {
        let c = bar_heat(&k, 30.0);
        assert!(c.status != Holds, "{what}: {c:?}");
        assert!(c.status == Unknown || (measured(&c).unwrap() - truth).abs() < 0.05 * truth, "{what}: {c:?}");
    }
    let c = bar_heat(v, 30.0);
    assert!(c.status != ink::claims::Status::Fails && (c.status == Unknown || (measured(&c).unwrap() - 25.238).abs() < 0.03 * 25.238), "{c:?}");
    let c = bar_heat(&format!("(select (max (- 10.005 x) (- x 10.045)) 2 {v})"), 26.0);
    assert!(c.status != Holds, "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn no_placement_of_a_film_and_a_step_beside_it_in_a_cell_hides_the_film() {
    let case = |f: f64, d: f64| bar_heat(&format!("(select (max (- {f} x) (- x {})) 0.1 (select (max (- {d} x) (- x {})) 150 200))", f + 0.02, d + 0.01), 30.0);
    let placements = (0..20).map(|i| (10.0 + 0.01 * i as f64, 10.05 + 0.01 * i as f64)).chain([10.16, 10.17, 10.175, 10.18].into_iter().flat_map(|f| [(f, 10.13), (f, 10.14)]));
    for (f, d) in placements {
        let c = case(f, d);
        assert!(c.status != ink::claims::Status::Holds, "film {f}, step {d}: {c:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_property_dipping_toward_zero_is_judged_as_its_cells_average_it() {
    let wrong = |c: &ink::claims::Check, holds: bool| c.status == if holds { ink::claims::Status::Fails } else { ink::claims::Status::Holds };
    for (name, k, limit, holds) in [
        ("dip-10.0125", "(min 200 (+ 0.01 (* 100 (abs (- x 10.0125)))))", 30.0, false),
        ("dip-10.037", "(min 200 (+ 0.01 (* 100 (abs (- x 10.037)))))", 30.0, false),
        ("dip-10.05", "(min 200 (+ 0.01 (* 100 (abs (- x 10.05)))))", 30.0, false),
        ("dip-10.1-lt32", "(min 200 (+ 0.01 (* 100 (abs (- x 10.1)))))", 32.0, false),
        ("dip-10.1-lt36", "(min 200 (+ 0.01 (* 100 (abs (- x 10.1)))))", 36.0, true),
        ("dip-10.1", "(min 200 (+ 0.01 (* 100 (abs (- x 10.1)))))", 30.0, false),
        ("dip-k1-10.3", "(min 200 (+ 1 (* 100 (abs (- x 10.3)))))", 30.05, true),
        ("dipsweep/d-0.01-100-10.1", "(min 200 (+ 0.01 (* 100 (abs (- x 10.1)))))", 34.79, true),
        ("dipsweep/d-0.01-100-10.15", "(min 200 (+ 0.01 (* 100 (abs (- x 10.15)))))", 34.79, true),
        ("dipsweep/d-0.01-100-10.3", "(min 200 (+ 0.01 (* 100 (abs (- x 10.3)))))", 34.79, true),
        ("dipsweep/d-0.1-100-10.1", "(min 200 (+ 0.1 (* 100 (abs (- x 10.1)))))", 32.42, true),
        ("dipsweep/d-0.1-100-10.15", "(min 200 (+ 0.1 (* 100 (abs (- x 10.15)))))", 32.42, true),
        ("dipsweep/d-0.1-100-10.3", "(min 200 (+ 0.1 (* 100 (abs (- x 10.3)))))", 32.42, true),
        ("dipsweep/d-1-100-10.1", "(min 200 (+ 1 (* 100 (abs (- x 10.1)))))", 30.05, true),
        ("dipsweep/d-1-100-10.15", "(min 200 (+ 1 (* 100 (abs (- x 10.15)))))", 30.05, true),
        ("dipsweep/d-1-100-10.3", "(min 200 (+ 1 (* 100 (abs (- x 10.3)))))", 30.05, true),
        ("dipsweep/d-1-1000-10.1", "(min 200 (+ 1 (* 1000 (abs (- x 10.1)))))", 26.06, true),
        ("dipsweep/d-1-1000-10.15", "(min 200 (+ 1 (* 1000 (abs (- x 10.15)))))", 26.06, true),
        ("dipsweep/d-1-1000-10.3", "(min 200 (+ 1 (* 1000 (abs (- x 10.3)))))", 26.06, true),
        ("dipsweep/d-5-100-10.1", "(min 200 (+ 5 (* 100 (abs (- x 10.1)))))", 28.41, true),
        ("dipsweep/d-5-100-10.15", "(min 200 (+ 5 (* 100 (abs (- x 10.15)))))", 28.41, true),
        ("dipsweep/d-5-100-10.3", "(min 200 (+ 5 (* 100 (abs (- x 10.3)))))", 28.41, true),
    ] {
        let c = bar_heat(k, limit);
        assert!(!wrong(&c, holds), "{name}: {c:?}");
    }
    let (_, c) = &checks(
        "(def part (move (box 20 2 2) 10 0 0))
(study pull (shape part) (elastic (E (* 1MPa (min 200000 (+ 200 (* 100000 (abs (- x 10.1))))))) (nu 0))
 (fix root (- x 0.01)) (load end (force 200N 0 0) (region (- 19 x))) (res 0.2))
(require stretch (max-displacement pull < 0.0111))",
    )[0];
    assert!(!wrong(c, true), "{c:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_film_is_judged_by_its_resistance_not_only_its_value() {
    let wrong = |c: &ink::claims::Check, holds: bool| c.status == if holds { ink::claims::Status::Fails } else { ink::claims::Status::Holds };
    for (name, k, limit, holds) in [
        (
            "boundary-film",
            "(select (max (- 10.023 x) (- x 10.027)) 0.01 (select (min (max (- 10.016 x) (- x 10.0175)) (max (- 10.032 x) (- x 10.033))) 120 (max 60 (min 200 (- 200 (* 700 (- x 10)))))))",
            35.0,
            false,
        ),
        ("decoy-next-box", "(select (max (- 10.001 x) (- x 10.005)) 0.01 (select (max (- 10.03 x) (- x 10.031)) 120 (max 60 (min 200 (- 200 (* 700 (- x 10)))))))", 35.0, false),
        ("floorbox-decoy", "(select (max (- 10.001 x) (- x 10.005)) 0.01 (select (max (- 10.007 x) (- x 10.008)) 120 (max 60 (min 200 (- 200 (* 700 (- x 10)))))))", 35.0, false),
        ("slope-film-control", "(select (max (- 10.001 x) (- x 10.005)) 0.01 (max 60 (min 200 (- 200 (* 700 (- x 10))))))", 35.0, false),
        ("v-film-10.0125", "(select (max (- 10.0115 x) (- x 10.0135)) 0.01 (min 200 (+ 0.5 (* 1000 (abs (- x 10.0125))))))", 28.0, false),
        ("v-film-10.037-lt38", "(select (max (- 10.036 x) (- x 10.038)) 0.01 (min 200 (+ 0.5 (* 1000 (abs (- x 10.037))))))", 38.0, true),
        ("v-film-10.037", "(select (max (- 10.036 x) (- x 10.038)) 0.01 (min 200 (+ 0.5 (* 1000 (abs (- x 10.037))))))", 28.0, false),
        ("v-film-10.05", "(select (max (- 10.049 x) (- x 10.051)) 0.01 (min 200 (+ 0.5 (* 1000 (abs (- x 10.05))))))", 28.0, false),
        ("v-film-10.1", "(select (max (- 10.099 x) (- x 10.101)) 0.01 (min 200 (+ 0.5 (* 1000 (abs (- x 10.1))))))", 28.0, false),
    ] {
        let c = bar_heat(k, limit);
        assert!(!wrong(&c, holds), "{name}: {c:?}");
    }
}

#[test]
fn a_smooth_property_is_resolved_where_a_step_is_not() {
    use ink::sim::variation_resolved as resolved;
    assert!(resolved(0.0, 0.0, 0.0), "one material");
    assert!(resolved(1.0, 2.0, 4.0), "affine");
    assert!(resolved(1.0, 4.0, 16.0), "least at the centre");
    assert!(resolved(0.14, 0.28, 0.6084), "least off the centre, past the half box");
    assert!(resolved(1.0, 2.05, 4.3) && resolved(1.0, 1.95, 3.7), "curved");
    assert!(!resolved(1.0, 1.0, 1.0), "a step");
    assert!(!resolved(0.76, 0.96, 1.0), "a step narrower than the cell");
    assert!(!resolved(10.0, 10.1, 10.2101), "a step on a slope growing slower than linearly");
    assert!(!resolved(0.25, 0.5, 5.0), "a step in the cell's outer part");
    assert!(!resolved(0.0, 0.0, 1.0), "a step in the cell's outer part, nothing within");
    assert!(!resolved(f64::INFINITY, f64::INFINITY, f64::INFINITY));
}
