use super::*;

#[test]
fn local_refinement_validates_its_size_and_keys_its_region() {
    let sc = Scratch::new("local-refinement");
    let model = |clause: &str| {
        sc.model(
            "local.ink",
            &format!(
                "(import \"std\") (param at 0.3) (def bar (box 8 4 4))
(study hot (shape bar) (heat (k 1W/m/K))
  (temperature cold (face bar (normal -1 0 0)) 20degC) (res 1) {clause})"
            ),
        )
    };
    let cache = sc.path("cache");
    let run = |m: &str, at: &str| sc.ink(["solve", m, "--setup", "--param", at]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").ok();
    let base = run(&model(""), "at=0.3");
    assert_eq!(base["grid"]["cells_refined"], 0);
    let local = model("(refine (- (abs (- x at)) 0.02) 0.4mm)");
    let cold = run(&local, "at=0.3");
    assert_eq!(n(&cold["grid"]["refined_res"]), 0.25);
    assert_eq!(cold["solver"]["cached"], false);
    assert_eq!(run(&local, "at=0.3")["solver"]["cached"], true);
    assert_eq!(run(&local, "at=1.3")["solver"]["cached"], false);
    let moved = run(&model("(refine (- (abs (- y at)) 0.02) 0.4mm)"), "at=0.3");
    assert_eq!(moved["solver"]["cached"], false);
    assert_ne!(moved["grid"]["cells_refined"], cold["grid"]["cells_refined"]);
    let smaller = run(&model("(refine (- (abs (- x at)) 0.02) 0.2mm)"), "at=0.3");
    assert_eq!(smaller["solver"]["cached"], false);
    assert_eq!(n(&smaller["grid"]["refined_res"]), 0.125);
    for size in ["0", "-0.1"] {
        let bad = model(&format!("(refine x {size})"));
        message_has(&sc.ink(["check", &bad]).err()["error"]["message"], &["cell size above 0 and finite"]);
    }
}

#[test]
fn a_study_past_the_time_limit_is_stopped() {
    let sc = Scratch::new("study-timeout");
    for name in ["two-materials-heat", "layout"] {
        let model = format!("{ROOT}/examples/{name}.ink");
        let d = fresh(&sc, ["require", &model, "--timeout", "0.000001"]).ok();
        assert!(d["stopped"] == json!(true) && !d.to_string().contains("not proven bounded"), "{name}: {}", pretty(&d));
    }
}

#[test]
fn a_deadline_during_sheet_meshing_stops_the_claim() {
    let sc = Scratch::new("sheet-timeout");
    // Eight cells through the sheet leave no strictly interior 8³ blocks
    // to trip the memory check first. The long bend keeps sampling busy.
    let model = sc.model(
        "sheet.ink",
        r#"(import "std")
(def S (sheet (polygon (vec (vec 0 0) (vec 60 0) (vec 60 120) (vec 0 120))) (vec) 1.6 0.4
              (vec (sheet-bend (vec 30 120) (vec 30 0) 90 0.9906))))
(study pull (shape (sheet-folded S)) (elastic (material aluminum-5052))
  (fix base (- x 5)) (load tip (force 0 0 5N) (region (- 20 z))) (res 0.2))
(require stiff (max-displacement pull < 5))"#,
    );
    let d = fresh(&sc, ["require", &model, "--timeout", "0.3"]).env("RAYON_NUM_THREADS", "1").ok();
    assert_eq!(d["execution_status"], "stopped", "{}", pretty(&d));
    assert_eq!(first(&d)["verdict"], "stopped");
    assert_eq!(first(&d)["status"], "unknown");
    message_has(&first(&d)["unavailable"], &["solve of study 'pull'", "time limit"]);
    assert!(n(&d["ms"]) < 1500.0, "{}", pretty(&d));
}

#[test]
fn a_dense_grid_inside_the_grid_size_limit_is_refused_before_expansion() {
    let sc = Scratch::new("study-refinement-budget");
    // 600³ cells fit the bounding-grid limit. Their elastic solve would need over a TB.
    let model = sc.model(
        "dense.ink",
        r#"(import "std")
(study pull (shape (box 60 60 60)) (elastic (material aluminum-5052))
  (fix base (+ x 25)) (load tip (force 0 0 5N) (region (- 25 x))) (res 0.1))
(require stiff (max-displacement pull < 5))"#,
    );
    let d = fresh(&sc, ["require", &model, "--timeout", "10"]).ok();
    let claim = first(&d);
    assert_eq!(claim["verdict"], "not settled", "{}", pretty(&d));
    assert_eq!(claim["status"], "unknown");
    message_has(&claim["unavailable"], &["refinement memory budget exceeded", "0.1 mm", "DOFs"]);
    assert!(!claim["cached"].as_bool().unwrap());
}

#[test]
fn a_solve_states_its_material_and_assumes_no_poissons_ratio() {
    let sc = Scratch::new("material-line");
    let study = "(import \"std\")\n(study s (shape (box 10 10 10)) (elastic (E 70000MPa) NU (yield 200MPa)) (fix f (+ x 4)) (load l (force 0 0 -100N) (region (- x 4))) (res 1))";
    let m = ink(["solve", &sc.model("m.ink", &study.replace("NU", "(nu 0.33)")), "--study", "s"])["material"].clone();
    assert!(n(&m["E_mpa"]) == 70000.0 && n(&m["nu"]) == 0.33 && n(&m["yield_mpa"]) == 200.0 && m.get("nu_assumed").is_none(), "{}", pretty(&m));
    message_has(&sc.ink(["solve", &sc.model("none.ink", &study.replace("NU ", "")), "--study", "s"]).err()["error"]["message"], &["elastic needs (nu ratio)"]);
    let named = ink(["solve", &sc.model("named.ink", &study.replace("(E 70000MPa) NU (yield 200MPa)", "(material aluminum-6061)")), "--study", "s"])["material"].clone();
    assert!(n(&named["nu"]) > 0.3 && n(&named["nu"]) < 0.36, "{}", pretty(&named));
}

#[test]
fn a_file_s_claims_on_its_studies_each_answer_as_they_do_alone() {
    let sc = Scratch::new("st-shared-reads");
    let head = "(import \"std\")\n(def part (min (move (box 24 8 8) 12 0 0) (move (box 8 8 24) 4 0 8)))\n\
        (study a (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa)) (fix root (- 19 z)) (load tip (force 0 0 -50N) (region (- 23 x))) (res 2))\n\
        (study named (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa)) (fix clamp (- 19 z)) (load push (force 0 0 -50N) (region (- 23 x))) (res 2))\n\
        (study weak (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 100MPa)) (fix root (- 19 z)) (load tip (force 0 0 -50N) (region (- 23 x))) (res 2))\n";
    let claims = [
        "(max-stress a < 40MPa)",
        "(max-stress a < 40MPa (excluding support-margin))",
        "(max-stress a < 40MPa (excluding sharp-corners))",
        "(max-stress a < 40MPa (excluding support-margin sharp-corners))",
        "(max-stress a > 40MPa (excluding support-margin sharp-corners))",
        "(max-stress a < 5MPa (excluding support-margin sharp-corners))",
        "(max-stress named < 40MPa (excluding sharp-corners))",
        "(max-stress weak < 40MPa (excluding support-margin))",
        "(min-safety-factor a > 2)",
        "(min-safety-factor a > 2 (excluding support-margin sharp-corners))",
        "(min-safety-factor a < 2 (excluding support-margin sharp-corners buckling))",
        "(min-safety-factor named > 2 (excluding support-margin sharp-corners))",
        "(min-safety-factor weak > 2 (excluding support-margin sharp-corners))",
        "(min-safety-factor weak > 2 (excluding sharp-corners))",
        "(max-displacement a < 1)",
        "(max-displacement named > 1)",
        "(compliance a < 100N*mm)",
        "(compliance weak > 100N*mm)",
        "(min-buckling-factor a > 2)",
    ];
    let asked = |name: &str, claims: &[&str]| {
        let text: String = claims.iter().enumerate().map(|(i, c)| format!("(require c{i} {c})\n")).collect();
        fresh(&sc, ["require", &sc.model(name, &format!("{head}{text}"))]).any()
    };
    let answer = |d: &Value, i: usize| {
        let mut a = d["requirements"][i].clone();
        for k in ["ms", "name", "from"] {
            a.as_object_mut().unwrap_or_else(|| panic!("{}", pretty(d))).remove(k);
        }
        a
    };
    let together = asked("together.ink", &claims);
    let mut answers = Vec::new();
    for (i, claim) in claims.iter().enumerate() {
        let (shared, alone) = (answer(&together, i), answer(&asked(&format!("alone-{i}.ink"), &[claim]), 0));
        assert!(same(&shared, &alone), "{claim}\nwith the file's others: {}\nalone: {}", pretty(&shared), pretty(&alone));
        answers.push(alone);
    }
    let value = |i: usize| n(&answers[i]["value"]);
    assert!((value(11) / value(12) - 2.5).abs() < 1e-9 && value(9) == value(11), "{} {} {}", value(9), value(11), value(12));
    assert!(any_has(&json!([answers[6]["excludes"][0]["what"]]), "'clamp'") && any_has(&json!([answers[2]["excludes"][0]["what"]]), "'root'"), "{}", pretty(&answers[6]));
    let statuses: std::collections::BTreeSet<&str> = answers.iter().filter_map(|a| a["status"].as_str()).collect();
    assert_eq!(statuses.len(), 3, "holds, fails and unknown each answered: {statuses:?}");
}

const FOR: &str = r#"(import "std")
(for r (vec 1 2 3) (def ball-$r (sphere r)))
(body flange (shape (subtract (cylinder-z 30 6) (cylinder-z 10 10))))
(body bolt (shape (cylinder-z 2 10)))
(assembly root (instance base flange) (for i (range 6) (instance bolt-$i bolt (at (move 20 0 0) (rot-z (* 60 i))))))
"#;

#[test]
fn for_generates_defs() {
    let sc = Scratch::new("st-for");
    let o = sc.model("for.ink", FOR);
    let d = sc.ink(["check", &o]).ok();
    let names: Vec<&str> = d["defs"].as_array().map_or(vec![], |a| a.iter().filter_map(|x| x["name"].as_str()).collect());
    assert_eq!(names, ["ball-1", "ball-2", "ball-3"], "{}", pretty(&d["defs"]));
}

#[test]
fn for_generates_study_loads() {
    let sc = Scratch::new("st-for-study");
    sc.model("for.ink", FOR);
    let studied = sc.model(
        "for-study.ink",
        r#"(import "for.ink")
(study twist (shape (shape-of flange)) (elastic (E 2000MPa) (nu 0.3)) (fix bore (- (len2 x y) 11))
  (for i (range 4) (load tab-$i (force (* -10N (sin (* i (/ pi 2)))) (* 10N (cos (* i (/ pi 2)))) 0)
    (region (- (len2 (- x (* 28 (cos (* i (/ pi 2))))) (- y (* 28 (sin (* i (/ pi 2)))))) 2)))))
"#,
    );
    let d = sc.ink(["solve", &studied, "--study", "twist", "--res", "2"]).ok();
    let names: Vec<&str> = d["loads"].as_array().map_or(vec![], |a| a.iter().filter_map(|x| x["name"].as_str()).collect());
    assert!(names == ["tab-0", "tab-1", "tab-2", "tab-3"] && n(&d["equilibrium_imbalance"]) < 1e-6, "{}", pretty(&d["loads"]));
}

#[test]
fn a_claim_is_cached_only_where_its_answer_came_from_the_cache() {
    let s = Scratch::new("claim-cached");
    let m = s.model(
        "beam.ink",
        "(import \"std\")\n(param h 4)\n(body beam (shape (move (box 42 10 h) 19 0 0)))\n\
        (study bend (shape (shape-of beam)) (elastic (material aluminum-6061)) (fix clamp x) (load tip (force 0 0 -50N) (region (- 39 x))) (res 2))\n\
        (require stiff (max-displacement bend < 5))\n(require thick (value h > 3))\n",
    );
    let cache = s.path("cache");
    let run = |cmd: &str| s.ink([cmd, &m]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").ok();
    run("check");
    let cached =
        |d: &Value| -> BTreeMap<String, Value> { d["requirements"].as_array().unwrap().iter().map(|a| (a["name"].as_str().unwrap().to_string(), a["cached"].clone())).collect() };
    let (first, again) = (run("require"), run("require"));
    assert_eq!(cached(&first), [("stiff".into(), json!(false)), ("thick".into(), json!(false))].into(), "{}", pretty(&first));
    assert_eq!(cached(&again), [("stiff".into(), json!(true)), ("thick".into(), json!(false))].into(), "{}", pretty(&again));
}

#[test]
fn a_study_claim_on_a_toleranced_part_says_which_band_and_the_size_to_check_at() {
    let s = Scratch::new("st-toleranced");
    let m = s.model(
        "column.ink",
        r#"(import "std")
(param w 3 (tol 0 0.1))
(def c (move (box w 2 20) 0 0 10))
(study loaded (shape c) (elastic (E 2000MPa) (nu 0.3)) (fix base (- z 0.5)) (load top (force 0 0 -1N) (region (- 19.5 z))) (res 0.5))
(require stiff (max-displacement loaded < 1))
"#,
    );
    let a = s.ink(["require", &m]).ok()["requirements"][0].clone();
    let at_end = s.ink(["require", &m, "--param", "w=3.1:3.1"]).ok()["requirements"][0].clone();
    assert!(
        a["status"] == "unknown" && has(&a["unavailable"], "w (3..3.1)") && has(&a["hint"], "--param w=3:3 or --param w=3.1:3.1") && at_end["status"] == "holds",
        "{}\n{}",
        pretty(&a),
        pretty(&at_end)
    );
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_solve_that_may_not_fit_in_memory_says_so_and_answers_as_it_would() {
    let s = Scratch::new("st-memory");
    let plate = s.model(
        "plate.ink",
        r#"(import "std")
(def part (box 20 4 0.6))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3)) (fix root (- (+ x 10) 1)) (load tip (force 0 0 -1N) (region (- 9 x))) (res 0.5))
(require stiff (max-displacement s < 1))
(require big (volume part > 10))
"#,
    );
    let run = |args: &[&str], budget: Option<&str>| {
        let i = s.ink(args).env("INK_NO_CACHE", "1");
        match budget {
            Some(b) => i.env("INK_MEMORY", b),
            None => i.env_remove("INK_MEMORY"),
        }
        .run()
    };
    let solved = run(&["solve", &plate, "--study", "s"], None).json();
    assert!(n(&solved["grid"]["memory_estimate_mb"]) > 0.0, "{}", pretty(&solved["grid"]));
    let same = |a: &Value, b: &Value| {
        let (x, y) = (&a["requirements"], &b["requirements"]);
        x.as_array().unwrap().len() == y.as_array().unwrap().len()
            && x.as_array()
                .unwrap()
                .iter()
                .zip(y.as_array().unwrap())
                .all(|(p, q)| p["name"] == q["name"] && p["status"] == q["status"] && (n(&p["value"]) - n(&q["value"])).abs() <= 1e-9 * n(&p["value"]).abs())
    };
    let plain = run(&["require", &plate], None);
    for (budget, says) in [("10M", "it may run out of memory"), ("10MB", "it may run out of memory"), ("lots", "INK_MEMORY 'lots' is not a size")] {
        let tight = run(&["require", &plate], Some(budget));
        assert!(
            tight.stderr.contains(says) && !plain.stderr.contains(says) && same(&plain.json(), &tight.json()),
            "{budget}: {}\n{}\n{}",
            tight.stderr,
            pretty(&plain.json()),
            pretty(&tight.json())
        );
    }
}

