use super::*;

#[test]
fn the_shelf_study_converges_in_equilibrium_under_its_weight_and_takes_probes() {
    let shelf = fixture("shelf-study.ink");
    let d = ink(["solve", &shelf, "--res", "6"]);
    let w = n(&d["loads"][0]["total"][2]);
    let weight = n(&d["grid"]["material_volume_mm3"]) * 1270e-9 * 9.81;
    assert!(
        d["solver"]["converged"] == json!(true) && n(&d["equilibrium_imbalance"]) < 1e-6 && (w + weight).abs() < 1e-6,
        "self-weight {w} against {weight}:\n{}",
        pretty(&json!({"solver": d["solver"], "imbalance": d["equilibrium_imbalance"], "loads": d["loads"]}))
    );
    let check = ink(["check", &shelf]);
    assert!(d["sources"].as_str().is_some_and(|s| s.len() == 32) && d["sources"] == check["sources"], "{} against {}", d["sources"], check["sources"]);
    assert!(d["solved_at_t_s"].as_f64() == Some(0.0), "{}", d["solved_at_t_s"]);
    let t = ink(["solve", &shelf, "--res", "6", "--points", "[[1000,0,0],[-100,5,2]]", "--keys", "von_mises_mpa", "--compact"])["probes"].clone();
    assert!(
        t["columns"] == json!(["von_mises_mpa"])
            && t["rows"][0] == json!([null])
            && n(&t["rows"][1][0]) > 0.0
            && t["outside"][0][0] == json!(0)
            && t["outside"].as_array().map(Vec::len) == Some(1)
            && has(&t["outside"][0][1], "in no cell of the solve"),
        "{}",
        pretty(&t)
    );
}

#[test]
fn each_strength_and_stiffness_answer_shows_the_load_with_its_direction() {
    let sc = Scratch::new("study-load-answers");
    let f = sc.model(
        "loads.ink",
        r#"(import "std")
(study press (shape (box 12 4 4)) (elastic (E 70000MPa) (nu 0) (yield 200MPa))
  (fix wall (+ x 5)) (load weight (force 0 0 24.525N) (region (- 5 x)))
  (load pull (force 0 -2.4525N 0) (region (- 4 x))) (res 1))
(require stiff (max-displacement press < 1mm))
(require strong (min-safety-factor press > 1))"#,
    );
    let solve = fresh(&sc, ["solve", &f, "--plain"]).run().stdout;
    let answers = fresh(&sc, ["require", &f, "--plain"]).run().stdout;
    for load in ["weight: force (0, 0, 24.52) N", "pull: force (0, -2.453, 0) N"] {
        assert!(solve.contains(load), "{solve}");
        assert_eq!(answers.matches(load).count(), 2, "{answers}");
    }
}

