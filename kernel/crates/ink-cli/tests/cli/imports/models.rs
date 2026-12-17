use super::*;

fn band(v: &Value, lo: f64, hi: f64) -> bool {
    let near = |x: &Value, y: f64| x.as_f64().is_some_and(|x| (x - y).abs() < 1e-12);
    near(&v[0], lo) && near(&v[1], hi) && v.as_array().map(Vec::len) == Some(2)
}

const FIT: &str = "(import \"std\")\n(param shaft-d 8 (tol -0.05 0.05))\n(param bore-d 8.05 (tol -0.05 0.05))\n\
(body shaft (shape (cylinder-z (/ shaft-d 2) 10)))\n\
(body sleeve (shape (subtract (cylinder-z 6 14) (cylinder-z (/ bore-d 2) 16))))\n\
(require apart (disjoint (shape-of shaft) (shape-of sleeve)) (accuracy 0.005))\n\
(require gap (value (- bore-d shaft-d) > 0))\n";

#[test]
fn check_lists_each_tolerance_band() {
    let s = Scratch::new("tol-check");
    let d = s.ink(["check", &s.model("tolerances.ink", FIT)]).ok();
    let p = d["params"].as_array().unwrap();
    assert!(
        p.len() == 2 && p[0]["name"] == "shaft-d" && band(&p[0]["band"], 7.95, 8.05) && p[1]["name"] == "bore-d" && band(&p[1]["band"], 8.0, 8.1) && d["warnings"] == json!([]),
        "{}",
        pretty(&d)
    );
}

#[test]
fn a_fit_fails_inside_its_tolerances_with_an_in_band_witness() {
    let s = Scratch::new("tol-fit");
    let d = s.ink(["require", &s.model("tolerances.ink", FIT)]).ok();
    let a = by_name(&d);
    let (apart, gap) = (&a["apart"], &a["gap"]);
    let spans = |s: &Value| s.as_object().map(|o| o.len()) == Some(2) && band(&s["shaft-d"], 7.95, 8.05) && band(&s["bore-d"], 8.0, 8.1);
    let p = |a: &Value, k: &str| a["params"][k].as_f64().unwrap_or(f64::NAN);
    assert!(
        verdict(apart) == "fails"
            && (7.95..=8.05).contains(&p(apart, "shaft-d"))
            && (8.0..=8.1).contains(&p(apart, "bore-d"))
            && p(apart, "shaft-d") > p(apart, "bore-d")
            && spans(&d["param_spans"])
            && spans(&apart["param_spans"]),
        "{}",
        pretty(&d)
    );
    assert!(
        verdict(gap) == "fails" && gap["value"].as_f64().unwrap() <= 0.0 && gap["params"].as_object().unwrap().keys().collect::<Vec<_>>() == ["shaft-d", "bore-d"],
        "{}",
        pretty(gap)
    );
}

#[test]
fn nominal_checks_at_the_values_only() {
    let s = Scratch::new("tol-nominal");
    let d = s.ink(["require", &s.model("tolerances.ink", FIT), "--nominal"]).ok();
    let v: Vec<String> = d["requirements"].as_array().unwrap().iter().map(verdict).collect();
    assert!(v == ["holds", "holds"] && d["param_spans"] == json!({}), "{}", pretty(&d));
}

#[test]
fn param_moves_a_band_ranges_a_param_or_pins_one() {
    let s = Scratch::new("tol-param");
    let tol = s.model("tolerances.ink", FIT);
    let d = s.ink(["require", &tol, "--param", "bore-d=8.15"]).ok();
    assert!(verdict(&d["requirements"][0]) == "holds" && band(&d["param_spans"]["bore-d"], 8.1, 8.2), "a band follows its param's value: {}", pretty(&d));
    let d = s.ink(["require", &tol, "--param", "bore-d=8.15:8.25", "--param", "shaft-d=8:8"]).ok();
    assert!(
        verdict(&d["requirements"][0]) == "holds" && d["param_spans"].as_object().map(|o| o.len()) == Some(1) && band(&d["param_spans"]["bore-d"], 8.15, 8.25),
        "k=lo:hi ranges, k=v:v pins: {}",
        pretty(&d)
    );
}