#[test]
fn study_material_limits_follow_the_values() {
    let s = Scratch::new("material-values");
    let bar = "(study pull (shape (box 12 4 4)) (elastic (E modulus) (nu 0)) (fix wall (+ x 5.5)) (load tip (force 10N 0 0) (region (- 5 x))) (res 1))\n(require stiff (max-displacement pull < 0.000001))";
    let model = |param: &str| s.model("bar.ink", &format!("(import \"std\") (param modulus {param}) {bar}"));
    message_has(&s.ink(["require", &model("200e9")]).err()["error"]["message"], &["E takes a pressure or stress, and modulus is a bare number"]);
    let m = model("200e9MPa");
    let error = s.ink(["require", &m]).err();
    message_has(&error["error"]["message"], &["modulus=200000000000", "E (MPa)", "0.0001..1200000"]);
    let m = model("200GPa");
    let d = s.ink(["require", &m]).any();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert!((n(&d["requirements"][0]["value"]) - 3.4375e-5).abs() < 1e-7);
    let d = s.ink(["require", &m, "--param", "modulus=200"]).err();
    message_has(&d["error"]["message"], &["modulus", "200GPa", "modulus=200"]);
    let d = s.ink(["require", &m, "--param", "modulus=100GPa:1300GPa"]).any();
    assert_eq!(d["requirements"][0]["status"], "unknown");
    message_has(&d["requirements"][0]["unavailable"], &["modulus=100000..1300000", "E (MPa)", "0.0001..1200000"]);
    let d = s.ink(["require", &model("1e6Pa")]).any();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert!((n(&d["requirements"][0]["value"]) - 6.875).abs() < 0.01);
    let bare = s.model("soft.ink", &format!("(import \"std\") (param modulus 1e6MPa) {}", bar.replace("0.000001", "0.001")));
    let d = s.ink(["require", &bare]).any();
    assert_eq!(d["requirements"][0]["status"], "holds");
    assert!((n(&d["requirements"][0]["value"]) - 6.875e-6).abs() < 1e-8);
    let explicit = s.model("soft.ink", &format!("(import \"std\") (param modulus 1e6Pa) {}", bar.replace("0.000001", "0.001")));
    assert_eq!(s.ink(["require", &explicit]).any()["requirements"][0]["status"], "fails");
    let m = s.model(
        "yield.ink",
        &format!(
            "(import \"std\") (param modulus 200GPa) (param strength 250e6) {} (require safe (min-safety-factor pull > 2))",
            bar.replace("(nu 0)", "(nu 0)\n(yield (* 1MPa strength))")
        ),
    );
    let error = s.ink(["require", &m]).err();
    message_has(&error["error"]["message"], &["strength=250000000", "yield strength (MPa)", "0.001..100000", "250e6Pa"]);
    assert_eq!(error["error"]["at"]["line"], 2);
    for (clause, value, why) in [("(density bad)", "2700", "density"), ("(nu bad)", "0.5", "nu must be"), ("(nu bad)", "0.2mm", "dimensionless")] {
        let m = s.model("invalid.ink", &format!("(import \"std\") (param modulus 200GPa) (param bad {value}) {}", bar.replace("(nu 0)", clause)));
        assert!(has(&s.ink(["check", &m]).err()["error"]["message"], why));
    }
}

