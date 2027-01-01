use super::*;
use serde_json::json;

#[test]
fn a_load_at_or_below_break_needs_a_working_limit() {
    let s = Scratch::new("require-break");
    s.model(
        "limits.json",
        r#"{
      "break":{"sizes":true,"reject-above":[{"read":"load"},{"number":2250,"unit":"N"}],"from":"breaking test"},
      "relation":{"sizes":true,"ordered":[{"read":"load"},{"read":"preload"}],"from":"design"}
    }"#,
    );
    let m = s.model(
        "load.ink",
        r#"(import "std")
(param factor 1)
(def demand -1800N)
(body pin (shape (box 1 1 1)) (attr ratings (read-json "limits.json")))
(assembly root (instance p pin (fact load (* factor (abs demand))) (fact preload 4000N)))
(require shear (within-ratings root))"#,
    );
    for d in [s.ink(["require", &m]).any(), s.ink(["check", &m, "--stage", "proof"]).any()] {
        let detail = d["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "requirements").unwrap()["detail"].as_str().unwrap();
        assert!(detail.contains("no working limit") && !detail.contains("Every requirement"), "{d}");
    }
    let over = s.ink(["require", &m, "--param", "factor=2"]).any();
    assert_eq!(over["requirements"][0]["verdict"], "no", "{over}");
    s.model(
        "working.json",
        r#"{
      "break":{"sizes":true,"reject-above":[{"read":"load"},{"number":2250,"unit":"N"}],"from":"breaking test"},
      "working":{"sizes":true,"working-limit":[{"read":"load"},{"number":1900,"unit":"N"}],"from":"maker's sheet"}
    }"#,
    );
    let safe = s.model("safe.ink", &std::fs::read_to_string(&m).unwrap().replace("limits.json", "working.json"));
    let yes = s.ink(["require", &safe]).ok();
    assert_eq!(yes["requirements"][0]["verdict"], "yes", "{yes}");
    assert_eq!(yes["requirements"][0]["rests_on"][0]["from"], "maker's sheet", "{yes}");
}

#[test]
fn a_proven_dimension_does_not_certify_the_mechanism() {
    let s = Scratch::new("require-scope");
    let m = s.model(
        "iris.ink",
        r#"(import "std")
(body leaf (shape (box 30 10 1)))
(assembly root (instance a leaf) (instance b leaf (at (rot-z 60))))
(require thin (value 1 < 2))"#,
    );
    let checks = s.ink(["require", &m]).ok();
    assert_eq!(checks["all_proven"], true);
    assert!(checks["verification_scope"].as_str().unwrap().contains("only the requested requirements"));
    assert_eq!(s.ink(["interfere", &m]).ok()["overlapping_pairs"], 1);
}

#[test]
fn proof_follow_up_keeps_the_question() {
    let s = Scratch::new("proof-follow-up");
    let fit = s.model("fit.ink", "(param stock 12) (param offset 0) (require fits (value (+ stock offset) <= 12.25))");
    let answer = s.ink(["require", &fit, "--param", "offset=-0.01", "--param", "stock=11.8:12.3", "--require-proven"]).ok();
    assert_eq!(answer["verdict"], "failed");
    assert_eq!(answer["next"], format!("ink check {fit} --stage proof --param offset=-0.01 --param stock=11.8:12.3 --require-proven"));

    let moving = s.model(
        "travel.ink",
        r#"(import "std")
(body pin (shape (box 2 2 2)))
(assembly root (instance a pin (at) (slide x (* (/ t 1s) 40))) (instance b pin (at (move 13 0 0))))"#,
    );
    for answer in [s.ink(["interfere", &moving]).ok(), s.ink(["interfere", &moving, "--t-span", "0:1"]).ok()] {
        let next = answer["next"].as_str().unwrap();
        assert!(next.contains("t-span") && !next.contains("ink check"), "{next}");
    }
}

#[test]
fn proof_follow_up_preserves_the_build_when_expanding_a_part_check() {
    let s = Scratch::new("proof-of-build");
    let model = r#"(import "std")
(param pitch 4mm)
(param shift 0mm)
(body pin (shape (box 4 3 3)))
(assembly root (instance a pin) (instance b pin (at (move (+ pitch shift) 0 0))))"#;
    let file = s.model("pins.ink", model);
    let params = ["--param", "pitch=0.4cm", "--param", "shift=-1mm", "--require-proven"];
    let args = |stage: &str| s.ink([&["check", &file, "--stage", stage, "--target", "root/a"][..], &params].concat()).any();
    let edit = args("edit");
    let part = args("proof");
    let whole = format!("ink check {file} --stage proof {}", params.join(" "));
    assert_eq!(edit["next_action"], format!("ink check --target root/a {file} --stage proof {}", params.join(" ")));
    assert_eq!(part["next_action"], whole);
    assert!(part["covered"]["note"].as_str().unwrap().ends_with(&whole), "{part}");
    assert_eq!(s.ink(["check", &file, "--stage", "proof"]).ok()["verdict"], "passed");
    let full = s.ink([&["check", &file, "--stage", "proof"][..], &params].concat()).any();
    assert_eq!(full["checks"]["clearance"]["overlapping_pairs"], 1, "{full}");

    let spaced = s.model("two pins.ink", model);
    let advice = s.ink(["check", &spaced, "--stage", "edit", "--param", "shift=0mm"]).any();
    let next = advice["next_action"].as_str().unwrap();
    assert!(!next.contains("ink check") && next.contains("--param"), "{next}");
}

// The public kernel has no catalog. In the full checkout also check the real part,
// even if its individual file is missing.
fn with_catalog(local: String, part: &str) -> Vec<String> {
    let mut models = vec![local];
    if std::fs::exists(root("../catalog/parts")).unwrap() {
        models.push(root(&format!("../catalog/parts/{part}")));
    }
    models
}

/// Two flanges 3.81 mm apart, asked for 3.8: how far each goes tells it at once, and a search by cells does not.
#[test]
fn two_parts_whose_boxes_are_far_enough_apart_are_clear() {
    let s = Scratch::new("flange-gap");
    let joint = s.model(
        "joint.ink",
        r#"(import "std")
(body flange (shape (revolve-z (polygon (vec (vec 12 0) (vec 20 0) (vec 20 -3) (vec 14 -5) (vec 14 -20) (vec 12 -20))))))
(body blank (shape (revolve-z (polygon (vec (vec 0 0) (vec 20 0) (vec 20 3) (vec 14 5) (vec 0 5))))))
(assembly joint (instance a flange) (instance b blank (at (move 0 0 3.81))))
(require flange-gap (clearance (shape-of joint/a) (shape-of joint/b) 3.8))"#,
    );
    for model in with_catalog(joint, "vacuum/KF25WNC.ink") {
        let checks = ink(["require", &model, "--name", "flange-gap"]);
        assert_eq!(checks["all_yes"], true, "{}", pretty(&checks));
        assert_eq!(checks["all_proven"], true, "{}", pretty(&checks));
    }
}