#[test]
fn a_param_given_twice_or_ranged_for_a_one_value_command_is_refused() {
    let s = Scratch::new("tol-refuse");
    let tol = s.model("tolerances.ink", FIT);
    let e = s.ink(["require", &tol, "--param", "shaft-d=7.9:8", "--param", "shaft-d=8.1:8.1"]).err();
    assert!(e["error"]["message"].as_str().unwrap().contains("shaft-d is given twice"), "{}", pretty(&e));
    let e = s.ink(["bounds", &tol, "--param", "bore-d=8:8.1"]).err();
    assert!(e["error"]["message"].as_str().unwrap().contains("require and interfere"), "{}", pretty(&e));
}

#[test]
fn interfere_covers_a_toleranced_placement() {
    let s = Scratch::new("tol-placed");
    let pl = s.model(
        "placed.ink",
        "(import \"std\")\n(param gap 0.5 (tol -0.8 0.6))\n(body a (shape (box 10 10 10)))\n\
        (assembly root (instance a a) (instance b a (at (move (+ 10 gap) 0 0))))\n",
    );
    let d = s.ink(["interfere", &pl]).ok();
    assert!(d["overlapping_pairs"] == 1 && d["pairs"][0]["params"]["gap"].as_f64().is_some_and(|g| g < 0.0), "{}", pretty(&d));
    let d = s.ink(["interfere", &pl, "--nominal"]).ok();
    assert!(d["overlapping_pairs"] == 0, "at its value the placement is clear: {}", pretty(&d));
}

#[test]
fn check_warns_of_a_toleranced_param_used_at_load_time() {
    let s = Scratch::new("tol-baked");
    let bk = s.model(
        "baked-tol.ink",
        "(import \"std\")\n(param n 3 (tol 0 1))\n(body plate (shape (if (> n 2) (box 10 10 1) (box 5 5 1))))\n\
        (require some (overlaps (shape-of plate) (sphere 1)))\n",
    );
    let d = s.ink(["check", &bk]).ok();
    assert!(warned(&d, &["'n'"]), "{}", pretty(&d));
}

#[test]
fn an_asserts_own_res_is_used_where_finer_than_res_and_says_so() {
    let s = Scratch::new("claim-res");
    let hx = s.model(
        "claim-res.ink",
        "(import \"std\")\n(def hex (extrude-z (polygon (regular-polygon-points 6 4.9975)) -2 2))\n\
        (require tight (subset hex (cylinder-z 5 6)) (res 0.01))\n(require plain (subset hex (cylinder-z 5 6)))\n",
    );
    let d = s.ink(["require", &hx, "--res", "0.02"]).ok();
    let got: Vec<(String, Value, Value)> = d["requirements"].as_array().unwrap().iter().map(|a| (verdict(a), a["res_given"].clone(), a["res_given_by"].clone())).collect();
    assert!(got == [("holds".into(), json!(0.01), json!("require")), ("holds".into(), json!(0.02), json!("--res"))], "{}", pretty(&d));
}

#[test]
fn a_mass_claims_number_is_its_value_and_an_imported_params_default_is_refused_saying_what_to_do() {
    let s = Scratch::new("premise2-docs");
    s.model("a.ink", "(import \"std\")\n(param base-t 5)\n(body plate (shape (box 10 10 base-t)) (attr density 2.7g/cm3))\n");
    let m = s.model("mass.ink", "(import \"a.ink\")\n(require light (integral plate (attr density) < 2))\n(require low (mean plate z (weight (attr density)) < 1))\n");
    let a = by_name(&s.ink(["require", &m]).ok());
    let n = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    let (mass, low) = (n(&a["light"]["value"]), n(&a["low"]["value"]));
    assert!((mass - 1.35).abs() < 0.03 && mass == n(&a["light"]["integral"]["estimate"]) && low.abs() < 0.01 && low == n(&a["low"]["mean"]["estimate"]), "{mass} {low}");
    let b = s.model("b.ink", "(import \"a.ink\")\n(param base-t 3.2)\n");
    let e = s.ink(["check", &b]).err();
    assert!(e["error"]["hint"].as_str().is_some_and(|h| h.ends_with("a.ink\" (base-t V))")), "{}", pretty(&e));
}

const DESIGN: &str = "(import \"std\")\n(param base-t 5mm (tol -0.1 0.1))\n(def reach (ranged 0 1))\n(def w 3)\n\
(body plate (shape (box 10 10 base-t)))\n(require thin (value base-t < 4))\n\
";