#[test]
fn material_checks_weigh_a_published_mass_only_when_used() {
    let s = Scratch::new("published-material");
    for density in ["(attr-of ballast density)", "(by-body ballast density)"] {
        let m = s.model(
            "part.ink",
            &format!(
                "(import \"std\") (body ballast (shape (box 10 10 10)) (attr mass 25000g))
            (study pull (shape (shape-of ballast)) (elastic (E 200GPa) (nu 0) (density {density})) (fix wall (+ x 4)) (load tip (force 10N 0 0) (region (- 4 x))) (res 1))"
            ),
        );
        let d = s.ink(["check", &m, "--load"]).ok();
        assert!(d["params"].as_array().unwrap().iter().any(|p| p["name"] == "ballast.mass-density" && p["value"].is_null()), "{}", pretty(&d));
        for cmd in ["mass", "solve"] {
            let d = s.ink([cmd, &m]).err();
            message_has(&d["error"]["message"], &["ballast.mass-density", "25000 g"]);
        }
    }
}

#[test]
fn a_study_of_a_shape_not_proven_bounded_is_refused() {
    let s = Scratch::new("study-unbounded");
    let f = s.model(
        "far.ink",
        "(import \"std\")\n(def remote (move (rect-2d 20 20) 1000 0 0))\n(body part (shape (min (box 20 8 8) remote)))\n\
         (study beam (shape (shape-of part)) (elastic (E 2000MPa) (nu 0.3) (density 1000kg/m3)) (gravity 0 0 -9.81m/s2) (fix base (+ x 8)) (res 2))\n\
         (require stiff (max-displacement beam < 1))",
    );
    let r = s.ink(["require", &f]).any();
    let a = first(&r);
    assert_eq!(r["all_yes"], false, "{}", pretty(&r));
    assert_eq!(a["status"], "unknown", "{}", pretty(&a));
    message_has(&a["unavailable"], &["study 'beam'", "not proven bounded", "intersect it with a containing shape"]);
    message_has(&s.ink(["solve", &f]).err()["error"]["message"], &["study 'beam'", "not proven bounded", "intersect it with a containing shape"]);
}