/// A box whose field is twice its distance, grown 1 mm: `(offset-shape f d)` says everything within 1 of it, and
/// builds f - d, which reaches half as far. A probe 0.75 mm off the face is within 1 mm of the box and outside
/// what was built, so neither answer about it is proven, and each says why. Grown from the box itself, it is.
#[test]
fn an_offset_of_a_field_not_shown_to_be_a_distance_is_never_proven() {
    let s = Scratch::new("require-offset");
    let grown = |shape: &str| {
        let m = s.model(
            "offset.ink",
            &format!(
                r#"(import "std")
(def grown (offset-shape {shape} 1))
(body grown (shape grown))
(require probe-inside-grown (subset (probe 5.75 0 0) grown))
(require probe-not-in-grown (disjoint grown (probe 5.75 0 0)))
(require apart (clearance (box 10 10 10) (move (box 1 1 1) 6.6 0 0) 1))"#
            ),
        );
        s.ink(["require", &m]).any()
    };
    let row = |d: &serde_json::Value, name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    let d = grown("(* 2 (box 10 10 10))");
    assert_eq!(d["all_proven"], false, "{d}");
    let out = row(&d, "probe-not-in-grown");
    assert!(out["verdict"] == "yes" && out["strength"] == "estimated", "{out}");
    let said = out["notes"].as_array().unwrap().iter().filter_map(|n| n.as_str()).find(|n| n.contains("offset")).unwrap_or_else(|| panic!("{out}")).to_string();
    assert!(said.contains("(offset-shape (* 2 (box 10 10 10)) 1)") && said.contains("within 0.4999"), "{said}");
    assert_eq!(row(&d, "probe-inside-grown")["strength"], "estimated", "{d}");
    // A claim that does not read the offset is untouched.
    assert_eq!(row(&d, "apart")["strength"], "proven to its accuracy", "{d}");

    let d = grown("(box 10 10 10)");
    let inside = row(&d, "probe-inside-grown");
    assert!(inside["verdict"] == "yes" && inside["strength"] == "proven", "{inside}");
    assert!(!inside["notes"].to_string().contains("offset not shown"), "{inside}");
}

/// Audit P1-3: an offset of a union grows exactly and shrinks only to within its slope, and this one's amount runs
/// from 1 at t = 0 to -1 at t = 1 s. Asked where it grows, the claim is proven; at --t 1s, or over a span past
/// 0.5 s, it shrinks, and the claim is not, though it used to be, judged at the load's moment.
#[test]
fn an_offset_is_judged_at_the_moment_or_span_asked() {
    let s = Scratch::new("require-offset-moment");
    let m = s.model(
        "moment.ink",
        r#"(import "std")
(def grown (offset-shape (min (box 10 10 10) (move (box 10 10 10) 5 0 0)) (- 1 (* 2 (/ t 1s)))))
(body a (shape grown))
(body b (shape (move (box 2 2 2) 12 0 0)))
(require clear (disjoint (shape-of a) (shape-of b)))"#,
    );
    let asked = |cmd: &str, at: &[&str]| Ink::new([cmd, m.as_str()].iter().chain(at)).any();
    for (at, proven) in [(&["--t", "0.25s"][..], true), (&["--t-span", "0s,0.4s"], true), (&["--t", "1s"], false), (&["--t-span", "0s,1s"], false)] {
        let row = &asked("require", at)["requirements"][0];
        let noted = row["notes"].to_string().contains("(offset-shape (min (box 10 10 10)");
        assert!(row["verdict"] == "yes" && row["strength"].as_str().unwrap().starts_with("proven") == proven && noted != proven, "{at:?}: {row}");
        assert_eq!(asked("interfere", at)["verdict"], if proven { "passed" } else { "incomplete" }, "{at:?}");
    }
}

const MODEL: &str = r#"(import "std")
(def w (ranged 4 6))
(body ball (shape (sphere 4)))
(require apart (disjoint (shape-of ball) (move 20 0 0 (sphere 4))) (accuracy 0.01))
(require wide (value w > 3))
(require narrow (value w > 5))
(require early (value t < 1s))
(require plain (value 2 > 1))
"#;

#[test]
fn a_files_requirements_are_answered_as_rows_and_in_words() {
    let s = Scratch::new("require");
    let m = s.model("m.ink", MODEL);
    let d = Ink::new(["require", &m]).any();
    assert_eq!(d["sources"], ink(["check", &m])["sources"]);
    assert_eq!(d["sources"].as_str().unwrap().len(), 32);
    assert!(d["ok"] == true && d["all_yes"] == false && d["counts"] == json!({"yes": 4, "no": 1}) && d["all_proven"] == false, "{d}");
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.iter().map(|r| r["name"].as_str().unwrap()).collect::<Vec<_>>(), ["apart", "wide", "narrow", "early", "plain"]);
    assert_eq!([1, 2, 3].map(|i| rows[i]["proven"].as_bool()), [Some(true), Some(false), Some(false)]);
    let wide = &rows[1];
    let story = json!({"verdict": "yes", "strength": "proven", "covers": {"w": "every value"}, "from": format!("{m}:5"), "notes": ["(value w > 3)"]});
    assert!(story.as_object().unwrap().iter().all(|(k, v)| wide[k] == *v), "{wide}");
    assert!(wide["status"] == "holds" && wide["accuracy"] == 0.0 && wide["bounds_over_scope"] == json!([4.0, 6.0]) && wide["claim"] == "(value w > 3)", "{wide}");
    assert!(rows[2]["verdict"] == "no" && rows[2]["status"] == "fails" && rows[0]["accuracy"] == 0.01, "{d}");
    assert!(rows[3]["verdict"] == "yes" && rows[3]["covers"] == json!({"t": "one value"}) && d["yes_at_one_value"] == json!(["early"]), "{d}");
    let only = Ink::new(["require", &m, "--name", "early"]).any();
    assert!(only["all_yes"] == false && only["counts"] == json!({"yes": 1}), "{only}");
    let wide = ink(["require", &m, "--name", "wide", "--keys", "verdict,strength"]);
    assert!(wide["all_yes"] == true && wide["requirements"] == json!([{"name": "wide", "verdict": "yes", "strength": "proven"}]), "{wide}");
    let two = ink(["require", &m, "--name", "narrow", "--name", "wide", "--keys", "verdict"]);
    assert!(two["requirements"] == json!([{"name": "wide", "verdict": "yes"}, {"name": "narrow", "verdict": "no"}]) && two["all_yes"] == false, "{two}");
    let one_wrong = ink_err(["require", &m, "--name", "wide", "--name", "wid"]);
    assert!(one_wrong["error"]["message"].as_str().unwrap().starts_with("no requirement named 'wid'"), "{one_wrong}");
    let none = ink_err(["require", &m, "--name", "wid"]);
    assert!(none["error"]["message"].as_str().unwrap().starts_with("no requirement named 'wid'"), "{none}");
    // A star is any run of characters. One that matches nothing is an error, and never an answer that reads as nothing wrong.
    let names = |d: &Value| d["requirements"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(
        [names(&ink(["require", &m, "--name", "*ide"])), names(&ink(["require", &m, "--name", "*ar*", "--name", "wide"]))],
        [vec!["wide"], vec!["apart", "wide", "narrow", "early"]]
    );
    let none = &ink_err(["require", &m, "--name", "wiring:*/laid/*"])["error"];
    assert_eq!(none["message"], "no requirement's name matches 'wiring:*/laid/*', so nothing was checked");
    let near = &ink_err(["require", &m, "--name", "ap*plain*"])["error"]["hint"];
    assert_eq!(near, "the nearest: apart, plain");
    let said = Ink::new(["require", &m, "--plain", "--name", "narrow"]).run();
    assert_eq!(rows[2]["detail"], "w = 5, value 5");
    assert_eq!(rows[2]["witness_on_inputs"], false);
    assert_eq!(
        (said.code, said.stdout.as_str()),
        (Some(3), format!("narrow: NO, proven, counterexample: w = 5, value 5  ({m}:6)\n  note: (value w > 5)\n  with: accuracy 0\n").as_str())
    );
    let ranged = s.model("bound.ink", "(param height 3 (tol -0.1 0.1)) (require fits (value 4 <= height))");
    let row = &Ink::new(["require", &ranged]).any()["requirements"][0];
    let detail = row["detail"].as_str().unwrap();
    assert!(detail.contains("value 1") && detail.contains("expression minus the bound"), "{row}");
    let plain = Ink::new(["require", &ranged, "--plain"]).run().stdout;
    assert!(plain.contains(detail) && plain.matches("expression minus the bound").count() == 1, "{plain}");
    let empty = ink(["require", &s.model("none.ink", "(def a 1)")]);
    assert!(empty["all_yes"].is_null() && empty["requirements"] == json!([]) && empty["nothing_required"].is_string(), "{empty}");
}

