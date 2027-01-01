use super::*;

#[test]
fn pressure_uncertainty_on_a_soft_bar_cannot_be_diluted_by_a_stiff_bar() {
    let sc = Scratch::new("st-soft-ridge");
    let f = sc.model(
        "bars.ink",
        r#"(import "std")
(def part (min (move (box 16 4 4) 8 -4 0) (move (box 16 4 4) 8 4 0)))
(study s (shape part) (elastic (E (* 1MPa (select y 100 1000000))) (nu 0))
  (fix root (- x 1))
  (load ends (pressure (select y (* 1MPa (- -0.001 (* 0.12 (max 0 (- 1 (* 64 (abs (+ y 4.03125)))))))) -10MPa))
        (region (face part (normal 1 0 0))))
  (res 1))
(require tiny (max-displacement s < 0.00020))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert_eq!(a["status"], "unknown", "{a}");
    assert!(has(&a["unavailable"], "pressure load 'ends'"), "{a}");
}

#[test]
fn whole_part_pressure_checks_the_magnitude_between_samples() {
    let sc = Scratch::new("st-pressure-ridge");
    let ridge = sc.model(
        "ridge.ink",
        r#"(import "std")
(def bar (box 16 8 8))
(study pull (shape bar) (elastic (E 10000MPa) (nu 0))
  (fix base (+ x 7))
  (load tip (pressure (* 1MPa (- -0.1 (* 128 (max 0 (- 1 (* 64 (abs (- y 0.03125)))))))))
            (region (face bar (normal 1 0 0))))
  (res 1))
(require little-extension (max-displacement pull < 0.00035))
(require sample (subset (probe 6 0 0) (- (study-field pull displacement) 1)))"#,
    );
    let a = by(&fresh(&sc, ["require", &ridge]).any()["requirements"], "name");
    for row in a.values() {
        assert_eq!(row["status"], "unknown", "{}", pretty(row));
        assert!(has(&row["unavailable"], "pressure"), "{}", pretty(row));
    }
}

#[test]
fn whole_part_pressure_reports_both_sides_of_its_coverage_cutoff() {
    let sc = Scratch::new("st-pressure-fraction");
    for (amplitude, refused) in [(0.002999, false), (0.003001, true)] {
        let src = format!(
            r#"(import "std")
(def bar (box 16 8 8))
(study s (shape bar) (elastic (E 10000MPa) (nu 0))
 (fix foot (+ x 7))
 (load ridge (pressure (* 1MPa (- -0.1 (* {amplitude} (max 0 (- 1 (* 64 (abs (- y 0.03125))))))))) (region (face bar (normal 1 0 0)))) (res 1))"#
        );
        let f = sc.model("ridge.ink", &src);
        let sol = fresh(&sc, ["solve", &f]).ok();
        let fraction = n(&sol["loads"][0]["pressure_error_fraction"]);
        if refused {
            assert!((fraction - amplitude / 0.1).abs() < 1e-9, "{sol}");
        } else {
            assert!(fraction <= 1.01e-8, "{sol}");
            assert!((n(&sol["loads"][0]["total"][0]) - (6.4 + amplitude / 8.0)).abs() < 1e-8, "{sol}");
        }
        assert_eq!(any_has(&sol["warnings"], "pressure load 'ridge'"), refused, "{sol}");
        assert_eq!(any_has(&sol["warnings"], "missed the cells and pressure variation"), refused, "{sol}");
    }
}

#[test]
fn whole_part_a_small_wave_between_samples_cannot_certify_a_close_limit() {
    let sc = Scratch::new("st-pressure-wave");
    let f = sc.model(
        "wave.ink",
        r#"(import "std")
(def bar (move (box 32 8 8) 16 0 0))
(study s (shape bar) (elastic (E 10000MPa) (nu 0))
 (fix base (- x 0.01)) (load end (pressure (* 1MPa (- -1 (* 0.028 (square (sin (* 18.84955592153876 y))))))) (region (face bar (normal 1 0 0)))) (res 1))
(require travel (max-displacement s < 0.003225))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert!(matches!(a["status"].as_str(), Some("fails" | "unknown")), "{a}");
    if a["status"] == "unknown" {
        assert!(has(&a["unavailable"], "Refine"), "{a}");
    }
}

#[test]
fn whole_part_a_resolved_pressure_gradient_needs_no_claim_warning() {
    let sc = Scratch::new("st-pressure-gradient");
    let f = sc.model(
        "gradient.ink",
        r#"(import "std")
(def bar (box 16 8 8))
(study s (shape bar) (elastic (E 10000MPa) (nu 0))
 (fix root (+ x 7)) (load water (pressure (* 1MPa (+ -1 (* y 0.1)))) (region (face bar (normal 1 0 0)))) (res 1))
(require travel (max-displacement s < 0.1))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert_eq!(a["status"], "holds", "{a}");
    assert!(!any_has(&a["warnings"], "pressure load"), "{a}");
}

/// A straight step in normal pressure is bounded (the strip load's stress is): two loads meeting at
/// a step across the surface above z = 4.5 converge (max displacement 4.92, 4.89, 4.82, 4.81e-4 mm
/// on 8 to 0.5 mm cells, peak 10.4 to 10.7 MPa) and hold with a finite band. One load whose
/// pressure steps inside the same surface (`select x`) leaves the facets straddling this step
/// short of the integration tolerance, so every claim is unknown ("Refine"). The integrator accepts
/// a facet whose variation it integrates to tolerance, so this refusal is this step's, not every
/// jump's. A corner of a pressure front is not bounded and still has a logarithmic shear-stress singularity.
#[test]
fn a_straight_pressure_step_is_bounded_and_this_one_inside_a_load_is_refused() {
    let sc = Scratch::new("st-pressure-step");
    let model = |loads: &str| {
        format!(
            "(import \"std\")\n(def part (box 20 20 10))\n(study s (shape part) (elastic (E 200000MPa) (nu 0.3))\n (fix base (+ z 4.5))\n{loads}\n (res 1))\n\
             (require d (max-displacement s < 1))\n(require st (max-stress s < 1000MPa))\n"
        )
    };
    // Both load the part's surface above z = 4.5 (its top face and the sides' top 0.5 mm), 10 MPa
    // where x < 0 and 1 MPa where x > 0: as two loads split at x = 0, and as one stepped field.
    let split = sc.model("split.ink", &model(" (load a (pressure 10MPa) (region (max (- 4.5 z) x)))\n (load b (pressure 1MPa) (region (max (- 4.5 z) (- x))))"));
    for a in fresh(&sc, ["require", &split]).any()["requirements"].as_array().unwrap() {
        assert!(a["status"] == "holds" && has(&a["estimate"], "its grid error") && !has(&a["estimate"], "nothing bounds it"), "{}", pretty(a));
    }
    let stepped = sc.model("stepped.ink", &model(" (load p (pressure (select x 10MPa 1MPa)) (region (- 4.5 z)))"));
    for a in fresh(&sc, ["require", &stepped]).any()["requirements"].as_array().unwrap() {
        assert!(a["status"] == "unknown" && has(&a["unavailable"], "pressure load 'p'") && has(&a["unavailable"], "Refine"), "{}", pretty(a));
    }
}

#[test]
fn a_load_region_no_sample_lies_in_says_so_not_that_it_holds_no_material() {
    let sc = Scratch::new("st-unsampled-load");
    let f = sc.model(
        "cube.ink",
        r#"(import "std")
(def part (move (max (move (box 16 16 8) 0 0 4) (- x) (- y)) 0.8284 1.4642 0.4722))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3))
  (fix base (move (- z 0.5) 0.8284 1.4642 0.4722)) (mirror left x 0.8284) (mirror front y 1.4642)
  (load tip (force 0 0 -100N) (region (move (max (- x 0.1) (- y 0.1) (- x) (- y) (- 7.9 z)) 0.8284 1.4642 0.4722)))
  (res 2))"#,
    );
    let e = sc.ink(["solve", &f]).err();
    let said = e["error"]["message"].as_str().unwrap_or("");
    assert!(said.contains("on none of their samples") && said.contains("Refine (res r)"), "{e}");
}

