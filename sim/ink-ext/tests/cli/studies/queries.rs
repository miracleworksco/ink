use super::*;

fn masses(d: &Value) -> BTreeMap<String, f64> {
    by(&d["targets"], "target").into_iter().map(|(k, v)| (k, n(&v["mass"]))).collect()
}

fn both<A: Send, B: Send>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B + Send) -> (A, B) {
    std::thread::scope(|s| {
        let b = s.spawn(b);
        let a = a();
        (a, b.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
    })
}

const CROSS: &str = r#"(import "std")
(param a 0)
(param r 30)
(param m 0)
(t-span 0 1s)
(def arm (move (box 27 4 4) 15 0 0))
(body ring (shape (max (- r (len2 x y)) (- (len2 x y) 34) (- (abs z) 3) (- (floor x) 1000))))
(body cross (shape (min arm (rotate-z arm 90) (rotate-z arm 180) (rotate-z arm 270))))
(assembly root (instance k ring) (instance c cross (at) (turn z (+ a (* m (/ t 1s))))))
(require clear (clearance (shape-of root/k) (shape-of root/c) 1))
"#;

#[test]
fn a_clearance_over_a_wide_ranged_turn_is_proven_and_a_failure_gives_the_turn_there() {
    let sc = Scratch::new("st-cross");
    let cross = sc.model("cross.ink", CROSS);
    let (held, failed) =
        both(|| first(&fresh(&sc, ["require", &cross, "--param", "a=0:180"]).ok()), || first(&fresh(&sc, ["require", &cross, "--param", "a=0:180", "--param", "r=29.4"]).ok()));
    let a = n(&failed["params"]["a"]);
    assert!(
        verdict(&held) == "holds" && verdict(&failed) == "fails" && (0.0..=180.0).contains(&a) && same(&failed["param_spans"], &json!({"a": [0.0, 180.0]})),
        "{}\n{}",
        pretty(&held),
        pretty(&failed)
    );
}

#[test]
fn a_distance_stopped_at_the_time_limit_gives_the_bracket_it_has_saying_so() {
    let sc = Scratch::new("st-dist-limit");
    let cross = sc.model("cross.ink", CROSS);
    let d = fresh(&sc, ["distance", &cross, "--a", "root/k", "--b", "root/c", "--param", "a=30"])
        .env("INK_DEADLINE", format!("{:.3}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() - 1.0))
        .ok();
    let up = &d["distance"]["upper_witness"];
    assert!(d["stopped"] == json!(true) && n(&d["distance"]["lower_proven"]) <= 1.43 && (up.is_null() || n(up) >= 1.43), "{}", pretty(&d));
}

const Q: &str = r#"(import "std")
(body cube (shape (box 20 20 20)))
(body ball (shape (move (sphere 5) 30 0 0)))
(def a (sphere 10))
(def far (move (sphere 5) 20 0 0))
(def steep (* 7 (sphere 10)))
(require c4 (clearance a far 4))
(require c6 (clearance a far 6))
(require s4 (clearance steep far 4))
"#;

#[test]
fn a_ray_gives_its_first_hit_and_many_rays_answer_in_one_call_or_as_a_table() {
    let sc = Scratch::new("st-ray");
    let q = sc.model("q.ink", Q);
    let d = sc.ink(["ray", &q, "--from", "[-50,0,0]", "--dir", "[1,0,0]"]).ok();
    assert!(d["nearest"]["target"] == "cube" && (n(&d["nearest"]["t"]) - 40.0).abs() < 1e-6, "{}", pretty(&d["nearest"]));
    let rays = "[[[-50,0,0],[1,0,0]], [[30,0,50],[0,0,-2]], [[0,50,40],[0,1,0]]]";
    let d = sc.ink(["ray", &q, "--rays", rays]).ok();
    let r = records(&d["rays"]);
    assert!(
        r.len() == 3
            && (n(&r[0]["nearest"]["t"]) - 40.0).abs() < 1e-6
            && r[1]["nearest"]["target"] == "ball"
            && (n(&r[1]["nearest"]["t"]) - 45.0).abs() < 1e-6
            && r[2]["nearest"]["target"].is_null(),
        "{}",
        pretty(&d)
    );
    let t = sc.ink(["ray", &q, "--rays", rays, "--keys", "nearest.target,nearest.t", "--compact"]).ok()["rays"].clone();
    let firsts: Vec<Value> = t["rows"].as_array().map_or(vec![], |rows| rows.iter().map(|r| r[0].clone()).collect());
    assert!(
        t["columns"] == json!(["nearest.target", "nearest.t"]) && firsts == [json!("cube"), json!("ball"), Value::Null] && t["rows"][2] == json!([null, null]),
        "{}",
        pretty(&t)
    );
}

#[test]
fn mass_gives_mass_centre_and_volume_and_the_inertia_only_when_keys_names_it() {
    let sc = Scratch::new("st-mass-keys");
    let q = sc.model("q.ink", Q);
    let t = sc.ink(["mass", &q, "--target", "cube", "--density", "1g/cm3"]).ok()["targets"][0].clone();
    let c = &t["center_of_mass"];
    assert!(
        (n(&t["mass"]) - 8.0).abs() < 1e-3
            && (0..3).all(|k| n(&c[k]).abs() < 1e-9)
            && t.get("volume").is_some()
            && ["inertia", "principal_moments", "principal_axes"].iter().all(|k| t.get(k).is_none()),
        "{}",
        pretty(&t)
    );
    let d = sc.ink(["mass", &q, "--target", "cube", "--density", "1g/cm3", "--keys", "mass,principal_moments", "--compact"]).ok();
    let t = &d["targets"][0];
    assert!(
        (n(&t["mass"]) - 8.0).abs() < 1e-3
            && (n(&t["principal_moments"][0]) - 8.0 * 800.0 / 12.0).abs() < 0.1
            && t["target"] == "cube"
            && t.get("volume").is_none()
            && d["total"].get("principal_moments").is_some()
            && d["total"].get("inertia").is_none(),
        "{}",
        pretty(&d)
    );
}

const STEPPER: &str = r#"(import "std")
(body motor (shape (move (box 42 42 40) 0 0 -20)) (attr mass 280g) (frame mount (at)))
(body stator (shape (subtract (move (box 42 42 40) 0 0 -20) (cylinder-z 3 100))) (frame mount (at)))
(body rotor (shape (cylinder-z 2.5 46)) (attr density 7.85g/cm3))
(assembly root (instance motor motor))
(assembly (drive (angle 0)) (attr mass 280g) (instance stator stator) (instance rotor rotor (frame-of stator) (turn z angle)))
"#;

#[test]
fn an_assemblys_mass_over_parts_carrying_theirs_keeps_theirs_and_shares_what_remains() {
    let sc = Scratch::new("st-nest-mass");
    sc.model("stepper.ink", STEPPER);
    sc.model("circlip.ink", "(import \"std\")\n(body ring (shape (max (ring-2d 9.5 12) (slab-z 0 1.2))))\n(assembly root (attr mass 1.3g) (instance ring ring))\n");
    let nest = sc.model(
        "nest-mass.ink",
        r#"(import "std")
(import "stepper.ink" as m)
(import "circlip.ink" as c)
(body plate (shape (box 50 50 5)))
(body cover (shape (move (box 50 50 2) 0 0 10)))
(assembly inner (attr mass 100g) (instance c cover))
(assembly root (attr mass 500g) (instance p plate) (instance i inner) (instance d m.drive (at (move 0 0 50))) (instance r c.root (at (move 80 0 0))))
"#,
    );
    let d = sc.ink(["mass", &nest]).ok();
    let t = masses(&d);
    assert!(
        (n(&d["total"]["mass"]) - 500.0).abs() < 1e-6
            && (t["root/i/c"] - 100.0).abs() < 1e-6
            && (t["root/d/stator"] + t["root/d/rotor"] - 280.0).abs() < 1e-6
            && (t["root/r/ring"] - 1.3).abs() < 1e-6
            && (t["root/p"] - (500.0 - 100.0 - 280.0 - 1.3)).abs() < 1e-6,
        "{}",
        pretty(&d)
    );
    let drive = sc.model("drive.ink", "(import \"stepper.ink\" as m)\n(assembly root (instance a m.drive))\n");
    let d = sc.ink(["mass", &drive]).ok();
    let rotor = n(&by(&d["targets"], "target")["root/a/rotor"]["mass"]);
    assert!((n(&d["total"]["mass"]) - 280.0).abs() < 1e-6 && (rotor / (std::f64::consts::PI * 2.5 * 2.5 * 46.0 * 0.00785) - 1.0).abs() < 0.01, "{}", pretty(&d));
}

#[test]
fn a_published_mass_is_measured_only_where_a_mass_is_read() {
    let sc = Scratch::new("st-derived");
    let stepper = sc.model("stepper.ink", STEPPER);
    let c = sc.ink(["check", &stepper, "--load"]).ok();
    let b: BTreeMap<String, Value> = by(&c["bodies"], "name").into_iter().map(|(k, v)| (k, v["attrs"]["density"].clone())).collect();
    let p: BTreeMap<String, Value> = by(&c["params"], "name").into_iter().filter(|(_, v)| v.get("derived").is_some()).collect();
    assert!(
        b["motor"] == json!({"derived": ["motor.mass-density"]})
            && b["stator"] == json!({"derived": ["drive.mass-density"]})
            && same(&b["rotor"], &json!(0.00785))
            && b.len() == 3
            && p.keys().eq(["drive.mass-density", "motor.mass-density"])
            && p.values().all(|x| x["value"].is_null()),
        "{}\n{}",
        pretty(&json!(b)),
        pretty(&json!(p))
    );
    let pm = sc.model("eval-mass.ink", "(import \"std\")\n(body b (shape (box 10 10 20)) (attr mass 10g))\n");
    let e0 = sc.ink(["eval", &pm, "--points", "[[0,0,0]]"]).ok();
    let e1 = sc.ink(["eval", &pm, "--points", "[[0,0,0]]", "--keys", "attrs.density"]).ok();
    assert!(
        records(&e0["targets"][0]["results"])[0]["attrs"]["density"] == json!({"derived": ["b.mass-density"]})
            && e0.get("solved_inputs").is_none()
            && (n(&records(&e1["targets"][0]["results"])[0]["attrs"]["density"]) - 0.005).abs() < 0.0001
            && e1["solved_inputs"] == json!(["b.mass-density"]),
        "{}\n{}",
        pretty(&e0),
        pretty(&e1)
    );
    let v = n(&sc.ink(["mass", &pm]).ok()["targets"][0]["mass"]);
    assert!((v - 10.0).abs() < 0.05, "{v}");
}

#[test]
fn a_published_mass_follows_its_param_and_a_part_sized_by_its_roots_arguments_weighs_its_files_mass_over_its_own_volume() {
    let sc = Scratch::new("st-param-mass");
    let pm = sc.model("param-mass.ink", "(import \"std\")\n(param M 162)\n(body bar (shape (box 20 300 10)) (attr mass (* 1g M)))\n");
    let m = n(&sc.ink(["mass", &pm, "--param", "M=172"]).ok()["total"]["mass"]);
    assert!((m - 172.0).abs() < 1e-6, "{m}");
    sc.model(
        "guide.ink",
        "(import \"std\")\n(param length 3000)\n(body (part (length length)) (shape (box length 32 30)))\n(assembly (root (length length)) (attr mass 2640g) (instance part (part length)))\n",
    );
    let ga = sc.model(
        "guide-args.ink",
        "(param travel 400)\n(import \"guide.ink\" as g)\n(assembly root (instance a (g.root 1000)) (instance b (g.root (+ travel 60)) (at (move 0 50 0))))\n",
    );
    let t = masses(&sc.ink(["mass", &ga, "--param", "travel=2940"]).ok());
    assert!((t["root/a/part"] / 880.0 - 1.0).abs() < 0.02 && (t["root/b/part"] / 2640.0 - 1.0).abs() < 0.02, "{t:?}");
}

#[test]
fn a_body_built_with_arguments_weighs_its_definitions_density() {
    let sc = Scratch::new("st-rod-mass");
    let rods = sc.model(
        "rod-mass.ink",
        r#"(import "std")
(body (rod (length 100)) (shape (box length 10 10)) (attr mass 100g))
(body (bar (length 100)) (shape (box length 10 10)) (attr mass (* length 1g)))
(assembly root (instance a rod) (instance b (rod 300) (at (move 0 50 0))) (instance c (bar 300) (at (move 0 100 0))))
"#,
    );
    let t = masses(&sc.ink(["mass", &rods]).ok());
    assert!((t["root/a"] - 100.0).abs() < 1e-6 && (t["root/b"] / 300.0 - 1.0).abs() < 0.02 && (t["root/c"] - 300.0).abs() < 1e-6, "{t:?}");
}

const THIN: &str = "(import \"std\")\n(body tube (shape (subtract (cylinder-z 2 100) (cylinder-z 1.9 101))) (attr density 2.7g/cm3))\n(body plate (shape (box 200 200 0.25)) (attr density 2.7g/cm3))\n";

#[test]
fn mass_and_volume_are_measured_to_two_percent_by_halving_cells() {
    let sc = Scratch::new("st-thin");
    let mat = sc.model("thin.ink", THIN);
    let exact = [("tube", std::f64::consts::PI * (4.0 - 1.9 * 1.9) * 100.0), ("plate", 200.0 * 200.0 * 0.25)];
    let m = by(&sc.ink(["mass", &mat]).ok()["targets"], "target");
    assert!(
        exact.iter().all(|(k, e)| {
            let (t, mass) = (&m[*k], 0.0027 * e);
            (n(&t["mass"]) / mass - 1.0).abs() < 0.02
                && (n(&t["volume"]["estimate"]) / e - 1.0).abs() < 0.02
                && n(&t["mass_bounds"][0]) <= mass
                && mass <= n(&t["mass_bounds"][1])
                && t.get("spread").is_none()
                && t.get("unsettled").is_none()
                && t.get("sampled").is_none()
        }),
        "{}",
        pretty(&json!(m))
    );
}

#[test]
fn a_distance_is_bracketed_and_clearance_proofs_are_sound_for_scaled_fields() {
    let sc = Scratch::new("st-distance");
    let q = sc.model("q.ink", Q);
    let d = sc.ink(["distance", &q, "--a", "cube", "--b", "ball"]).ok()["distance"].clone();
    let (lo, hi) = (n(&d["lower_proven"]), n(&d["upper_witness"]));
    assert!(lo <= 15.0 && 15.0 <= hi + 1e-6 && hi - lo < 0.3, "{}", pretty(&d));
    let st = statuses(&sc.ink(["require", &q]).ok());
    assert!(st == BTreeMap::from([("c4".into(), "holds".into()), ("c6".into(), "fails".into()), ("s4".into(), "holds".into())]), "{st:?}");
}

#[test]
fn a_body_modelled_outside_the_window_is_analysed_where_it_is_placed() {
    let sc = Scratch::new("st-own-frame");
    let o = sc.model("own-frame.ink", "(import \"std\")\n(body low (shape (move (box 10 10 10) 0 0 -600)))\n(assembly root (instance low low (at (move 0 0 660))))\n");
    let w = sc.ink(["check", &o]).ok()["warnings"].clone();
    let d = sc.ink(["bounds", &o]).ok()["targets"][0].clone();
    assert!(w == json!([]) && (n(&d["min"][2]) - 55.0).abs() < 0.5 && (n(&d["max"][2]) - 65.0).abs() < 0.5, "{}\n{}", pretty(&w), pretty(&d));
}

#[test]
fn overlaps_and_value_claims_hold_and_fail_as_their_numbers_say() {
    let sc = Scratch::new("st-claims");
    let o = sc.model(
        "claims.ink",
        r#"(import "std")
(param hole 5) (param pin 5.05)
(def plate (subtract (box 30 30 6) (cylinder-z hole 20)))
(require press-fit (overlaps plate (cylinder-z pin 30)) (accuracy 0.005))
(require no-fit (overlaps plate (cylinder-z 4.5 30)))
(require ratio (value (/ pin hole) < 1.02))
(require ratio-bad (value (/ pin hole) < 1.005))
"#,
    );
    let st = statuses(&sc.ink(["require", &o]).ok());
    let want: BTreeMap<String, String> = [("press-fit", "holds"), ("no-fit", "fails"), ("ratio", "holds"), ("ratio-bad", "fails")].map(|(a, b)| (a.into(), b.into())).into();
    assert_eq!(st, want);
}

fn import_summary(sc: &Scratch) -> String {
    let part = std::fs::read_to_string(kernel_fixture("import-summary.ink")).unwrap();
    sc.model("summary/part.ink", &part);
    sc.model("summary/standards.json", &json!({"rows": (0..20000).collect::<Vec<_>>()}).to_string());
    sc.model("summary/record.json", &json!({"mechanical": {"density-g-mm3": 0.00785}}).to_string());
    sc.path("summary")
}

#[test]
fn check_summarizes_a_big_imported_value_by_its_keys_and_size() {
    let sc = Scratch::new("st-summary");
    let summary = import_summary(&sc);
    let imp = sc.model("imports-screw.ink", &format!("(import \"std\")\n(import \"{summary}/part.ink\" as screw)\n"));
    let r = sc.ink(["check", &imp, "--compact", "--imports"]).text();
    let d: Value = serde_json::from_str(&r).unwrap();
    let def = by(&d["defs"], "name")["screw.standards"].clone();
    assert!(def["value"]["data"].get("keys").is_some() && n(&def["value"]["data"]["bytes"]) > 100000.0 && r.len() < 50000, "{} bytes: {}", r.len(), pretty(&def));
}

#[test]
fn check_lists_the_files_own_names_and_an_import_in_brief_and_eval_leaves_out_a_record_unless_asked() {
    let sc = Scratch::new("st-brief");
    let summary = import_summary(&sc);
    let imp = sc.model("imports-screw.ink", &format!("(import \"std\")\n(import \"{summary}/part.ink\" as screw)\n(def gap 2)\n(assembly root (instance s screw.part))\n"));
    let r = sc.ink(["check", &imp, "--compact"]).text();
    let d: Value = serde_json::from_str(&r).unwrap();
    let names = |k: &str| -> Vec<String> { d[k].as_array().map_or(vec![], |a| a.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect()) };
    let part = d["imports"].as_array().and_then(|i| i.iter().find(|i| i["file"].as_str().is_some_and(|f| f.ends_with("summary/part.ink")))).cloned().unwrap_or_default();
    assert!(
        names("defs") == ["gap"]
            && names("assemblies") == ["root"]
            && d["fns"].as_array().is_some_and(|a| a.is_empty())
            && d["bodies"].as_array().is_some_and(|a| a.is_empty())
            && part["bodies"] == json!({"screw.part": ["seat"]})
            && n(&part["defs"]) > 3.0
            && !r.contains("screw.standards")
            && r.len() < 3000,
        "{} bytes: {}",
        r.len(),
        pretty(&d["imports"])
    );
    let at = |keys: &[&str]| records(&sc.ink([&["eval", imp.as_str(), "--points", "[0,0,-1]"][..], keys].concat()).ok()["targets"][0]["results"])[0]["attrs"].clone();
    let plain = at(&[]);
    let asked = at(&["--keys", "attrs.spec.mechanical"]);
    assert!(plain.get("color").is_some() && plain.get("spec").is_none() && asked["spec"]["mechanical"].get("density-g-mm3").is_some(), "{}\n{}", pretty(&plain), pretty(&asked));
}

#[test]
fn check_lists_a_def_holding_a_function_with_the_fns_by_its_params() {
    let sc = Scratch::new("st-callable");
    let f = sc.model("callable-defs.ink", "(import \"std\")\n(fn cube (a) (box a a a))\n(def sq (lambda (a) (* a a)))\n(def top max)\n(def n 2)\n");
    let d = sc.ink(["check", &f, "--load"]).ok();
    let defs: Vec<&str> = d["defs"].as_array().map_or(vec![], |a| a.iter().filter_map(|x| x["name"].as_str()).collect());
    assert!(d["fns"] == json!(["(cube a)", "(sq a)", "(top ...)"]) && defs == ["n"], "{}\n{}", pretty(&d["fns"]), pretty(&d["defs"]));
}