#[test]
fn an_imports_value_is_its_params_default_for_the_whole_load() {
    let num = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    let s = Scratch::new("import-values");
    let ink = |args: &[&str]| s.ink(args).cwd(&s);
    s.model("a.ink", DESIGN);
    s.model("b.ink", "(import \"a.ink\" (base-t 3.2mm))\n");
    let b = "b.ink";
    let a = by_name(&ink(&["require", b, "--imports"]).ok());
    assert!(a["thin"]["status"] == "holds" && band(&a["thin"]["param_spans"]["base-t"], 3.1, 3.3), "{}", pretty(&a["thin"]));
    let top = ink(&["eval", b, "--target", "plate", "--points", "[[0,0,0]]"]).ok();
    assert!((num(&records(&top["targets"][0]["results"])[0]["value"]) + 1.6).abs() < 1e-9, "the plate is 3.2 thick: {}", pretty(&top));
    let c = ink(&["check", b, "--imports"]).ok();
    let param = |name: &str| c["params"].as_array().unwrap().iter().find(|p| p["name"] == name).cloned().unwrap_or_else(|| panic!("{name}: {}", pretty(&c)));
    let base = param("base-t");
    assert!(base["default"] == 3.2 && base["written"] == 5.0 && base["set_at"] == "b.ink:1", "{}", pretty(&base));
    let a = by_name(&ink(&["require", b, "--imports", "--param", "base-t=4.5mm"]).ok());
    assert!(a["thin"]["status"] == "fails" && a["thin"]["value"] == 4.5, "{}", pretty(&a["thin"]));
    s.model("two.ink", "(import \"a.ink\" (base-t 0.125in (tol 0 0.2mm)))\n(import \"a.ink\" as thin (base-t 2mm))\n");
    let a = by_name(&ink(&["require", "two.ink", "--imports"]).ok());
    assert!(band(&a["thin"]["param_spans"]["base-t"], 3.175, 3.375), "{}", pretty(&a["thin"]));
    assert!(band(&a["thin.thin"]["param_spans"]["thin.base-t"], 1.9, 2.1), "{}", pretty(&a["thin.thin"]));
    s.model(
        "pass.ink",
        "(param t0 3.2mm)
(import \"a.ink\" as q (base-t t0))
",
    );
    let a = by_name(&ink(&["require", "pass.ink", "--imports", "--param", "t0=4.5mm"]).ok());
    assert!(a["q.thin"]["status"] == "fails" && a["q.thin"]["value"] == 4.5, "{}", pretty(&a["q.thin"]));
}

fn import_refused(src: &str) -> (String, u64) {
    let s = Scratch::new("import-units");
    s.model("a.ink", "(import \"std\")\n(param p 5mm)\n");
    s.model("m.ink", src);
    let e = s.ink(["check", "m.ink"]).cwd(&s).err();
    (e["error"]["message"].as_str().unwrap_or("").to_string(), e["error"]["at"]["line"].as_u64().unwrap_or(0))
}

#[test]
fn an_imports_band_is_said_in_its_params_quantity() {
    let (e, line) = import_refused("\n(import \"a.ink\" (p 3 (tol -1MPa 1MPa)))\n");
    assert!(e.contains("a.ink's p takes a length") && e.contains("MPa is a pressure") && line == 2, "{e} (line {line})");
}

#[test]
fn a_repeated_imports_value_is_said_in_its_params_quantity() {
    let (e, line) = import_refused("(import \"a.ink\" (p 3mm))\n(import \"a.ink\" (p 3MPa))\n");
    assert!(e.contains("a.ink's p takes a length") && e.contains("MPa is a pressure") && line == 2, "{e} (line {line})");
    let s = Scratch::new("repeat-bare-import");
    s.model("a.ink", "(param p 1)");
    s.model("m.ink", r#"(import "a.ink" (p 3)) (import "a.ink" (p 3))"#);
    s.ink(["check", "m.ink", "--param", "p=4mm"]).cwd(&s).ok();
}

#[test]
fn an_imports_value_is_refused_where_the_load_cannot_give_it() {
    let s = Scratch::new("import-values-refused");
    let ink = |args: &[&str]| s.ink(args).cwd(&s);
    s.model("a.ink", DESIGN);
    s.model("b.ink", "(import \"a.ink\" (base-t 3.2mm))\n");
    s.model("c.ink", "(import \"std\")\n(param base-t 5)\n");
    s.model("via.ink", "(import \"c.ink\")\n");
    let refused = |src: &str| {
        s.model("m.ink", src);
        let e = ink(&["check", "m.ink"]).err();
        let e = &e["error"];
        (format!("{} | {}", e["message"].as_str().unwrap_or(""), e["hint"].as_str().unwrap_or("")), e["at"]["line"].as_u64().unwrap_or(0))
    };
    for (src, says, line) in [
        ("(import \"b.ink\")\n(import \"a.ink\" (base-t 2.5))\n", "a.ink's base-t is already 3.2mm, set by b.ink:1; this import asks 2.5", 2),
        ("(import \"b.ink\")\n(import \"a.ink\" (base-t 2.5))\n", "(import \"a.ink\" as NS (base-t 2.5))", 2),
        ("(import \"a.ink\")\n(import \"a.ink\" (base-t 2.5))\n", "a.ink was read at m.ink:1 with base-t 5mm | give the value at a.ink's first import (m.ink:1)", 2),
        ("\n(import \"a.ink\" (base-t 3psi))\n", "a.ink's base-t takes a length", 2),
        ("(import \"a.ink\" (reach 0.5))\n", "'reach' is a (ranged ...), a range of the question: an import sets params", 1),
        ("(import \"a.ink\" (w 2))\n", "'w' is a def, not a param", 1),
        ("(import \"a.ink\" (bse-t 2))\n", "a.ink has no param 'bse-t' | did you mean 'base-t'?", 1),
        ("(import \"via.ink\" (base-t 2mm))\n", "base-t is c.ink's: import c.ink with it, before via.ink", 1),
    ] {
        let (e, at) = refused(src);
        assert!(e.contains(says) && at == line, "{src}: {e} (line {at})");
    }
    s.model("same.ink", "(import \"b.ink\")\n(import \"a.ink\" (base-t 3.2mm))\n(import \"a.ink\")\n");
    assert!(by_name(&ink(&["require", "same.ink", "--imports"]).ok())["thin"]["status"] == "holds");
}

#[test]
fn import_identity_text_cases_and_defaults() {
    let s = Scratch::new("import-text");
    s.model("variant.ink", r#"(param mode "A" (cases "BB"))"#);
    let d = s
        .ink([
            "require",
            &s.model(
                "paired.ink",
                r#"
        (import "variant.ink" as left)
        (import "variant.ink" as right)
        (require same-size (value (abs (- (len (char-codes left.mode)) (len (char-codes right.mode)))) < 1))"#,
            ),
        ])
        .ok();
    let cases = d["requirements"][0]["cases"].as_array().unwrap();
    assert_eq!(cases.iter().filter(|r| r["status"] == "fails" && r["value"] == 1.0).count(), 2, "{d}");
    s.model("label.ink", r#"(param label "STOP")"#);
    let d = s
        .ink([
            "require",
            &s.model(
                "labels.ink",
                r#"
        (import "label.ink" as first (label "OK"))
        (import "label.ink" as second)
        (require fits (value (len (char-codes second.label)) <= 2))"#,
            ),
        ])
        .ok();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert_eq!(d["requirements"][0]["value"], 4.0);
}

#[test]
fn import_identity_motion_span() {
    let s = Scratch::new("import-motion");
    s.model("travel.ink", "(param duration 10) (require safe (value t < 2s)) (t-span 0 duration)");
    let m = s.model("spans.ink", r#"(import "travel.ink" as long (duration 10s)) (import "travel.ink" as short (duration 1s))"#);
    let d = by_name(&s.ink(["require", &m, "--imports"]).ok());
    assert_eq!(d["long.safe"]["status"], "fails");
    let witness = d["long.safe"]["value"].as_f64().unwrap();
    assert!((2.0..=10.0).contains(&witness));
    assert_eq!(d["long.safe"]["t"], witness);
    assert_eq!(d["long.safe"]["motion"]["span"], json!([0.0, 10.0]));
    assert_eq!(d["short.safe"]["status"], "holds");
    assert_eq!(d["short.safe"]["motion"]["span"], json!([0.0, 1.0]));
    let c = s.ink(["check", &m, "--load"]).ok();
    assert_eq!(c["import_t_spans"][s.path("travel.ink")], json!({"long":[0.0,10.0], "short":[0.0,1.0]}));
    let limited = by_name(&s.ink(["require", &m, "--imports", "--t-span", "0:1"]).ok());
    assert_eq!(limited["long.safe"]["status"], "holds");
}

#[test]
#[cfg(unix)]
fn import_identity_relative_data_through_a_symlink() {
    let s = Scratch::new("import-reader");
    s.model("small/dimensions.json", r#"{"radius":2}"#);
    s.model("large/dimensions.json", r#"{"radius":5}"#);
    s.model("large/reader.ink", r#"(def radius (get (read-json "dimensions.json") "radius"))"#);
    std::os::unix::fs::symlink("../large/reader.ink", s.join("small/reader.ink")).unwrap();
    let d = s
        .ink([
            "require",
            &s.model(
                "fit.ink",
                r#"
        (import "small/reader.ink" as small) (import "large/reader.ink" as large)
        (require drawing-limit (value large.radius <= 4)) (require small-limit (value small.radius <= 4))"#,
            ),
        ])
        .ok();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert_eq!(d["requirements"][0]["value"], 5.0);
    assert_eq!(by_name(&d)["small-limit"]["status"], "holds");
    assert_eq!(by_name(&d)["small-limit"]["value"], 2.0);
    let m = s.model("ambiguous.ink", r#"(import "small/reader.ink") (import "large/reader.ink") (require drawing-limit (value radius <= 4))"#);
    assert!(s.ink(["require", &m]).err()["error"]["message"].as_str().unwrap().contains("different directory"));
}

#[test]
fn import_identity_lexical_frame() {
    let s = Scratch::new("lexical-frame");
    s.model("ref.ink", "(body base (shape 1) (frame datum (at (move 20 0 0)))) (fn origin-of-base () (frame-of base datum))");
    let caller = |instance: &str| {
        s.model(
            "caller.ink",
            &format!(
                r#"
        (import "ref.ink" as ref) (body block (shape 1) (frame datum (at)))
        (assembly jig (instance {instance} block (at)) (instance located block (ref.origin-of-base)))
        (require near-zero (value (nth (get (frame-of jig/located) "origin") 0) < 1))"#
            ),
        )
    };
    let e = s.ink(["require", &caller("base")]).err();
    assert!(e["error"]["message"].as_str().unwrap().contains("ambiguous frame"), "{e}");
    let d = s.ink(["require", &caller("other")]).ok();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert_eq!(d["requirements"][0]["value"], 20.0);
}

#[test]
fn import_identity_nested_loop_names() {
    let s = Scratch::new("nested-loop-names");
    let d = s
        .ink([
            "require",
            &s.model(
                "pattern.ink",
                r#"
        (import "std") (body pin-2 (shape (sphere 1))) (body pin-12 (shape 1))
        (for i (vec 1) (for i2 (vec 2) (require no-pin (empty (shape-of pin-$i2)))))"#,
            ),
        ])
        .ok();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert_eq!(d["requirements"][0]["claim"], "(empty (shape-of pin-2))");
}

#[test]
fn import_identity_generated_joint_claims_follow_the_argument_site() {
    let s = Scratch::new("joint-span");
    s.model("driver.ink", "(t-span 0 1s) (body b (shape 1)) (assembly (driver (v 1)) (instance m b (at) (slide x (* v (/ t 1s))) (limits 0 2)))");
    let m = s.model("main.ink", r#"(import "driver.ink" as ref) (t-span 0 10s) (assembly root (instance d (ref.driver 1)))"#);
    let d = by_name(&s.ink(["require", &m, "--imports"]).ok());
    assert_eq!(d["limits:ref.driver/m"]["status"], "holds");
    assert_eq!(d["limits:root/d/m"]["status"], "fails");
    assert_eq!(d["limits:root/d/m"]["motion"]["span"], json!([0.0, 10.0]));
    let own = s.ink(["require", &m]).ok();
    assert_eq!(own["imported_not_run"], 1);
    assert_eq!(own["requirements"].as_array().unwrap().len(), 1);
    assert_eq!(by_name(&own)["limits:root/d/m"]["status"], "fails");
    let same = by_name(&s.ink(["require", &m, "--imports", "--t-span", "0:1"]).env("INK_NO_CACHE", "1").ok());
    assert_eq!(same["limits:root/d/m"]["status"], "holds");
    assert_eq!(same["limits:root/d/m"]["cached"], true);
}

#[test]
fn import_identity_function_objects_and_cached_fields_are_lexical() {
    let s = Scratch::new("lexical-objects");
    s.model("field.ink", "(param k 1) (def f k) (fn get-f () (shape-of f))");
    let m = s.model(
        "fields.ink",
        r#"(import "field.ink" as a) (import "field.ink" as b (k 5))
        (require small (value (a.get-f) < 2)) (require large (value (b.get-f) < 2))"#,
    );
    let d = by_name(&s.ink(["require", &m]).ok());
    assert_eq!(d["small"]["status"], "holds");
    assert_eq!(d["large"]["status"], "fails");
    assert_eq!(d["large"]["value"], 5.0);
    s.model("hidden.ink", "(fn field () (shape-of unimported))");
    let m = s.model("hidden-caller.ink", r#"(import "hidden.ink" as h) (body unimported (shape 1)) (require hidden (empty (h.field)))"#);
    let e = s.ink(["require", &m]).err();
    assert!(e["error"]["message"].as_str().unwrap().contains("outside this file's scope"), "{e}");
}

#[test]
fn import_identity_loop_shadowing_and_literal_dollars() {
    let s = Scratch::new("loop-shadowing");
    let m = s.model(
        "nested.ink",
        r#"
        (for i (vec 1) (for i (vec (+ i 1)) (for i-tag (vec 9)
            (require v-$i-$i-tag (value (+ i i-tag) > 10)))))
        (for word (vec "$j") (for j (vec "X") (require literal (value (len (char-codes "$word$j")) > 2))))"#,
    );
    let d = by_name(&s.ink(["require", &m]).ok());
    assert_eq!(d["v-2-9"]["value"], 11.0);
    assert_eq!(d["literal"]["value"], 3.0);
}

#[test]
fn import_identity_plain_repeat_keeps_its_cases() {
    let s = Scratch::new("repeat-cases");
    s.model("part.ink", r#"(param mode "A" (cases "BB" "C"))"#);
    let m = s.model(
        "main.ink",
        r#"(import "part.ink" (mode "A")) (import "part.ink" (mode "A"))
        (require too-short (value (len (char-codes mode)) < 2))"#,
    );
    let d = s.ink(["require", &m]).ok();
    assert_eq!(d["requirements"][0]["value"], 1.0);
    assert_eq!(d["cases"], json!([{"mode":"BB"},{"mode":"C"}]));
    assert_eq!(
        d["requirements"][0]["cases"],
        json!([{"case":{"mode":"BB"},"status":"fails","value":2.0,"accuracy":0.0},{"case":{"mode":"C"},"status":"holds","value":1.0,"accuracy":0.0}])
    );
}

#[test]
fn import_identity_names_with_colons_cannot_select_a_caller_binding() {
    let s = Scratch::new("private-names");
    for name in ["fixture:limit", "file:1:limit", "limit"] {
        s.model("child.ink", &format!("(fn read () {name})"));
        let m = s.model("caller.ink", r#"(def fixture:limit 1) (def limit 1) (import "child.ink" as child) (require leaked (value (child.read) < 2))"#);
        let e = s.ink(["require", &m]).err();
        assert!(e["error"]["message"].as_str().unwrap().contains("unknown name"), "{e}");
    }
    s.model("child.ink", "(def fixture:limit 5) (fn read () fixture:limit)");
    let m = s.model("caller.ink", r#"(def fixture:limit 1) (import "child.ink" as child) (require fits (value (child.read) < 2))"#);
    let d = s.ink(["require", &m]).ok();
    assert_eq!(d["requirements"][0]["status"], "fails");
    assert_eq!(d["requirements"][0]["value"], 5.0);
}

#[test]
fn import_identity_body_and_field_targets_keep_the_written_name() {
    let s = Scratch::new("body-and-field");
    s.model("part.ink", "(body shape (shape 1)) (def part.shape -1) (fn body-value () (shape-of shape)) (fn field-value () (shape-of part.shape))");
    let m = s.model("caller.ink", r#"(import "part.ink" as part) (require body-empty (empty (part.body-value))) (require field-empty (empty (part.field-value)))"#);
    let d = by_name(&s.ink(["require", &m]).ok());
    assert_eq!(d["body-empty"]["status"], "holds");
    assert_eq!(d["field-empty"]["status"], "fails");
}

#[test]
fn import_identity_a_function_cannot_silently_move_a_part() {
    let s = Scratch::new("frame-argument");
    let bodies = "(body base (shape 1) (frame top (at (move 0 0 5)))) (body pin (shape 1))";
    let bad = s.model(
        "bad.ink",
        &format!(
            "{bodies} (fn on-top () (frame-of base top))
        (assembly jig (instance base base (at (move 100 0 0))) (instance p pin (on-top)))"
        ),
    );
    let e = s.ink(["check", &bad, "--load"]).err();
    let msg = e["error"]["message"].as_str().unwrap();
    assert!(msg.contains("ambiguous frame") && msg.contains("base") && msg.contains("Pass the frame as an argument"), "{msg}");
    let good = s.model(
        "good.ink",
        &format!(
            r#"{bodies} (def file-top (frame-of base top)) (fn on-top (f) f)
        (assembly jig (instance base base (at (move 100 0 0)))
          (instance p pin (on-top (frame-of base top))) (instance q pin (on-top file-top)))
        (require placed (value (nth (get (frame-of jig/p) "origin") 0) > 50))
        (require local (value (nth (get (frame-of jig/q) "origin") 0) > 50))"#
        ),
    );
    let d = by_name(&s.ink(["require", &good]).ok());
    assert_eq!(d["placed"]["status"], "holds");
    assert_eq!(d["placed"]["value"], 100.0);
    assert_eq!(d["local"]["status"], "fails");
    assert_eq!(d["local"]["value"], 0.0);
}

#[test]
fn import_identity_a_default_argument_cannot_silently_move_a_part() {
    let s = Scratch::new("frame-default");
    let holder = "(body base (shape 1) (frame top (at (move 0 0 5))))
        (body pin (shape 1))
        (assembly (holder (f (frame-of base top))) (instance p pin f))";
    let assert_position = r#"(require placed (value (nth (get (frame-of jig/h/p) "origin") 0) > 50))"#;
    let m = s.model(
        "default.ink",
        &format!(
            "{holder}
        (assembly jig (instance base base (at (move 100 0 0))) (instance h (holder))) {assert_position}"
        ),
    );
    let e = s.ink(["require", &m]).err();
    let msg = e["error"]["message"].as_str().unwrap();
    assert!(msg.contains("ambiguous frame") && msg.contains("rename instance 'base'"), "{msg}");

    for (instance, args, x, status) in [("placed-base", "", 0.0, "fails"), ("base", "(frame-of base top)", 100.0, "holds")] {
        let good = s.model(
            "explicit.ink",
            &format!(
                "{holder}
            (assembly jig (instance {instance} base (at (move 100 0 0))) (instance h (holder {args}))) {assert_position}"
            ),
        );
        let d = by_name(&s.ink(["require", &good]).ok());
        assert_eq!(d["placed"]["status"], status);
        assert_eq!(d["placed"]["value"], x);
    }
}

#[test]
fn import_identity_diamond_and_nested_copies_with_cold_warm_and_disabled_cache() {
    let s = Scratch::new("import-diamond");
    s.model(
        "part.ink",
        r#"(import "std") (param label "A")
        (def width (len (char-codes label))) (body b (shape (box 12 12 width)))
        (require short (value width < 2)) (require walls (min-thickness (shape-of b) > 2) (res 0.25))"#,
    );
    s.model("left.ink", r#"(import "part.ink" as shared) (import "part.ink" as narrow)"#);
    s.model("right.ink", r#"(import "./part.ink" as shared) (import "part.ink" as wide (label "LONG"))"#);
    s.model("pair.ink", r#"(import "left.ink") (import "right.ink")"#);
    let m = s.model("main.ink", r#"(import "pair.ink" as pair)"#);
    for mode in ["cold", "warm", "disabled"] {
        let cmd = s.ink(["require", &m, "--imports"]).env("XDG_CACHE_HOME", s.path("cache"));
        let d = if mode == "disabled" { cmd.env("INK_NO_CACHE", "1") } else { cmd.env_remove("INK_NO_CACHE") }.ok();
        let rows = by_name(&d);
        assert_eq!(rows.len(), 6, "{d}");
        for (ns, width, short, walls) in [("shared", 1.0, "holds", "fails"), ("narrow", 1.0, "holds", "fails"), ("wide", 4.0, "fails", "holds")] {
            let short_row = &rows[&format!("pair.{ns}.short")];
            assert_eq!(short_row["status"], short);
            assert_eq!(short_row["value"], width);
            let wall = &rows[&format!("pair.{ns}.walls")];
            assert_eq!(wall["status"], walls, "{wall}");
            if mode == "warm" {
                assert_eq!(wall["cached"], true, "{wall}");
            }
        }
    }
}

#[test]
fn import_identity_own_omits_a_failing_configured_import() {
    let s = Scratch::new("own-configured-import");
    let part = s.model("part.ink", r#"(param mode "A") (require short (value (len (char-codes mode)) < 2))"#);
    let caller = s.model("caller.ink", r#"(import "part.ink" as b (mode "BB")) (require supplied (value (len (char-codes b.mode)) > 0))"#);
    assert_eq!(s.ink(["require", &part]).ok()["all_proven"], true);
    let own = s.ink(["require", &caller]).ok();
    assert_eq!(own["all_proven"], true);
    assert_eq!(own["imported_not_run"], 1);
    assert_eq!(by_name(&own).keys().collect::<Vec<_>>(), ["supplied"]);
    let full = by_name(&s.ink(["require", &caller, "--imports"]).ok());
    assert_eq!(full["b.short"]["status"], "fails");
    assert_eq!(full["b.short"]["value"], 2.0);
}

#[test]
fn a_mass_claim_states_the_bounds_that_decided_it_beside_its_estimate() {
    let s = Scratch::new("require-integral-bounds");
    let m = s.model(
        "ball.ink",
        r#"(import "std")
(body ball (shape (sphere 10)) (attr density 2.7g/cm3))
(require loose (integral ball (attr density) < 20))
(require heavy (integral ball (attr density) < 5))
(require low (mean ball z (weight (attr density)) < 4))
"#,
    );
    let a = by_name(&s.ink(["require", &m]).ok());
    let n = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    let mass = 0.0027 * 4.0 / 3.0 * std::f64::consts::PI * 1000.0;
    for (name, held) in [("loose", true), ("heavy", false)] {
        let (r, limit) = (&a[name], if held { 20.0 } else { 5.0 });
        let (lo, hi) = (n(&r["value_bounds"][0]), n(&r["value_bounds"][1]));
        assert!(r["strength"] == "proven" && r["value"] == r["integral"]["estimate"] && r["value_bounds"] == r["integral"]["bounds"], "{}", pretty(r));
        assert!((lo..=hi).contains(&mass) && lo < hi && if held { hi < limit } else { lo > limit }, "{name}: {mass} in {lo}..{hi} against {limit}: {}", pretty(r));
    }
    let low = &a["low"];
    let (lo, hi, w) = (n(&low["value_bounds"][0]), n(&low["value_bounds"][1]), &low["weight"]["bounds"]);
    assert!((lo..=hi).contains(&0.0) && hi < 4.0 && low["value_bounds"] == low["mean"]["bounds"], "{}", pretty(low));
    assert!((n(&w[0])..=n(&w[1])).contains(&mass), "{}", pretty(low));
}

#[test]
fn a_motion_does_not_publish_a_single_instants_mass_or_mean_bounds() {
    let s = Scratch::new("require-moving-bounds");
    let m = s.model(
        "varying.ink",
        r#"(import "std")
(t-span 0 1s)
(body ball (shape (sphere (+ 5 (/ t 1s)))) (attr density 2.7g/cm3))
(require light (integral ball (attr density) < 20))
(require low (mean ball z (weight (attr density)) < 4))
"#,
    );
    let a = by_name(&s.ink(["require", &m]).ok());
    for (name, kind) in [("light", "integral"), ("low", "mean")] {
        let row = &a[name];
        assert!(row["motion"].is_object() && row[kind]["estimate"].is_number(), "{}", pretty(row));
        assert!(row.get("value_bounds").is_none() && row[kind].get("bounds").is_none() && row["weight"].get("bounds").is_none(), "{}", pretty(row));
    }
}