#[test]
fn quarter_tube_receives_its_share_of_axial_pressure() {
    let sc = Scratch::new("st-tube-pressure");
    let f = sc.model(
        "quarter-tube.ink",
        r#"(import "std")
(def tube (subtract (cylinder-z 10 16) (cylinder-z 6 20)))
(def part (max tube (- x) (- y)))
(study s (shape part) (elastic (E 200000MPa) (nu 0))
  (fix root (+ z 7)) (mirror left x 0) (mirror bottom y 0)
  (load end (pressure -1MPa) (region (face part (normal 0 0 1)))) (res 1))
(require stress (max-stress s < 100MPa))"#,
    );
    let sol = fresh(&sc, ["solve", &f]).ok();
    let force = n(&sol["loads"][0]["total"][2]);
    let exact = 16.0 * std::f64::consts::PI;
    assert!((force - exact).abs() < 1e-4 * exact, "{force} N vs {exact} N");
}

const SHEET: &str = "(import \"std\")\n(def part (min (move (box 4 6 6) 2 0 0) (move (box 20 4 0.189) 10 0 0.0945)))\n";

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_pressure_on_a_resolved_sheet_presses_all_of_it() {
    let sc = Scratch::new("st-press-sheet");
    let m = sc.model(
        "sheet.ink",
        &format!(
            "{SHEET}(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1))\n  (load top (pressure 0.001MPa) (region (- 0.0945 z))) (res 0.5))\n(require stiff (max-displacement s < 0.0364))\n"
        ),
    );
    let d = sc.ink(["solve", &m]).ok();
    let total = &d["loads"][0]["total"];
    assert!((n(&total[2]) + 0.088).abs() < 1e-4 && n(&total[0]).abs() < 1e-3, "{}", pretty(&d["loads"]));
    let sm = &d["surface_measures"][0];
    assert!(n(&sm["shortfall_mm2"]) == 0.0 && (n(&sm["covered_mm2"]) - 149.1).abs() < 1.5 && (n(&sm["lines_mm2"]) - 149.1).abs() < 1.5, "{}", pretty(sm));
    let a = &sc.ink(["require", &m]).any()["requirements"][0];
    assert!(a["status"] == "unknown" && a["grid_error"].is_null() && (n(&a["value"]) - 0.0728).abs() < 0.1 * 0.0728, "{}", pretty(a));
}

