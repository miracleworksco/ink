use super::*;

#[test]
fn a_solve_is_an_estimate_and_says_which_stress_peak_leaves_out_the_supports() {
    let d = ink(["solve", &fixture("shelf-study.ink"), "--res", "6"]);
    let (away, near) = (&d["results"]["max_von_mises_mpa"], &d["results"]["max_von_mises_near_supports_mpa"]);
    assert!(
        d.get("accuracy") == Some(&Value::Null)
            && has(&d["estimate"], "not a bound")
            && has(&away["excludes"], "12 mm of fix 'wall'")
            && n(&near["within_mm"]) == 12.0
            && has(&near["note"], "bounds nothing")
            && n(&near["value"]) > 0.0,
        "{}",
        pretty(&d["results"])
    );
}

#[test]
fn a_solve_that_glued_a_gap_shut_decides_no_claim_either_way() {
    let sc = Scratch::new("st-glued-both");
    let m = sc.model(
        "cut.ink",
        "(import \"std\")\n(def part (subtract (move (box 20 8 8) 10 0 0) (move (box 0.000001 40 40) 5.01 0 0)))\n(study s (shape part) (elastic (material steel))\n \
         (fix root (- x 1))\n (load tip (force 0 0 -1N) (region (- 19 x))) (res 1))\n(require stiff (max-displacement s > 0.1))\n(require strong (min-safety-factor s < 2))\n",
    );
    let d = sc.ink(["require", &m]).any();
    for a in d["requirements"].as_array().unwrap() {
        assert!(a["status"] == "unknown" && has(&a["undecided"], "glue shut") && a["hint"].as_str().is_some_and(|h| !h.is_empty()), "{}", pretty(a));
    }
}

/// A slit under the claim's finest cells names its width and the res that settles it (`ink_fem::settling_res`:
/// two of its cells' eighths across it), whether those cells glue it or part it thinner than they read.
#[test]
fn a_claim_on_a_gap_too_thin_for_its_cells_says_its_width_and_the_res_that_settles_it() {
    let sc = Scratch::new("st-glued-res");
    for (width, res) in [(0.05, 0.198), (0.02, 0.078)] {
        let m = sc.model(
            "slit.ink",
            &format!(
                "(import \"std\")\n(def part (subtract (move (box 20 8 8) 10 0 0) (move (box {width} 40 4) 10 0 2)))\n(study s (shape part) (elastic (material steel))\n \
                 (fix root (- x 1))\n (load tip (force 0 0 -1N) (region (- 19 x))) (res 1))\n(require stiff (max-displacement s > 0.1))\n"
            ),
        );
        let d = sc.ink(["require", &m]).any();
        let a = &d["requirements"][0];
        let (gap, to) = (format!("a gap about {width} mm wide"), format!("refine to (res {res}) or finer"));
        assert!(a["status"] == "unknown" && has(&a["undecided"], &gap) && has(&a["undecided"], &to), "{}", pretty(a));
    }
}

#[test]
fn a_probe_says_it_is_one_read_and_a_cut_cells_scatters() {
    let d = ink(["solve", &fixture("stress-reads/vessel.ink"), "--points", "[[34.7,34.7,20],[35.6,35.6,20]]"]);
    let probes = records(&d["probes"]);
    assert!(probes.iter().any(|p| n(&p["cell_material_fraction"]) < 1.0), "{}", pretty(&d["probes"]));
    for p in probes {
        let e = p["estimate"].as_str().unwrap_or("");
        assert!(e.contains("not a bound") && (n(&p["cell_material_fraction"]) >= 1.0 || e.contains("scatters")), "{p}");
    }
}

#[test]
fn a_bar_in_tension_reads_its_stress_beside_a_symmetry_plane() {
    let sc = Scratch::new("st-sym-bar");
    let bar = sc.model(
        "bar.ink",
        "(import \"std\")\n(param r 1)\n(study sym (shape (move (box 20 4 4) 10 2 2)) (elastic (E 200000MPa) (nu 0.3))\n  (fix plane (- x 0.01) (dofs x))\n  (fix line (max (- 19.99 x) (- y 0.01)) (dofs y z)) (fix point (max (- 19.99 x) (- z 0.01) (- 3.99 y)) (dofs z))\n  (load end (force 160N 0 0) (region (- 19 x))) (res r))\n",
    );
    for h in [1.0, 0.5] {
        let d = sc.ink(["solve", &bar, "--param", &format!("r={h}"), "--points", "[[0,2,2],[0,0.5,3.5]]"]).ok();
        let expect = 10.0;
        for p in records(&d["probes"]) {
            let s = n(&p["stress_mpa"]["xx"]);
            assert!((s - expect).abs() < 0.005 * expect, "at {h} mm cells, {}: {s} MPa against {expect}", p["point"]);
        }
    }
}