#[test]
fn a_failed_case_shows_its_own_load() {
    let sc = Scratch::new("study-case-load");
    let f = sc.model(
        "cases.ink",
        r#"(import "std")
(param weight 1 (cases -400))
(study press (shape (box 12 4 4)) (elastic (E 70000MPa) (nu 0))
  (fix wall (+ x 5)) (load tip (force 0 0 (* weight 1N)) (region (- 5 x))) (res 1))
(require stiff (max-displacement press < 0.01mm))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert_eq!(a["status"], "fails", "{a}");
    assert_eq!(a["setup"], "tip: force (0, 0, -400) N", "{a}");
    assert_eq!(a["at_values_result"]["setup"], "tip: force (0, 0, 1) N", "{a}");
}

#[test]
fn a_stalled_search_reports_both_limits_on_its_grid_without_a_first_mode() {
    let sc = Scratch::new("st-buckling-limits");
    let f = sc.model(
        "pull.ink",
        r#"(import "std")
(def bar (box 12 4 4))
(study pull (shape bar) (elastic (E 1MPa) (nu 0.3)) (fix wall (+ x 5))
  (load tip (pressure -0.625MPa) (region (face bar (normal 1 0 0)))) (res 0.5))
(require stable (min-buckling-factor pull > 1e6))
(topology full (study pull) (volume-fraction 0.5) (iterations 3) (keep (- z 3)))"#,
    );
    let solve = sc.ink(["solve", &f]).ok();
    let b = &solve["results"]["buckling"];
    assert!(b.get("factor") == Some(&Value::Null) && n(&b["low"]) == 100.0 && n(&b["high"]) > 100.0, "{b}");
    assert!(b.get("at").is_none() && b.get("mode").is_none(), "{b}");
    let note = b["note"].as_str().unwrap();
    let limits = format!("at least 100 and at most {}", n(&b["high"]));
    assert!(note.contains(&limits) && sc.ink(["solve", &f, "--plain"]).text().contains(note), "{note}");
    let claim = first(&sc.ink(["require", &f]).any());
    assert_eq!(claim["status"], "unknown", "{claim}");
    assert!(claim.get("value") == Some(&Value::Null) && claim.get("at").is_none(), "{claim}");
    assert_eq!(claim["grid_bounds"], json!({"low": b["low"], "high": b["high"]}));
    assert!(has(&claim["band"]["basis"], note) && claim["grid_error"].is_null() && claim["band"]["high"].is_null(), "{claim}");
    let said = sc.ink(["require", &f, "--plain"]).run().stdout;
    assert!(said.contains(note) && !said.contains("with: value "), "{said}");
    let layout = sc.ink(["topology", &f]).ok();
    let part = &layout["results"];
    assert_eq!(part.get("part_buckling_factor"), Some(&Value::Null));
    assert_eq!(part["part_buckling_bounds"]["low"], b["low"]);
    assert!(n(&part["part_buckling_bounds"]["high"]) > 100.0, "{part}");
    assert!(any_has(&layout["warnings"], "before resolving the first mode"), "{layout}");
}

#[test]
fn whole_part_two_reversed_mirrors_win_on_a_two_span_beam() {
    let sc = Scratch::new("st-two-spans");
    let f = sc.model(
        "two-spans.ink",
        r#"(import "std")
(def bar (move (box 24 4 2) 12 0 1))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (mirror middle x 0) (mirror thickness z 0)
  (fix guide -1 (dofs y) (support))
  (fix mid (- x 0.01) (dofs z) (support))
  (fix end (- 23.99 x) (dofs z) (support))
  (load squeeze (pressure 5MPa) (region (face bar (normal 1 0 0)))) (res 1))
(require stable (min-buckling-factor s > 10))"#,
    );
    let sol = fresh(&sc, ["solve", &f]).ok();
    let b = &sol["results"]["buckling"];
    assert_eq!(b["sectors_solved"], 4);
    assert_eq!(b["antisymmetric_axes"], json!(["x", "z"]));
    assert!(n(&b["factor"]) < 10.0 && n(&b["symmetric_factor"]) > 10.0, "{b}");
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert!(a["status"] == "fails" && has(&a["estimate"], "three grids converging"), "{a}");
    assert!(has(&a["setup"], "6 supports and loads in all, see ink solve FILE --study s --plain"), "{a}");
}

#[test]
fn whole_part_physical_supports_are_not_symmetry_cuts() {
    let sc = Scratch::new("st-physical-support");
    let base = r#"(import "std")
(def c (move (box 4 4 20) 2 2 10))
(study s (shape c) (elastic (E 2000MPa) (nu 0) (yield 200MPa))
  (fix base (- z 0.5)) (fix top (- 19.99 z) (dofs z) (move 0 0 -0.001))
  (fix floor (- y 0.01) (dofs y) (support)) (res 1))
(require stress (max-displacement s < 1))"#;
    for (name, src) in [
        ("roller", base.to_string()),
        ("gravity", base.replace(" (support)", "").replace("(E 2000MPa)", "(E 2000MPa) (density 1000kg/m3)").replace("(res 1)", "(gravity 0 -9.81m/s2 0) (res 1)")),
        ("legacy-floor", base.replace(" (support)", "")),
        ("two-rollers", base.replace("(support))", ") (fix ceiling (- 3.99 y) (dofs y))")),
        ("seat", base.replace("(fix floor (- y 0.01) (dofs y) (support))", "(fix floor (max (- y 0.01) (- z 19.5)) (dofs normal) (support))")),
        ("corner-seat", base.replace("(fix floor (- y 0.01) (dofs y) (support))", "(fix floor (- y 0.01) (dofs normal) (support))")),
    ] {
        let f = sc.model(&format!("{name}.ink"), &src);
        let a = first(&fresh(&sc, ["require", &f]).any());
        assert!(a["status"] == "holds" || name == "seat" && a["status"] == "unknown", "{name}: {}", pretty(&a));
        assert!(!pretty(&a).contains("symmetry cut"));
    }
    let unsaid = first(
        &fresh(&sc, ["require", &sc.model("seat-unsaid.ink", &base.replace("(fix floor (- y 0.01) (dofs y) (support))", "(fix floor (max (- y 0.01) (- z 19.5)) (dofs normal))"))])
            .any(),
    );
    assert!(unsaid["status"] == "unknown" && has(&unsaid["undecided"], "does not say what it is"), "{}", pretty(&unsaid));
}