#[test]
fn a_film_on_a_resolved_sheet_cools_all_of_it() {
    let sc = Scratch::new("st-film-sheet");
    let m = sc.model(
        "sheet.ink",
        &format!(
            "{SHEET}(study s (shape part) (heat (k 50W/m/K))\n  (convection air (- 0.0945 z) (coefficient 25W/m2/K) (ambient 20degC))\n  (source back (power 0.01W) (region (- x 1))) (res 0.5))\n(require cool (max-temperature s < 23.5degC))\n"
        ),
    );
    let d = sc.ink(["solve", &m]).ok();
    let t = n(&d["results"]["max_temperature"]["value"]);
    assert!(t > 22.68 && t < 23.05 && n(&d["surface_measures"][0]["shortfall_mm2"]) == 0.0, "{t}: {}", pretty(&d["surface_measures"]));
    let a = &sc.ink(["require", &m]).any()["requirements"][0];
    assert!((a["status"] == "holds" || a["status"] == "unknown") && n(&a["value"]) > 22.68 && n(&a["value"]) < 23.05, "{}", pretty(a));
}

#[test]
fn excess_pressure_area_cannot_certify_a_close_displacement_limit() {
    let sc = Scratch::new("st-extra-strip");
    let f = sc.model(
        "strip-close.ink",
        r#"(import "std")
(def part (move (box 40 4 2) 20 0 0))
(param pressure-value 0.001)
(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1))
 (load strip (pressure (* 1MPa pressure-value)) (region (max (- 0.9 z) (- 0.05 y) (- y 0.25) (- 1 x)))) (res 0.5))