#[test]
fn a_study_grid_error_hint_names_res_inside_the_study_form() {
    let sc = Scratch::new("st-hint-study-res");
    let f = sc.model(
        "hang.ink",
        r#"(import "std")
(study hang (shape (move (box 60 8 4) 30 0 0)) (elastic (E 2000MPa) (nu 0.3))
  (fix wall (- x 1)) (load tip (force 0 0 -10N) (region (- 59 x))) (res 4))
(require stiff (max-displacement hang < 7.9mm))"#,
    );
    let a = first(&sc.ink(["require", &f]).any());
    assert_eq!(a["status"], "unknown", "{}", pretty(&a));
    assert!(has(&a["hint"], "(res ") && has(&a["hint"], "in (study hang ...)"), "{}", pretty(&a));
    let with_flag = first(&sc.ink(["require", &f, "--res", "1"]).any());
    assert_eq!(with_flag["status"], "unknown", "{}", pretty(&with_flag));
    assert_eq!(with_flag["value"], a["value"], "{}", pretty(&with_flag));
}

#[test]
fn a_study_setup_failure_still_reports_independent_assertions() {
    let sc = Scratch::new("st-setup-report");
    let f = sc.model(
        "outside.ink",
        r#"(import "std")
(study h (shape (box 10 10 10)) (heat (k 20W/m/K))
  (temperature base (+ z 4) 20degC)
  (source heater (power 5W) (region (- 50 x))) (res 2))
(require hot (max-temperature h < 100degC))
(require width (value 8 < 7))"#,
    );
    let r = sc.ink(["require", &f]).any();
    assert_eq!(r["all_yes"], false, "{}", pretty(&r));
    let reqs = r["requirements"].as_array().unwrap();
    assert_eq!(reqs.len(), 2, "{}", pretty(&r));
    let hot = reqs.iter().find(|x| x["name"] == "hot").unwrap();
    let width = reqs.iter().find(|x| x["name"] == "width").unwrap();
    assert_eq!(hot["status"], "unknown", "{}", pretty(hot));
    assert!(has(&hot["unavailable"], "heater"), "{}", pretty(hot));
    assert_eq!(width["status"], "fails", "{}", pretty(width));
    let e = sc.ink(["solve", &f]).err();
    assert!(has(&e["error"]["message"], "heater"), "{}", pretty(&e));
}