#[test]
fn whole_part_reflection_checks_loads_and_free_turns() {
    let sc = Scratch::new("st-reflection-loads");
    let octant = r#"(import "std")
(def c (move (box 4 4 4) 2 2 2))
(study s (shape c) (elastic (E 2000MPa) (nu 0) (density 1000kg/m3))
  (mirror mx x 0) (mirror my y 0) (mirror mz z 0)
  (load pull (pressure -1MPa) (region (max (- 3.99 (max x y z)) (- 0.000001 x) (- 0.000001 y) (- 0.000001 z)))) (res 0.5))
(require stable (min-buckling-factor s > 2))"#;
    let model = sc.model("octant.ink", octant);
    let sol = fresh(&sc, ["solve", &model]).ok();
    assert_eq!(sol["results"]["buckling"]["sectors_solved"], 8, "{}", pretty(&sol));
    assert_eq!(first(&fresh(&sc, ["require", &model]).any())["status"], "holds");
    let unloaded = sc.model("unloaded.ink", &octant.replace("(pressure -1MPa)", "(pressure 0)"));
    let unloaded = first(&fresh(&sc, ["require", &unloaded]).any());
    assert_eq!(unloaded["status"], "unknown", "{unloaded}");
    assert!(unloaded["value"].is_null(), "{unloaded}");
    assert_eq!(unloaded["unavailable"], "study s has no load", "{unloaded}");
    for (name, case, reason) in [
        ("free support", octant.replace("(res 0.5)", "(fix guide (- x 0.1) (slide 0 1 0)) (res 0.5)"), "free motion on a support that may touch the mirror"),
        ("gravity", octant.replace("(res 0.5)", "(gravity 0 0 -9.81m/s2) (res 0.5)"), "gravity acts across"),
        ("pressure", octant.replace("(max (- 3.99 (max x y z)) (- 0.000001 x) (- 0.000001 y) (- 0.000001 z))", "-1"), "loads a symmetry cut"),
        ("interior", octant.replace("(mirror mx x 0)", "(mirror mx x 2)"), "entire part on one side"),
        ("parallel", octant.replace("(mirror mx x 0)", "(mirror mx x 0) (mirror end x 4)"), "parallel mirrors"),
    ] {
        let f = sc.model(&format!("{name}.ink"), &case);
        let d = fresh(&sc, ["solve", &f]).any();
        assert!(has(&d["error"]["message"], reason), "{name}: {}", pretty(&d));
    }
}

#[test]
fn whole_part_a_pinned_end_keeps_the_rotation_in_its_mirror_plane() {
    let sc = Scratch::new("st-mirror-pin");
    let f = sc.model(
        "pinned.ink",
        r#"(import "std")
(def part (move (box 100 2 4) 50 1 0))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3))
 (fix base (- x 0.01) (pivot (at 0 0 0) (axis 0 1 0)))
 (fix top (- 99.99 x) (slide 1 0 0) (pivot (at 100 0 0) (axis 0 1 0)))
 (mirror cut y 0) (load end (force -500N 0 0) (region (- 99 x))) (res 1))
(require margin (min-buckling-factor s > 3))"#,
    );
    let a = first(&fresh(&sc, ["require", &f]).any());
    assert_eq!(a["status"], "holds", "{a}");
    assert!((n(&a["value"]) / 4.211 - 1.0).abs() < 0.05, "{a}");
    let sol = fresh(&sc, ["solve", &f]).ok();
    assert_eq!(sol["results"]["buckling"]["sectors_solved"], 2);
}

#[test]
fn whole_part_a_floor_roller_beside_a_hinge_carries_the_pull() {
    let sc = Scratch::new("st-floor-hinge");
    let src = r#"(import "std")
(def part (move (box 20 4 4) 10 2 0))
(study s (shape part) (elastic (E 10000MPa) (nu 0))
 (fix hinge (- x 1) (pivot (at 0 0 0) (axis 0 0 1)) (rigid))
 (fix floor (- y 0.01) (dofs y))
 (load pull (pressure -1MPa) (region (face part (normal 1 0 0)))) (res 1))
(require travel (max-displacement s < 1))"#;
    for model in [src.to_owned(), src.replace("(dofs y)", "(dofs y) (support)")] {
        let f = sc.model("hinge.ink", &model);
        let a = first(&fresh(&sc, ["require", &f]).any());
        assert_eq!(a["status"], "holds", "{a}");
        assert!((n(&a["value"]) - 0.0019).abs() < 0.0001, "{a}");
    }
}

#[test]
fn a_bar_held_at_its_end_takes_its_hold_where_it_is() {
    let sc = Scratch::new("st-hold-reach");
    let f = sc.model(
        "bar.ink",
        r#"(import "std")
(def bar (move (box 6 2 2) 3 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- x 0.1))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.1))
(require lo (max-displacement s > 0.0585mm))"#,
    );
    let a = first(&sc.ink(["require", &f]).any());
    assert_ne!(a["status"], "fails", "{}", pretty(&a));
}