(require travel (max-displacement s > 0.000125))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert!(a["status"] == "fails" && (n(&a["value"]) / 0.0001088 - 1.0).abs() < 0.01, "{a}");
    let unloaded = first(&fresh(&sc, ["require", &f, "--param", "pressure-value=0"]).any());
    assert_eq!(unloaded["status"], "unknown", "{unloaded}");
    assert!(unloaded["value"].is_null(), "{unloaded}");
    assert_eq!(unloaded["unavailable"], "study s has no load", "{unloaded}");
}

#[test]
fn a_load_on_a_strip_narrower_than_the_lines_is_measured_and_unknown_only_where_a_grid_misses_it() {
    let sc = Scratch::new("st-strips");
    for (b, w) in [(0.1, 0.1), (0.1, 0.05), (0.1, 0.15), (0.05, 0.2), (0.0, 0.1)] {
        let m = sc.model(
            &format!("strip-{b}-{w}.ink"),
            &format!(
                "(import \"std\")\n(def part (move (box 40 4 2) 20 0 0))\n(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1))\n  (load strip (pressure 0.001MPa) (region (max (- 0.9 z) (- {b} y) (- y {}) (- 1 x)))) (res 0.5))\n(require stiff (max-displacement s < 1))\n",
                b + w
            ),
        );
        let sm = &sc.ink(["solve", &m]).ok()["surface_measures"][0];
        assert!((n(&sm["lines_mm2"]) - 39.0 * w).abs() <= n(&sm["uncertainty_mm2"]) && n(&sm["uncertainty_mm2"]) < 0.25 * 39.0 * w.max(0.1), "y {b}, w {w}: {}", pretty(sm));
        let a = &sc.ink(["require", &m]).any()["requirements"][0];
        assert!(
            a["status"] == "holds"
                || a["status"] == "unknown" && (has(&a["undecided"], "its integral over the surface missed") || has(&a["undecided"], "beyond the pressure region")),
            "y {b}, w {w}: {}\n{}",
            pretty(sm),
            pretty(a)
        );
    }
}

/// What a sound load or film covered agrees with the lines wherever its rim falls among the patches they
/// are compared in, and its facets' own bevels and chords are not what it pressed.
#[test]
fn a_sound_load_or_film_covers_what_the_lines_count() {
    let sc = Scratch::new("st-covered");
    let block = "(max (- (abs x) 14) (- (abs y) 14) (- (abs z) 6))";
    let (c, s) = (16.0 / 257f64.sqrt(), 1.0 / 257f64.sqrt());
    let strip = format!("(max (- 5.9 z) (- (abs (+ (* {c} x) (* {s} y))) 9) (- (abs (- (* {c} y) (* {s} x) 0.03)) 0.1))");
    let bore = "(max (- (len2 x y) 5.200001) (- (abs z) 4))";
    let ring = "(max (- 15.999999 (len2 x y)) (neg x) (neg y))";
    let quarter = "(max (extrude-z (ring-2d 10 16) -2 2) (neg x) (neg y))";
    let drilled = format!("(max {block} (- 5.2 (len2 x y)))");
    for (name, shape, region, res, exact, right_to, film) in [
        ("strip", block, &*strip, 1.0, 3.6, 0.002, true),
        ("bore", &drilled, bore, 1.3, 332.8, 0.005, false),
        ("bore-film", &drilled, bore, 1.3, 332.8, 0.005, true),
        ("ring", quarter, ring, 2.0, 128.0, 0.002, false),
    ] {
        let study = if film {
            format!("(heat (k 50W/m/K)) (source c (power 1W) (region (+ z 5))) (convection q {region} (coefficient 25W/m2/K) (ambient 25degC))")
        } else {
            format!("(elastic (E 200000MPa) (nu 0.3)) (fix root (+ z {})) (load q (pressure 1MPa) (region {region}))", if name == "ring" { 1 } else { 5 })
        };
        let m = sc.model(&format!("{name}.ink"), &format!("(import \"std\")\n(study s (shape {shape}) {study} (res {res}))\n"));
        let sm = &sc.ink(["solve", &m]).ok()["surface_measures"][0];
        let [covered, lines, short, over] = ["covered_mm2", "lines_mm2", "shortfall_mm2", "excess_mm2"].map(|k| n(&sm[k]));
        assert!(short == 0.0 && over == 0.0 && (covered / exact - 1.0).abs() < right_to && (lines / exact - 1.0).abs() < 0.001, "{name}: {exact} mm2, {}", pretty(sm));
    }
}