#[test]
fn a_requirement_is_asked_at_each_declared_case() {
    let s = Scratch::new("require-cases");
    let m = s.model("c.ink", "(param n 2 (cases 3 7))\n(require small (value n < 5))\n(require pos (value n > 0))\n");
    let d = Ink::new(["require", &m]).any();
    assert!(d["all_yes"] == false && d["cases"] == json!([{"n": 3.0}, {"n": 7.0}]), "{d}");
    let (small, pos) = (&d["requirements"][0], &d["requirements"][1]);
    assert!(small["verdict"] == "no" && small["status"] == "fails" && small["cases"][1]["value"] == 7.0 && small["covers"] == json!({"n": 3}), "{d}");
    assert_eq!(small["notes"][1], "the worst of its cases: at the case {\"n\":7.0}", "{d}");
    assert_eq!(small["detail"], r#"case {"n":7.0}, value 7"#);
    assert_eq!(small["witness_on_inputs"], false);
    assert!(pos["verdict"] == "yes" && pos["covers"] == json!({"n": 3}) && pos["notes"].as_array().unwrap().len() == 1, "{d}");
    assert_eq!(pos["cases"].as_array().unwrap().iter().map(|c| c["status"].as_str().unwrap()).collect::<Vec<_>>(), ["holds", "holds"], "{d}");
    let set = ink(["require", &m, "--param", "n=4"]);
    assert!(set["all_yes"] == true && set.get("cases").is_none() && set["requirements"][0].get("covers").is_none(), "{set}");
    let switched = s.model(
        "switch.ink",
        "(param mode 0 (cases 1))\n(for i (range (- 1 mode)) (require fits (value 2 < 3)) (require here (value 1 < 2)))\n(for i (range mode) (require fits (value 6 < 4)))",
    );
    let d = Ink::new(["require", &switched, "--name", "fits", "--name", "here"]).any();
    assert_eq!(d["counts"], json!({"yes": 1, "no": 1}), "{d}");
    assert_eq!(d["requirements"][1]["covers"], json!({"mode": 1}));
    let r = &d["requirements"][0];
    assert_eq!(r["covers"], json!({"mode": 2}));
    assert_eq!((&r["claim"], &r["value"]), (&json!("(value 6 < 4)"), &json!(6.0)), "{r}");
    assert_eq!(r["at_values_result"]["claim"], "(value 2 < 3)");
    assert_eq!(r["cases"][0]["claim"], r["claim"]);
    assert_eq!(r["witness_on_inputs"], false);
}

#[test]
fn a_case_only_edit_changes_the_answer_without_changing_the_open_model() {
    let s = Scratch::new("case-source");
    let m = s.model(
        "main.ink",
        r#"(param mode 0 (cases 1))
(for i (range (- 1 mode)) (require fits (value 10 < 20)))
(for i (range mode) (require fits (value 10 < (get (read-json "limit.json") "limit"))))"#,
    );
    let missing = ink_err(["require", &m]);
    let limit = s.model("limit.json", r#"{"limit":11}"#);
    let pass = s.ink(["require", &m, "--name", "fits"]).ok();
    assert_eq!(missing["case_sources"], json!({(&limit): null}));
    assert_eq!(missing["sources"], pass["sources"]);
    s.model("limit.json", r#"{"limit":9}"#);
    let fail = s.ink(["require", &m]).any();
    assert!(pass["all_proven"] == true && fail["requirements"][0]["verdict"] == "no");
    assert_eq!(pass["sources"], fail["sources"]);
    assert_eq!(pass["case_sources"].as_object().unwrap().len(), 1);
    assert_ne!(pass["case_sources"][&limit], fail["case_sources"][&limit]);
}

#[test]
fn an_alternate_lookup_depends_on_the_index_even_before_it_names_the_part() {
    let s = Scratch::new("case-index");
    let m = s.model(
        "main.ink",
        r#"(param mode 0 (cases 1))
(for i (range mode) (require fits (value 10 < (get (read-json "parts/limit.json") "limit"))))"#,
    );
    let index = s.model("parts/families.json", "{}");
    let missing = ink_err(["require", &m]);
    s.model("parts/families.json", r#"{"family":{"members":{"limit":{"limit":11}}}}"#);
    let pass = s.ink(["require", &m]).ok();
    assert!(pass["all_proven"] == true && missing["case_sources"][&index].is_string());
    assert_ne!(missing["case_sources"][&index], pass["case_sources"][&index]);
    let shadow = s.model("parts/limit.json", "{}");
    let conflict = ink_err(["require", &m]);
    assert!(conflict["case_sources"][&shadow].is_string() && conflict["case_sources"][&index] == pass["case_sources"][&index]);
}

/// Stall torque approves a load only beside a check, of the same shaft, against a torque the maker says the motor keeps up. A figure
/// its record holds and nothing checks does not count, and neither does one checked on another shaft.
#[test]
fn stall_torque_approves_a_load_only_beside_a_sustained_torque_checked_on_the_same_shaft() {
    let s = Scratch::new("stall-torque");
    let on = |shaft: &str, figure: &str| json!({"ordered": [{"read": "torque", "on": shaft}, {"number": {"record": ["motor", figure]}, "unit": "N*m"}], "sizes": true, "from": "a sheet"});
    let stall = on("out", "stall-torque-Nm");
    let mut floored = stall.clone();
    floored["ordered"].as_array_mut().unwrap().insert(0, json!({"number": 0, "unit": "N*m"}));
    let volts = json!({"voltage-V": 12, "stall-torque-Nm": 2, "rated-torque-Nm": 0.5});
    let no_volts = json!({"stall-torque-Nm": 2, "rated-torque-Nm": 0.5});
    let ask = |name: &str, motor: &Value, ratings: Value, torque: f64| {
        // The record always holds the sustained rating. Only what the part carries is checked.
        let spec = json!({"motor": motor, "ratings": {"continuous-torque": on("out", "rated-torque-Nm")}});
        s.model(&format!("{name}-spec.json"), &spec.to_string());
        s.model(&format!("{name}-ratings.json"), &ratings.to_string());
        let m = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
                (body motor (shape (box 5 5 5)) (frame in (at)) (frame out (at (move 5 0 0)))
                    (attr spec (read-json "{name}-spec.json")) (attr ratings (read-json "{name}-ratings.json")))
                (assembly root (instance m motor (fact torque in 0.2N*m) (fact torque out {torque}N*m) (fact output-torque out {torque}N*m)))
                (require ok (within-ratings root/m))"#
            ),
        );
        s.ink(["require", &m]).any()["requirements"][0]["verdict"].as_str().unwrap().to_owned()
    };
    let open = "not settled";
    assert_eq!(ask("alone", &volts, json!({"torque": stall}), 1.0), open);
    assert_eq!(ask("alone-over", &volts, json!({"torque": stall}), 2.1), "no");
    assert_eq!(ask("alone-idle", &volts, json!({"torque": stall}), 0.0), "yes");
    assert_eq!(ask("no-volts", &no_volts, json!({"torque": stall}), 1.0), open);
    assert_eq!(ask("floored", &volts, json!({"torque": floored}), 1.0), open);
    assert_eq!(ask("other-shaft", &volts, json!({"torque": stall, "continuous-torque": on("in", "rated-torque-Nm")}), 1.0), open);
    // Neither another name for the demand nor calling the stall figure a working limit makes it one.
    let mut renamed = stall.clone();
    renamed["ordered"][0]["read"] = json!("output-torque");
    assert_eq!(ask("renamed", &volts, json!({"torque": renamed}), 1.0), open);
    let working = json!({"working-limit": stall["ordered"], "sizes": true, "from": "a sheet"});
    assert_eq!(ask("working", &volts, json!({"torque": working}), 1.0), open);
    // Whatever the rating is called, it is the figure it checks that counts.
    let kept_up = json!({"torque": stall, "all-day": on("out", "rated-torque-Nm")});
    assert_eq!(ask("sustained", &volts, kept_up.clone(), 0.4), "yes");
    assert_eq!(ask("sustained-over", &volts, kept_up, 1.0), "no");
}

/// A load stated by what is measured on an estimate is one, and so is the rating that reads it. In a design built by such a number every
/// rating is. A load that has nothing to do with it stays as stated.
#[test]
fn a_rating_whose_load_is_measured_on_an_estimate_is_an_estimate() {
    let s = Scratch::new("guessed-load");
    s.model("rated.json", r#"{"static": {"ordered": [{"read": "load"}, {"number": 100, "unit": "N"}], "from": "a sheet"}}"#);
    let ask = |name: &str, part: &str, load: &str, more: &str| {
        let m = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
                (body part (shape {part}))
                (def wide (nth (nth (bounds (shape-of part)) 1) 0)) {more}
                (body rated (shape (box 5 5 5)) (attr ratings (read-json "rated.json")))
                (assembly root (instance p part) (instance q rated (at (move 60 0 0)) (fact load {load})))
                (require ok (within-ratings root/q))"#
            ),
        );
        s.ink(["require", &m]).any()["requirements"][0].clone()
    };
    let (sure, guessed) = ("(box 20 20 20)", r#"(tag "estimated: feature guessed" (box 20 20 20))"#);
    let is = |row: &Value, strength: &str| assert!(row["verdict"] == "yes" && row["strength"] == strength, "{row}");
    is(&ask("sure", sure, "(* 1N wide)", ""), "as stated");
    let row = ask("guessed", guessed, "(* 1N wide)", "");
    is(&row, "estimated");
    assert!(row.to_string().contains("it is an estimate: feature guessed"), "{row}");
    is(&ask("beside", guessed, "10N", ""), "as stated");
    let row = ask("built", guessed, "10N", "(def many (if (> wide 5) 3 1))");
    is(&row, "estimated");
    assert!(row.to_string().contains("the design is built by a number measured on an estimate"), "{row}");
}

#[test]
fn a_case_can_limit_a_pass_and_introduce_a_failed_rating() {
    let s = Scratch::new("require-conditional");
    s.model("limits.json", r#"{"ratings":{"load":{"ordered":[{"read":"radial-load","on":"shaft"},{"number":100,"unit":"N"}],"from":"test"}}}"#);
    let m = s.model(
        "drive.ink",
        r#"(param mode 0 (cases 1))
(body rotor (shape -1) (frame shaft (at)) (attr ratings (get (read-json "limits.json") "ratings")))
(assembly drive (instance rotor rotor (fact radial-load shaft 150N)))
(for i (range (- 1 mode)) (require fits (value 1 < 2)))
(for i (range mode) (require fits (value t < 1s)) (require rated (within-ratings drive)))"#,
    );
    let fits = Ink::new(["require", &m, "--name", "fits"]).any();
    assert!(fits["all_yes"] == false && fits["yes_at_one_value"] == json!(["fits"]), "{fits}");
    let both = Ink::new(["require", &m, "--t-span", "0:0.5"]).any();
    assert_eq!(both["counts"], json!({"yes": 1, "no": 1}), "{both}");
    assert_eq!(both["requirements"][1]["at_values"], false);
    assert_eq!(both["requirements"][1]["verdict"], "no");
}

const WALL_BOX: &str = r#"(import "std")
(t-span 0 1s)
(param lift 0mm)
(body box
  (shape (subtract (min (subtract (box 90 90 50) (move (box 84 84 50) 0 0 3))
                        (move (cylinder-x 4 10) 30 -40 30) (move (box 10 6 10) 30 -42 25)
                        (move (cylinder-x 4 10) -30 -40 30) (move (box 10 6 10) -30 -42 25))
                   (move (cylinder-x 2.2 100) 0 -40 30))))
(body pin (shape (move (cylinder-x 2 76) 0 -40 30)))
(body standoff (shape (cylinder-z 3 8)))
(body plate (shape (move (box 70 70 2) 0 0 (+ -13 (/ lift 1mm)))))
(body lid (shape (subtract (min (cylinder-x 4 20) (move (box 40 80 3) 0 42 0)) (cylinder-x 2.2 100))))
(body handle (shape (move (box 20 4 4) 0 78 3.5)))
(assembly lid-unit (instance lid lid) (instance handle handle))
(assembly root
  (instance box box)
  (instance pin pin)
  (instance s1 standoff (at (move 25 25 -18)))
  (instance s2 standoff (at (move -25 25 -18)))
  (instance s3 standoff (at (move 25 -25 -18)))
  (instance s4 standoff (at (move -25 -25 -18)))
  (instance plate plate)
  (instance lid lid-unit (at (move 0 -40 30)) (turn x (- 90deg (* 90deg/s t)))))
(require ok (within-ratings root))
"#;

#[test]
fn placement_cut_short_by_the_deadline_is_not_reported_clear() {
    let s = Scratch::new("require-placement-stopped");
    let m = s.model("box.ink", WALL_BOX);
    let args = ["require", &m, "--timeout", "0.000001"];
    let d = s.ink(args).any();
    assert!(d["stopped"] == true && d["all_yes"] == false && d.get("placement").is_none(), "{d}");
    assert!(d["not_checked_here"][0].as_str().unwrap().contains("time limit passed before placement finished"), "{d}");
    let said = s.ink(args.into_iter().chain(["--plain"])).run();
    assert_eq!(said.code, Some(3));
    assert!(said.stdout.starts_with("PLACEMENT NOT CHECKED") && !said.stdout.contains("no two parts overlap"), "{}", said.stdout);
}

#[test]
fn an_undecided_placement_pair_is_reported() {
    let s = Scratch::new("require-placement-undecided");
    let m = s.model(
        "fit.ink",
        "(import \"std\")\n(t-span 0 1s)\n\
         (body bush (shape (subtract (cylinder-z 10 12) (cylinder-z 5 20))))\n\
         (body shaft (shape (min (cylinder-z 5.002 12) (move (cylinder-z 8 2) 0 0 12))))\n\
         (assembly root (instance b bush) (instance s shaft))\n(require ok (within-ratings root))\n",
    );
    let d = s.ink(["require", &m]).any();
    assert!(d["placement"]["incomplete"] == true && d["placement"]["clashes"] == json!([]) && d["all_yes"] == false, "{d}");
    let said = s.ink(["require", &m, "--plain"]).run();
    assert!(said.stdout.starts_with("PLACEMENT: Some parts or pairs are undecided") && !said.stdout.contains("no two parts overlap"), "{}", said.stdout);
}

#[test]
fn a_part_that_touches_nothing_is_named_where_the_parts_are_placed() {
    let s = Scratch::new("require-loose");
    let asked = |name: &str, model: &str, args: &[&str]| -> (Value, String) {
        let m = s.model(name, model);
        let d = Ink::new(["require", m.as_str()].into_iter().chain(args.iter().copied())).any();
        let said = Ink::new(["require", m.as_str(), "--plain"].into_iter().chain(args.iter().copied())).run().stdout;
        (d, said.lines().next().unwrap_or_default().to_string())
    };
    let (built, said) = asked("box.ink", WALL_BOX, &[]);
    assert!(built["placement"]["loose"] == json!([]), "{built}");
    assert!(said.starts_with("PLACEMENT: no two parts overlap at the start of the motion. None is proven more than 1 mm from all the rest."), "{said}");
    for (lift, loose) in [("4.5", json!([["root/plate"]])), ("0.5", json!([]))] {
        let (d, said) = asked("box.ink", WALL_BOX, &["--param", &format!("lift={lift}")]);
        assert!(d["placement"]["loose"] == loose && d["all_yes"] == built["all_yes"] && d["counts"] == built["counts"], "{lift}: {d}");
        assert_eq!(said.contains("a requirement answers for it as if it was held."), lift == "4.5", "{said}");
        assert_eq!(said.contains("LOOSE: 1 part touches no other part, none within 1 mm and no relation or joint joining it: root/plate."), lift == "4.5", "{said}");
    }
    let (d, said) = asked("nopin.ink", &WALL_BOX.replace("  (instance pin pin)\n", ""), &[]);
    assert_eq!(d["placement"]["loose"], json!([["root/lid/lid", "root/lid/handle"]]), "{d}");
    assert!(said.starts_with("PLACEMENT: no two parts overlap") && said.contains("root/lid/lid, root/lid/handle (touching only each other)"), "{said}");
    assert!(said.contains("a requirement answers for them as if they were held."), "{said}");
    let none = WALL_BOX.lines().filter(|l| !l.contains("standoff (at")).collect::<Vec<_>>().join("\n");
    assert_eq!(asked("none.ink", &none, &[]).0["placement"]["loose"], json!([["root/plate"]]));
    let three = WALL_BOX.replace("  (instance s1 standoff (at (move 25 25 -18)))\n", "");
    assert_eq!(asked("three.ink", &three, &[]).0["placement"]["loose"], json!([]));
    let related = WALL_BOX.replace("  (instance plate plate)\n", "  (instance plate plate)\n  (contact plate s1 (move (box 10 10 10) 25 25 -10))\n");
    assert_eq!(asked("related.ink", &related, &["--param", "lift=4.5"]).0["placement"]["loose"], json!([]));
    let (d, said) = asked("nopin.ink", &WALL_BOX.replace("  (instance pin pin)\n", ""), &["--param", "lift=-1"]);
    assert!(d["placement"]["clashes"].as_array().unwrap().len() == 4 && d["placement"]["loose"] == json!([["root/lid/lid", "root/lid/handle"]]), "{d}");
    assert!(said.starts_with("NOT COVERED: the parts are not placed as built: root/s1 and root/plate overlap in solid") && said.contains(". LOOSE: 2 parts"), "{said}");
}

/// 65 cubes in a row 0.5 mm apart, the last `gap` mm past its neighbour: over the 60 parts whose clashes `ink require` checks.
fn row_of_cubes(gap: f64, rated: bool) -> String {
    let at = |i: usize| {
        if i == 64 { 64.0 * 10.5 - 0.5 + gap } else { i as f64 * 10.5 }
    };
    let head = if rated { "(def spec (read-json \"rated.json\"))\n(body rated (shape (box 10 10 10)) (attr ratings (get spec \"ratings\")) (frame shaft (at)))\n" } else { "" };
    let cubes: String =
        (0..65)
            .map(|i| {
                if rated && i == 0 {
                    "  (instance c0 rated (at) (fact radial-load shaft 50N))\n".to_string()
                } else {
                    format!("  (instance c{i} cube (at (move {} 0 0)))\n", at(i))
                }
            })
            .collect();
    format!("(import \"std\")\n(t-span 0 1s)\n{head}(body cube (shape (box 10 10 10)))\n(assembly root\n{cubes})\n(require ok (within-ratings root))\n")
}

#[test]
fn past_60_parts_a_loose_part_is_named_and_clashes_are_said_unchecked() {
    let s = Scratch::new("require-loose-many");
    s.model("rated.json", r#"{"ratings":{"side-load":{"ordered":[{"read":"radial-load","on":"shaft"},{"number":100,"unit":"N"}],"from":"a test rating"}}}"#);
    let asked = |name: &str, gap: f64, rated: bool| -> (Value, String) {
        let m = s.model(name, &row_of_cubes(gap, rated));
        (Ink::new(["require", &m]).any(), Ink::new(["require", &m, "--plain"]).run().stdout)
    };
    let (held, held_said) = asked("held.ink", 0.5, false);
    let (loose, loose_said) = asked("loose.ink", 5.0, false);
    for (d, said, named) in [(&held, &held_said, json!([])), (&loose, &loose_said, json!([["root/c64"]]))] {
        let p = &d["placement"];
        assert!(p["loose"] == named && p.get("clashes").is_none() && p.get("incomplete").is_none(), "{d}");
        assert_eq!(p["clashes_not_checked"], "it places 65 parts, over the 60 whose clashes are checked unasked", "{d}");
        assert!(d["not_checked_here"][0].as_str().unwrap().starts_with("CLASHES NOT CHECKED") && d["all_yes"] == held["all_yes"] && d["counts"] == held["counts"], "{d}");
        assert!(d["requirements"][0]["headline"].as_str().unwrap().ends_with("clashes not checked (over 60)"), "{d}");
        assert!(said.starts_with("CLASHES NOT CHECKED") && !said.contains("no two parts overlap") && !said.contains("PLACEMENT NOT CHECKED"), "{said}");
        assert!(said.contains("clashes not checked (over 60)"), "{said}");
    }
    assert!(held_said.contains("(not checked here: it places 65 parts, over the 60 whose clashes are checked unasked). PLACEMENT: none is proven more than 1 mm"), "{held_said}");
    assert!(
        !loose_said.contains("none is proven") && loose_said.contains(". LOOSE: 1 part touches no other part, none within 1 mm and no relation or joint joining it: root/c64."),
        "{loose_said}"
    );
    // With a passing rating, skipping clashes past 60 parts preserves all_yes: true and names clashes not checked in the headline.
    let (rated_held, rated_held_said) = asked("rated-held.ink", 0.5, true);
    let (rated_loose, rated_loose_said) = asked("rated-loose.ink", 5.0, true);
    for (d, said, named) in [(&rated_held, &rated_held_said, json!([])), (&rated_loose, &rated_loose_said, json!([["root/c64"]]))] {
        assert_eq!(d["all_yes"], true, "{d}");
        assert_eq!(d["placement"]["loose"], named, "{d}");
        assert!(d["requirements"][0]["headline"].as_str().unwrap().ends_with("clashes not checked (over 60)"), "{d}");
        assert!(said.contains("clashes not checked (over 60)"), "{said}");
    }
}

#[test]
fn timed_out_claims_report_stopped_instead_of_not_settled() {
    let s = Scratch::new("require-claims-stopped");
    let m = s.model(
        "timed.ink",
        "(import \"std\")\n(def plate-t 6.35)\n(body part (shape (box 10 10 10)))\n\
         (require clear (disjoint (shape-of part) (move 20 0 0 (sphere 5))) (accuracy 0.01))\n\
         (require plate-thick (value plate-t >= 6.35))\n",
    );
    let args = ["require", &m, "--timeout", "0.000001"];
    let d = s.ink(args).any();
    assert!(d["stopped"] == true && d["all_yes"] == false && d["counts"] == json!({"stopped": 2}), "{d}");
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{d}");
    for row in rows {
        assert_eq!(row["verdict"], "stopped", "{row}");
        assert_eq!(row["why"], "the call's time limit passed", "{row}");
        assert!(row["hint"].as_str().is_some_and(|h| h.contains("time limit")), "{row}");
    }
    let said = s.ink(args.into_iter().chain(["--plain"])).run();
    assert_eq!(said.code, Some(3));
    assert!(
        said.stdout.contains("clear: stopped: the call's time limit passed")
            && said.stdout.contains("plate-thick: stopped: the call's time limit passed")
            && !said.stdout.contains("not settled")
            && !said.stdout.contains("a source could not decide"),
        "{}",
        said.stdout
    );
}

#[test]
fn insert_ratings_read_the_hole_in_the_host() {
    let s = Scratch::new("insert-ratings");
    s.model(
        "sleeve.json",
        r#"{
  "family":"heat-set",
  "geometry":{"outer-d":4.6,"length":5.7,"pilot-d":3.9},
  "installation":{"hole-diameter":4,"blind-hole-depth-min":6.7,"wall-min":1.6,"boss-od-min":7.2},
  "ratings":{
    "mounting-hole":{"from":"test bore","ordered":[
      {"number":{"record":["installation","hole-diameter"]},"unit":"mm"},
      {"read":"hole-diameter","on":"insertion"},
      {"number":{"record":["installation","hole-diameter"]},"unit":"mm"}]},
    "minimum-hole-depth":{"from":"test depth","ordered":[
      {"number":{"record":["installation","blind-hole-depth-min"]},"unit":"mm"},{"read":"hole-depth","on":"insertion"}]},
    "minimum-wall":{"from":"test wall","ordered":[
      {"number":{"record":["installation","wall-min"]},"unit":"mm"},{"read":"wall-thickness","on":"insertion"}]},
    "minimum-boss-od":{"from":"test boss","ordered":[
      {"number":{"record":["installation","boss-od-min"]},"unit":"mm"},{"read":"boss-od","on":"insertion"}]}
  }
}"#,
    );
    let sleeve = s.model(
        "sleeve.ink",
        r#"(import "std")
(def spec (read-json "sleeve.json"))
(body part (shape (extrude-z (ring-2d 1.5 2.3) 0 5.7))
  (attr spec spec) (attr ratings (get spec "ratings")) (frame insertion (at (rot-x 180))))"#,
    );
    for insert in with_catalog(sleeve.clone(), "insert/RX-M3x5.7.ink") {
        // Ruthex labels its L + 1 mm "blind or through hole". The made-up sleeve asks it of a blind hole only.
        check_insert_ratings(&s, &insert, insert != sleeve);
    }
}

/// CNC Kitchen lets a plate be as thin as its insert is long. McMaster gives a thickness for any hole.
#[test]
fn a_through_hole_is_held_to_what_its_maker_asks_of_one() {
    let s = Scratch::new("insert-plates");
    for (part, radius, length, min) in [("CNCK-M2x3", 1.6, 3., 3.), ("RX-M3Sx4", 2., 4., 5.), ("94459A130", 2., 4.3, 5.1)] {
        for insert in with_catalog(String::new(), &format!("insert/{part}.ink")).into_iter().skip(1) {
            let check = |plate: f64, cut: &str, stated: &str| {
                let m = s.model(
                    "plate.ink",
                    &format!(
                        r#"(import "std")
(import "{insert}" as i)
(body plate (shape (subtract (box-bounds -9 9 -9 9 -{plate} 0) (extrude-z (circle-2d {radius}) -20 1) {cut})) (attr material "pla") (attr process "fdm"))
(assembly root (instance plate plate) (instance i i.part (at (move 0 0 -{length})) {stated}) (relate i plate (heat-set i.spec)))
(require rated (within-ratings root))"#
                    ),
                );
                s.ink(["require", &m, "--plain"]).run().stdout
            };
            let ask = |plate, cut: &str| check(plate, cut, "");
            for plate in [min, min + 0.0001, min + 1.] {
                let said = ask(plate, "");
                assert!(said.contains("rated: YES"), "{part} {plate}: {said}");
            }
            let short = ask(length - 0.1, "");
            assert!(short.contains("rated: NO"), "{part}: {short}");
            if part == "94459A130" {
                // Adding an exit cut to a thin plate must not bring a stated thickness back into use.
                for cut in ["", "(box-bounds 0 11 -1 1 -9 -4.2)", "(cone-z 2.7 2 -4.8 -4.1)"] {
                    let said = check(4.8, cut, "(fact material-thickness insertion 6mm)");
                    assert!(said.contains("rated: not settled") && said.contains("material-thickness on root/i insertion: not settled"), "{cut}: {said}");
                }
            }
            if min > length {
                for plate in [length, min - 0.5, min - 0.0001] {
                    let said = ask(plate, "");
                    assert!(said.contains("rated: not settled") && said.contains("The plate is too thin."), "{part} {plate}: {said}");
                }
                // The plate is thick enough. Only its bore is short.
                let eased = ask(min, &format!("(cone-z {} {radius} -{min} -{})", radius + 0.2, min - 0.2));
                assert!(eased.contains("rated: not settled") && eased.contains("shortens the bore") && !eased.contains("too thin"), "{part}: {eased}");
            }
        }
    }
}

fn check_insert_ratings(s: &Scratch, insert: &str, plate_needs_depth: bool) {
    let model = format!(
        r#"(import "std")
(import "{insert}" as i)
(body boss (shape (subtract (box-bounds -8 8 -8 8 -10 0) (extrude-z (circle-2d 2) -8 1))) (attr material "pla") (attr process "fdm"))
(assembly root (instance boss boss) (instance i i.part (at (move 0 0 -5.7))) (relate i boss (heat-set i.spec)))
(require rated (within-ratings root))"#
    );
    let ask = |src: &str| {
        let m = s.model("insert.ink", src);
        s.ink(["require", &m, "--plain"]).run().stdout
    };
    let ok = ask(&model);
    assert!(ok.contains("rated: YES, estimated") && ok.contains("no tolerance"), "{ok}");
    let metal = ask(&model.replace(r#""pla""#, r#""aluminum-6061""#));
    assert!(metal.contains("rated: NO") && metal.contains("is metal"), "{metal}");
    let phenolic = ask(&model.replace(r#""pla""#, r#""phenolic""#));
    assert!(phenolic.contains("rated: not settled") && phenolic.contains("thermoplastic"), "{phenolic}");
    let missing = ask(&model.replace(r#"(attr material "pla")"#, ""));
    assert!(missing.contains("rated: not settled") && missing.contains("attr material"), "{missing}");
    let almost = ask(&model.replace("-8 1)", "-5.6998 1)"));
    assert!(almost.contains("rated: not settled") && almost.contains("5.699800"), "{almost}");
    let through = |t| model.replace("-10 0)", &format!("-{t} 0)"));
    let thin = ask(&through(5.));
    assert!(thin.contains("rated: NO") && thin.contains("Through hole in 5."), "{thin}");
    for t in [5.7, 6.2] {
        let ok = ask(&through(t));
        if plate_needs_depth {
            assert!(ok.contains("rated: not settled") && ok.contains("at least 6.700 mm. The plate is too thin."), "{ok}");
            continue;
        }
        assert!(ok.contains("rated: YES") && ok.contains("Through hole"), "{ok}");
    }
    for t in [6.7, 7.2] {
        let ok = ask(&through(t));
        assert!(ok.contains("rated: YES") && ok.contains("Through hole"), "{ok}");
    }
    // A socket below ends the hole where it first breaks the bore's edge. The
    // opposite wall must not make it a through hole, which asks for less.
    let socket = |cut: String| ask(&model.replace("-10 0)", "-20 0)").replace("-8 1)))", &format!("-8 1) {cut}))")));
    for depth in [6.2, 6.7] {
        for cut in [
            format!("(box-bounds -4 4 -9 9 -18 -{depth})"),
            format!("(rotate-z (move (extrude-y (circle-2d 4) -9 9) 0 0 -{}) 7.5)", depth + 4.),
            format!("(rotate-z (move (rotate-y (box-bounds -6 6 -6 6 -5 0) 20) 0 0 -{}) 7.5)", depth + 2. * 20f64.to_radians().tan()),
        ] {
            let said = socket(cut);
            let verdict = if depth < 6.7 { "rated: not settled" } else { "rated: YES" };
            assert!(said.contains(verdict) && said.contains(&format!("Full diameter for {depth:.6} mm")), "{said}");
        }
    }
    let hangs = socket("(box-bounds -4 4 -9 9 -18 -5.6)".into());
    assert!(hangs.contains("rated: NO") && hangs.contains("Full diameter for 5.600000 mm"), "{hangs}");
    let peak = "(rotate-z (move (extrude-x (polygon (vec (vec 0 0) (vec -1 -1) (vec 1 -1))) 0 20) 0 0 -6.5) 127.5)";
    for (bottom, cut, depth) in [
        // A deburred exit or a small vent shortens the wall of a plate that is thick enough.
        ("-5.7", "(cone-z 2.1 2 -5.7 -5.6)", "5.600000"),
        ("-7", "(rotate-z (move (extrude-x (circle-2d 0.275) 0 20) 0 0 -5.405) 7.5)", "5.130000"),
        // A cavity a little wider than the wall that is read still has a floor.
        ("-50", "(extrude-z (circle-2d 3.2) -40 -6.2)", "6.200000"),
        // The lower of two exits, though a ray meets the higher one first.
        ("-20", &format!("(box-bounds 0 20 -0.6 0.6 -9 -6.72) {peak}"), "6.500000"),
    ] {
        let said = ask(&model.replace("-10 0)", &format!("{bottom} 0)")).replace("-8 1)))", &format!("-8 1) {cut}))")));
        assert!(said.contains("rated: not settled") && said.contains(&format!("Full diameter for {depth} mm")), "{said}");
    }
    // The second exit lies past the end of a flat one.
    let beside = socket(format!("(box-bounds 0 20 -0.6 0.6 -9 -6.72) {}", peak.replace("127.5", "-22.5")));
    assert!(beside.contains("rated: not settled") && beside.contains("Full diameter for 6.500000 mm"), "{beside}");
    // A boss standing on a plate is solid across the face they share.
    let boss = ask(&model.replace("(box-bounds -8 8 -8 8 -10 0)", "(min (extrude-z (circle-2d 5) -5.7 0) (box-bounds -8 8 -8 8 -10 -5.7))"));
    assert!(boss.contains("rated: YES") && !boss.contains("opens"), "{boss}");
    // A thin sleeve below a plate does not make the plate thick enough.
    let sleeve = ask(&model.replace("(box-bounds -8 8 -8 8 -10 0)", "(min (box-bounds -8 8 -8 8 -5 0) (extrude-z (circle-2d 2.5) -7 -0.5))"));
    assert!(sleeve.contains("rated: NO") && sleeve.contains("Through hole in 5."), "{sleeve}");
    let stated = ask(&model.replace("circle-2d 2", "circle-2d 2.3").replace("-5.7)))", "-5.7)) (fact hole-diameter insertion 4mm))"));
    assert!(stated.contains("rated: NO") && stated.contains("nothing to grip"), "{stated}");
    let typed = model
        .replace("circle-2d 2", "circle-2d 2.3")
        .replace("(relate i boss (heat-set i.spec))", "")
        .replace("-5.7)))", "-5.7)) (fact hole-diameter insertion 4mm) (fact hole-depth insertion 8mm) (fact wall-thickness insertion 3mm) (fact boss-od insertion 12mm))");
    let open = ask(&typed);
    assert!(open.contains("rated: not settled") && open.contains("relate"), "{open}");
    for cut in [
        "(rotate-z (move (cylinder-z 0.3 24) 2.9 0 0) 7.5)",
        "(rotate-z (box-bounds 1 12 -0.1 0.1 -11 1) 7.5)",
        "(extrude-z (circle-2d 2.6) -0.6 1)",
        "(extrude-z (circle-2d 3.5) -3.9 -3.1)",
        "(box-bounds 2.3 9 -9 9 -0.9 -0.1)",
        "(box-bounds 1 9 -0.6 0.6 -2.6 -1.6)",
    ] {
        let interrupted = ask(&model.replace("-8 1)))", &format!("-8 1) {cut}))")));
        assert!(interrupted.contains("rated: not settled"), "{interrupted}");
    }
    for (edit, replacement, detail) in
        [("circle-2d 2", "circle-2d 2.1", "4.200 mm"), ("bounds -8", "bounds -2.5", "0.500 mm"), ("-8 1)", "-6 1)", "6.000000 mm"), ("move 0 0", "move 0.5 0", "off the hole axis")]
    {
        let open = ask(&model.replace(edit, replacement));
        assert!(open.contains("rated: not settled") && open.contains(detail), "{open}");
    }
}

#[test]
fn an_overlap_found_within_the_accuracy_is_said_where_a_yes_is_read() {
    let s = Scratch::new("require-near");
    // A shaft 0.01 mm over its bore's radius, which is no placed part, and a lid seated on the same block.
    let fit = "(import \"std\")\n(def shaft (extrude-z (circle-2d 4.01) -6 6))\n(def lid (move (box 20 20 4) 0 0 7))\n\
        (body host (shape (subtract (box 20 20 10) (extrude-z (circle-2d 4) -6 6))))\n(assembly root (instance part host))\n\
        (require fits (disjoint (shape-of root/part) shaft))\n(require meets (touches (shape-of root/part) shaft))\n\
        (require seated (touches (shape-of root/part) lid))\n(require apart (disjoint (shape-of root/part) lid))\n";
    let m = s.model("fit.ink", fit);
    let d = ink(["require", &m]);
    let rows = d["requirements"].as_array().unwrap();
    let said: Vec<bool> = rows.iter().map(|r| r["verdict"] == "yes" && r["near_note"].is_string()).collect();
    assert_eq!(said, [true, true, false, false], "{}", pretty(&d));
    let description = ink(["describe", &m]);
    assert_eq!(description["require"]["ok"], true);
    let described = description["require"]["requirements"].as_array().unwrap();
    assert_eq!(described.len(), rows.len());
    for (actual, expected) in described.iter().zip(rows) {
        for field in ["name", "verdict", "proven", "accuracy", "near", "near_note"] {
            assert_eq!(actual[field], expected[field], "{field}");
        }
    }
    let at = |k: usize| rows[0]["near"]["at"][k].as_f64().unwrap();
    let (r, depth) = (at(0).hypot(at(1)), rows[0]["near"]["depth"].as_f64().unwrap());
    assert!(0.0 < depth && depth <= (r - 4.0).min(4.01 - r) + 1e-9, "no deeper than the point is in both: {}", pretty(&rows[0]));
    let plain = Ink::new(["require", &m, "--plain"]).run().stdout;
    assert_eq!(plain.matches("OVERLAP FOUND").count(), 2, "{plain}");
    let proof = Ink::new(["check", &m, "--stage", "proof"]).any();
    let asked = proof["not_checked"].as_array().unwrap().iter().any(|q| q["why_not"].as_str().is_some_and(|w| w.starts_with("fits: OVERLAP FOUND") && w.contains("Also meets")));
    assert!(asked && proof["headline"].as_str().unwrap().contains("(fits, meets)"), "{}", pretty(&proof));
    let tight = Ink::new(["require", &s.model("tight.ink", &fit.replace(" shaft))", " shaft) (accuracy 0.001))")), "--plain"]).run().stdout;
    assert!(tight.contains("fits: NO") && tight.contains("meets: NO") && !tight.contains("FOUND"), "{tight}");
}

#[test]
fn a_contact_found_by_angle_does_not_report_the_angle_as_a_time() {
    let s = Scratch::new("contact-angle");
    let m = s.model(
        "wheel.ink",
        r#"(import "std")
        (t-span 0s 4s)
        (body wheel (shape (min (cylinder-z 20 4) (move (box 2 6 4) 0 22.02 0))))
        (body fixed (shape (min (move (box 60 60 4) 0 0 -4) (move (box 4 10 4) 27 0 0))))
        (assembly root (instance w wheel (at (rot-z (* 720 (square (/ t 4s)))))) (instance f fixed))
        (require on (touches (shape-of root/w) (shape-of root/f)))"#,
    );
    let d = ink(["require", &m]);
    let on = &d["requirements"][0];
    assert_eq!(on["verdict"], "yes", "{}", pretty(&d));
    if let Some(t) = on["near"]["params"]["t"].as_f64() {
        assert!((0.0..=4.0).contains(&t), "{}", pretty(on));
    }
}