#[test]
fn a_bar_whose_grids_converge_faster_than_they_can_is_not_given_their_last_difference() {
    let sc = Scratch::new("st-faster");
    let f = sc.model(
        "bar.ink",
        r#"(import "std")
(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0)) (fix wall (- x 1.0))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.3))
(require reach (max-displacement s > 0.187mm (excluding buckling)))"#,
    );
    let a = first(&sc.ink(["require", &f]).any());
    assert_ne!(a["status"], "fails", "{}", pretty(&a));
}

#[test]
fn a_displacement_its_grids_move_away_from_is_not_settled() {
    let sc = Scratch::new("st-patch-load");
    let f = sc.model(
        "patch.ink",
        r#"(import "std")
(def block (move (box 16 16 8) 0 0 4))
(def part (max block (- x) (- y)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3))
  (fix base (- z 0.5)) (mirror left x 0) (mirror front y 0)
  (load tip (force 0 0 -100N) (region (max (- x 0.1) (- y 0.1) (- 7.9 z))))
  (res 1))
(require d (max-displacement s < 0.0022mm))"#,
    );
    let d = sc.ink(["require", &f]).any();
    let a = &d["requirements"][0];
    assert!(a["status"] == "unknown" && has(&a["undecided"], "three grids moving apart") && has(&a["hint"], "settled there if its next change is smaller than"), "{}", pretty(a));
}

#[test]
fn a_displacement_carried_whole_by_a_held_move_is_not_settled_by_the_offset() {
    let sc = Scratch::new("st-patch-carried");
    let f = sc.model(
        "patch-carried.ink",
        r#"(import "std")
(def block (move (box 16 16 8) 0 0 4))
(def part (max block (- x) (- y)))
(study s (shape part) (elastic (E 200000MPa) (nu 0.3))
  (fix base (- z 0.5) (move 0 0 -1000)) (mirror left x 0) (mirror front y 0)
  (load tip (force 0 0 -100N) (region (max (- x 0.1) (- y 0.1) (- 7.9 z))))
  (res 1))
(require d (max-displacement s < 1000.1mm))"#,
    );
    let d = sc.ink(["require", &f]).any();
    let a = &d["requirements"][0];
    assert!(a["status"] == "unknown" && has(&a["undecided"], "three grids moving apart"), "{}", pretty(a));
}

#[test]
fn whole_part_elastic_and_modal_claims_count_an_unheld_piece() {
    let sc = Scratch::new("st-floating-elastic");
    let cubes = sc.model(
        "cubes.ink",
        r#"(import "std")
(def cubes (min (move (box 8 8 8) -8 0 0) (move (box 8 8 8) 8 0 0)))
(study weight (shape cubes) (elastic (E 1000MPa) (nu 0.3) (density 1000kg/m3) (yield 10MPa))
  (fix foot (+ x 11)) (gravity 0 0 -9.81m/s2) (res 1))
(study vibration (shape cubes) (elastic (E 1000MPa) (nu 0.3) (density 1000kg/m3))
  (fix foot (+ x 11)) (modes 1) (res 1))
(require stress (max-stress weight < 100MPa))
(require travel (max-displacement weight < 10))
(require work (compliance weight < 1000N*mm))
(require margin (min-safety-factor weight > 2 (excluding buckling)))
(require buckle (min-buckling-factor weight > 2))
(require frequency (min-frequency vibration > 1Hz))"#,
    );
    let answer = fresh(&sc, ["require", &cubes]).ok();
    for a in answer["requirements"].as_array().unwrap() {
        assert_eq!(a["status"], "unknown", "{}", pretty(a));
        assert!(has(&a["unavailable"], "512.0 mm^3 of material is not connected to any fix and was dropped"), "{}", pretty(a));
        assert_eq!(has(&a["setup"], "foot held in x, y and z. gravity applied."), a["name"] == "buckle", "{a}");
    }
}