#[test]
fn a_line_down_a_strip_s_middle_counts_the_strip_not_the_line() {
    let sc = Scratch::new("st-strip-middle");
    let m = sc.model(
        "middle.ink",
        "(import \"std\")\n(def part (move (box 40 4 2) 20 0 0))\n(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1))\n  (load p (pressure 0.001MPa) (region (min (max (- 0.9 z) (- 38.1 x) (- x 38.15)) (max (- 0.9 z) (- 1 x) (- x 1.25))))) (res 0.5))\n",
    );
    let sm = &sc.ink(["solve", &m]).ok()["surface_measures"][0];
    assert!((n(&sm["lines_mm2"]) - 1.2).abs() < 0.3, "{}", pretty(sm));
}

#[test]
fn a_load_or_film_its_facets_miss_on_contact_strips_never_holds_a_claim() {
    let sc = Scratch::new("st-rollers");
    let strips = |phase: f64| {
        let one = |x0: f64| format!("(max (- 0.9 z) (- {x0} x) (- x {}))", x0 + 0.05);
        let all: Vec<String> = (0..9).map(|k| one(6.0 + phase + 4.0 * k as f64)).chain(["(max (- 0.9 z) (- 1 x) (- x 1.25))".to_string()]).collect();
        format!("(min {})", all.join(" "))
    };
    for phase in [0.1, 0.225] {
        let roller = sc.model(
            &format!("rollers-{phase}.ink"),
            &format!(
                "(import \"std\")\n(def part (move (box 40 4 2) 20 0 0))\n(study s (shape part) (elastic (E 200000MPa) (nu 0)) (fix root (- x 1))\n  (load p (pressure 0.001MPa) (region {})) (res 0.5))\n(require stiff (max-displacement s < 1e-5))\n(require strong (max-stress s < 0.01MPa))\n",
                strips(phase)
            ),
        );
        let hot = sc.model(
            &format!("hot-{phase}.ink"),
            &format!(
                "(import \"std\")\n(def part (move (box 40 4 2) 20 0 0))\n(study s (shape part) (heat (k 50W/m/K))\n  (temperature cold (- x 1) 20degC)\n  (convection hot {} (coefficient 5000W/m2/K) (ambient 100degC)) (res 0.5))\n(require cool (max-temperature s < 30degC))\n",
                strips(phase)
            ),
        );
        for m in [roller, hot] {
            for a in sc.ink(["require", &m]).any()["requirements"].as_array().unwrap() {
                assert!(a["status"] == "fails" || a["status"] == "unknown", "{m}: {}", pretty(a));
            }
        }
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_fin_its_cells_cannot_see_decides_no_claim_either_way() {
    let sc = Scratch::new("st-unseen-fin");
    let fin = sc.model(
        "fin.ink",
        "(import \"std\")\n(def part (min (move (box 4 6 6) 2 0 0) (move (box 20 4 0.05) 10 0 0.13)))\n\
         (study s (shape part) (elastic (E 200000MPa) (nu 0))\n (fix root (- x 1)) (load tip (force 0 0 -1e-5N) (region (- 19 x))) (res 1))\n\
         (require moves (max-displacement s > 0.0013))\n(require stiff (max-displacement s < 0.0013))\n",
    );
    let d = sc.ink(["require", &fin]).any();
    for a in d["requirements"].as_array().unwrap() {
        assert!(a["status"] == "unknown" && has(&a["undecided"], "cannot see the part") && has(&a["hint"], "refine"), "{}", pretty(a));
    }
}

#[test]
fn a_pressure_on_a_strip_narrower_than_a_facet_takes_its_area() {
    let sc = Scratch::new("strip-load");
    for (b, w) in [(0.1, 0.1), (0.0, 0.1), (0.05, 0.03), (0.37, 0.21), (1.0, 2.0)] {
        let f = sc.model(
            &format!("strip-{b}-{w}.ink"),
            &format!(
                "(import \"std\")\n(study s (shape (move (box 40 4 2) 20 2 1)) (elastic (E 2000MPa) (nu 0.3)) (fix wall (- x 0.5))\n\
                 (load p (pressure 0.001MPa) (region (max (- {b} y) (- y {}) (- 1.9 z) (- 1 x)))) (res 0.5))",
                b + w
            ),
        );
        let d = ink(["solve", &f]);
        let got = -n(&d["loads"][0]["total"][2]);
        let meant = 39.0 * w * 0.001;
        assert!((got / meant - 1.0).abs() < 0.005, "b {b} w {w}: {got} against {meant}");
    }
}

// NAFEMS T4 exact: 18.2538 degC at (600, 200, 0).
#[test]
fn a_region_a_micron_under_a_face_holds_the_face() {
    let sc = Scratch::new("region-sliver");
    let t4 =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../benchmarks/standard/nafems-t4.ink")).unwrap() + "\n(def T (study-field s temperature))\n";
    let d = sc.ink(["eval", &sc.model("t4.ink", &t4), "--target", "T", "--points", "[[600,200,0]]"]).ok();
    let t = n(&d["targets"][0]["results"]["rows"][0][1]);
    assert!((t / 18.253756537134212 - 1.0).abs() < 1e-3, "{t}");
    let tube = |region: &str| {
        let f = sc.model(
            &format!("tube-{}.ink", region.len()),
            &format!(
                "(import \"std\")\n(def tube (subtract (cylinder-z 10 16) (cylinder-z 6 20)))\n(study s (shape tube) (elastic (E 200000MPa) (nu 0))\n  (fix root (+ z 7)) (load end (pressure -1MPa) (region {region})) (res 1))"
            ),
        );
        n(&ink(["solve", &f])["loads"][0]["total"][2])
    };
    let (face, slab) = (tube("(face tube (normal 0 0 1))"), tube("(- 7.999999 z)"));
    assert!((slab / face - 1.0).abs() < 1e-4 && (face / (64.0 * std::f64::consts::PI) - 1.0).abs() < 0.002, "{slab} and {face}");
}

#[test]
fn solve_explains_why_an_unloaded_bar_has_no_safety_factor() {
    let sc = Scratch::new("st-unloaded");
    let f = sc.model(
        "bar.ink",
        r#"(import "std")
(study press (shape (box 12 4 4)) (elastic (material aluminum-6061))
  (fix wall (+ x 5)) (res 1))"#,
    );
    let sol = fresh(&sc, ["solve", &f]).ok();
    assert_eq!(sol["results"]["min_safety_factor"]["unavailable"], "study press has no load");
}