#[test]
fn a_solve_after_its_setup_starts_from_the_setup_s_cells_and_answers_as_a_cold_solve_does() {
    let sc = Scratch::new("setup-cells");
    let model = |name: &str, width: f64, e: u32, grip: f64| {
        sc.model(
            name,
            &format!(
                "(import \"std\")\n(def part (subtract (move (box 40 {width} 6) 20 0 0) (move (cylinder-z 2 10) 20 0 0)))\n\
                (study bend (shape part) (elastic (E {e}MPa) (nu 0.3) (yield 200MPa)) (fix wall (- x {grip}))\n  \
                (load tip (force 0 0 -20N) (region (- 38 x))) (load skin (pressure 0.2MPa) (region (max (- (abs (- x 10)) 3) (- 2.9 z)))) (res 1))\n"
            ),
        )
    };
    let run = |cache: &str, args: &[&str]| sc.ink(args).env("XDG_CACHE_HOME", sc.path(cache)).env_remove("INK_NO_CACHE").ok();
    let kept = |kind: &str| std::fs::read_dir(format!("{}/ink/{kind}", sc.path("shared"))).map_or(0, |d| d.count());
    // All a solve says but how long it took.
    fn answers(d: &Value) -> Value {
        match d {
            Value::Object(o) => o.iter().filter(|(k, _)| !k.ends_with("_ms") && *k != "ms").map(|(k, v)| (k.clone(), answers(v))).collect::<serde_json::Map<_, _>>().into(),
            Value::Array(a) => a.iter().map(answers).collect::<Vec<_>>().into(),
            v => v.clone(),
        }
    }
    let base = model("base.ink", 7.5, 70000, 2.0);
    // A setup keeps its cells and lands its loads; nothing of it is a solve's, asked once or again.
    for cached in [false, true] {
        let setup = run("shared", &["solve", &base, "--setup"]);
        assert!(setup["setup_only"] == true && setup["solver"]["cached"] == cached && setup["fixes"].is_array(), "{}", pretty(&setup));
        assert!(["results", "reactions", "reactions_from", "equilibrium_imbalance", "estimate"].iter().all(|k| setup.get(k).is_none()), "{}", pretty(&setup));
        assert_eq!((kept("cells"), kept("setups"), kept("studies"), kept("solved-reports")), (1, 1, 0, 0));
    }
    let setup = run("shared", &["solve", &base, "--setup"]);
    // Its solve is solved here, from those cells (no others are kept), and is the cold solve's whole answer.
    let after = run("shared", &["solve", &base]);
    assert!(after["solver"]["cached"] == false && after.get("setup_only").is_none(), "{}", pretty(&after["solver"]));
    assert_eq!((kept("cells"), kept("studies")), (1, 1));
    assert!(same(&answers(&after), &answers(&run("cold", &["solve", &base]))), "a solve from its setup's cells is not the cold solve:\n{}", pretty(&after));
    assert_eq!(after["loads"], setup["loads"]);
    let total = |of: &str| -> f64 { after[of].as_array().unwrap().iter().map(|r| n(&r["total"][2])).sum() };
    let (pulls, pushes) = (total("reactions"), total("loads"));
    assert!(pushes < -20.0 && (pulls + pushes).abs() < 1e-6 * pushes.abs(), "the reactions are the solve's own, balancing the loads: {pulls} against {pushes}");
    // What the cells sample, changed after the setup: its solve samples its own (one more entry kept)
    // and answers as a cold solve of it.
    let changed: [(&str, String, &[&str]); 4] = [
        ("a shape dimension", model("wide.ink", 8.5, 70000, 2.0), &[]),
        ("the cell size", base.clone(), &["--res", "1.5"]),
        ("the material", model("steel.ink", 7.5, 200000, 2.0), &[]),
        ("a hold", model("grip.ink", 7.5, 70000, 3.5), &[]),
    ];
    for (i, (what, m, more)) in changed.into_iter().enumerate() {
        let args = [&["solve", m.as_str()][..], more].concat();
        let before = kept("cells");
        let after = run("shared", &args);
        assert_eq!(kept("cells") - before, 1, "{what}");
        assert!(after["solver"]["cached"] == false, "{what}");
        assert!(same(&answers(&after), &answers(&run(&format!("cold-{i}"), &args))), "{what}:\n{}", pretty(&after));
    }
}