#[test]
fn a_supported_modal_claim_counts_the_motions_its_supports_leave_free() {
    let sc = Scratch::new("st-modal-free-motions");
    let steel = "(elastic (E 200000MPa) (nu 0.3) (density 7.85g/cm3))";
    let left = "(fix left (+ x 99) (dofs z) (pivot (at -99.5 0 0) (axis 0 1 0)))";
    let right = "(fix right (- 99 x) (dofs z) (pivot (at 99.5 0 0) (axis 0 1 0)))";
    let model = format!(
        r#"(import "std")
(def bar (box 200 10 10))
(def gapped (min bar (move (box 10 10 10) -107 0 0)))
(study cut (shape gapped) {steel} (fix foot (+ x 105)) (modes 2) (res 2))
(study one (shape bar) {steel} {left} (modes 2) (res 2))
(study two (shape bar) {steel} {left} {right} (modes 2) (res 2))
(study free (shape bar) {steel} (modes 2) (res 2))
(require cut-ring (min-frequency cut > 500Hz))
(require one-ring (min-frequency one > 800Hz))
(require two-ring (min-frequency two > 500Hz))
(require two-elastic (min-frequency two > 500Hz (excluding rigid-motions)))
(require free-ring (min-frequency free > 1250Hz))"#
    );
    let answer = fresh(&sc, ["require", &sc.model("bars.ink", &model)]).ok();
    let claim = |name: &str| answer["requirements"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap().clone();
    let cut = claim("cut-ring");
    assert!(cut["status"] == "unknown" && has(&cut["unavailable"], "not connected to any fix and was dropped"), "{}", pretty(&cut));
    for name in ["one-ring", "two-ring"] {
        let a = claim(name);
        assert_eq!(a["status"], "unknown", "{}", pretty(&a));
        assert!(pretty(&a).contains("rigid-motions") && pretty(&a).contains("excluding rigid-motions"), "{}", pretty(&a));
    }
    for name in ["two-elastic", "free-ring"] {
        let a = claim(name);
        assert_eq!(a["status"], "holds", "{}", pretty(&a));
    }
}

#[test]
fn whole_part_static_claims_count_the_buckle_a_mirror_hides() {
    let sc = Scratch::new("st-mirror-buckle");
    let source = r#"(import "std")
(def bar (move (box 32 16 2) 16 0 1))
(study push (shape bar) (elastic (E 1000MPa) (nu 0) (yield 100MPa))
  (fix foot (- x 1)) (mirror mirror z 0)
  (load end (pressure 5MPa) (region (face bar (normal 1 0 0)))) (res 1))
(require margin (min-safety-factor push > 2))
(require stress (max-stress push < 100MPa))
(require travel (max-displacement push < 10))
(require work (compliance push < 1000N*mm))
(require buckle (min-buckling-factor push > 2))
(require yield-alone (min-safety-factor push > 2 (excluding buckling)))
(require weak (min-safety-factor push > 100))
(require sampled (subset (probe 30 0 1) (- (study-field push displacement) 10)))
(require normalized (subset (probe 30 0 1) (- (study-field push displacement (mode 1)) 2)))"#;
    let column = sc.model("column.ink", source);
    let a = by(&fresh(&sc, ["require", &column]).any()["requirements"], "name");
    for name in ["margin", "stress", "travel", "work"] {
        assert_eq!(a[name]["status"], "unknown", "{name}: {}", pretty(&a[name]));
        assert!(has(&a[name]["undecided"], "linear buckling factor"), "{}", pretty(&a[name]));
    }
    assert_eq!(a["buckle"]["status"], "fails");
    assert_eq!(a["sampled"]["status"], "unknown");
    assert_eq!(a["normalized"]["status"], "holds");
    assert_eq!(a["weak"]["status"], "fails");
    assert_eq!(a["yield-alone"]["status"], "holds");
    assert!(any_has(&a["yield-alone"]["warnings"], "buckl"), "{}", pretty(&a["yield-alone"]));

    let mut whole: Option<(f64, f64)> = None;
    let mut common = (0.0_f64, f64::INFINITY);
    for (name, shape, cuts, sectors) in [
        ("whole", "(box 32 16 4) 16 0 0", "", 1),
        ("half", "(box 32 16 2) 16 0 1", "(mirror mirror z 0)", 2),
        ("quarter", "(box 32 8 2) 16 4 1", "(mirror side y 0) (mirror mirror z 0)", 4),
    ] {
        let file = sc.model(&format!("{name}.ink"), &source.replace("(box 32 16 2) 16 0 1", shape).replace("(mirror mirror z 0)", cuts));
        let solve = fresh(&sc, ["solve", &file]).ok();
        let b = &solve["results"]["buckling"];
        let (low, high) = (n(&b["low"]), n(&b["factor"]));
        common = (common.0.max(low), common.1.min(high));
        assert!(common.0 <= common.1, "no common factor after {name}: {b}");
        let (pressed, meant) = (n(&solve["loads"][0]["total"][0]), -320.0 / f64::from(sectors));
        assert!((pressed / meant - 1.0).abs() < 1e-12, "{name}: {pressed} for {meant}");
        if let Some((whole_low, whole_high)) = whole {
            assert!(low <= whole_high && whole_low <= high, "{name}: {b}, whole {whole:?}");
            assert!((high - whole_high).abs() <= (whole_high - whole_low).min(high - low), "{name}: {b}, whole {whole:?}");
        } else {
            assert!((0.66..0.70).contains(&high));
            whole = Some((low, high));
        }
        if sectors > 1 {
            assert_eq!(b["sectors_solved"], sectors);
            assert_eq!(b["antisymmetric_axes"], json!(["z"]));
            assert!(n(&b["symmetric_factor"]) > 2.0);
        }
    }
    let plane = sc.model("exact-face.ink", &source.replace("(face bar (normal 1 0 0))", "(- 32 x)"));
    let pressure = fresh(&sc, ["solve", &plane]).ok();
    assert!((n(&pressure["loads"][0]["total"][0]) / -160.0 - 1.0).abs() < 1e-12, "{}", pressure["loads"][0]);
    let claims = source.split("(require normalized").next().unwrap();
    for restraint in ["(- z 0.01) (dofs z)", "(- z 0.01) (dofs normal)", "(max (- z 0.01) (- 8 x)) (dofs z)"] {
        let leftover = sc.model("leftover.ink", &claims.replace("(mirror mirror z 0)", &format!("(mirror mirror z 0) (fix old {restraint})")));
        let rows = by(&fresh(&sc, ["require", &leftover]).any()["requirements"], "name");
        assert_eq!(rows["stress"]["status"], "unknown", "{restraint}: {}", rows["stress"]);
        assert!(has(&rows["stress"]["unavailable"], "Remove the leftover fix, or mark it (support)"));
        if restraint.starts_with("(- z 0.01) (dofs z)") {
            let said = fresh(&sc, ["require", &leftover, "--plain"]).run().stdout;
            let unavailable: Vec<&str> = ["margin", "stress", "travel", "work"].into_iter().filter(|r| rows[*r]["unavailable"].is_string()).collect();
            assert!(unavailable.len() > 1, "{said}");
            for name in unavailable {
                let row: String = said.lines().skip_while(|l| !l.starts_with(&format!("{name}:"))).skip(1).take_while(|l| l.starts_with(' ')).collect::<Vec<_>>().join("\n");
                assert!(row.contains(&format!("  note: {}", rows[name]["unavailable"].as_str().unwrap())), "{name}:\n{said}");
            }
        }
    }
    let deep = sc.model("deep.ink", &claims.replace("(mirror mirror z 0)", "(fix old (- z 1.75) (dofs z))"));
    let rows = by(&fresh(&sc, ["require", &deep]).any()["requirements"], "name");
    assert_eq!(rows["travel"]["status"], "unknown", "{}", rows["travel"]);
    assert!(has(&rows["travel"]["undecided"], "symmetry cut"));
    let overload = sc.model(
        "overload.ink",
        &source
            .replace("(pressure 5MPa)", "(pressure 100MPa)")
            .replace("(yield 100MPa)", "(yield 10000MPa)")
            .replace("travel (max-displacement push < 10)", "travel (max-displacement push < 10 (excluding buckling))"),
    );
    let a = by(&fresh(&sc, ["require", &overload]).any()["requirements"], "name");
    for name in ["travel", "yield-alone"] {
        assert_eq!(a[name]["status"], "unknown", "{}", pretty(&a[name]));
        assert!(has(&a[name]["undecided"], "buckling factor"), "{}", pretty(&a[name]));
    }
    let pulled = sc.model("pulled.ink", &source.split("(require normalized").next().unwrap().replace("(pressure 5MPa)", "(pressure -5MPa)"));
    let a = by(&fresh(&sc, ["require", &pulled]).any()["requirements"], "name");
    assert_eq!(a["margin"]["status"], "holds");
    assert_eq!(a["buckle"]["status"], "holds");
}

#[test]
fn a_moved_studys_compliance_has_no_value_saying_to_read_the_reaction() {
    let sc = Scratch::new("st-moved");
    let col = sc.model(
        "pressed-column.ink",
        r#"(import "std")
(def c (move (box 3 2 20) 0 0 10))
(study moved (shape c) (elastic (E 2000MPa) (nu 0.3)) (fix base (- z 0.5)) (fix top (- 19.5 z) (dofs z) (move 0 0 -0.001)) (res 0.5))
(study loaded (shape c) (elastic (E 2000MPa) (nu 0.3)) (fix base (- z 0.5)) (load top (force 0 0 -1N) (region (- 19.5 z))) (res 0.5))
"#,
    );
    let m = sc.ink(["solve", &col, "--study", "moved"]).ok()["results"].clone();
    let l = sc.ink(["solve", &col, "--study", "loaded"]).ok()["results"].clone();
    assert!(
        m["compliance_nmm"]["value"].is_null() && has(&m["compliance_nmm"]["unavailable"], "reaction") && l["compliance_nmm"].is_f64(),
        "moved: {}\nloaded: {}",
        pretty(&m["compliance_nmm"]),
        pretty(&l["compliance_nmm"])
    );
}

#[test]
fn a_linear_study_warns_past_5_degrees_of_rotation_and_its_claims_bounds_are_param_expressions() {
    let sc = Scratch::new("st-leaf");
    let o = sc.model(
        "leaf.ink",
        r#"(import "std")
(param angle 30) (param limit 3)
(body leaf (shape (move (box 22 1 4) 9 0 0)))
(study turn (shape (shape-of leaf)) (elastic (E 2100MPa) (nu 0.38))
  (fix clamp x) (load twist (torque 0 0 (* 1N*mm (* (/ (* 2100 (/ 1 3)) 19.75) (/ (* pi angle) 180)))) (region (- 19.5 x))) (res 0.25))
(require travel (max-displacement turn < (* 2 limit) (excluding buckling)))
(require small (value angle < (* 15 limit)))
"#,
    );
    let d = sc.ink(["solve", &o]).ok();
    let w: Vec<&Value> = d["warnings"].as_array().map_or(vec![], |w| w.iter().filter(|x| has(x, "large rotation")).collect());
    assert!(w.len() == 1 && (n(&d["results"]["max_rotation_deg"]["value"]) - 30.0).abs() < 1.5, "{}\n{}", pretty(&d["results"]["max_rotation_deg"]), pretty(&d["warnings"]));
    let d = sc.ink(["solve", &o, "--param", "angle=2"]).ok();
    assert!(
        d["warnings"].as_array().is_some_and(|w| w.is_empty()) && (n(&d["results"]["max_rotation_deg"]["value"]) - 2.0).abs() < 0.1,
        "{}\n{}",
        pretty(&d["results"]["max_rotation_deg"]),
        pretty(&d["warnings"])
    );
    let a = sc.ink(["require", &o]).ok();
    let travel = by(&a["requirements"], "name")["travel"].clone();
    assert!(any_has(&travel["warnings"], "large rotation"), "{}", pretty(&travel));
    let want = |t: &str, s: &str| BTreeMap::from([("travel".to_string(), t.to_string()), ("small".to_string(), s.to_string())]);
    assert_eq!(statuses(&a), want("holds estimate", "holds"));
    assert_eq!(statuses(&sc.ink(["require", &o, "--param", "limit=1.9"]).ok()), want("fails estimate", "fails"));
}

#[test]
fn a_partial_hold_that_does_not_say_what_it_is_leaves_its_claim_unsettled() {
    let s = Scratch::new("study-unstated-hold");
    let bar = "(import \"std\")\n(study s (shape (box 40 6 6)) (elastic (E 70000MPa) (nu 0.33)) (fix wall (+ x 19.5))\n\
               (fix guide (max (- 15 x) (- y -2)) (dofs y) SUPPORT) (load tip (force 0 0 -20N) (region (- 19.5 x))) (res 1))\n\
               (require stiff (max-displacement s < 5mm))";
    let ask = |name: &str, support: &str| s.ink(["require", &s.model(name, &bar.replace("SUPPORT", support))]).any()["requirements"][0].clone();
    let unsaid = ask("unsaid.ink", "");
    assert!(unsaid["status"] == "unknown" && has(&unsaid["undecided"], "does not say what it is") && has(&unsaid["undecided"], "guide"), "{}", pretty(&unsaid));
    let said = ask("said.ink", "(support)");
    assert!(said["status"] == "holds" && !said.to_string().contains("does not say what it is"), "{}", pretty(&said));
}

#[test]
fn a_pinned_column_buckles_where_euler_says() {
    let sc = Scratch::new("st-pinned-column");
    let (e, l, b, t) = (200000.0, 204.0, 7.2, 4.8);
    let truth = |nu: f64, kl: f64| {
        let (i, a, g, kappa) = (b * t * t * t / 12.0, b * t, e / (2.0 * (1.0 + nu)), 10.0 * (1.0 + nu) / (12.0 + 11.0 * nu));
        let pe = kl * kl * e * i / (l * l);
        pe / (1.0 + pe / (kappa * g * a)) / 100.0
    };
    let mut text = String::from("(import \"std\")\n(def part (move (box 204 7.2 4.8) 102 0 0))\n");
    let mut cases = Vec::new();
    for (end, kl) in [("pp", std::f64::consts::PI), ("fp", 4.493409457909064)] {
        for nu in [0.0, 0.3, 0.45] {
            let name = format!("{end}{}", (nu * 100.0) as u32);
            let near = if end == "pp" { "(pivot (at 0 0 0) (axis 0 1 0))" } else { "" };
            text += &format!(
                "(study {name} (shape part) (elastic (E 200000MPa) (nu {nu}))\n  (fix pin (- x 1e-06) {near})\n  (fix roller (- 203.999999 x) (pivot (at 204 0 0) (axis 0 1 0)) (slide 1 0 0))\n  (load push (force -100N 0N 0N) (region (- 203.999999 x)))\n  (res 0.6))\n(require {name} (min-buckling-factor {name} > 0))\n"
            );
            cases.push((name, truth(nu, kl)));
        }
    }
    let d = sc.ink(["require", &sc.model("columns.ink", &text)]).any();
    for (name, want) in cases {
        let a = d["requirements"].as_array().and_then(|r| r.iter().find(|r| r["name"] == name.as_str())).unwrap_or_else(|| panic!("{name}: {}", pretty(&d)));
        let (x, lo, hi) = (n(&a["value"]), n(&a["band"]["low"]), n(&a["band"]["high"]));
        eprintln!("{name}: {x} (band {lo} to {hi}) against {want}");
        let setup = a["setup"].as_str().unwrap();
        assert_eq!(setup.contains("pin mean motion held in x, y and z, free to turn"), name.starts_with("pp"), "{a}");
        assert!(setup.contains("free to slide") && setup.contains("3 supports and loads in all"), "{a}");
        // Engesser/Cowper shear-corrected Euler buckling; 0.5% fixed-pinned tol at nu=0.45 for clamped-face Poisson stiffening.
        let within = if name == "fp45" { 5e-3 } else { 1e-3 };
        assert!((x - want).abs() < within * want && lo < x && x < hi, "{name}: {x} (band {lo} to {hi}) against {want}: {}", pretty(a));
    }
}

#[test]
fn an_elastic_study_balances_moments_as_well_as_forces() {
    let sc = Scratch::new("st-moment-balance");
    let bend = sc.model(
        "bend.ink",
        r#"(import "std")
(study s (shape (move (box 40 6 6) 20 0 0)) (elastic (E 70000MPa) (nu 0.3))
  (fix wall (- x 1)) (load tip (force 0 0 -10N) (region (- 39 x))) (res 2))"#,
    );
    let d = ink(["solve", &bend]);
    let lm = &d["loads"][0]["moment_nmm"];
    let rm = &d["reactions"][0]["moment_nmm"];
    assert!(
        n(&d["moment_imbalance"]) < 1e-6 && n(&d["equilibrium_imbalance"]) < 1e-6 && (n(&lm[1]) - 395.0).abs() < 15.0 && (n(&lm[1]) + n(&rm[1])).abs() < 1e-4,
        "{}",
        pretty(&json!({"imbalance": d["equilibrium_imbalance"], "moment_imbalance": d["moment_imbalance"], "loads": d["loads"], "reactions": d["reactions"]}))
    );
    let twist = sc.model(
        "twist.ink",
        r#"(import "std")
(study s (shape (move (box 40 8 8) 20 0 0)) (elastic (E 70000MPa) (nu 0.3))
  (fix wall (- x 1)) (load t (torque 500N*mm 0 0) (region (- 39 x))) (res 2))"#,
    );
    let d = ink(["solve", &twist]);
    assert!(
        n(&d["moment_imbalance"]) < 1e-6
            && n(&d["equilibrium_imbalance"]) < 1e-6
            && (n(&d["loads"][0]["moment_nmm"][0]) - 500.0).abs() < 1e-3
            && (n(&d["reactions"][0]["moment_nmm"][0]) + 500.0).abs() < 1e-3,
        "{}",
        pretty(&json!({"imbalance": d["equilibrium_imbalance"], "moment_imbalance": d["moment_imbalance"], "loads": d["loads"], "reactions": d["reactions"]}))
    );
    let pull = sc.model(
        "pull.ink",
        r#"(import "std")
(study s (shape (box 40 6 6)) (elastic (E 70000MPa) (nu 0.3))
  (fix wall (+ x 19)) (load end (force 100N 0 0) (region (- x 19))) (res 2))"#,
    );
    let d = ink(["solve", &pull]);
    assert!(
        n(&d["moment_imbalance"]) < 1e-6 && n(&d["equilibrium_imbalance"]) < 1e-6,
        "{}",
        pretty(&json!({"imbalance": d["equilibrium_imbalance"], "moment_imbalance": d["moment_imbalance"], "loads": d["loads"], "reactions": d["reactions"]}))
    );
}

#[test]
fn a_cantilevers_balance_is_independent_of_its_distance_from_the_origin() {
    let sc = Scratch::new("st-translated-balance");
    let solve_at = |x: i32, name: &str| {
        let model = format!(
            "(import \"std\")
(study s (shape (move (box 20 4 4) {x} 0 0)) (elastic (E 70000MPa) (nu 0.3))
   (fix wall (- x {})) (load tip (force 0 0 -10N) (region (- {} x))) (res 1))",
            x - 9,
            x + 9
        );
        let f = sc.model(name, &model);
        ink(["solve", &f])
    };
    let (near, far) = (solve_at(0, "near.ink"), solve_at(1000, "far.ink"));
    for key in ["equilibrium_imbalance", "moment_imbalance"] {
        let (a, b) = (n(&near[key]), n(&far[key]));
        assert!((a - b).abs() < 0.02 * a.max(b) + 2e-12, "{key}: {a:e} at the origin, {b:e} at x = 1000");
    }
    let moment = |r: &Value| n(&r["loads"][0]["moment_nmm"][1]);
    assert!((moment(&far) - moment(&near) - 10_000.0).abs() < 1e-7);
}