#[test]
fn a_stress_peak_at_the_edge_of_a_support_margin_says_whose_and_how_far() {
    let sc = Scratch::new("st-beside-fix");
    let m = sc.model(
        "beam.ink",
        "(import \"std\")\n(body beam (shape (move (box 42 10 4) 19 0 0)))\n\
        (study bend (shape (shape-of beam)) (elastic (material aluminum-6061)) (fix clamp x) (load tip (force 0 0 -50N) (region (- 39 x))) (res 1))\n\
        (require strong (max-stress bend < 1000MPa))\n(require safe (min-safety-factor bend > 1))\n(require stiff (max-displacement bend < 5))\n",
    );
    let d = sc.ink(["solve", &m, "--study", "bend"]).ok();
    let peak = &d["results"]["max_von_mises_mpa"];
    let a = sc.ink(["require", &m]).ok();
    let warned = |name: &str| {
        a["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == name)
            .is_some_and(|x| x["warnings"].as_array().is_some_and(|w| w.iter().any(|w| has(w, "at the edge of the excluded zone around fix 'clamp'"))))
    };
    let strong = a["requirements"].as_array().unwrap().iter().find(|x| x["name"] == "strong").unwrap();
    let margin = strong["excludes"].as_array().and_then(|e| e.iter().find(|e| e["key"] == "support-margin")).unwrap_or_else(|| panic!("{}", pretty(strong)));
    assert!(margin.get("value").is_none() && n(&margin["value_if_counted"]) >= n(&strong["value"]), "{}", pretty(strong));
    assert!(
        peak["nearest_excluded"]["fix"] == "clamp"
            && n(&peak["nearest_excluded"]["distance_mm"]) <= 3f64.sqrt()
            && has(&peak["note"], "at the edge of the excluded zone around fix 'clamp'")
            && warned("strong")
            && warned("safe")
            && !warned("stiff"),
        "{}\n{}",
        pretty(peak),
        pretty(&a)
    );
}

const STRESS_REFERENCES: [(&str, &[(&str, bool)]); 7] = [
    // CalculiX 327.12 MPa.
    ("hole-split-r1.ink", &[("lt-310", false), ("lt-320", false), ("lt-335", true), ("lt-345", true), ("lt-360", true), ("gt-310", true), ("gt-335", false)]),
    ("hole-split-r2.ink", &[("lt-310", false), ("lt-320", false), ("lt-335", true), ("lt-345", true), ("lt-360", true), ("gt-310", true), ("gt-335", false)]),
    // CalculiX 23.8-24.7 MPa.
    ("pocket.ink", &[("lt-22", false), ("lt-28", true), ("lt-33", true), ("gt-22", true), ("sf-gt-9", true), ("sf-gt-11", false), ("some", true), ("nonzero-safety", true)]),
    // CalculiX 2.956 MPa.
    (
        "bore-skewed.ink",
        &[("lt-2-8", false), ("lt-3-0", true), ("lt-3-05", true), ("lt-3-1", true), ("lt-3-2", true), ("lt-3-4", true), ("gt-2-8", true), ("gt-3-1", false), ("sf-gt-80", true)],
    ),
    // Lame 51.05 MPa.
    ("vessel.ink", &[("vessel-peak-over-52", false), ("vessel-over-51-1", false), ("vessel-under-51-1", true)]),
    // CalculiX 2.27 MPa.
    ("flexure.ink", &[("root-stress-under-2-24", false)]),
    // Analytical 44.19 degC at 1000 s.
    ("transient-heat.ink", &[("true-lower", true)]),
];

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_peak_claim_near_its_reference_never_answers_against_it() {
    for (file, truths) in STRESS_REFERENCES {
        let d = ink(["require", &fixture(&format!("stress-reads/{file}"))]);
        let a = by(&d["requirements"], "name");
        assert_eq!(a.len(), truths.len(), "{file}: {}", pretty(&d["requirements"]));
        for (name, true_) in truths {
            let wrong = if *true_ { "fails" } else { "holds" };
            assert!(a[*name]["status"] != wrong, "{file} {name}: {}", pretty(&a[*name]));
        }
    }
}

#[test]
fn a_sharp_inside_corner_on_or_off_the_cells_planes_leaves_stress_claims_unknown() {
    for f in ["sharp-L.ink", "sharp-rotated.ink"] {
        let d = ink(["require", &fixture(&format!("stress-reads/{f}"))]);
        for a in d["requirements"].as_array().unwrap() {
            assert!(a["status"] == "unknown" && has(&a["undecided"], "sharp inside corner"), "{f}: {}", pretty(a));
        }
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_sharp_inside_corner_is_what_leaves_its_claims_unknown_however_far_its_clamp() {
    let sc = Scratch::new("st-crease-far");
    for (size, turn, dx, dy, res) in [(40, 0, 0.0, 0.0, 1.0), (40, 17, 0.37, 0.61, 1.0), (40, 30, 0.25, 0.5, 0.5), (20, 17, 0.25, 0.5, 0.5)] {
        let (a, reach) = (size / 2, size / 2 - 1);
        let m = sc.model(
            &format!("L{size}-{turn}-{dx}-{res}.ink"),
            &format!(
                "(import \"std\")\n(def raw (subtract (box {size} {size} 4) (move (box {size} {size} 8) {a} {a} 0)))\n\
                 (def part (move (rotate-z raw {turn}) {dx} {dy} 0))\n(fn reg (f) (move (rotate-z f {turn}) {dx} {dy} 0))\n\
                 (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))\n (fix wall (reg (+ x {reach})))\n \
                 (load end (force 0 1N 0) (region (reg (- {reach} x)))) (res {res}))\n\
                 (require lt1 (max-stress s < 1MPa))\n(require lt1e4 (max-stress s < 10000MPa))\n(require gt1e-3 (max-stress s > 0.001MPa))\n\
                 (require sf-gt1 (min-safety-factor s > 1))\n(require sf-gt1e-3 (min-safety-factor s > 0.001))\n(require sf-lt1e6 (min-safety-factor s < 1000000))\n"
            ),
        );
        let d = sc.ink(["require", &m]).any();
        for a in d["requirements"].as_array().unwrap() {
            if ["gt1e-3", "sf-lt1e6"].contains(&a["name"].as_str().unwrap()) {
                let grids = a["status"] == "unknown" && has(&a["undecided"], "grid") && !has(&a["undecided"], "sharp inside corner");
                assert!(a["status"] == "holds" || grids, "{m}: {}", pretty(a));
            } else {
                assert!(a["status"] == "unknown" && has(&a["undecided"], "sharp inside corner"), "{m}: {}", pretty(a));
            }
        }
    }
}

#[test]
fn a_sharp_inside_corner_away_from_the_read_peak_holds_no_stress_bound() {
    let d = ink(["require", &fixture("stress-reads/shaft.ink")]);
    let a = by(&d["requirements"], "name");
    assert!(
        a["shoulder-peak-band"]["status"] == "unknown"
            && has(&a["shoulder-peak-band"]["undecided"], "of a sharp inside corner")
            && has(&a["shoulder-peak-band"]["undecided"], "that load passes"),
        "{}",
        pretty(&d["requirements"])
    );
    assert!(a["shoulder-peak-over-155"]["status"] != "fails", "{}", pretty(&d["requirements"]));
    let sc = Scratch::new("st-shaft-corners");
    let own = std::fs::read_to_string(fixture("stress-reads/shaft.ink")).unwrap().replace("(max-stress drive < 1e6MPa)", "(max-stress drive < 1e6MPa (excluding sharp-corners))");
    let d = sc.ink(["require", &sc.model("shaft.ink", &own)]).any();
    let x = &by(&d["requirements"], "name")["shoulder-peak-band"];
    assert!(x["status"] == "holds" && pretty(x).contains("on purpose (excluding sharp-corners)"), "{}", pretty(x));
    assert!(
        pretty(x).contains("wherever load passes it the elastic stress there is unbounded") && pretty(x).contains("Counted, it is unbounded, and the verdict is fails"),
        "{}",
        pretty(x)
    );
    assert!(!pretty(x).contains("Including its value"), "{}", pretty(x));
}

#[test]
fn what_a_survey_of_sharp_corners_found_is_kept_with_its_solve_and_read_back() {
    if no_cache() {
        return;
    }
    let sc = Scratch::new("st-corners-kept");
    let cache = sc.path("cache");
    let corners = std::path::Path::new(&cache).join("ink/corners");
    let require = |m: &str| sc.ink(["require", m]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").any()["requirements"].clone();
    let answers = |r: &Value| {
        let mut r = r.clone();
        for a in r.as_array_mut().unwrap() {
            let a = a.as_object_mut().unwrap();
            a.remove("ms");
            a.remove("cached");
        }
        r
    };
    let served = |r: &Value| r.as_array().unwrap().iter().all(|a| a["cached"] == true);
    let entries = || std::fs::read_dir(&corners).map_or(Vec::new(), |d| d.map(|e| e.unwrap().path()).collect::<Vec<_>>());
    let l = std::fs::read_to_string(fixture("stress-reads/sharp-L.ink")).unwrap();
    let m = sc.model("sharp-L.ink", &l);
    let surveyed = require(&m);
    let kept = entries();
    assert!(!kept.is_empty() && !served(&surveyed), "nothing kept: {}", pretty(&surveyed));
    let again = require(&m);
    assert!(answers(&again) == answers(&surveyed) && served(&again), "{}", pretty(&again));
    kept.iter().for_each(|p| std::fs::write(p, b"no survey").unwrap());
    let corrupt = require(&m);
    assert!(answers(&corrupt) == answers(&surveyed) && !served(&corrupt), "{}", pretty(&corrupt));
    assert!(served(&require(&m)), "not kept again");
    let before = kept.len();
    let thinner = l.replacen("(box 20 20 4)", "(box 20 20 3)", 1);
    assert_ne!(thinner, l, "the L's plate is not where the test looks");
    require(&sc.model("sharp-L.ink", &thinner));
    assert!(entries().len() > before, "the changed L's survey is not its own");
    let empty = sc.path("empty");
    sc.ink(["require", &m]).env("XDG_CACHE_HOME", &empty).env("INK_NO_CACHE", "1").any();
    assert!(!std::path::Path::new(&empty).exists(), "INK_NO_CACHE wrote {empty}");
}

#[test]
fn a_solve_reads_the_same_whatever_surveyed_its_corners_before_it() {
    if no_cache() {
        return;
    }
    let sc = Scratch::new("st-corners-order");
    let m = sc.model(
        "bosses.ink",
        r#"(import "std")
(def part (min (move (box 40 4 4) 20 0 0) (move (box 6 4 8) 3 0 2) (move (box 4 4 6) 32 0 1)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield (* 1MPa (select (- x 28) 250 1))))
 (fix wall (- x 1))
 (load end (force 0 0 -10N) (region (- 39 x))) (res 1))
(require safe (min-safety-factor s > 1))
"#,
    );
    let ink = |cmd: &str, cache: &str| sc.ink([cmd, &m]).env("XDG_CACHE_HOME", cache).env_remove("INK_NO_CACHE").any();
    let results = |v: Value| {
        let mut r = v["results"].clone();
        r["buckling"].as_object_mut().unwrap().remove("solve_ms");
        r
    };
    let alone = results(ink("solve", &sc.path("alone")));
    let after = sc.path("after");
    ink("require", &after);
    let read = results(ink("solve", &after));
    assert!(alone["von_mises_percentiles_mpa"]["p50"].is_number() && alone["max_von_mises_near_corners_mpa"]["value"].is_number(), "{}", pretty(&alone));
    assert_eq!(read, alone, "after the claim:\n{}\nalone:\n{}", pretty(&read), pretty(&alone));
}

#[test]
fn a_near_miss_round_ladder_agrees_cold_warm_and_with_no_cache() {
    let sc = Scratch::new("st-corners-round-share");
    let m = sc.model(
        "round-joint.ink",
        r#"(import "std")
(def part (smooth-union (tube (vec (vec 0 0 0) (vec 20 0 0)) 3.5) (tube (vec (vec 8 0 0) (vec 8 0 18)) 3.5) 1.5))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
 (fix top (- 15 z))
 (load tip (force 0 0 -50N) (region (- 17 x))) (res 1))
(require strong (min-safety-factor s > 1))
"#,
    );
    let strip = |r: &Value| {
        let mut r = r["requirements"].clone();
        for a in r.as_array_mut().unwrap() {
            let a = a.as_object_mut().unwrap();
            a.remove("ms");
            a.remove("cached");
        }
        r
    };
    let no_cache_dir = sc.path("nocache");
    let nc = sc.ink(["require", &m]).env("XDG_CACHE_HOME", &no_cache_dir).env("INK_NO_CACHE", "1").any();
    assert!(!std::path::Path::new(&no_cache_dir).exists(), "INK_NO_CACHE wrote {no_cache_dir}");
    if no_cache() {
        return;
    }
    let cache = sc.path("cache");
    let cold = sc.ink(["require", &m]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").any();
    let warm = sc.ink(["require", &m]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").any();
    assert_eq!(strip(&cold), strip(&nc), "cold vs INK_NO_CACHE:\n{}\nvs\n{}", pretty(&cold), pretty(&nc));
    assert_eq!(strip(&warm), strip(&nc), "warm vs INK_NO_CACHE:\n{}\nvs\n{}", pretty(&warm), pretty(&nc));
    assert!(warm["requirements"].as_array().unwrap().iter().all(|a| a["cached"] == true), "warm not cached: {}", pretty(&warm));
}

#[test]
fn a_face_beside_a_thin_gap_holds_no_safety_factor_its_plates_do_not_have() {
    let d = ink(["require", &fixture("stress-reads/gap-face.ink")]);
    let a = by(&d["requirements"], "name");
    assert!(a["gap-sf-under-30-6"]["status"] != "holds" && a["gap-sf-over-30-6"]["status"] != "fails", "{}", pretty(&d["requirements"]));
}

#[test]
fn a_band_turned_off_the_planes_holds_no_stress_its_bar_does_not_have() {
    let d = ink(["require", &fixture("stress-reads/band-turned.ink")]);
    let a = by(&d["requirements"], "name");
    for x in a.values() {
        assert!(x["status"] == "unknown" && has(&x["undecided"], "not flat along the cells") && has(&x["hint"], "turn the part"), "{}", pretty(x));
    }
    let d = ink(["solve", &fixture("stress-reads/band-turned.ink")]);
    assert!(any_has(&d["warnings"], "not flat along the cells"), "{}", pretty(&d["warnings"]));
}

#[test]
fn a_solve_tells_a_face_off_its_planes_where_stiffness_changes_and_not_where_yield_alone_does() {
    let s = Scratch::new("face-off-plane");
    // A coat between the two stiffnesses, 0.002 mm thick, keeps the cell from being taken as the two in layers.
    for (name, e, told) in [("coated", "(select (- x 2.03) 2000 (select (- x 2.032) 20000 200000))", true), ("yield", "2000", false)] {
        let src = format!(
            "(import \"std\")\n(def part (move (box 4 2 2) 2 0 0))\n(study s (shape part) (elastic (E (* 1MPa {e})) (nu 0) (yield (* 1MPa (select (- x 2.03) 100 250))))
 (fix a (- x 0.001) (move 0 0 0)) (fix b (- 3.999 x) (move 0.002 0 0)) (res 0.2))"
        );
        let d = s.ink(["solve", &s.model(&format!("{name}.ink"), &src)]).ok();
        assert_eq!(any_has(&d["warnings"], "off a plane of cells"), told, "{name}: {}", pretty(&d["warnings"]));
    }
}

#[test]
fn a_safety_factor_beside_a_band_reads_the_bars() {
    let d = ink(["require", &fixture("stress-reads/band-beside.ink")]);
    let a = by(&d["requirements"], "name");
    assert!(a["band-sf-under-95-9"]["status"] != "holds" && a["band-sf-over-100"]["status"] != "fails", "{}", pretty(&d["requirements"]));
    assert!((n(&a["band-sf-over-100"]["value"]) / 102.0 - 1.0).abs() < 0.02, "{}", pretty(&d["requirements"]));
}

#[test]
fn a_claim_on_a_studys_stress_field_is_not_settled() {
    let s = Scratch::new("study-field-strength");
    let f = s.model(
        "field.ink",
        "(import \"std\")\n(def bar (move (box 20 4 4) 10 0 0))\n\
         (study s (shape bar) (elastic (E 2000MPa) (nu 0.3)) (fix wall (- x 0.5)) (load tip (force 0 0 -10N) (region (- 19.5 x))) (res 1))\n\
         (def stress (study-field s von-mises))\n(require under (subset bar (- stress 1000)))",
    );
    let a = s.ink(["require", &f]).any()["requirements"][0].clone();
    assert!(a["status"] == "unknown" && a.to_string().contains("each cell's stress at its centre") && a.to_string().contains("max-stress"), "{}", pretty(&a));
}

#[test]
fn a_wall_thinner_than_half_a_cell_has_its_stress_read() {
    let s = Scratch::new("study-thin-wall");
    let wall = "(import \"std\")\n(def part (min (move (box 20 20 10) 0 0 5) (move (box 20 0.8 10) 0 0.3 15)))\n\
                (study s (shape part) (elastic (E 2000MPa) (nu 0.3)) (fix base (- z 0.5)) (load push (force 0 2N 0) (region (- 19 z))) (res RES) (support-margin 4))\n\
                (require strong (max-stress s < 1000MPa (excluding sharp-corners)))";
    let peak = |res: &str| n(&s.ink(["require", &s.model(&format!("wall-{res}.ink"), &wall.replace("RES", res))]).any()["requirements"][0]["value"]);
    let (coarse, fine) = (peak("2"), peak("0.25"));
    let beam = 2.0 * 5.5 / (20.0 * 0.8 * 0.8 / 6.0);
    assert!((coarse - fine).abs() < 0.1 * fine && (fine - beam).abs() < 0.05 * beam, "{coarse} on 2 mm cells against {fine} on 0.25 mm (beam {beam})");
}

#[test]
fn a_bore_written_as_the_cube_of_a_distance_is_the_same_part() {
    let sc = Scratch::new("bore-cube");
    let plate = |bore: &str| {
        let f = sc.model(
            &format!("p{}.ink", bore.len()),
            &format!(
                "(import \"std\")\n(def part (max (box 30 20 4) {bore}))\n(study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))\n \
                 (fix wall (+ x 14.5)) (load pull (force 160N 0 0) (region (- 14.5 x))) (res 0.5))"
            ),
        );
        let d = ink(["solve", &f]);
        (n(&d["grid"]["cells_refined"]), n(&d["results"]["max_von_mises_mpa"]["value"]))
    };
    let (cube, distance) = (plate("(pow (- 1.5 (sqrt (+ (square x) (square y)))) 3)"), plate("(- 1.5 (sqrt (+ (square x) (square y))))"));
    assert!(cube.0 == distance.0 && (cube.1 / distance.1 - 1.0).abs() < 1e-3, "cube {cube:?}, distance {distance:?}");
    let skewed = ink(["solve", &fixture("stress-reads/bore-skewed.ink")]);
    assert!(skewed["grid"]["glued"].is_null() && !skewed.to_string().contains("glue shut"), "{}", pretty(&skewed["warnings"]));
}

#[test]
fn the_stress_picture_follows_the_bar_to_the_moment_solved() {
    let sc = Scratch::new("moving-stress");
    let bar = sc.model(
        "bar.ink",
        r#"(import "std")
(gravity 0 0 0)
(t-span 0 1s)
(def s (* 100 (/ t 1s) (/ t 1s) (/ t 1s)))
(body bar (shape (box 20 10 10)) (attr density 2.7g/cm3))
(assembly root (instance a bar (at) (slide x s)))
(study hold (shape (shape-of root/a)) (elastic (material aluminum-6061))
  (fix wall (- x (+ s -9)))
  (load push (force (nth (reaction root/a) 0) 0N 0N) (region (- (+ s 9) x)))
  (res 1))"#,
    );
    let (worst, end) = (sc.path("worst.png"), sc.path("end.png"));
    let d = sc.ink(["solve", &bar, "--render", &worst, "--size", "128"]).ok();
    assert_eq!(d["solved_at_t_s"], 1.0);
    assert_eq!(d["bodies"]["solved"], json!(["root/a"]));
    let setup = sc.ink(["solve", &bar, "--setup"]).ok();
    assert_eq!(setup["bodies"], d["bodies"]);
    let e = sc.ink(["solve", &bar, "--t", "1", "--render", &end, "--size", "128"]).ok();
    assert_eq!(d["render"]["range"], e["render"]["range"]);
    assert!(std::fs::read(worst).unwrap() == std::fs::read(end).unwrap(), "same stress field drawn at different positions");
}