#[test]
fn a_glued_gap_names_the_two_parts_it_lies_between() {
    let sc = Scratch::new("st-glued-between");
    let f = sc.model(
        "rig.ink",
        r#"(import "std")
(body slab (shape (box-bounds 0 16.13 0 6 0 6)) (attr material "aluminum-6061"))
(body block (shape (box-bounds 0 12 -2.6 6 0 6)) (attr material "aluminum-6061"))
(assembly rig (instance left slab (at (move -4 0 0))) (instance far block (at (move 40 0 0))) (instance right block (at (move 12.1302 0 0))))
(study s (shape (min (shape-of rig/left) (shape-of rig/right))) (heat (k 167W/m/K)) (source q (power 5W) (region (- 18 x)))
  (temperature cold (+ x 0) 25degC) (res 2))
(require cool (max-temperature s < 96degC))"#,
    );
    let named = "between 'rig/left' and 'rig/right'";
    let setup = sc.ink(["solve", &f, "--study", "s", "--setup"]).ok();
    assert!(any_has(&setup["warnings"], &format!("the gap {named} is glued shut")), "{}", pretty(&setup["warnings"]));
    let claim = &sc.ink(["require", &f]).any()["requirements"][0];
    assert!(claim["status"] == "unknown" && has(&claim["undecided"], &format!("a gap {named}")), "{}", pretty(claim));
}

