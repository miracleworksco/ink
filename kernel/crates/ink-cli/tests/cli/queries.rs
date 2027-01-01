use crate::common::{num_or_nan as n, *};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const CRATE: &str = "(max (box 60 60 1) (* (sin (* 20 x)) (sin (* 20 y))))";

fn message_has(value: &Value, expected: &[&str]) {
    let message = value.as_str().expect("diagnostic message");
    for text in expected {
        assert!(message.contains(text), "expected {text:?} in {message}");
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

fn has(v: &Value, text: &str) -> bool {
    v.as_str().is_some_and(|s| s.contains(text))
}

fn any_has(v: &Value, text: &str) -> bool {
    v.as_array().is_some_and(|a| a.iter().any(|w| has(w, text)))
}

fn by(v: &Value, key: &str) -> BTreeMap<String, Value> {
    v.as_array().unwrap_or_else(|| panic!("not a list: {}", pretty(v))).iter().map(|r| (r[key].as_str().unwrap_or("?").to_string(), r.clone())).collect()
}

fn fresh<S: AsRef<std::ffi::OsStr>>(sc: &Scratch, args: impl IntoIterator<Item = S>) -> Ink {
    sc.ink(args).env("INK_NO_CACHE", "1")
}

fn first(d: &Value) -> Value {
    d["requirements"][0].clone()
}

fn deadline(secs: f64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    format!("{:.3}", now + secs)
}

#[test]
fn describe_reports_placed_geometry_and_file_claims_in_one_answer() {
    let sc = Scratch::new("describe");
    let file = sc.model(
        "plate.ink",
        r#"(import "std")
        (param step 20)
        (def mounting (min (move (cylinder-z 1 8) -3 0 0) (move (cylinder-z 1 8) 3 0 0)))
        (body plate (shape (subtract (box 12 8 4) mounting (move (cylinder-z 2 10) 50 0 0))))
        (assembly root (instance a plate) (instance b plate (at (rot-y 90) (move step 0 0))))
        (require spacing (value step >= 15))"#,
    );
    let out = sc.ink(["describe", &file, "--contacts", "--res", "0.2"]).ok();
    assert_eq!(out["require"]["verdict"], "passed", "{out}");
    assert_eq!(out["require"]["counts"]["yes"], 1);
    let bodies = by(&out["bodies"], "path");
    let b = &bodies["root/b"];
    assert_eq!(b["body"], "plate");
    assert_eq!(b["mesh"]["genus"], 2);
    assert_eq!(b["features"].as_array().unwrap().len(), 1, "{b}");
    let holes = &b["features"][0];
    assert_eq!(holes["name"], "mounting");
    assert_eq!(holes["axis"], "x");
    assert_eq!(holes["count"], 2);
    assert_eq!(holes["through"], true);
    assert!(holes["centres"].as_array().unwrap().iter().all(|p| n(&p[0]) == 20. && n(&p[2]).abs() == 3.));
    assert_eq!(n(&out["unresolved_regions"]), bodies.values().map(|b| n(&b["mesh"]["unresolved_regions"])).sum::<f64>());
    let volume = 2. * (12. * 8. * 4. - 2. * std::f64::consts::PI * 4.);
    let bounds = &out["volume"]["bounds"];
    assert!(n(&bounds[0]) <= volume && volume <= n(&bounds[1]));
    assert!((n(&out["bbox"]["size"][0]) - 28.).abs() < 1e-6);
    assert!(out["contacts"][0]["witness"]["on_a"].is_array());
    assert_eq!(out["contacts"][0]["overlapping"], false);
    let bad = sc.ink(["describe", &file, "--target", "root/a", "--param", "step=10"]).ok();
    assert_eq!(bad["bodies"].as_array().unwrap().len(), 1);
    assert_eq!(bad["require"]["verdict"], "failed", "{bad}");
    assert_eq!(bad["require"]["requirements"][0]["name"], "spacing");
    assert_eq!(bad["require"]["requirements"][0]["verdict"], "no");
    assert!(bad.get("contacts").is_none());
}

#[test]
fn describe_distinguishes_a_counterbore_from_a_slightly_smaller_through_hole() {
    let sc = Scratch::new("describe-step");
    let file = sc.model(
        "step.ink",
        r#"(import "std")
        (body stepped (shape (subtract (box 20 20 10) (move (cylinder-z 5 8) 0 0 3) (cylinder-z 4.9 20) (cylinder-z 4.9 18) (move (cylinder-z 4.9 20) 0 0 4))))
        (body touching (shape (move (max (box 4 4 4) (move (box 4 4 4) 4 0 0)) 500 0 0)))
        (body empty (shape (max (box 3 3 2) (move (box 5 2 2) 10 0 0))))"#,
    );
    let out = sc.ink(["describe", &file, "--contacts"]).ok();
    let bodies = by(&out["bodies"], "path");
    assert_eq!(bodies["empty"]["empty"], true);
    assert_eq!(bodies["touching"]["empty"], true);
    assert!((n(&out["bbox"]["size"][0]) - 20.).abs() < 1e-6);
    assert_eq!(out["contacts"], json!([]));
    let cuts = bodies["stepped"]["features"].as_array().unwrap();
    assert_eq!(cuts.len(), 2, "{out}");
    for cut in cuts {
        assert_eq!(cut["count"], 1, "{cut}");
        assert_eq!(cut["through"] == true, cut["diameter"] == 9.8, "{cut}");
    }
}

#[test]
fn describe_keeps_edge_cuts_and_buried_voids_distinct_from_holes_and_pockets() {
    let sc = Scratch::new("describe-openings");
    let file = sc.model(
        "cuts.ink",
        r#"(import "std")
        (body edge (shape (subtract (box 20 20 10) (move (cylinder-z 2 12) 9 0 0))))
        (body diagonal (shape (subtract (rotate-z (box 20 20 10) 45) (move (cylinder-z 2 12) 6 6 0))))
        (body sealed (shape (subtract (box 20 20 10) (box 5 5 4) (move (cylinder-z 2 4) 6 0 0))))
        (body open (shape (subtract (box 20 20 10) (move (cylinder-z 2 6) 6 0 4) (move (box 5 5 6) -6 0 4))))"#,
    );
    let out = sc.ink(["describe", &file]).ok();
    let bodies = by(&out["bodies"], "path");
    let kinds = |path: &str| {
        let cuts = bodies[path]["features"].as_array().unwrap();
        assert!(cuts.iter().all(|cut| cut["through"] != true), "{cuts:?}");
        let mut kinds = cuts.iter().map(|cut| cut["kind"].as_str().unwrap()).collect::<Vec<_>>();
        kinds.sort_unstable();
        kinds
    };
    assert_eq!(kinds("edge"), ["cylindrical_cut"]);
    assert_eq!(kinds("diagonal"), ["cylindrical_cut"]);
    assert_eq!(kinds("sealed"), ["cylindrical_cut", "rectangular_cut"]);
    assert_eq!(kinds("open"), ["bore", "pocket"]);
}

#[test]
fn describe_follows_a_thread_through_a_slot_but_ignores_a_plain_flat() {
    let sc = Scratch::new("describe-slotted");
    let file = sc.model(
        "slot.ink",
        r#"(import "std")
        (body shaft (shape (min (max (thread-iso 6 1) (box 2 2 8)) (max (cylinder-z 3 8) (- (neg x) 2.4587341)))))
        (body nut (shape (subtract (box 12 12 8) (thread-iso 6 1) (move (box 10 1 40) 5 0 0))))"#,
    );
    let out = sc.ink(["describe", &file]).ok();
    let bodies = by(&out["bodies"], "path");
    assert_eq!(bodies["shaft"]["features"], json!([]));
    assert!(bodies["nut"]["features"].as_array().unwrap().iter().any(|f| f["kind"] == "thread" && f["internal"] == true && f["major"] == 6.));
}

#[test]
fn describe_checks_the_requested_pose_even_when_zero_is_invalid() {
    let sc = Scratch::new("describe-pose");
    let file = sc.model(
        "pose.ink",
        r#"(import "std")
        (def pose (unit (vec (/ t 1s) 0 0)))
        (body block (shape (move (box 4 4 4) (nth pose 0) 0 0)))
        (require forward (value (nth pose 0) > 0))"#,
    );
    let out = sc.ink(["describe", &file, "--t", "1"]).ok();
    assert_eq!(out["require"]["verdict"], "passed", "{out}");
    assert!((n(&out["bbox"]["max"][0]) - 3.).abs() < 1e-6);
}

#[test]
fn a_hub_cut_beyond_the_face_does_not_cost_the_exact_width() {
    let sc = Scratch::new("hub-run");
    // SS6-46 section with the hub welded across the 60 mm end plane.
    let file = sc.model(
        "hub.ink",
        r#"(import "std")
        (def blank (min (extrude-z (circle-2d 144) 0 60)
                        (extrude-z (circle-2d 90) 60 83)
                        (extrude-z (circle-2d 90) 59 61)))
        (def run (nth (mesh-teeth blank 46 6 1e-7) 0))
        (require full (value (- (nth run 1) (nth run 0)) >= 60))"#,
    );
    let row = first(&fresh(&sc, ["require", &file]).ok());
    assert_eq!(row["verdict"], "yes");
    assert_eq!(row["value"], 60.0);
}

#[test]
fn a_material_run_cannot_reuse_the_outer_ends() {
    let sc = Scratch::new("runs");
    // Material on 0..2 and 6..8, without an explicit cut plane in the gap.
    let file = sc.model(
        "runs.ink",
        r#"(import "std")
        (def f (max (circle-2d 5) (neg z) (- z 8) (min (- (* z z) 4) (- 36 (* z z)))))
        (def hull (bounds f (vec) (ends z 1e-7)))
        (def run (nth (bounds f (vec) (runs z 1e-7)) 0))
        (require outer (value (- (nth (nth hull 1) 2) (nth (nth hull 0) 2)) > 7))
        (require continuous (value (- (nth run 1) (nth run 0)) > 7))"#,
    );
    let d = fresh(&sc, ["require", &file]).any();
    let rows = by(&d["requirements"], "name");
    assert_eq!(rows["outer"]["verdict"], "yes");
    assert_ne!(rows["continuous"]["verdict"], "yes");
}

#[test]
fn automatic_checks_keep_the_inventory_and_search_the_declared_range() {
    let sc = Scratch::new("automatic-check");
    let file = sc.model(
        "fit.ink",
        r#"(import "std")
        (param w 20 (tol -0.5 0.5))
        (body plate (shape (box w 10 10)))
        (def guess (estimate-when 5 (- w 20.25) "inner guard"))
        (def nested (estimate-when 9 guess "outer guard"))
        (require narrow (value w <= 20.1))
        (require fits (disjoint (shape-of plate) (move (sphere 2) 50 0 0)))"#,
    );
    let check = fresh(&sc, ["check", &file]).ok();
    let separate = fresh(&sc, ["require", "--name=narrow", "--name=fits", "--", &file]).any();
    let joined = fresh(&sc, ["check", "--", &file]).env("INK_CHECK_SESSION", sc.path("")).run();
    assert_eq!(joined.code, Some(3));
    let joined = joined.json();
    let report: Value = serde_json::from_slice(&std::fs::read(sc.path("checked")).unwrap()).unwrap();
    for key in ["sources", "requirements", "warnings", "params"] {
        assert!(same(&report[key], &check[key]), "{key}");
    }
    assert_eq!(joined["sources"], check["sources"]);
    let rows = by(&joined["requirements"], "name");
    assert_eq!(rows["narrow"]["verdict"], "no");
    assert_eq!(rows["fits"]["verdict"], "yes");
    let reference = by(&separate["requirements"], "name");
    for (name, row) in rows {
        for key in ["verdict", "strength", "claim", "witness_on_inputs", "params", "accuracy"] {
            assert_eq!(row[key], reference[&name][key], "{name} {key}");
        }
    }
}

#[test]
fn a_timed_query_loads_std_sweeps() {
    let sc = Scratch::new("timed-sweeps");
    for (name, field) in [
        ("sweep", "(sweep (rect-2d 2 2) (vec (vec 0 0 0) (vec 10 0 0)) (vec 0 0 1))"),
        ("path-sweep", "(path-sweep (rect-2d 2 2) (path (vec (path-line (vec 0 0 0) (vec 10 0 0))) (vec 0 0 1)))"),
    ] {
        let file =
            sc.model(&format!("{name}.ink"), &format!("(import \"std\")\n(body swept (shape {field}))\n(assembly root (instance a swept) (instance b swept (at (move 0 3 0))))"));
        for command in ["interfere", "render", "mass"] {
            let d = fresh(&sc, [command, &file, "--timeout", "0.000001"]).ok();
            assert_eq!(d["stopped"], true, "{name} / {command}: {d}");
        }
    }
}

#[test]
fn a_stopped_enclosure_does_not_say_a_shape_is_unbounded() {
    let sc = Scratch::new("timed-enclosures");
    let file = sc.model("far.ink", "(import \"std\")\n(body part (shape (move (box 2 2 2) 2000 0 0)))");
    for command in ["bounds", "mass", "check", "render", "slice", "components"] {
        let d = fresh(&sc, [command, &file, "--timeout", "0.000001"]).ok();
        let text = d.to_string();
        assert_eq!(d["stopped"], true, "{command}: {d}");
        assert!(!text.contains("not proven bounded") && !text.contains("\"unbounded\":true") && !text.contains("\"empty\":true"), "{command}: {d}");
    }

    let published = sc.model("published.ink", "(import \"std\")\n(body part (shape (box 10 10 10)) (attr mass 1g))");
    let d = fresh(&sc, ["mass", &published, "--timeout", "0.000001"]).ok();
    assert_eq!(d["stopped"], true, "{d}");
    message_has(&d["reason"], &["published mass", "stopped by the time limit"]);

    let contact = sc.model("contact.ink", "(import \"std\")\n(body part (shape (box 2 2 2)))\n(assembly root (instance a part) (instance b part) (contact a b (box 3 3 3)))");
    let d = fresh(&sc, ["require", &contact, "--timeout", "0.000001"]).ok();
    assert!(d["stopped"] == true && d["all_yes"] == false, "{d}");
    message_has(&d["reason"], &["contact zone", "stopped by the time limit"]);
}

#[test]
fn an_interfere_stopped_before_planning_has_no_pair_counts() {
    let sc = Scratch::new("st-interfere-cli-timeout");
    let blocks: String = (0..6).map(|i| format!(" (instance s{i} block (at (move {} 0 0)))", 3 * i)).collect();
    let slid = sc.model(
        "timeout-slide.ink",
        &format!(
            "(import \"std\")\n(t-span 0 1s)\n(body block (shape (box 2 2 2)))\n\
             (assembly root (instance m block (at (move (* 15 (/ t 1s)) 0 1.5))){blocks})\n"
        ),
    );
    let stopped = [fresh(&sc, ["interfere", &slid]).env("INK_DEADLINE", deadline(-1.0)).ok(), fresh(&sc, ["interfere", &slid, "--timeout", "0.000001"]).ok()];
    for d in stopped {
        assert!(d["stopped"] == true && d["planning_incomplete"] == true && d["pairs"] == json!([]), "{}", pretty(&d));
        assert_eq!(d["all_pairs_proven_clear"], false);
        for key in ["pairs_apart_by_bounding_boxes", "overlapping_pairs", "undecided_pairs", "near_pairs", "auto_fastener_contact_pairs"] {
            assert!(d.get(key).is_none(), "{}", pretty(&d));
        }
    }

    let done = fresh(&sc, ["interfere", &slid, "--timeout", "2min"]).ok();
    assert!(done.get("stopped").is_none() && done["overlapping_pairs"].as_u64().unwrap_or(0) >= 1, "{}", pretty(&done));
}

#[test]
fn interfere_counts_an_estimated_overlap_in_its_total() {
    let sc = Scratch::new("interfere-estimated-overlap");
    let model = sc.model(
        "sampled.ink",
        r#"(import "std")
(body block (shape (box 2 2 2)))
(body sampled (shape (grid-bake (box 2 2 2) (res 0.25))))
(assembly root (instance a block) (instance b sampled))"#,
    );
    let threads = std::env::var("RAYON_NUM_THREADS").unwrap_or_else(|_| THREADS.into());
    let d = fresh(&sc, ["interfere", &model]).env("RAYON_NUM_THREADS", threads).ok();
    assert_eq!(d["pairs"].as_array().unwrap().len(), 1);
    assert_eq!(d["pairs"][0]["status"], "fails");
    assert_eq!(d["pairs"][0]["accuracy"], Value::Null);
    assert_eq!(d["overlapping_pairs"], 1);
    assert_eq!(d["overlapping_pairs_estimated"], 1);
}

#[test]
fn a_pair_with_a_moving_field_gives_the_same_rows_on_one_and_four_threads() {
    let sc = Scratch::new("interfere-thread-count");
    let model = sc.model(
        "moving-field.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body base (shape (box 10 10 2)))\n\
         (body moving (shape (move (cylinder-z (+ 1 (/ t 1s)) 2) (* 8 (/ t 1s)) 0 0)))\n\
         (assembly root (instance m moving (at (move 0 0 1.75)))\n\
           (instance a base (at (move 7 0 0))) (instance b base (at (move 16.75 0 0))))\n",
    );
    let rows = |threads: &str| {
        let mut doc = fresh(&sc, ["interfere", &model]).env("RAYON_NUM_THREADS", threads).ok();
        let rows = doc["pairs"].as_array_mut().unwrap();
        for row in rows.iter_mut() {
            let row = row.as_object_mut().unwrap();
            row.remove("ms");
            row.remove("cached");
        }
        rows.clone()
    };
    let one = rows("1");
    assert!(one.len() >= 2 && one.iter().any(|row| verdict(row) == "fails"), "{one:?}");
    assert_eq!(one, rows("4"));
}

#[test]
fn interfere_accounts_for_every_belt_pair_and_obeys_the_deadline() {
    let sc = Scratch::new("st-interfere-upgrade-stop");
    let model = "(import \"std\")\n(t-span 0 3s)\n(def centres (* 0.5 (- 200 (* 2 pi 25))))\n(def moved (* 30 (/ t 1s)))\n\
         (def tread (belt-loop-path (vec (vec (* -0.5 centres) 0 25 1) (vec (* 0.5 centres) 0 25 1))))\n\
         (body slat (shape (move (box 18.5 4 50) 10 -2 0)))\n(body roller (shape (cylinder-z 24.8 56)))\n\
         (assembly root (instance r0 roller (at (move (* -0.5 centres) 0 0)) (turn z (rad->deg (/ (neg moved) 25))))\n\
          (for i (range 6) (instance slat-$i slat (path-link-at tread (- (* i 20) moved) 20))))\n";
    let f = sc.model("belt.ink", model);
    let log = sc.path("progress.jsonl");
    let d = fresh(&sc, ["interfere", &f]).env("INK_PROGRESS", &log).ok();
    assert!(d.get("stopped").is_none(), "{d}");
    let mut first_decided: BTreeMap<String, String> = BTreeMap::new();
    for l in std::fs::read_to_string(&log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        if let Some(st) = l["status"].as_str()
            && st != "unknown"
        {
            first_decided.entry(l["done"].to_string()).or_insert_with(|| st.to_string());
        }
    }
    let pairs = d["pairs"].as_array().cloned().unwrap_or_default();
    assert_eq!(pairs.len() as f64 + n(&d["pairs_apart_by_bounding_boxes"]), 21.0);
    assert_eq!(d["all_pairs_proven_clear"], false);
    assert!(first_decided.values().any(|st| st == "fails"));
    for pair in &pairs {
        if let Some(was) = first_decided.remove(&pair["pair"].to_string()) {
            assert_ne!(verdict(pair), "unknown", "{pair}");
            if was == "fails" {
                assert_eq!(verdict(pair), "fails", "{pair}");
            }
        }
    }
    assert!(first_decided.is_empty(), "missing pairs: {first_decided:?}");

    // Give the real CLI deadline ample work, independent of the upgrade test.
    let long = sc.model("long.ink", &model.replace("(range 6)", "(range 60)"));
    let (limit, stop) = stop_at(0.1);
    let (d, cpu) = fresh(&sc, ["interfere", &long]).env("INK_DEADLINE", limit).cpu_past(stop);
    assert!(d["stopped"] == true && cpu < 2.0 * PAST_CPU_S, "{cpu:.2} CPU s past stop: {d}");
}

#[test]
fn mass_reads_the_materials_density_else_its_density_attr_and_a_density_named_that_a_body_lacks_is_an_error() {
    let sc = Scratch::new("st-material");
    let mat = sc.model(
        "mat.ink",
        "(import \"std\")\n(body a (shape (box 20 20 20)) (attr material \"petg\"))\n(body b (shape (box 20 20 20)) (attr material \"petg\") (attr density 2g/cm3))\n",
    );
    let m: BTreeMap<String, f64> = by(&sc.ink(["mass", &mat]).ok()["targets"], "target").into_iter().map(|(k, v)| (k, n(&v["mass"]))).collect();
    assert!((m["a"] - 10.16).abs() < 0.01 && (m["b"] - 16.0).abs() < 0.01, "{m:?}");
    let e = sc.ink(["mass", &mat, "--density", "densitty"]).err()["error"].clone();
    assert!(e["message"] == "'a' has no attr 'densitty'" && e["hint"] == "its attrs: material", "mass: {}", pretty(&e));
}

/// Every kind of wire weighs what a metre of it does times its length, its loose cores by theirs. A flat one of 20 g a metre was drawn at 3 g a metre, and passed for under 1 g.
#[test]
fn a_wire_of_any_make_weighs_its_grams_a_metre_times_its_length() {
    let s = Scratch::new("wire-kinds");
    let cores = "(cores (1 a/two/1 b/two/1) (2 a/two/2 b/two/2)) (strip from 20) (strip to 20)";
    // Each with what its body weighs, g: by the grams a metre said, or worked out by hand from std's strands and plastic, 192 mm face to face
    // or cut to the length said. Of 200 mm with 20 stripped at each end 160 are jacketed.
    let kinds = [
        ("flat", "a/w b/w (flat-cable 6 7.62 0.89 3 20 \"flat\")".to_string(), 20.0 * 0.192),
        ("ribbon", "a/w b/w (ribbon 6 3)".into(), 6.0 * 1.4936 * 0.192),
        ("folded", "a/w c/w (flat-cable 6 7.62 0.89 3 20 \"flat\") (folded 1.5) (length 240)".into(), 20.0 * 0.240),
        ("round", "a/one b/one (pvc-wire 20) (length 200)".into(), 7.2336 * 0.200),
        ("made", "a/one b/one (wire-make 1.5 9 20 100 100 \"round\") (length 200)".into(), 20.0 * 0.200),
        ("sheathed", format!("(concat (vec 1.5 8 14 60 200 \"sheathed\") (vec (vec \"cores\" \"1\" \"2\") (vec \"core\" (fep-wire 28)))) (length 200) {cores}"), 14.0 * 0.160),
        (
            "twisted",
            format!("(concat (stranded-wire 14 0.127 2 30 1.4 3 \"twisted\") (vec (vec \"cores\" \"1\" \"2\") (vec \"core\" (fep-wire 28)))) (length 200) {cores}"),
            5.6436 * 0.160,
        ),
    ];
    let end = |name: &str, way: f64, six: &str, two: &str| {
        format!(
            "(body {name} (shape (box-bounds -12 12 -4 4 0 11)) (port w (at (rot-x 90) (move 0 -4 9)) (pins {six}) (seats 2) (pitch 1.27) (lead 3))
             (port one (at (rot-x 90) (move {} -4 5)) (pins 1) (lead 3)) (port two (at (rot-x 90) (move {} -4 3)) (pins {two}) (pitch 1.6) (lead 3)))\n",
            10.0 * way,
            -8.0 * way
        )
    };
    let mut text = format!("(import \"std\")\n{}{}", end("near", 1.0, "6 5 4 3 2 1", "1 2"), end("far", -1.0, "1 2 3 4 5 6", "2 1"));
    let (mut placed, mut asked) = (String::new(), String::new());
    for (i, (name, wire, grams)) in kinds.iter().enumerate() {
        let other = if *name == "folded" { "(instance c near (at (rot-z 90) (move 100 -70 0)))" } else { "(instance b far (at (rot-z 180) (move 0 -200 0)))" };
        text += &format!("(assembly {name} (instance a near) {other} (wiring w (wire x {wire})))\n");
        asked += &format!("(require {name}-light (integral root/{name}/w/x (attr density) < {}))\n", 0.9 * grams);
        placed += &format!("(instance {name} {name} (at (move {} 0 0)))", 300 * i);
    }
    let m = s.model("kinds.ink", &format!("{text}(assembly root {placed})\n{asked}"));
    let found: BTreeMap<String, f64> =
        by(&s.ink(["mass", &m, "--target", "root"]).ok()["targets"], "target").into_iter().filter(|(k, _)| k.contains("/w/")).map(|(k, v)| (k, n(&v["mass"]))).collect();
    for (name, _, grams) in &kinds {
        let read = found[&format!("root/{name}/w/x")];
        assert!((read / grams - 1.0).abs() < 0.005, "{name}: {read} g, by hand {grams}");
        let light = s.ink(["require", &m, "--name", &format!("{name}-light")]).any();
        assert_eq!(statuses(&light)[&format!("{name}-light")], "fails estimate", "{}", pretty(&light));
    }
    let loose: Vec<f64> = found.iter().filter(|(k, _)| k.contains("/x.")).map(|(_, v)| *v).collect();
    assert!(loose.len() == 8 && loose.iter().all(|g| (g / (2.2683 * 0.020) - 1.0).abs() < 0.005), "{found:?}");
}

#[test]
fn a_distant_body_keeps_its_moments_and_a_negative_density_is_refused() {
    let sc = Scratch::new("mass-far");
    let far = sc.model(
        "far.ink",
        "(import \"std\")\n(body cube (shape (move (box 1 1 1) 100000000 100000000 100000000)) (attr density 0.001g/mm3))\n(assembly root (instance cube cube))\n",
    );
    let d = sc.ink(["mass", &far, "--target", "root", "--keys", "mass,principal_moments"]).ok();
    let p = d["total"]["principal_moments"].as_array().cloned().unwrap_or_default();
    assert!(p.len() == 3 && p.iter().all(|v| (v.as_f64().unwrap() * 6000.0 - 1.0).abs() < 1e-6), "{}", pretty(&d));
    let signed = sc.model("signed.ink", "(import \"std\")\n(body b (shape (box 2 2 2)) (attr mx (- x 2)))\n");
    let e = sc.ink(["mass", &signed, "--density", "mx"]).err()["error"].clone();
    assert!(has(&e["message"], "--density mx on 'b'") && has(&e["message"], "-3.95"), "{}", pretty(&e));
}

const BARE: &str = r#"(import "std")
(body steel (shape (box 10 10 10)) (attr material "steel"))
(body bare (shape (box 10 10 10)))
(def shape (box 10 10 10))
(assembly root (instance a steel) (instance b bare (at (move 20 0 0))) (instance c bare (at (move 40 0 0))))
"#;

#[test]
fn a_body_with_no_density_has_no_mass_and_the_total_names_it_once_by_body() {
    let sc = Scratch::new("st-bare");
    let bare = sc.model("bare.ink", BARE);
    let d = sc.ink(["mass", &bare]).ok();
    let t = by(&d["targets"], "target");
    let b = &t["root/b"];
    let no_mass = &d["total"]["no_mass"];
    assert!(
        (n(&t["root/a"]["mass"]) - 7.85).abs() < 0.01
            && b["mass"].is_null()
            && b["center_of_mass"].is_null()
            && b["density"].is_null()
            && (n(&b["volume"]["estimate"]) / 1000.0 - 1.0).abs() < 0.02
            && t.values().all(|x| x.get("no_mass").is_none())
            && d["total"]["mass"].is_null()
            && d["total"]["without_mass"] == json!({"bare": ["root/b", "root/c"]})
            && has(no_mass, "(attr material NAME)")
            && has(no_mass, "--target T --density"),
        "{}",
        pretty(&d)
    );
    let d = sc.ink(["mass", &bare, "--target", "shape", "--keys", "mass,inertia"]).ok();
    assert!(d["targets"][0]["mass"].is_null() && d["targets"][0]["inertia"].is_null() && d["total"]["without_mass"] == json!({"shape": ["shape"]}), "{}", pretty(&d));
}

#[test]
fn a_claim_over_a_body_with_no_density_names_it_and_its_file() {
    let sc = Scratch::new("st-bare-claim");
    sc.model("bare.ink", BARE);
    let claim = sc.model("bare-claim.ink", "(import \"bare.ink\" as k)\n(assembly root (instance b k.bare))\n(require light (integral root (attr density) < 10))\n");
    let e = sc.ink(["check", &claim]).err()["error"].clone();
    let m = e["message"].as_str().unwrap_or("");
    assert!(
        m.starts_with("'root/b' (body 'k.bare' in ")
            && m.ends_with("bare.ink) has no attr 'density'")
            && has(&e["hint"], "Give its body (attr material NAME) or (attr density 7.85g/cm3) in the file that defines it")
            && has(&e["hint"], "an assembly placing it a published (attr mass M)"),
        "{}",
        pretty(&e)
    );
}

#[test]
fn an_assemblys_published_mass_is_shared_by_its_bodies_measured_at_the_params_defaults() {
    let sc = Scratch::new("st-drive-mass");
    let am = sc.model(
        "drive-mass.ink",
        r#"(import "std")
(param w 10)
(body case (shape (box w 10 10)))
(body out (shape (move (box 2 2 2) 0 0 6)))
(body shaft (shape (move (box 1 1 4) 3 0 0)) (attr material "steel"))
(assembly (drive (angle 0)) (attr mass 20g) (instance case case) (instance o1 out) (instance o2 out (at (move 5 0 0)))
  (instance s shaft (at) (turn z angle)))
"#,
    );
    let d = sc.ink(["mass", &am, "--target", "drive"]).ok();
    let t = by(&d["targets"], "target");
    assert!(
        (n(&d["total"]["mass"]) - 20.0).abs() < 1e-6
            && (n(&t["drive/s"]["mass"]) - 4.0 * 0.00785).abs() < 1e-4
            && t["drive/o1"]["mass"] == t["drive/o2"]["mass"]
            && t["drive/case"]["density"].as_str().is_some_and(|s| s.starts_with("published mass of 'drive', less what its bodies with a density of their own weigh")),
        "{}",
        pretty(&d)
    );
    let d = sc.ink(["mass", &am, "--target", "drive", "--param", "w=20"]).ok();
    assert!((n(&d["total"]["mass"]) - (20.0 + n(&d["targets"][0]["mass"]) / 2.0)).abs() < 1e-3, "{}", pretty(&d));
}

#[test]
fn an_assemblys_mass_that_gives_no_body_a_density_is_a_warning() {
    let sc = Scratch::new("st-inert");
    let inert = sc.model(
        "inert-mass.ink",
        r#"(import "std")
(body plate (shape (box 50 50 5)) (attr material "aluminum-6061"))
(body post (shape (move (cylinder-z 5 40) 0 0 20)) (attr material "steel"))
(assembly root (attr mass 5000g) (instance p plate) (instance q post))
"#,
    );
    let c = sc.ink(["check", &inert, "--load"]).ok();
    let (w, a) = (&c["warnings"], &c["assemblies"][0]["mass"]);
    let d = sc.ink(["mass", &inert]).ok();
    let want = 50.0 * 50.0 * 5.0 * 0.0027 + std::f64::consts::PI * 25.0 * 40.0 * 0.00785;
    assert!(
        w.as_array().is_some_and(|w| w.len() == 1)
            && has(&w[0], "the (attr mass ...) of assembly 'root' gives no body a density")
            && n(&a["published"]) == 5000.0
            && a["met"].is_null()
            && a["why"].as_str().is_some_and(|s| s.starts_with("gives no body a density"))
            && (n(&d["total"]["mass"]) - want).abs() < 1.0,
        "{}\n{}\n{}",
        pretty(w),
        pretty(a),
        pretty(&d["total"])
    );
}

#[test]
fn check_warns_of_a_mass_too_dense_for_its_bodies_boxes_as_mass_refuses_it() {
    let sc = Scratch::new("st-dense");
    let dense = sc.model("dense.ink", "(import \"std\")\n(body payload (shape (box 60 30 20)) (attr mass 1.2kg))\n(assembly root (instance p payload))\n");
    let c = sc.ink(["check", &dense]).ok();
    let m = sc.ink(["mass", &dense]).err();
    assert!(
        any_has(&c["warnings"], "payload.mass-density: 1200 g published mass implies density at least 0.03")
            && any_has(&c["warnings"], "its bodies' boxes hold at most 36")
            && has(&m["error"]["message"], "do not establish the expected 0.00000005..0.023"),
        "{}\n{}",
        pretty(&c["warnings"]),
        pretty(&m)
    );
}

#[test]
fn a_full_check_warns_of_a_published_mass_that_cannot_be_weighed_and_load_measures_none() {
    let sc = Scratch::new("st-heavy");
    let heavy = sc.model(
        "heavy-mass.ink",
        "(import \"std\")\n(body s (shape (box 20 20 20)) (attr material \"steel\"))\n(body c (shape (move (box 5 5 5) 0 0 20)))\n(assembly root (attr mass 20g) (instance s s) (instance c c))\n",
    );
    let (c, cl) = (sc.ink(["check", &heavy]).ok(), sc.ink(["check", &heavy, "--load"]).ok());
    let (a, al) = (&c["assemblies"][0]["mass"], &cl["assemblies"][0]["mass"]);
    assert!(
        any_has(&c["warnings"], "more than its published 20 g")
            && cl["warnings"] == json!([])
            && n(&a["published"]) == 20.0
            && a["met"] == json!(false)
            && has(&a["why"], "more than its published 20 g")
            && same(al, &json!({"published": 20, "met": null, "why": "checked by ink check, not with --load"})),
        "{}\n{}\n{}\n{}",
        pretty(&c["warnings"]),
        pretty(&cl["warnings"]),
        pretty(a),
        pretty(al)
    );
}

#[test]
fn a_published_mass_nothing_weighs_does_not_refuse_a_toleranced_claim() {
    let sc = Scratch::new("st-tol-mass");
    let base = "(import \"std\")\n(param w 20 (tol -0.5 0.5))\n(body b (shape (box w 10 10)) (attr mass 10g))\n(require fits (subset (shape-of b) (box 30 30 30)))\n";
    let a = sc.ink(["require", &sc.model("tol-mass.ink", base)]).ok();
    let r = sc.ink(["require", &sc.model("tol-weighed.ink", &format!("{base}(require light (integral b (attr density) < 200))\n"))]).err();
    assert!(a["counts"] == json!({"yes": 1}) && has(&r["error"]["message"], "depends on ranged 'w'"), "{}\n{}", pretty(&a), pretty(&r));
}

#[test]
fn a_proof_rests_on_no_more_than_the_field_shows() {
    let sc = Scratch::new("field-shows");
    let src = "(import \"std\")\n(require zero (value (- (+ 1e16 (+ (- x x) 0.5)) 1e16) <= 0))\n(require times (value (- (+ 1e16 (+ (* 0 x) 0.5)) 1e16) <= 0))\n\
               (require written (value (- (+ 1e16 0.5) 1e16) <= 0))\n";
    let d = sc.ink(["require", &sc.model("fold.ink", src)]).any();
    let status = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap()["status"].clone();
    assert!(status("zero") != "holds" && status("times") != "holds" && status("written") == "fails", "{}", pretty(&d));
    let time = "(import \"std\")\n(t-span 0 1s)\n(require of-t (value (- (+ 1e16 (+ (* 0 (/ t 1s)) 0.5)) 1e16) <= 0))\n";
    let d = sc.ink(["require", &sc.model("time.ink", time)]).any();
    assert_ne!(d["requirements"][0]["status"], "holds", "{}", pretty(&d));
    let band = sc.model("band.ink", "(import \"std\")\n(body b (shape (- (- (+ 1e16 (+ (* 0 x) 0.5)) 1e16) 0.3)))\n");
    let e = sc.ink(["eval", &band, "--points", "[[0,0,0]]"]).any();
    let row = &e["targets"][0]["results"]["rows"][0];
    let at = |key: &str| e["targets"][0]["results"]["columns"].as_array().unwrap().iter().position(|c| c == key).map(|i| row[i].clone());
    assert!(at("inside") == Some(Value::Null) && at("band").is_some_and(|b| b[0].as_f64() < Some(0.2) && b[1].as_f64() > Some(0.2)), "{}", pretty(&e));
    let warp = "(import \"std\")\n(def s (select y -1 1))\n(def k (+ 0.001 (* 3 (abs (* (- x s) (+ x s))))))\n(def f (- (* (square x) x) (* 3 x)))\n\
                (def folded (warp (lipschitz k f) s y z))\n(require range-claim (range folded -3 -1 (box 2 2 2)))\n";
    let d = sc.ink(["require", &sc.model("warp.ink", warp)]).any();
    assert_eq!(d["requirements"][0]["status"], "fails", "{}", pretty(&d));
}

#[test]
fn a_typical_strength_makes_a_claim_on_it_an_estimate() {
    let sc = Scratch::new("typical-strength");
    let src = "(import \"std\")\n(def stress 30)\n(require pla (value stress < (get (material \"pla\") \"yield\")))\n\
               (require al (value stress < (* 0.8 (get (material \"aluminum-6061-t6-extrusion\") \"yield\"))))\n(require written (value stress < 51))\n";
    let d = sc.ink(["require", &sc.model("strength.ink", src)]).ok();
    let row = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    let pla = row("pla");
    assert!(verdict(&pla) == "holds estimate" && pla["typical_strengths"] == json!(["pla-prusament-fff-horizontal yield (datasheet typical)"]), "{}", pretty(&pla));
    for name in ["al", "written"] {
        assert!(verdict(&row(name)) == "holds" && row(name).get("typical_strengths").is_none(), "{}", pretty(&row(name)));
    }
}

#[test]
fn a_published_masss_tolerance_reaches_what_shares_it() {
    let sc = Scratch::new("mass-tolerance");
    let src = |m: &str, bound: &str| {
        format!(
            "(import \"std\")\n(param m {m})\n(body known (shape (sphere 10)) (attr density 0.001g/mm3))\n(body plug (shape (box 1 1 1)))\n\
             (assembly root (attr mass m) (instance b known) (instance p plug (at (move 12 0 0))))\n(require light (integral root/p (attr density) < {bound}))\n"
        )
    };
    let ask = |name: &str, m: &str, bound: &str| {
        let d = sc.ink(["require", &sc.model(name, &src(m, bound))]).any();
        d["requirements"][0].clone()
    };
    let tol = "4.19g (tol -0.5mg 0.5mg)";
    assert_eq!(verdict(&ask("wide.ink", tol, "3mg")), "holds estimate");
    let tight = ask("tight.ink", tol, "1.3mg");
    assert!(verdict(&tight).starts_with("fails") && tight["value"].as_f64().is_some_and(|v| v > 1.3e-3), "{}", pretty(&tight));
    assert_eq!(verdict(&ask("exact.ink", "4.19g", "1.3mg")), "holds estimate");
    let none = ask("none.ink", "4.1888g (tol -2mg 2mg)", "1.3mg");
    assert!(none["status"] == "unknown" && pretty(&none).contains("leaves these bodies nothing"), "{}", pretty(&none));
}

#[test]
fn bodies_sharing_a_published_mass_keep_theirs_as_one_deforms() {
    let sc = Scratch::new("kept-share");
    let m = sc.model(
        "spring.ink",
        "(import \"std\")\n(t-span 0 2s)\n(body base (shape (box 20 20 10)))\n(body spring (shape (move (cylinder-z 5 (- 20 (* 5 (/ t 1s)))) 30 0 0)))\n\
         (assembly root (attr mass 100g) (instance b base) (instance s spring))\n",
    );
    let at = |t: &str| -> Vec<f64> {
        let d = ink(["mass", &m, "--t", t]);
        d["targets"].as_array().unwrap().iter().map(|x| x["mass"].as_f64().unwrap()).collect()
    };
    let (start, later) = (at("0"), at("1.5"));
    assert!((start[0] + start[1] - 100.0).abs() < 0.5 && (start[0] - 71.8).abs() < 0.3, "{start:?}");
    for (a, b) in start.iter().zip(&later) {
        assert!((a - b).abs() < 0.05 * a / 100.0 + 1e-6, "{start:?} then {later:?}");
    }
}

#[test]
fn a_published_mass_whose_volume_does_not_settle_loads_and_says_so() {
    let sc = Scratch::new("st-sheet");
    let sheet = sc.model("sheet.ink", &format!("(import \"std\")\n(body sheet (shape {CRATE}) (attr mass 2.7g))\n"));
    let s = sc.ink(["mass", &sheet]).ok();
    assert!(
        (n(&s["total"]["mass"]) / 2.7 - 1.0).abs() < 0.02
            && has(&s["targets"][0]["unsettled"], "halving")
            && has(&s["unsettled"]["sheet.mass-density"], "halving")
            && s["solved_inputs"] == json!(["sheet.mass-density"]),
        "{}",
        pretty(&s)
    );
    let claims = sc.model("claims.ink", r#"(import "sheet.ink") (require weight (integral sheet (attr density) < 1000g)) (require width (value 8 < 7))"#);
    let report = sc.ink(["require", &claims]).any();
    assert_eq!(report["requirements"][0]["status"], "unknown");
    message_has(&report["requirements"][0]["unavailable"], &["sheet.mass-density", "measurement bounds", "0.00000005..0.023"]);
    assert_eq!(report["requirements"][1]["status"], "fails");
}

#[test]
fn a_published_mass_on_a_thread_is_read() {
    let sc = Scratch::new("st-lead-screw");
    let screw = sc.model(
        "screw.ink",
        "(import \"std\")\n\
         (def k pi)\n\
         (def a (* 4 (atan2 y x)))\n\
         (def w (/ (atan2 (abs (- (* (sin (* k z)) (cos a)) (* (cos (* k z)) (sin a)))) (+ (* (cos (* k z)) (cos a)) (* (sin (* k z)) (sin a)))) k))\n\
         (def r (len2 x y))\n\
         (def flank (+ (* (sin (deg->rad 15)) (- r 3.5)) (* (cos (deg->rad 15)) (- w 0.5))))\n\
         (body screw (shape (max (min (- r 2.75) (max (- r 4) flank)) (slab-z 0 100))) (attr mass 35g))\n\
         (require light (integral screw (attr density) < 1000g))\n",
    );
    let report = sc.ink(["require", &screw]).any();
    assert_eq!(report["requirements"][0]["status"], "holds", "{}", pretty(&report));
}

#[test]
fn check_lists_an_assemblys_published_mass_met_and_unsettled_where_its_density_is() {
    let sc = Scratch::new("st-sheets");
    let nested = sc.model(
        "sheets.ink",
        &format!("(import \"std\")\n(body sheet (shape {CRATE}))\n(body cube (shape (move (box 10 10 10) 0 0 20)))\n(assembly inner (attr mass 2.7g) (instance s sheet))\n(assembly root (attr mass 10g) (instance i inner) (instance c cube))\n"),
    );
    let c = sc.ink(["check", &nested]).ok();
    let a: BTreeMap<String, Value> = by(&c["assemblies"], "name").into_iter().map(|(k, v)| (k, v["mass"].clone())).collect();
    let (root, inner) = (&a["root"], &a["inner"]);
    assert!(
        n(&root["published"]) == 10.0
            && root["met"] == json!(true)
            && root["density"] == "root.mass-density"
            && root.get("unsettled").is_none()
            && inner["met"] == json!(true)
            && has(&inner["unsettled"]["inner.mass-density"], "halving"),
        "{}",
        pretty(&json!(a))
    );
}

#[test]
fn a_published_mass_is_of_the_defaults_and_sums_at_the_placed_centroids() {
    let sc = Scratch::new("st-placed-mass");
    let mat = sc.model(
        "placed.ink",
        "(import \"std\")\n(param w 20)\n(body b (shape (box w 10 10)) (attr mass 19.9g))\n(assembly root (instance a b) (instance b b (at (rot-z 90) (move 40 0 0))))\n",
    );
    for w in [20.0, 40.0] {
        let m = sc.ink(["mass", &mat, "--param", &format!("w={w}")]).ok();
        let c = &m["total"]["center_of_mass"];
        let off = ((n(&c[0]) - 20.0).powi(2) + n(&c[1]).powi(2) + n(&c[2]).powi(2)).sqrt();
        assert!(
            (n(&m["total"]["mass"]) / (39.8 * w / 20.0) - 1.0).abs() < 0.01
                && off < 0.01
                && m["targets"]
                    .as_array()
                    .is_some_and(|t| t.iter().all(|t| t["density"].as_str().is_some_and(|d| d.starts_with("published mass of 'b' over its volume") && d.contains("centroid"))))
                && m.get("solved_inputs").is_some(),
            "w = {w}: {}",
            pretty(&m)
        );
    }
}

#[test]
fn a_field_is_read_for_its_sign_and_only_what_it_shows() {
    let sc = Scratch::new("field-sign");
    let thick = sc.model("thick.ink", "(import \"std\")\n(def part (max (box 10 10 10) (- -1e-10 (abs (- z 3)))))\n(require thick (min-thickness part > 6) (res 0.5))\n");
    let d = sc.ink(["require", &thick]).ok();
    assert_eq!(verdict(&d["requirements"][0]), "holds estimate", "{}", pretty(&d));
    let warns = |name: &str, src: &str| -> Vec<String> {
        let d = sc.ink(["check", &sc.model(name, src)]).ok();
        d["warnings"].as_array().map(|w| w.iter().map(|x| x.as_str().unwrap().to_string()).collect()).unwrap_or_default()
    };
    let arc = "(def arc (map (lambda (k) (let ((a (* pi (/ k 39) (/ 2 3)))) (vec (* 3 (cos a)) (* 3 (sin a)) 0))) (range 40)))";
    assert!(warns("edge.ink", &format!("(import \"std\")\n{arc}\n(body s (shape (sweep (rect-2d 10 1) arc (vec 0 0 1))))\n")).is_empty());
    let flat = warns("flat.ink", &format!("(import \"std\")\n{arc}\n(body s (shape (sweep (rect-2d 1 10) arc (vec 0 0 1))))\n"));
    assert!(flat.len() == 1 && flat[0].contains("turns too sharply"), "{flat:?}");
}

#[test]
fn a_distance_to_an_empty_assembly_and_a_thickness_no_sample_measured_say_so() {
    let sc = Scratch::new("st-empty");
    let mat = sc.model(
        "empty.ink",
        "(assembly root)\n(body b (shape (- (+ (square x) (square y) (square z)) 4)))\n(body thin (shape (max (- (abs x) 10) (- (abs y) 10) (- (abs z) 0.01))))\n(require thick (min-thickness (shape-of thin) > 5))\n",
    );
    let e = sc.ink(["distance", &mat, "--a", "root", "--b", "b"]).err()["error"]["message"].clone();
    let a = first(&sc.ink(["require", &mat]).ok());
    assert!(e == "a target is empty" && has(&a["unavailable"], "no surface sample") && a["status"] == "unknown" && a["value"].is_null(), "{e}\n{}", pretty(&a));
}

#[test]
fn a_clearance_no_cell_size_decides_ends_at_its_first_stuck_box_with_the_accuracy_it_holds_to() {
    let sc = Scratch::new("st-edges");
    let edges = sc.model(
        "edges.ink",
        r#"(fn turned (cx h) (max (- (abs (* (+ (- x cx) y) .7071067811865476)) h) (- (abs (* (- (- x cx) y) .7071067811865476)) h) (- (abs z) h)))
(body a (shape (turned 0 50)))
(body b (shape (turned 172.44135623730952 50)))
(body s (shape (turned 96.12589168102785 1)))
(assembly root (instance a a) (instance b b))
(require c (clearance (shape-of a) (shape-of b) 31))
(require lag (clearance (shape-of a) (shape-of s) 24))
"#,
    );
    let d = fresh(&sc, ["distance", &edges, "--a", "root/a", "--b", "root/b"]).ok()["distance"].clone();
    let a = fresh(&sc, ["require", &edges]).ok()["requirements"].clone();
    let (lo, hi) = (n(&d["lower_proven"]), n(&d["upper_witness"]));
    let rows = a.as_array().cloned().unwrap_or_default();
    let acc = n(&a[0]["accuracy_attained"]);
    let field = 31.02 / 2f64.sqrt();
    let finest = |x: &Value| x["hint"].as_str().and_then(|h| h.split("cells, about ").nth(1)?.split(' ').next()?.parse::<f64>().ok());
    assert!(
        (30.969..31.02).contains(&lo)
            && !has(&d, "undecided_at")
            && (31.02..31.03).contains(&hi)
            && rows.len() == 2
            && rows.iter().all(|x| x["status"] == "unknown" && n(&x["undecided_cells"]) < 100000.0 && has(&x["hint"], "It holds to") && finest(x).is_some_and(|f| f < 5.0))
            && (31.0 - field..31.01 - field).contains(&acc),
        "{}\n{}",
        pretty(&d),
        pretty(&a)
    );
}

#[test]
fn a_cavities_claim_past_20000_cells_across_is_an_error() {
    let sc = Scratch::new("st-voids-fine");
    let fine = sc.model("voids-fine.ink", "(import \"std\")\n(require v (cavities (box 20 20 20) < 1) (res 0.0005))\n");
    let e = sc.ink(["require", &fine]).err();
    assert!(e.to_string().contains("the limit is 20000"), "{}", pretty(&e));
}

#[test]
fn an_overlap_with_a_probe_box_thinner_than_twice_the_accuracy_is_unknown_its_hint_saying_so() {
    let sc = Scratch::new("st-probe-box");
    let pb = sc.model(
        "probe-box.ink",
        "(import \"std\")\n(body f (shape (box 10 10 10)))\n(require reach (overlaps (shape-of f) (box 0.02 0.02 0.05)))\n(require reach-fine (overlaps (shape-of f) (box 0.02 0.02 0.05)) (accuracy 0.005))\n",
    );
    let a = by(&sc.ink(["require", &pb]).ok()["requirements"], "name");
    assert!(
        verdict(&a["reach"]) == "unknown"
            && has(&a["reach"]["hint"], "under twice the accuracy")
            && has(&a["reach"]["hint"], "(probe x y z)")
            && verdict(&a["reach-fine"]) == "holds",
        "{}",
        pretty(&json!(a))
    );
}

#[test]
fn a_failure_names_the_bodies_at_its_witness() {
    let s = Scratch::new("at-witness");
    let f = s.model(
        "w.ink",
        "(import \"std\")\n(body a (shape (box 10 10 10)))\n(body b (shape (sphere 4)))\n(body c (shape (sphere 2)))\n\
         (assembly root (instance left a (at (move -3 0 0))) (instance right b (at (move 4 0 0))) (instance far c (at (move 0 30 0))))\n\
         (require apart (disjoint (shape-of root/left) (shape-of root/right)))\n(require whole (disjoint (shape-of root) (move (sphere 1) 0 30 0)))\n\
         (require gap (clearance (shape-of root/far) (shape-of root/left) 30))\n(require in (subset (probe 0 30 0) (shape-of root/left)))\n",
    );
    let d = s.ink(["require", &f]).any();
    let at = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap()["at_witness"].clone();
    assert!(
        at("apart") == json!([["root/left"], ["root/right"]])
            && at("whole") == json!([["root/far"], []])
            && at("gap") == json!([["root/far"], ["root/left"]])
            && at("in") == json!([[]]),
        "{}",
        pretty(&d)
    );
}

#[test]
fn clearance_names_each_points_owner_at_the_failure_time() {
    let s = Scratch::new("clearance-owners");
    let file = s.model(
        "group.ink",
        r#"(import "std")
(t-span 0 10s)
(def h (max 0 (- 1 (* 5000 (abs (- (/ t 1s) 6.123))))))
(body bead (shape (sphere 1)))
(body other (shape (* 0.001 (sphere 1))))
(assembly duo (instance tip bead (at (move (* 10 h) 0 0))) (instance far other (at (move (* 5 (- 1 h)) 0 0))))
(assembly root (instance group duo) (instance post bead (at (move 12.5 0 0))))
(require gap (clearance (shape-of root/group) (shape-of root/post) 1) (accuracy 0.05))"#,
    );
    let r = &s.ink(["require", &file]).any()["requirements"][0];
    assert_eq!(r["at_witness"], json!([["root/group/tip"], ["root/post"]]), "{r}");
    let t = r["t"].as_f64().unwrap();
    let again = &s.ink(["require", &file, "--t", &t.to_string()]).any()["requirements"][0];
    assert_eq!(again["at_witness"], r["at_witness"], "{again}");
}

#[test]
fn a_shape_is_a_regular_solid() {
    let s = Scratch::new("regular-solid");
    let f = s.model(
        "flush.ink",
        "(import \"std\")\n(body two (shape (min (box 10 10 10) (move (box 10 10 10) 10 0 0))))\n\
         (body cut (shape (subtract (box 10 10 10) (box 0.2 20 20))))\n\
         (require join-in (subset (probe 5 0 0) (shape-of two)))\n(require face-out (disjoint (probe 15 0 0) (shape-of two)))\n\
         (require face-in (subset (probe 15 0 0) (shape-of two)))\n(require across (subset (move (box 2 2 2) 5 0 0) (shape-of two)))\n\
         (require gap-out (disjoint (probe 0 0 0) (shape-of cut)))\n",
    );
    let d = s.ink(["require", &f]).any();
    let status = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap()["status"].clone();
    let solids = |t: &str| s.ink(["components", &f, "--target", t]).ok()["targets"][0]["solids"].clone();
    let at = s.ink(["eval", &f, "--target", "two", "--points", "[[5,0,0],[15,0,0]]"]).ok();
    assert!(
        status("join-in") == "holds"
            && status("face-out") == "holds"
            && status("face-in") == "fails"
            && status("across") == "holds"
            && status("gap-out") == "holds"
            && solids("two") == 1
            && solids("cut") == 2
            && at["targets"][0]["results"]["rows"][0][2] == true
            && at["targets"][0]["results"]["rows"][1][2] == false,
        "{}\n{}",
        pretty(&d),
        pretty(&at)
    );
}

#[test]
fn a_field_of_0_over_a_volume_is_said_not_silently_read() {
    let s = Scratch::new("zero-volume");
    let f = s.model(
        "zero.ink",
        "(import \"std\")\n(body part (shape (min (move (box 4 4 4) -8 0 0) (subtract (box 10 10 10) (min 0 x)))))\n\
         (require point-in (subset (probe 2 0 0) (shape-of part)))\n(require box-in (subset (move (box 1 1 1) 2 0 0) (shape-of part)))\n\
         (require block-in (subset (move (box 1 1 1) -8 0 0) (shape-of part)))\n",
    );
    let check = s.ink(["check", &f]).ok();
    let warned = check["warnings"].as_array().unwrap().iter().any(|w| has(w, "its field is 0 throughout a volume"));
    // The probe's answer, stored, reads back as computed: the same warning at the same point.
    let cache = s.path("cache");
    let stored = || s.ink(["check", &f]).env("XDG_CACHE_HOME", &cache).env_remove("INK_NO_CACHE").ok()["warnings"].clone();
    let (cold, warm) = (stored(), stored());
    assert!(cold.as_array().unwrap().iter().any(|w| has(w, "its field is 0 throughout a volume")) && cold == warm, "{}\n{}", pretty(&cold), pretty(&warm));
    let d = s.ink(["require", &f]).any();
    let row = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    assert!(warned && row("point-in")["status"] == "fails" && row("box-in")["status"] == "fails" && row("block-in")["status"] == "holds", "{}\n{}", pretty(&check), pretty(&d));
}

#[test]
fn a_fillet_of_shapes_with_caps_in_one_plane_is_warned_of_and_capped() {
    let s = Scratch::new("fillet-caps");
    let f = s.model(
        "caps.ink",
        "(import \"std\")\n(body ridge (shape (fillet-union (box 80 40 5) (box 200 20 5) 2 90)))\n\
         (body capped (shape (fillet-union (box 80 40 5) (box 200 20 5) 2 90 (- (abs z) 2.5))))\n\
         (require ridge-under (empty (max (shape-of ridge) (- 2.6 z))))\n(require capped-under (empty (max (shape-of capped) (- 2.6 z))))\n\
         (require capped-fillets (subset (probe -40.5 10.5 0) (shape-of capped)))\n",
    );
    let check = s.ink(["check", &f]).ok();
    let warned = |body: &str| check["warnings"].as_array().unwrap().iter().any(|w| has(w, &format!("body '{body}': a fillet-union joins two shapes")));
    let d = s.ink(["require", &f]).any();
    let status = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap()["status"].clone();
    assert!(
        warned("ridge") && !warned("capped") && status("ridge-under") == "fails" && status("capped-under") == "holds" && status("capped-fillets") == "holds",
        "{}\n{}",
        pretty(&check),
        pretty(&d)
    );
}

#[test]
fn a_value_outside_its_own_band_is_warned_of_and_measured_saying_so() {
    let s = Scratch::new("outside-band");
    let src = |pin: &str| {
        format!(
            "(import \"std\")\n(param bore-d 8.4 (tol 0 0.036))\n{pin}\n(body bracket (shape (subtract (box 6 20 20) (cylinder-x (/ bore-d 2) 30))))\n(body pin (shape (cylinder-x (/ pin-d 2) 10)))\n(assembly root (instance b bracket) (instance p pin))\n"
        )
    };
    let basic = s.model("basic.ink", &src("(param pin-d 8 (tol -0.049 -0.013))"));
    let inside = s.model("inside.ink", &src("(param pin-d 7.969 (tol -0.018 0.018))"));
    let warned = |f: &str| s.ink(["check", f]).ok()["warnings"].as_array().cloned().unwrap_or_default().iter().any(|w| has(w, "param pin-d is 8 with its band 7.951..7.987"));
    let measured = |f: &str, extra: &[&str]| {
        let mut args = vec!["distance", f, "--a", "root/p", "--b", "root/b"];
        args.extend(extra);
        s.ink(args).ok()["outside_band"].clone()
    };
    let at_basic = measured(&basic, &[]);
    let mass = s.ink(["mass", &basic]).ok()["outside_band"].clone();
    assert!(
        warned(&basic)
            && !warned(&inside)
            && at_basic["pin-d"] == json!({"value": 8.0, "band": [7.951, 7.987]})
            && mass["pin-d"]["value"] == 8.0
            && measured(&basic, &["--param", "pin-d=7.969"]).is_null()
            && measured(&inside, &[]).is_null(),
        "{}\n{}",
        pretty(&at_basic),
        pretty(&mass)
    );
}

#[test]
fn an_integral_claim_is_not_decided_by_its_estimate_alone() {
    let sc = Scratch::new("integral-estimate");
    let m = sc.model(
        "ball.ink",
        "(import \"std\")\n(body ball (shape (sphere 10)) (attr density 1g/cm3))\n\
         (require heavier (integral ball (attr density) > 4.189))\n(require bigger (volume (sphere 10) > 4189))\n",
    );
    let d = sc.ink(["require", &m]).any();
    for r in d["requirements"].as_array().unwrap() {
        assert_ne!(r["status"], "holds", "4188.790 is not over its limit: {}", pretty(r));
    }
}

#[test]
fn eval_does_not_say_inside_where_the_bounds_reach_across_zero() {
    let sc = Scratch::new("eval-absorb");
    let m = sc.model("h9.ink", "(import \"std\")\n(body h9 (shape (max (- (- (+ x 1e9) 1e9) 0.3) (box 10 10 10))))\n");
    let e = sc.ink(["eval", &m, "--points", "[[0.30000001,0,0]]", "--keys", "inside"]).any();
    let inside = &e["targets"][0]["results"]["rows"][0][0];
    assert_ne!(*inside, Value::Bool(true), "{}", pretty(&e));
}

#[test]
fn a_value_claim_on_constants_carries_their_rounding() {
    let sc = Scratch::new("val-float");
    let m = sc.model(
        "val.ink",
        "(import \"std\")\n(require ft (value (/ 1ft 12in) > 1))\n(require sin30 (value (sin 30deg) >= 0.5))\n\
         (require cos90 (value (cos 90deg) > 0))\n(require root2 (value (* (sqrt 2) (sqrt 2)) > 2))\n",
    );
    let d = sc.ink(["require", &m]).any();
    let status = |name: &str| d["requirements"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap()["status"].clone();
    assert!(status("ft") != "holds" && status("sin30") != "fails" && status("cos90") != "holds" && status("root2") != "holds", "{}", pretty(&d));
    let exact = sc.model(
        "exact.ink",
        "(import \"std\")\n(require ft-is-12in (value (- 1ft 12in) >= 0))\n(require ft-not-over (value (- 1ft 12in) > 0))\n\
         (require tenths (value (+ 0.1 0.2) <= 0.3))\n(require tenth (value (* 3 0.1) > 0.3))\n",
    );
    let d = sc.ink(["require", &exact]).any();
    let got: Vec<(String, String)> = d["requirements"].as_array().unwrap().iter().map(|r| (r["name"].as_str().unwrap().into(), r["status"].as_str().unwrap().into())).collect();
    let want = [("ft-is-12in", "holds"), ("ft-not-over", "fails"), ("tenths", "holds"), ("tenth", "fails")].map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(got, want, "{}", pretty(&d));
}

#[test]
fn a_value_claim_reads_a_written_param_as_its_digits() {
    let sc = Scratch::new("param-exact");
    sc.model("chain.json", r#"{"pitch": 16.7}"#);
    let m = sc.model(
        "cancels.ink",
        "(import \"std\")\n(param big 1e16)\n(param far (* 1e16 (sqrt 2)))\n(param length 334)\n(def pitch (get (read-json \"chain.json\") \"pitch\"))\n\
         (def links (neg (floor (neg (/ length pitch)))))\n\
         (require cancels (value (- (+ big 1) big) >= 1))\n(require stock (value (* pitch links) >= length))\n\
         (require over (value (* pitch links) > length))\n(require inexact (value (- (+ far 1) far) >= 1))\n\
         (require not-one (value (* length 1.00000000000000001) <= length))\n",
    );
    let d = sc.ink(["require", &m]).env("INK_NO_CACHE", "1").any();
    let got: Vec<(String, String)> =
        d["requirements"].as_array().unwrap().iter().map(|r| (r["name"].as_str().unwrap().to_string(), r["status"].as_str().unwrap().to_string())).collect();
    let want = [("cancels", "holds"), ("stock", "holds"), ("over", "fails"), ("inexact", "unknown"), ("not-one", "fails")].map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(got, want, "{}", pretty(&d));
}

#[test]
fn a_sampled_mass_states_its_proven_bounds_and_no_spread() {
    let sc = Scratch::new("mass-spread");
    let m = sc.model("step.ink", "(import \"std\")\n(body stepf (shape (select (- (len3 x y z) 10) -1 1)) (attr density 1g/cm3))\n");
    let t = &sc.ink(["mass", &m]).any()["targets"][0];
    let b = &t["mass_bounds"];
    assert!(t.get("spread").is_none() && b[0].as_f64() <= Some(4.188790205) && Some(4.188790205) <= b[1].as_f64(), "{}", pretty(t));
}

#[test]
fn check_reports_the_kernel_sources_fingerprint() {
    let sc = Scratch::new("check-sources");
    sc.model("spec.json", r#"{"w": 10}"#);
    let m = sc.model("part.ink", "(import \"std\")\n(def w (get (read-json \"spec.json\") \"w\"))\n(body p (shape (box w 10 10)))\n");
    let expected = format!("{:032x}", ink::load_file_importing(std::path::Path::new(&m), &[], &[]).unwrap().sources());
    let full = sc.ink(["check", &m]).ok();
    let load = sc.ink(["check", &m, "--load"]).ok();
    assert_eq!(full["sources"].as_str(), Some(expected.as_str()), "{}", pretty(&full));
    assert_eq!(load["sources"].as_str(), Some(expected.as_str()), "{}", pretty(&load));
    assert_ne!(expected, "00000000000000000000000000000000");

    sc.model("spec.json", r#"{"w": 20}"#);
    let changed = sc.ink(["check", &m, "--load"]).ok();
    let changed_fp = changed["sources"].as_str().unwrap();
    assert_eq!(changed_fp.len(), 32);
    assert_ne!(changed_fp, expected);

    sc.model("spec.json", r#"{"w": 10}"#);
    let restored = sc.ink(["check", &m, "--load"]).ok();
    assert_eq!(restored["sources"].as_str(), Some(expected.as_str()));
}

#[test]
fn mass_reports_the_kernel_sources_fingerprint() {
    let sc = Scratch::new("mass-sources");
    sc.model("spec.json", r#"{"w": 10}"#);
    let m = sc.model("part.ink", "(import \"std\")\n(def w (get (read-json \"spec.json\") \"w\"))\n(body p (shape (box w 10 10)) (attr density 1g/cm3))\n");
    let check = sc.ink(["check", &m, "--load"]).ok();
    let mass = sc.ink(["mass", &m, "--res", "1"]).ok();
    assert_eq!(mass["sources"], check["sources"], "{}", pretty(&mass));
    assert_eq!(mass["sources"].as_str().map(str::len), Some(32));
    sc.model("spec.json", r#"{"w": 20}"#);
    assert_ne!(sc.ink(["mass", &m, "--res", "1"]).ok()["sources"], check["sources"]);
}

#[cfg(unix)]
#[test]
fn check_sources_fingerprint_changes_when_symlinked_inputs_swap() {
    use std::os::unix::fs::symlink;
    let sc = Scratch::new("check-sources-symlink-swap");
    let dir = std::path::PathBuf::from(sc.path("swap"));
    std::fs::create_dir_all(&dir).unwrap();
    let ten = dir.join("ten.json");
    let twenty = dir.join("twenty.json");
    std::fs::write(&ten, r#"{"w": 10}"#).unwrap();
    std::fs::write(&twenty, r#"{"w": 20}"#).unwrap();
    let left = dir.join("left.json");
    let right = dir.join("right.json");
    symlink(&ten, &left).unwrap();
    symlink(&twenty, &right).unwrap();
    let model = dir.join("swap.ink");
    std::fs::write(
        &model,
        "(import \"std\")\n(def left (get (read-json \"left.json\") \"w\"))\n(def right (get (read-json \"right.json\") \"w\"))\n\
         (body plate (shape (box left right 10)))\n(body ballast (shape (box left 10 10)) (attr density 1g/cm3))\n\
         (assembly root (instance p plate) (instance b ballast (at (move 0 0 20))) (attr mass 1.5g))\n",
    )
    .unwrap();
    let model_s = model.to_string_lossy().into_owned();
    let ink_path = dir.to_string_lossy().into_owned();

    let a = sc.ink(["check", &model_s, "--load"]).env("INK_PATH", &ink_path).ok();
    let fp_a = a["sources"].as_str().unwrap().to_owned();

    std::fs::remove_file(&left).unwrap();
    std::fs::remove_file(&right).unwrap();
    symlink(&twenty, &left).unwrap();
    symlink(&ten, &right).unwrap();
    let b = sc.ink(["check", &model_s, "--load"]).env("INK_PATH", &ink_path).ok();
    let fp_b = b["sources"].as_str().unwrap().to_owned();
    assert_ne!(fp_a, fp_b, "swapping symlinked inputs must produce distinct sources fingerprints");

    std::fs::remove_file(&left).unwrap();
    symlink(&ten, &left).unwrap();
    let c = sc.ink(["check", &model_s, "--load"]).env("INK_PATH", &ink_path).ok();
    let fp_c = c["sources"].as_str().unwrap().to_owned();
    assert_ne!(fp_c, fp_a);
    assert_ne!(fp_c, fp_b);

    let root_a = dir.join("root_a");
    let root_b = dir.join("root_b");
    let work = dir.join("work");
    std::fs::create_dir_all(&root_a).unwrap();
    std::fs::create_dir_all(&root_b).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(root_a.join("spec.json"), r#"{"w": 10}"#).unwrap();
    std::fs::write(root_b.join("spec.json"), r#"{"w": 20}"#).unwrap();
    let link_a = work.join("dir_a");
    let link_b = work.join("dir_b");
    symlink(&root_a, &link_a).unwrap();
    symlink(&root_b, &link_b).unwrap();
    let dir_model = work.join("dir_swap.ink");
    std::fs::write(
        &dir_model,
        "(import \"std\")\n(def a (get (read-json \"dir_a/spec.json\") \"w\"))\n(def b (get (read-json \"dir_b/spec.json\") \"w\"))\n(body p (shape (box a b 10)))\n",
    )
    .unwrap();
    let dir_model_s = dir_model.to_string_lossy().into_owned();
    let two_roots = std::env::join_paths([&root_a, &root_b]).unwrap().to_string_lossy().into_owned();
    let d1 = sc.ink(["check", &dir_model_s, "--load"]).env("INK_PATH", &two_roots).ok();
    let fp_d1 = d1["sources"].as_str().unwrap().to_owned();
    std::fs::remove_file(&link_a).unwrap();
    std::fs::remove_file(&link_b).unwrap();
    symlink(&root_b, &link_a).unwrap();
    symlink(&root_a, &link_b).unwrap();
    let d2 = sc.ink(["check", &dir_model_s, "--load"]).env("INK_PATH", &two_roots).ok();
    let fp_d2 = d2["sources"].as_str().unwrap().to_owned();
    assert_ne!(fp_d1, fp_d2, "swapping symlinked directories that are INK_PATH roots must change sources");

    let direct_model = dir.join("ab_swap.ink");
    std::fs::write(
        &direct_model,
        "(import \"std\")\n(def a (get (read-json \"root_a/spec.json\") \"w\"))\n(def b (get (read-json \"root_b/spec.json\") \"w\"))\n(body p (shape (box a b 10)))\n",
    )
    .unwrap();
    let direct_s = direct_model.to_string_lossy().into_owned();
    let e1 = sc.ink(["check", &direct_s, "--load"]).env("INK_PATH", &two_roots).ok();
    let fp_e1 = e1["sources"].as_str().unwrap().to_owned();
    std::fs::write(root_a.join("spec.json"), r#"{"w": 20}"#).unwrap();
    std::fs::write(root_b.join("spec.json"), r#"{"w": 10}"#).unwrap();
    let e2 = sc.ink(["check", &direct_s, "--load"]).env("INK_PATH", &two_roots).ok();
    let fp_e2 = e2["sources"].as_str().unwrap().to_owned();
    assert_ne!(fp_e1, fp_e2, "exchanging contents across two INK_PATH roots with identical relative names must change sources");
}

#[test]
fn default_target_picks_primary_local_assembly_without_root_and_preserves_body_only_and_root_files() {
    let s = Scratch::new("default-target-smart");
    s.model("lib.ink", "(import \"std\")\n(body huge (shape (box 200 200 200)))\n");
    let multi = s.model(
        "multi.ink",
        "(import \"std\")\n(import \"lib.ink\" as lib)\n\
         (body peg (shape (box 10 10 10)))\n\
         (assembly primary (instance p peg (at (move 50 0 0))))\n\
         (assembly secondary (instance p peg (at (move 300 0 0))))\n",
    );
    let chk = s.ink(["check", &multi, "--load"]).ok();
    assert_eq!(chk["default_target"], json!("primary"), "{}", pretty(&chk));
    let b = s.ink(["bounds", &multi]).ok();
    assert!(
        (num_or_nan(&b["union"]["min"][0]) - 45.0).abs() < 0.2 && (num_or_nan(&b["union"]["max"][0]) - 55.0).abs() < 0.2,
        "must evaluate only primary assembly, not imported lib.huge at origin: {}",
        pretty(&b)
    );

    let bodies_only = s.model("bodies.ink", "(import \"std\")\n(body a (shape (box 4 4 4)))\n(body b (shape (move (box 4 4 4) 20 0 0)))\n");
    assert_eq!(s.ink(["check", &bodies_only, "--load"]).ok()["default_target"], json!("all bodies"));
    let bb = s.ink(["bounds", &bodies_only]).ok();
    assert!((num_or_nan(&bb["union"]["max"][0]) - 22.0).abs() < 0.2, "{}", pretty(&bb));

    let with_root = s.model("rooted.ink", "(import \"std\")\n(body a (shape (box 4 4 4)))\n(assembly primary (instance x a (at (move 50 0 0))))\n(assembly root (instance x a))\n");
    assert_eq!(s.ink(["check", &with_root, "--load"]).ok()["default_target"], json!("root"));
}

#[test]
fn parallel_surveys_keep_corner_and_mass_diagnostics_in_order() {
    let s = Scratch::new("parallel-check");
    let f = s.model(
        "warnings.ink",
        r#"(import "std")
        (body ridge (shape (fillet-union (box 80 40 5) (box 200 20 5) 2 90)))
        (body payload (shape (box 60 30 20)) (attr mass 1.2kg))"#,
    );
    let check = |threads: &str| s.ink(["check", &f]).env("RAYON_NUM_THREADS", threads).env("INK_NO_CACHE", "1").ok()["warnings"].clone();
    let warnings = check("1");
    assert_eq!(warnings, check("4"));
    let position = |needle: &str| warnings.as_array().unwrap().iter().position(|w| has(w, needle)).unwrap();
    assert!(position("a fillet-union joins two shapes") < position("1200 g published mass implies density"));
}

#[test]
fn parallel_bounds_and_render_match_across_thread_counts_without_cache() {
    let s = Scratch::new("parallel-bounds-render");
    let f = s.model(
        "placed.ink",
        r#"(import "std") (param a 30)
        (body plate (shape (subtract (box 40 30 4) (cylinder-z 3 10))) (attr color (vec (clamp (/ (+ x 20) 40) 0 1) 0.4 0.2)))
        (body peg (shape (cylinder-z 2 12)))
        (body loose (shape (move (sphere 5) 60 0 0)))
        (assembly pair (instance p peg (at (move 5 0 0))) (instance q peg (at (move -5 0 0))))
        (assembly root
          (instance base plate)
          (instance turned plate (at (rot-z 30) (move 0 0 20)))
          (instance slid peg (at (move a 0 0)))
          (instance mirrored plate (at (mirror-x)))
          (instance both pair (at (move 0 40 0)))
          (instance free loose))"#,
    );
    let bounds = |threads: &str| {
        let mut out = s.ink(["bounds", &f]).env("RAYON_NUM_THREADS", threads).env("INK_NO_CACHE", "1").ok();
        out.as_object_mut().unwrap().remove("ms");
        out
    };
    assert_eq!(bounds("1"), bounds("8"));

    let render = |threads: &str, name: &str| {
        let out = s.path(name);
        s.ink(["render", &f, "--size", "128", "--out", &out]).env("RAYON_NUM_THREADS", threads).env("INK_NO_CACHE", "1").ok();
        std::fs::read(out).unwrap()
    };
    assert_eq!(render("1", "t1.png"), render("8", "t8.png"));
}

/// The pins never touch. The relation says a carriage the file does not model carries the arm.
const MOVING_PAIR: &str = r#"(import "std")
(t-span 0 2s)
(body pin (shape (sphere 1)) (frame tip (at (move 1 0 0))))
(assembly link (instance p pin (at (move 0 2 0))) (frame end (frame-of p tip)))
(assembly root (instance fixed pin) (instance arm link (at (rot-z 90) (move (+ 10 (* 1mm/s t)) 0 0)))
  (relate fixed arm (lambda (fa fb sa sb) (relation carriage))))
(require size (value 1 < 2))"#;

#[test]
fn staged_revision_is_independent_of_spelling_and_tracks_dependencies() {
    let sc = Scratch::new("stage-revision");
    let model = sc.model("pair.ink", "(import \"pins.ink\")");
    sc.model("pins.ink", MOVING_PAIR);
    let check = |name: &str| sc.ink(["check", name, "--load"]).cwd(&sc).ok();
    let original = check("pair.ink");
    for path in ["./pair.ink", &model] {
        let v = check(path);
        assert_eq!(v["sources"], original["sources"]);
        assert_eq!(v["file"], path);
        assert!(v.get("stage").is_none());
        assert_eq!(sc.ink(["check", path, "--stage", "edit"]).cwd(&sc).ok()["revision"], original["sources"]);
        assert_eq!(sc.ink(["inspect", path]).cwd(&sc).ok()["revision"], original["sources"]);
    }
    sc.model("pins.ink", &MOVING_PAIR.replace("sphere 1", "sphere 2"));
    assert_ne!(check("pair.ink")["sources"], original["sources"]);
}

#[test]
fn staged_inspect_batches_placed_frames_and_bounds_and_isolates_bad_paths() {
    let sc = Scratch::new("inspect");
    let file = sc.model("pair.ink", MOVING_PAIR);
    let result = sc.ink(["inspect", &file, "--targets", "root/arm/p,missing", "--targets", "root/arm,pin", "--frames", "--world", "--bounds", "--pose", "1"]).ok();
    let rows = result["targets"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let pin = &rows[0]["instances"][0];
    assert_eq!(pin["path"], "root/arm/p");
    assert_eq!(pin["body"], "pin");
    let tip = &pin["frames"]["tip"];
    assert_eq!(n(&tip["local"]["origin"][0]), 1.);
    assert_eq!(n(&tip["world"]["origin"][0]), 9.);
    assert_eq!(n(&tip["world"]["origin"][1]), 1.);
    assert_eq!(n(&tip["world"]["x"][1]), 1.);
    let b = sc.ink(["bounds", &file, "--target", "root/arm/p", "--t", "1"]).ok();
    assert_eq!(pin["bounds"], b["targets"][0]);
    assert_eq!(rows[1]["ok"], false);
    assert!(rows[1]["error"]["message"].is_string());
    assert_eq!(rows[2]["frames"]["end"]["world"], tip["world"]);
    assert_eq!(rows[2]["union"], b["union"], "the missing target does not open the next target's bounds");
    assert_eq!(rows[3]["instances"][0]["frames"]["tip"]["world"], tip["local"]);
    assert_eq!(result["not_available"][0]["target"], "missing");
    // A star names each placement it matches, the highest there is.
    let targets = |d: &Value| d["targets"].as_array().unwrap().iter().map(|r| r["target"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(targets(&sc.ink(["inspect", &file, "--targets", "root/a*"]).ok()), ["root/arm"]);
    assert_eq!(targets(&sc.ink(["bounds", &file, "--target", "*/p"]).ok()), ["root/arm/p"]);
}

#[test]
fn inspect_says_what_each_part_is_made_of_and_what_moves() {
    let sc = Scratch::new("inspect-parts");
    sc.model("bolt.json", r#"{"family":"bolt"}"#);
    sc.model("bolt.ink", "(import \"std\")\n(def spec (read-json \"bolt.json\"))\n(body part (shape (box 3 3 10)) (attr material \"steel\") (attr spec spec))\n");
    let m = sc.model(
        "m.ink",
        "(import \"std\")\n(import \"bolt.ink\" as bolt)\n(t-span 0 1s)\n(body arm (shape (box 9 9 9)))\n\
         (assembly root (instance arm arm (at (move (* 30 (/ t 1s)) 0 0))) (instance bolt bolt.part (at (move 0 20 0))))\n",
    );
    let v = sc.ink(["inspect", &m]).ok();
    let part = |path: &str| v["targets"][0]["instances"].as_array().unwrap().iter().find(|p| p["path"] == path).unwrap();
    let (arm, bolt) = (part("root/arm"), part("root/bolt"));
    assert_eq!((&arm["moves"], arm.get("material"), arm.get("catalog")), (&json!(true), None, None), "{v}");
    assert_eq!((&bolt["material"], &bolt["catalog"], bolt.get("moves")), (&json!("steel"), &json!("bolt"), None), "{v}");
}

#[test]
fn inspect_says_where_each_pin_is_and_what_it_does() {
    let sc = Scratch::new("inspect-ports");
    let m = sc.model(
        "m.ink",
        "(import \"std\") (body supply (shape (box 9 9 9)) (port out (at (move 0 0 5)) (pins + -) (pitch 4mm) (gives (+ -) 24V 8.8A)))
         (assembly root (instance psu supply (at (move 100 0 0))) (port dc (frame-of psu out)))",
    );
    let v = sc.ink(["inspect", &m, "--targets", "root", "--ports", "--world"]).ok();
    let psu = &v["targets"][0]["instances"][0];
    assert_eq!(
        psu["ports"]["out"]["pins"]["+"],
        serde_json::json!({"at": [-2.0, 0.0, 5.0], "leaves": [0.0, 0.0, 1.0], "says": "gives 24V 8.8A as +, with out/-", "world": {"at": [98.0, 0.0, 5.0], "leaves": [0.0, 0.0, 1.0]}})
    );
    assert_eq!(psu["pins_do"], serde_json::json!(["(gives (out/+ out/-) 24V 8.8A)"]));
    assert_eq!(v["targets"][0]["ports"]["dc"]["pins"]["-"]["of"], "psu/out/-");
}

/// Each pin says on its own line what its part states of it, a pin that stands for one inside too; what has to be wired is the circuit check's to say.
#[test]
fn inspect_says_of_each_pin_what_it_does() {
    let sc = Scratch::new("inspect-pins-say");
    let m = sc.model(
        "m.ink",
        "(import \"std\") (body board (shape (box 9 9 9)) (states open pressed)
           (port vin (at) (pins + -) (pitch 4mm) (limit 5A) (takes (+ -) (range 20V 28V) 0.5A)) (port usb (at) (pins + -) (pitch 4mm) (takes (+ -) 5V 1A))
           (port out (at) (pins + -) (pitch 4mm) (gives (+ -) 3.3V 1A (when (powered vin/+ vin/-))) (gives (+ -) 3.3V 1A (when (powered usb/+ usb/-))))
           (port io (at) (pins en tx led) (pitch 4mm) (signal en in 3.3V run (pulled-up)) (unused tx)) (port pe (at) (earth pe))
           (port sw (at) (pins 1 2) (pitch 4mm) (joins 1 2 (when pressed))) (limit (vin/- usb/- out/-) 3A)
           (port supply (at) (pins a b) (pitch 4mm) (gives ?))
           (port diode (at) (pins a k) (pitch 4mm) (flyback a k))
           (port clamp (at) (pins out g) (pitch 4mm) (flyback out g clamp))
           (port coil (at) (pins a b) (pitch 4mm) (takes (a b) 24V 0.1A either-way) (flyback a b either-way)))
         (assembly sub (instance b board) (port vin (frame-of b vin)) (port io (frame-of b io)))
         (assembly root (instance b board) (instance s sub (at (move 40 0 0))) (port up (frame-of s io)) (port vin (frame-of s vin)))",
    );
    let v = sc.ink(["inspect", &m, "--ports"]).ok();
    let ports = &v["targets"][0]["instances"][0]["ports"];
    for (port, pin, says) in [
        ("vin", "+", "limit 5A; takes (range 20V 28V) 0.5A as +, with vin/-"),
        ("usb", "-", "takes 5V 1A as -, with usb/+; limit 3A together with vin/- out/-"),
        ("io", "en", "signal in 3.3V run (pulled-up)"),
        ("io", "tx", "may stay bare"),
        ("io", "led", "says nothing of what it does"),
        ("pe", "pe", "earth"),
        ("sw", "1", "joins sw/2 (when pressed)"),
        ("supply", "a", "gives power with supply/b, polarity unknown"),
        ("diode", "a", "flyback diode to diode/k"),
        ("diode", "k", "flyback diode from diode/a"),
        ("clamp", "out", "flyback clamp to clamp/g"),
        ("coil", "b", "takes 24V 0.1A either-way with coil/a; flyback clamp either way with coil/a"),
    ] {
        assert_eq!(ports[port]["pins"][pin]["says"], says, "{port}/{pin}");
    }
    let up = &v["targets"][0]["ports"];
    for (port, pin, says) in
        [("vin", "+", "limit 5A; takes (range 20V 28V) 0.5A as +, with vin/-"), ("up", "en", "signal in 3.3V run (pulled-up)"), ("up", "led", "says nothing of what it does")]
    {
        assert_eq!(up[port]["pins"][pin]["says"], says, "{port}/{pin}");
    }
    let back = ports["out"]["pins"]["-"]["says"].as_str().unwrap();
    assert!(back.starts_with("gives 3.3V 1A (when (powered vin/+ vin/-)) as -, with out/+; ") && !back.contains("must"), "{back}");
}

#[test]
fn inspect_construction_emits_structured_json() {
    let sc = Scratch::new("inspect-construction");
    let file = sc.model(
        "bracket.ink",
        r#"(import "std")
(param w 40)
(body plate
  (shape (subtract (box w 20 6) (move (cylinder-z 3 10) 10 0 0)))
  (frame hole (at (move 10 0 3)))
  (attr threads "hole=M6x1-6H ↧6")
  (attr material "aluminum-6061"))
(assembly root (instance p plate (at (move 5 0 0))))
"#,
    );
    let out = sc.ink(["inspect", &file, "--construction", "--param", "w=50"]).ok();
    let c = &out["targets"][0]["construction"];
    assert_eq!(c["bodies"][0]["name"], "plate");
    assert_eq!(c["bodies"][0]["shape"]["op"], "subtract");
    assert_eq!(c["bodies"][0]["shape"]["base"]["op"], "box");
    assert_eq!(c["bodies"][0]["shape"]["base"]["size"], json!([50.0, 20.0, 6.0]));
    assert_eq!(c["bodies"][0]["threads"][0]["frame"], "hole");
    assert_eq!(c["bodies"][0]["material"]["name"], "aluminum-6061");
    assert_eq!(c["instances"][0]["path"], "root/p");
    assert_eq!(c["instances"][0]["transform"][0][3], json!(5.0));
}

/// STEP export keeps what it found of a part under this: it changes with whatever an answer about the part reads, and
/// with nothing else.
#[test]
fn a_parts_fingerprint_is_its_shape_and_place_and_not_its_name() {
    let sc = Scratch::new("inspect-fingerprint");
    let of = |src: &str, args: &[&str]| {
        let file = sc.model("m.ink", src);
        let v = sc.ink([&["inspect", &file, "--fingerprint"], args].concat()).ok();
        let all = v["targets"][0]["instances"].as_array().unwrap();
        all.iter().map(|p| p["fingerprint"].as_str().expect("one a part").to_owned()).collect::<Vec<_>>()
    };
    const SRC: &str = r#"(import "std")
(param w 10) (param gap 30)
(body plate (shape (subtract (box w 20 6) (cylinder-z 3 10))) (attr density 2.7g/cm3))
(body pin (shape (cylinder-z 3 (+ 4 (/ t 1s)))))
(assembly root (instance a plate) (instance b plate (at (move gap 0 0))) (instance c pin (at (move 0 0 9))))"#;
    let base = of(SRC, &[]);
    assert!(base[0] != base[1] && base[1] != base[2] && base[0] != base[2], "{base:?}");
    let renamed = SRC.replace("plate", "slab").replace("(param w 10)", "(param other 3) (param w 10)").replace("instance a", "instance z");
    assert_eq!(of(&renamed, &[]), base, "the same parts by other names");
    // Which of the three each change is to.
    let changes: [(&str, Vec<String>, [bool; 3]); 6] = [
        ("a param both plates read", of(SRC, &["--param", "w=10.001"]), [true, true, false]),
        ("a place", of(SRC, &["--param", "gap=31"]), [false, true, false]),
        ("the moment", of(SRC, &["--t", "1"]), [false, false, true]),
        ("a formula", of(&SRC.replace("cylinder-z 3 10)", "cylinder-z 3.5 10)"), &[]), [true, true, false]),
        ("a density", of(&SRC.replace("2.7g/cm3", "7.8g/cm3"), &[]), [true, true, false]),
        ("a turn", of(&SRC.replace("(move gap 0 0)", "(move gap 0 0) (rot-z 90)"), &[]), [false, true, false]),
    ];
    for (what, now, differ) in changes {
        assert_eq!([0, 1, 2].map(|i| now[i] != base[i]), differ, "{what}");
    }
    // A maker's mass gives a density only once that is asked for.
    let weighed = |mass: &str| of(&SRC.replace("(attr density 2.7g/cm3)", &format!("(attr mass {mass})")), &[]);
    assert_ne!(weighed("3g")[0], weighed("4g")[0]);
    // Ink answers nothing of a model with a number out of its range, whoever reads it, nor where a part has no number yet.
    for (from, to) in [("(param w 10)", "(def junk 1e200) (param w 10)"), ("(+ 4 (/ t 1s))", "(estimate-when 0 0 \"stop unavailable\")")] {
        let file = sc.model("m.ink", &SRC.replace(from, to));
        let v = sc.ink(["inspect", &file, "--fingerprint"]).run().json();
        assert!(v["targets"][0]["instances"].as_array().unwrap().iter().all(|p| p["fingerprint"].is_null()), "{to}: {v}");
    }
}

#[test]
fn a_bad_rating_leaves_the_others_in_the_proof() {
    let sc = Scratch::new("bad-rating");
    sc.model(
        "ratings.json",
        r#"{"voltage-min": 4.8, "load": {"ordered":[{"number":3,"unit":"N"}]},
            "broken": {"from":"sheet", "ordered":[{"read":"load","least":50,"unit":"N"},{}]},
            "capacity": {"from":" ", "ordered":[{"read":"load"},{"number":10,"unit":"N"}]}}"#,
    );
    let ask = |fact: &str, require: &str| {
        let src = format!(
            r#"(import "std")
            (body part (shape (box 1 1 1)) (attr ratings (read-json "ratings.json")))
            (assembly root (instance p part {fact}))
            (require other (value 1 < 2))
            {require}"#
        );
        let proof = sc.ink(["check", &sc.model("part.ink", &src), "--stage", "proof"]).run().json();
        let open = proof["not_checked"].as_array().unwrap();
        assert!(open.iter().any(|q| q["why_not"] == "root/p: rating 'voltage-min': no `from`"), "{proof}");
        assert!(open.iter().any(|q| q["why_not"] == "root/p: rating 'load': no `from`"), "{proof}");
        assert!(open.iter().any(|q| q["why_not"].as_str().is_some_and(|s| s.contains("rating 'broken': a term"))), "{proof}");
        assert_eq!(proof["checks"]["requirements"]["counts"]["yes"], 1, "{proof}");
        proof
    };
    assert!(ask("", "")["coverage_line"].as_str().unwrap().contains("NOT checked: 3 unreadable ratings"));
    // Neither a bad rating with the fact's name nor a partial lower bound may hide the load.
    // Ordered comparisons have always run with a blank source. They can still disprove a load.
    let rated = "(require safe (within-ratings root))";
    let under = ask("(fact load 5N)", rated);
    assert_eq!(under["verdict"], "incomplete");
    assert_eq!(under["checks"]["requirements"]["counts"]["not settled"], 1);
    assert_eq!(ask("(fact load 20N)", rated)["verdict"], "failed");
}

#[test]
fn staged_clearance_requires_a_complete_unscoped_sweep() {
    let sc = Scratch::new("stage-proof");
    let file = sc.model("pair.ink", MOVING_PAIR);
    let edit = sc.ink(["check", &file, "--stage", "edit", "--pose", "1"]).ok();
    assert_eq!(edit["execution_status"], "complete");
    assert_eq!(edit["checks"]["bom"]["quantities"]["pin"], 2);
    assert_eq!(edit["checks"]["clearance"]["verdict"], "passed");
    assert_eq!(n(&edit["checks"]["clearance"]["verification_scope"]["at_time"]), 1.);
    assert_eq!(edit["counts"], json!({"passed":4,"skipped":2,"unknown":0,"failed":0,"stopped":0}));
    let log = sc.path("proof.progress");
    let proof = sc.ink(["check", &file, "--stage", "proof"]).env("INK_PROGRESS", &log).ok();
    let events = std::fs::read_to_string(log).unwrap();
    let last = events.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|v| v["status"] == "requirements").unwrap();
    let partial = &last["answer"];
    assert_eq!(partial["revision"], edit["revision"]);
    assert_eq!(partial["execution_status"], "stopped");
    assert_eq!(partial["checks"]["clearance"]["verdict"], "passed");
    assert_eq!(partial["all_pairs_proven_clear"], false);
    assert!(any_has(&partial["remaining"], "requirements"));
    assert_eq!(proof["revision"], edit["revision"]);
    assert_eq!(proof["all_pairs_proven_clear"], true, "{proof}");
    assert_eq!(proof["checks"]["requirements"]["all_proven"], true, "{proof}");
    assert_eq!(proof["remaining"], json!([]));
    assert_eq!(proof["release_clear"], false);
    for stage in ["proof", "edit"] {
        let stopped = sc.ink(["check", &file, "--stage", stage, "--deadline-ms", "0"]).ok();
        assert_eq!(stopped["execution_status"], "stopped");
        assert_eq!(stopped["counts"]["stopped"], 1);
        for v in [&edit, &stopped] {
            assert_eq!(v["all_pairs_proven_clear"], false);
            assert_eq!(v["release_clear"], false);
            assert!(any_has(&v["remaining"], "full_motion_clearance") && any_has(&v["remaining"], "requirements"));
        }
    }
    let bad = sc.model("bad.ink", &MOVING_PAIR.replace("frame-of p tip", "frame-of p missing"));
    let v = sc.ink(["check", &bad, "--stage", "edit"]).err();
    assert_eq!(v["execution_status"], "error");
    assert_eq!(v["checks"]["load"]["verdict"], "failed");
    assert!(v["revision"].is_null() && v["error"]["at"].is_object());
    sc.ink(["check", &file, "--stage", "proof", "--pose", "1"]).err();
    sc.ink(["check", &file, "--deadline-ms", "123"]).err();
}

#[test]
fn staged_pose_cannot_hide_a_mid_sweep_collision_or_a_failed_requirement() {
    let sc = Scratch::new("stage-clash");
    let file = sc.model("pair.ink", &MOVING_PAIR.replace("(+ 10 (* 1mm/s t))", "(- (* 8mm/s t) 6)").replace("1 < 2", "2 < 1"));
    let edit = sc.ink(["check", &file, "--stage", "edit"]).ok();
    assert_eq!(edit["checks"]["clearance"]["verdict"], "passed");
    assert_eq!(edit["all_pairs_proven_clear"], false);
    let proof = sc.ink(["check", &file, "--stage", "proof"]).ok();
    assert_eq!(proof["checks"]["clearance"]["verdict"], "failed", "{proof}");
    assert_eq!(proof["checks"]["requirements"]["verdict"], "failed");
    assert_eq!(proof["all_pairs_proven_clear"], false);
    assert_eq!(proof["counts"]["failed"], 2);
}

/// A clevis with a pivot pin. `PIN` is the pin's shape and `AT` where it sits along the ears' axis.
/// The contact zone is as wide as the one that hid the astronaut boom's screw.
const CLEVIS: &str = r#"(import "std")
(def ear (box 30 4 20))
(body clevis (shape (subtract (min (move ear 0 -10 0) (move ear 0 10 0) (move (box 30 24 4) 0 0 -12)) (cylinder-y 3 40))))
(body pin (shape PIN))
(assembly root (instance clevis clevis) (instance pin pin (at (move 0 AT 0))) (contact clevis pin (box 80 80 80)))"#;
/// Head against the near ear, shank through both.
const PIN: &str = "(min (move (cylinder-y 5 3) 0 -13.5 0) (cylinder-y 2.9 26))";
/// Centred cylinders placed as if their origin sat at one end: the tip is 5 mm of air from the shank.
const SPLIT_PIN: &str = "(min (move (cylinder-y 5 3) 0 -13.5 0) (move (cylinder-y 2.9 10) 0 -8 0) (move (cylinder-y 2 4) 0 4 0))";

#[test]
fn staged_proof_fails_a_part_or_a_piece_of_one_that_touches_nothing() {
    let sc = Scratch::new("stage-connectivity");
    let proof = |name: &str, pin: &str, at: &str| sc.ink(["check", &sc.model(name, &CLEVIS.replace("PIN", pin).replace("AT", at)), "--stage", "proof"]).ok();
    let blocked = |v: &Value| v["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "connectivity").cloned().unwrap_or_default();

    // The boom's screw: split in two and hovering outside the ears, with no clash to report.
    let broken = proof("broken.ink", SPLIT_PIN, "-30");
    assert_eq!(broken["checks"]["clearance"]["verdict"], "passed", "{broken}");
    assert_eq!(broken["checks"]["clearance"]["overlapping_pairs"], 0);
    let row = &broken["checks"]["connectivity"];
    assert_eq!(row["verdict"], "failed", "{broken}");
    assert_eq!(row["split"]["pin"].as_array().map(Vec::len), Some(2));
    assert_eq!(row["loose"], json!([["root/pin"], ["root/pin (piece 2)"]]));
    assert_eq!(broken["verdict"], "failed");
    assert_eq!(blocked(&broken)["reason"], "failed");
    assert_eq!(blocked(&broken)["subject"], json!(["root/pin", "root/pin (piece 2)"]));
    assert_eq!(broken["coverage"]["attachments"], json!({"state":"failed", "reason":"loose_parts"}));
    assert!(broken["coverage_line"].as_str().unwrap().contains("failed: attachments"), "{broken}");
    let detail = blocked(&broken)["detail"].as_str().unwrap().to_owned();
    assert!(
        detail.starts_with("LOOSE: 2 parts touch no other part")
            && detail.contains("A contact zone only allows overlap")
            && detail.contains("(piece N) is one of the solids its body is a union of"),
        "{detail}"
    );

    // A whole pin left outside the ears is a loose part. The zone does not hold it.
    let hovering = proof("hovering.ink", PIN, "-30");
    assert_eq!(hovering["checks"]["connectivity"]["split"], json!({}), "{hovering}");
    assert_eq!(hovering["checks"]["connectivity"]["loose"], json!([["root/pin"]]));
    assert_eq!(hovering["verdict"], "failed");

    // Seated, the split pin's head and shank ride the near ear. Its tip hangs between the ears.
    let split = proof("split.ink", SPLIT_PIN, "0");
    assert_eq!(split["checks"]["connectivity"]["loose"], json!([["root/pin (piece 2)"]]), "{split}");
    assert!((n(&split["checks"]["connectivity"]["split"]["pin"][1]["min"][1]) - 2.).abs() < 0.1, "{split}");
    assert_eq!(split["verdict"], "failed");
    // A relation holds the pin, which is its largest solid. The tip still touches nothing.
    let related = CLEVIS.replace("PIN", SPLIT_PIN).replace("AT", "0").replace("(contact clevis pin (box 80 80 80))", "(relate clevis pin (lambda (fa fb sa sb) (relation pivot)))");
    let related = sc.ink(["check", &sc.model("related.ink", &related), "--stage", "proof"]).ok();
    assert_eq!(related["checks"]["connectivity"]["loose"], json!([["root/pin (piece 2)"]]), "{related}");

    // One piece, seated through both ears.
    let seated = proof("seated.ink", PIN, "0");
    assert_eq!(
        seated["checks"]["connectivity"],
        json!({"verdict":"passed", "gap":1.0, "parts":2, "split":{}, "loose":[], "ms":seated["checks"]["connectivity"]["ms"]}),
        "{seated}"
    );
    assert_eq!(seated["verdict"], "passed", "{seated}");
    assert_eq!(seated["remaining"], json!([]));
    assert_eq!(seated["all_pairs_proven_clear"], true);
    assert_eq!(seated["coverage"]["attachments"]["state"], "not_run");

    // Several solids on purpose pass where each is seated: two bushings in one body, one in each ear.
    let bushings = "(min (move (cylinder-y 2.9 4) 0 -10 0) (move (cylinder-y 2.9 4) 0 10 0))";
    let grouped = proof("grouped.ink", bushings, "0");
    assert_eq!(grouped["checks"]["connectivity"]["split"]["pin"].as_array().map(Vec::len), Some(2), "{grouped}");
    assert_eq!(grouped["checks"]["connectivity"]["loose"], json!([]));
    assert_eq!(grouped["verdict"], "passed");

    // The edit stage keeps its budget for the pose.
    let edit = sc.ink(["check", &sc.path("broken.ink"), "--stage", "edit"]).ok();
    assert!(edit["checks"].get("connectivity").is_none(), "{edit}");
}

#[test]
fn staged_proof_under_a_param_override_covers_the_sweep_it_was_asked_for() {
    let sc = Scratch::new("stage-param");
    let file = sc.model("pair.ink", &MOVING_PAIR.replace("(t-span", "(param offset 10)\n(t-span").replace("(+ 10 ", "(+ offset "));
    let plain = sc.ink(["check", &file, "--stage", "proof"]).ok();
    let moved = sc.ink(["check", &file, "--stage", "proof", "--param", "offset=12"]).ok();
    for v in [&plain, &moved] {
        assert_eq!(v["checks"]["clearance"]["verdict"], "passed", "{v}");
        assert_eq!(v["checks"]["requirements"]["all_proven"], true);
        assert_eq!(v["all_pairs_proven_clear"], true, "{v}");
        assert_eq!(v["remaining"], json!([]));
        assert_eq!(v["verdict"], "passed");
    }
    assert_eq!(plain["applied_scope"]["params"], Value::Null);
    assert_eq!(moved["applied_scope"]["params"], json!(["offset=12"]));
    // The override is the model swept, not a label on the default one.
    let through = sc.ink(["check", &file, "--stage", "proof", "--param", "offset=-1"]).ok();
    assert_eq!(through["checks"]["clearance"]["verdict"], "failed", "{through}");
    assert_eq!(through["all_pairs_proven_clear"], false);
    assert_eq!(through["verdict"], "failed");
}

#[test]
fn staged_process_checks_apply_the_requested_bend_radius_and_run_print_advice() {
    let sc = Scratch::new("stage-dfm");
    // This executable has no linked Verify probe. A part still says how it is made.
    let fdm = sc.model("fdm.ink", r#"(import "std") (body p (shape (box 10 10 10)) (attr process "fdm"))"#);
    let proof = sc.ink(["check", &fdm, "--stage", "proof"]).ok();
    assert_eq!(proof["checks"]["bom"]["made_by"], json!(["3d-print"]), "{proof}");
    let file = sc.model(
        "sheet.ink",
        r#"(import "std")
(def blank (sheet (polygon (vec (vec 0 0) (vec 60 0) (vec 60 40) (vec 0 40))) (vec) 2 0.4 (vec (sheet-bend (vec 30 40) (vec 30 0) 90 2))))
(body bracket (shape (sheet-folded blank)))"#,
    );
    let sheet = |r| sc.ink(["check", &file, "--stage", "edit", "--dfm-process", "sheet-metal", "--min-bend-radius", r]).ok();
    assert_eq!(sheet("2")["checks"]["dfm"]["verdict"], "passed");
    let bad = sheet("3");
    assert_eq!(bad["checks"]["dfm"]["verdict"], "failed", "{bad}");
    assert!(any_has(&bad["checks"]["dfm"]["parts"]["bracket"]["issues"], "below 3"));
    let block = sc.model("block.ink", "(import \"std\") (body root (shape (box 10 10 10)))");
    let print = sc.ink(["check", &block, "--stage", "edit", "--dfm-process", "3dp", "--deadline-ms", "10000"]).ok();
    assert_eq!(print["checks"]["dfm"]["targets"][0]["target"], "root", "{print}");
    assert_eq!(print["checks"]["dfm"]["verdict"], "passed");
    assert_eq!(print["checks"]["dfm"]["targets"][0]["bed_contact_area"], 100.0);
    assert_eq!(print["checks"]["dfm"]["targets"][0]["shells"]["outward"], 1);
}

#[test]
fn staged_proof_does_not_extend_clearance_to_other_assemblies_or_parameter_cases() {
    let sc = Scratch::new("partial-proof");
    // Two 4 mm blocks clear at the default spacing and collide in the other case.
    let file = sc.model(
        "static.ink",
        r#"(import "std")
        (param offset 4.5 (cases 1))
        (body pin (shape (box 4 4 4)))
        (assembly root (instance a pin) (instance b pin (at (move offset 0 0))))"#,
    );
    let partial = sc.ink(["check", &file, "--stage", "proof"]).ok();
    assert_eq!(partial["checks"]["clearance"]["verdict"], "passed");
    assert_eq!(partial["all_pairs_proven_clear"], false);
    assert_eq!(partial["blockers"][0]["reason"], "missing_scope", "{partial}");
    let file = sc.model("cases.ink", &MOVING_PAIR.replace("(t-span", "(param offset 10 (cases 2))\n(t-span").replace("(+ 10 ", "(+ offset "));
    let cases = sc.ink(["check", &file, "--stage", "proof"]).ok();
    assert_eq!(cases["checks"]["clearance"]["verdict"], "passed");
    assert_eq!(cases["all_pairs_proven_clear"], false);
    assert!(any_has(&cases["remaining"], "parameter_case_clearance"));
    for name in ["root", "first"] {
        let file = sc.model("two.ink", &(MOVING_PAIR.replace("assembly root", &format!("assembly {name}")) + "\n(assembly other (instance a pin) (instance b pin))"));
        let two = sc.ink(["check", &file, "--stage", "proof"]).ok();
        assert_eq!(two["all_pairs_proven_clear"], false);
        assert!(any_has(&two["remaining"], "other_assemblies"));
    }
    // A one-part root skips clearance. Its own passing requirement says nothing about a second assembly.
    let file = sc.model(
        "single.ink",
        r#"(import "std")
        (body pin (shape (sphere 1)))
        (assembly root (instance a pin))
        (assembly other (instance a pin) (instance b pin))
        (require size (value 1 < 2))"#,
    );
    let run = sc.ink(["check", &file, "--stage", "proof", "--require-proven"]).run();
    assert_eq!(run.code, Some(3));
    let out = run.json();
    assert_eq!(out["verdict"], "incomplete");
    assert!(out["blockers"].as_array().unwrap().iter().any(|b| b["check"] == "clearance"), "{out}");
    let file = sc.model("pose.ink", &MOVING_PAIR.replace("(t-span 0 2s)", ""));
    let pose = sc.ink(["check", &file, "--stage", "proof"]).ok();
    assert_eq!(pose["checks"]["clearance"]["verdict"], "passed");
    assert_eq!(pose["all_pairs_proven_clear"], false);
    assert!(any_has(&pose["remaining"], "full_motion_clearance"));
}

/// A yes that is only an estimate is no proof, and the verdict says so before anything else does: in JSON, in the line of
/// what was covered and in words. It holds nothing up unless a proof was required.
#[test]
fn a_pass_that_rests_on_an_estimate_does_not_read_as_a_proof() {
    let sc = Scratch::new("on-estimates");
    let model = |claim: &str| {
        format!(
            "(import \"std\")\n(body plate (shape (box 20 20 2)) (attr density 1g/cm3))\n(body pin (shape (cylinder-z 1 4)))\n(assembly root (instance p plate) (instance q pin (at (move 0 0 3))))\n(require wide (value 20 > 19))\n{claim}\n"
        )
    };
    let guessed = sc.model("guessed.ink", &model("(require light (value (estimate-when 5 1 \"weighed by hand\") < 9))"));
    let proven = sc.model("proven.ink", &model(""));
    for command in [&["require"][..], &["check", "--stage", "proof"]] {
        let ask = |file: &str, more: &[&str]| {
            let run = sc.ink([&[command[0], file], &command[1..], more].concat()).run();
            (run.json(), run.code)
        };
        let ((d, code), (sure, _), (strict, held)) = (ask(&guessed, &[]), ask(&proven, &[]), ask(&guessed, &["--require-proven"]));
        assert!(d["verdict"] == "passed_on_estimates" && d["estimated_yes"] == json!(["light"]) && code == Some(0), "{}", pretty(&d));
        assert!(sure["verdict"] == "passed" && sure.get("estimated_yes").is_none(), "{}", pretty(&sure));
        assert!(strict["verdict"] == "incomplete" && held == Some(3), "{}", pretty(&strict));
        assert!(command[0] == "require" || d["coverage_line"].as_str().unwrap().contains("NOT proven: requirements (light)"), "{}", pretty(&d));
    }
    let words = sc.ink(["require", &guessed, "--plain"]).run();
    assert!(words.stdout.lines().last().unwrap().starts_with("PASSED ON ESTIMATES, NOT PROVEN: light.") && words.code == Some(0), "{}", words.stdout);
}

#[test]
fn a_secondary_assembly_cannot_claim_its_contacts_have_room() {
    let sc = Scratch::new("selected-contacts");
    let model = r#"(import "std")
(body post (shape (box 20 20 2)) (attr material "brass") (port f (at (move 0 0 1)) (pins a b) (pitch 6)))
(body top (shape (box-bounds -10 10 0 10 -1 1)) (attr material "brass") (port f (at (rot-x 180) (move 0 0 -1)) (pins 1 2) (pitch 6)))
(body bottom (shape (box-bounds -10 10 -10 0 -1 1)) (attr material "brass") (port f (at (rot-x 180) (move 0 0 -1)) (pins 1 2) (pitch 6)))
(assembly root (instance only post))
(assembly run (instance a post) (instance b top (at (move 0 0 2))) (instance c bottom (at (move 0 0 2))) (wiring one (mate a/f b/f)) (wiring two (mate a/f c/f)))
(assembly other (instance r run))
(require size (value 1 < 2))"#;
    let check = |file: &str, target: &str| sc.ink(["check", file, "--stage", "proof", "--target", target]).run().json();
    let file = sc.model("contacts.ink", model);
    for target in ["other", "other/r"] {
        let out = check(&file, target);
        assert_eq!(out["verdict"], "incomplete", "{out}");
        assert_eq!(out["covered"]["nothing_open_in_it"], false, "{out}");
        assert!(out["blockers"].as_array().unwrap().iter().any(|b| b["check"] == "wiring" && b["subject"] == json!(["other"])), "{out}");
    }
    assert_eq!(check(&file, "root")["covered"]["nothing_open_in_it"], true);
    let main = model.replace("assembly root", "assembly spare").replace("assembly other", "assembly root");
    let failed = check(&sc.model("overfull.ink", &main), "root");
    assert_eq!(failed["verdict"], "failed", "{failed}");
    assert!(failed["blockers"].as_array().unwrap().iter().any(|b| b["subject"] == json!(["wiring:root/seats"])), "{failed}");
    let fits = main.replace("(pins a b)", "(pins a b) (seats 2)");
    assert_eq!(check(&sc.model("fits.ink", &fits), "root")["covered"]["nothing_open_in_it"], true);
}

/// A proof of one assembly says which it covered and what of the file it did not check, and never passes: not in its
/// verdict, its exit or any count of proof, whether that one is clear, clashes, or is a placement inside another.
#[test]
fn a_proof_of_one_assembly_is_no_pass_of_the_file() {
    let sc = Scratch::new("one-assembly");
    let text = MOVING_PAIR.to_string() + "\n(assembly wall (instance a pin) (instance b pin))\n(assembly shelf (instance a pin) (instance b pin (at (move 0 0 2.001))))";
    let file = sc.model("three.ink", &text);
    let ask = |file: &str, target: &str| {
        let run = sc.ink(["check", file, "--stage", "proof", "--target", target]).run();
        (run.json(), run.code)
    };
    let none_of = |d: &Value| d["verdict"] != "passed" && d["all_pairs_proven_clear"] == false && d["release_clear"] == false;
    for (target, rest, clear) in [
        ("root", json!(["wall", "shelf"]), true),
        ("shelf", json!(["root", "wall"]), true),
        ("wall", json!(["root", "shelf"]), false),
        ("root/fixed", json!(["root", "wall", "shelf"]), true),
    ] {
        let (d, code) = ask(&file, target);
        let (covered, open) = (&d["covered"], d["blockers"].as_array().unwrap().last().unwrap());
        assert!(code == Some(3) && none_of(&d), "{target}: {code:?} {}", pretty(&d));
        assert!(covered["target"] == target && covered["not_checked"] == rest && covered["nothing_open_in_it"] == clear, "{}", pretty(&d));
        let note = open["detail"].as_str().unwrap();
        assert!(
            open["reason"] == "rest_not_checked" && note.contains("was NOT checked") && note.contains("whichever assembly") && !note.contains("nothing is left open"),
            "{}",
            pretty(&d)
        );
        assert_eq!(d["verdict"], if clear { "incomplete" } else { "failed" }, "{}", pretty(&d));
    }
    // The one assembly of a file is the file.
    let one = sc.model("one.ink", &MOVING_PAIR.replace("assembly root", "assembly lamp"));
    let (d, code) = ask(&one, "lamp");
    assert!(code == Some(0) && d["verdict"] == "passed" && d["covered"].is_null(), "{code:?} {}", pretty(&d));
    // Cases that were not asked stay open in it.
    let cases = sc.model("cases.ink", &(text.replace("(t-span", "(param offset 10 (cases 2))\n(t-span").replace("(+ 10 ", "(+ offset ")));
    let (d, _) = ask(&cases, "root");
    assert!(d["covered"]["nothing_open_in_it"] == false && any_has(&d["remaining"], "parameter_case_clearance"), "{}", pretty(&d));
    let bad = sc.ink(["check", &file, "--stage", "proof", "--target", "root,wall"]).err();
    assert!(bad["error"]["message"].as_str().unwrap().contains("one --target"), "{bad}");
}

#[test]
fn check_says_how_a_viewer_shows_each_param_changed() {
    let sc = Scratch::new("live-params");
    let file = sc.model(
        "live.ink",
        "(import \"std\")\n(param wall 2mm (limits 1.2mm 4mm))\n(param spin 30)\n(param n 2)\n(param gap 1)\n(param tag \"Ada\")\n\
         (body plate (shape (box 20 20 wall)))\n(body peg (shape (box 2 2 2)))\n\
         (assembly root (instance p plate) (instance s peg (at (move 0 0 3)) (turn z (* 2 spin)))\n  (for i (range n) (instance q-$i peg (at (move (* 5 i) 9 0)))))\n\
         (require apart (value gap > 0))\n",
    );
    for load in [true, false] {
        let c = if load { sc.ink(["check", &file, "--load"]).ok() } else { sc.ink(["check", &file]).ok() };
        let p = |k: &str| c["params"].as_array().unwrap().iter().find(|p| p["name"] == k).unwrap_or_else(|| panic!("{k}: {}", pretty(&c["params"]))).clone();
        let wall = p("wall");
        assert_eq!((n(&wall["limits"][0]), n(&wall["limits"][1]), &wall["live"]), (1.2, 4.0, &json!("sweep")), "{}", pretty(&wall));
        assert_eq!(wall["source"], json!({"file": std::fs::canonicalize(&file).unwrap().to_string_lossy(), "line": 2, "col": 13, "text": "2mm"}));
        assert!(wall.get("live_why").is_none(), "{}", pretty(&wall));
        assert_eq!((&p("spin")["live"], p("spin").get("limits")), (&json!("pose"), None));
        assert_eq!(p("spin")["source"]["text"], "30");
        let count = p("n");
        assert_eq!(count["live"], "rebuild");
        assert!(count["live_why"].as_str().is_some_and(|w| w.contains("live.ink:9")), "{}", pretty(&count));
        assert_eq!(p("gap")["live"], "claims");
        assert_eq!((&p("tag")["live"], &p("tag")["live_why"]), (&json!("rebuild"), &json!("a text param")));
    }
    let e = sc.ink(["check", &file, "--param", "wall=5"]).err();
    assert!(e["error"]["message"].as_str().is_some_and(|m| m.contains("'wall' is (limits 1.2 4)") && m.ends_with("not 5")), "{}", pretty(&e));
}

/// A viewer shows one target at a time, and offers a control only for what someone may set: each
/// param moved live names the targets whose drawing it moves, and what ink works out is no control.
#[test]
fn check_says_which_targets_a_param_moves_and_that_a_solved_one_is_no_control() {
    let sc = Scratch::new("live-targets");
    let file = sc.model(
        "two.ink",
        "(import \"std\")\n(param a-wall 2 (limits 1 4))\n(param b-wall 2 (limits 1 4))\n(param b-lift 0)\n(param b-tint 0.5)\n(param a-spin 0)\n\
         (body plate (shape (box 20 20 a-wall)))\n(body block (shape (box 10 10 b-wall)) (attr color (vec b-tint 0.2 0.2)))\n(body peg (shape (box 2 2 2)))\n\
         (assembly a (instance p plate) (instance s peg (at (move 0 0 3)) (turn z a-spin)))\n\
         (assembly b (instance k block (at (move 0 0 b-lift))) (instance s peg (at (move 30 0 0))))\n",
    );
    let c = sc.ink(["check", &file, "--load"]).ok();
    assert_eq!(c["default_target"], "a");
    let moves: BTreeMap<String, (Value, Value)> =
        c["params"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap().to_string(), (p["live"].clone(), p["targets"].clone()))).collect();
    let want = |live: &str, targets: Value| (json!(live), targets);
    assert_eq!(
        moves,
        BTreeMap::from([
            ("a-wall".into(), want("sweep", json!(["plate", "a"]))),
            ("a-spin".into(), want("pose", json!(["a"]))),
            // Moved in b alone: a viewer showing a, the file's default, has nothing of them to move.
            ("b-wall".into(), want("sweep", json!(["block", "b"]))),
            ("b-lift".into(), want("sweep", json!(["b"]))),
            ("b-tint".into(), want("sweep", json!(["block", "b"]))),
        ]),
        "{}",
        pretty(&c["params"])
    );
    // A published mass's density is measured, so it has a number, but no one sets it: a viewer
    // that offers sweeps and rebuilds offers it neither.
    let published = sc.model(
        "published.ink",
        "(import \"std\")\n(param side 10 (limits 5 20))\n(body part (shape (box side side side)) (attr mass 1g))\n(assembly root (instance p part))\n\
         (require low (mean root z (weight (attr density)) < 80))\n",
    );
    for load in [true, false] {
        let c = if load { sc.ink(["check", &published, "--load"]).ok() } else { sc.ink(["check", &published]).ok() };
        let density = c["params"].as_array().unwrap().iter().find(|p| p["name"] == "part.mass-density").cloned().unwrap_or_else(|| panic!("{}", pretty(&c["params"])));
        assert!(density["value"].as_f64().is_some_and(f64::is_finite) && density.get("set_at").is_none(), "{}", pretty(&density));
        assert_eq!((&density["live"], &density["live_why"]), (&json!("solved"), &json!("solved by 'part.mass-density'")), "{}", pretty(&density));
        assert!(density.get("targets").is_none(), "{}", pretty(&density));
    }
    let e = sc.ink(["check", &published, "--param", "part.mass-density=0.002"]).err();
    assert!(e["error"]["message"].as_str().is_some_and(|m| m.contains("is solved by 'part.mass-density'")), "{}", pretty(&e));
}

/// A range's two ends, as a value, lie within the param's limits: (limits 2 8) asked over 1:9 once
/// proved its claims at 1 (a counterexample it can never take), and a count was laid out at a value
/// the limits refuse before anything said so.
#[test]
fn every_value_and_range_end_given_lies_within_the_params_limits() {
    let sc = Scratch::new("param-limits");
    let part = "(import \"std\")\n(param wall 4 (limits 2 8))\n(body plate (shape (box 20 20 wall)))\n(require thick (value wall >= 2))\n";
    let wall = sc.model("wall.ink", &format!("{part}(body peg (shape (box 2 2 2)))\n(assembly root (instance p plate) (instance q peg (at (move 30 0 0))))\n"));
    sc.model("part.ink", part);
    // Two namespaced imports load side by side: each name still resolves to its declaration.
    let two = sc.model("two.ink", "(import \"part.ink\" as a)\n(import \"part.ink\" as b)\n(assembly root (instance p a.plate) (instance q b.plate (at (move 30 0 0))))\n(require both (value (+ a.wall b.wall) >= 4))\n");
    let count = sc.model(
        "count.ink",
        "(import \"std\")\n(param n 3 (limits 1 5))\n(body peg (shape (box 2 2 2)))\n(assembly root (for i (range n) (instance q-$i peg (at (move (* 5 i) 0 0)))))\n",
    );
    let refused = |cmd: &str, file: &str, given: &str, name: &str, says: &str| {
        let e = sc.ink([cmd, file, "--param", given]).err();
        let m = e["error"]["message"].as_str().unwrap_or_default();
        assert!(m.starts_with(&format!("'{name}' is (limits ")) && m.ends_with(says), "{cmd} --param {given}: {}", pretty(&e));
        assert!(e["error"]["hint"].as_str().is_some_and(|h| h.contains("widen them where it is declared")), "{cmd} --param {given}: {}", pretty(&e));
    };
    for cmd in ["require", "interfere"] {
        refused(cmd, &wall, "wall=1:9", "wall", "but 1:9 reaches 1 and 9");
        refused(cmd, &wall, "wall=1:8", "wall", "but 1:8 reaches 1");
        refused(cmd, &wall, "wall=2:9", "wall", "but 2:9 reaches 9");
        // Canonical ends: 0.05in is 1.27mm, and 0.9cm is 9mm.
        refused(cmd, &wall, "wall=0.05in:0.3in", "wall", "reaches 1.27");
        refused(cmd, &wall, "wall=0.2cm:0.9cm", "wall", "but 2:9 reaches 9");
        refused(cmd, &two, "a.wall=1:9", "a.wall", "but 1:9 reaches 1 and 9");
        refused(cmd, &two, "b.wall=3:9", "b.wall", "but 3:9 reaches 9");
        // The stops themselves, and ranges in other units within them, are the param's to take.
        for (file, given) in [(&wall, "wall=2:8"), (&wall, "wall=0.1in:0.3in"), (&wall, "wall=8:8"), (&two, "a.wall=2:8")] {
            let d = sc.ink([cmd, file.as_str(), "--param", given]).ok();
            assert_eq!(d["verdict"], "passed", "{cmd} --param {given}: {}", pretty(&d));
        }
    }
    let d = sc.ink(["require", wall.as_str(), "--param", "wall=2:8"]).ok();
    assert_eq!(d["param_spans"]["wall"], json!([2.0, 8.0]), "{}", pretty(&d));
    // A value is refused where the param is declared, whatever unit it is written in, an import's too.
    refused("check", &wall, "wall=0.5in", "wall", "not 12.7");
    refused("check", &two, "a.wall=9", "a.wall", "not 9");
    // A count read at load is refused before it is laid out, not after 50 million instances.
    refused("check", &count, "n=50000000", "n", "not 50000000");
    refused("bounds", &count, "n=6", "n", "not 6");
    assert!(sc.ink(["check", count.as_str(), "--param", "n=5"]).ok()["params"].as_array().unwrap().iter().any(|p| p["name"] == "n" && p["value"] == 5.0));
}

#[test]
fn a_cutoff_keeps_the_counterexample_but_never_a_pass_from_one_case() {
    let sc = Scratch::new("require-kept");
    let file = sc.model("cases.ink", "(t-span 0 2s) (param p 0 (cases 1 2)) (require always (value p < 3)) (require sometimes (value (+ p (/ t 1s)) < 3))");
    let answer = sc.ink(["require", &file, "--timeout", "60"]).env("INK_CHECK_SESSION", sc.path("")).any();
    assert_eq!(answer["verdict"], "failed");
    // Read the same search at every publication point, including one byte
    // short of its last write. A wall-clock sleep would race the kernel.
    let bytes = std::fs::read(sc.path("answers")).unwrap();
    let mut failed = false;
    let mut held = false;
    for (k, _) in bytes.iter().enumerate().filter(|(_, c)| **c == b'\n') {
        let before = ink_cli::interrupted_requirements(&bytes[..k]);
        let partial = ink_cli::interrupted_requirements(&bytes[..=k]).unwrap();
        assert!(partial["stopped"] == true && partial["all_yes"] == false && partial["all_proven"] == false);
        assert!(!partial["requirements"].as_array().unwrap().iter().any(|r| r["name"] == "sometimes" && r["verdict"] == "yes"));
        if partial["counts"]["no"] == 1 && !failed {
            let row = &partial["requirements"][0];
            assert_eq!(row["cases"][0]["case"]["p"], 1.0);
            assert_eq!(row["witness_on_inputs"], false);
            assert!(row["detail"].as_str().unwrap().contains(r#"case {"p":1.0}, t = 2, value 3"#), "{row}");
            assert_eq!(row["covers"]["p"], 2);
            let full = answer["requirements"].as_array().unwrap().iter().find(|r| r["name"] == "sometimes").unwrap();
            for key in ["strength", "witness_on_inputs", "detail", "notes", "verdict"] {
                assert_eq!(row[key], full[key], "{key}");
            }
            assert_eq!(partial["unfinished_requirements"], json!(["always"]));
            assert!(before.unwrap()["requirements"].as_array().unwrap().is_empty());
            failed = true;
        }
        if partial["counts"]["yes"] == 1 {
            assert!(failed);
            held = true;
        }
    }
    assert!(failed && held);
    let retained = ink_cli::interrupted_requirements(&bytes).unwrap();
    for full in answer["requirements"].as_array().unwrap() {
        assert!(retained["requirements"].as_array().unwrap().contains(full), "{full}");
    }
    // Ratings at the given inputs come after the alternatives. The
    // requirement is there, even though it has no default answer yet.
    sc.model("limit.json", r#"{"load-limit":{"ordered":[{"read":"load"},{"number":100,"unit":"N"}],"from":"test"}}"#);
    let rating = sc.model(
        "rating.ink",
        r#"(param p 0 (cases 1))
        (body pin (shape -1) (attr ratings (read-json "limit.json")))
        (assembly root (instance a pin (fact load 150N)))
        (require rated (within-ratings root))"#,
    );
    let dir = sc.path("rating");
    std::fs::create_dir(&dir).unwrap();
    sc.ink(["require", &rating, "--timeout", "60"]).env("INK_CHECK_SESSION", &dir).any();
    let updates = std::fs::read_to_string(sc.path("rating/answers")).unwrap();
    let early = updates.lines().find_map(|line| serde_json::from_str::<Value>(line).unwrap().get("row").cloned()).unwrap();
    assert!(early["verdict"] == "no" && early["at_values"].is_null() && early["notes"].to_string().contains("not yet checked at the given inputs"), "{early}");
}
