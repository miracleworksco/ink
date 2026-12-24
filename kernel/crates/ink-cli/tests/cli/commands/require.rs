use super::*;
use serde_json::json;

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
    let at = |i: usize| if i == 64 { 64.0 * 10.5 - 0.5 + gap } else { i as f64 * 10.5 };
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