/// A foil met flush by one part and short of the next: the gap is the foil's and the next's, though its middle told to
/// 0.001 mm lies in the foil, or nearer the first. A part moved for the study has no name of its own.
#[test]
fn a_glued_gap_is_named_by_what_holds_each_side_of_it() {
    let sc = Scratch::new("st-glued-foil");
    let said = |name: &str, shape: &str, [foil, next]: [f64; 2]| {
        let f = sc.model(
            name,
            &format!(
                r#"(import "std")
(body base (shape (box-bounds -2 8.1448 0 1 0 1)))
(body finish (shape (box-bounds 8.1448 {foil} 0 1 0 1)))
(body block (shape (box-bounds {next} 16 0 1 0 1)))
(assembly rig (instance left base) (instance foil finish) (instance right block))
(study s (shape {shape}) (heat (k 20W/m/K)) (temperature cold x 25degC) (source q (power 1W) (region (- 14 x))) (res 2))"#
            ),
        );
        sc.ink(["solve", &f, "--study", "s", "--setup"]).ok()["warnings"].clone()
    };
    for at in [[8.1452, 8.1454], [8.1454, 8.1654]] {
        let w = said("foil.ink", "(shape-of rig)", at);
        assert!(any_has(&w, "the gap between 'rig/foil' and 'rig/right' is glued shut"), "{at:?}: {}", pretty(&w));
    }
    let w = said("moved.ink", "(move (shape-of rig) 0.01 0 0)", [8.1452, 8.1454]);
    assert!(any_has(&w, "a gap is glued shut"), "{}", pretty(&w));
}
