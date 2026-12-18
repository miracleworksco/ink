use super::*;

fn warnings(d: &Value, needle: &str) -> Vec<String> {
    strs(&d["warnings"]).into_iter().filter(|w| w.contains(needle)).collect()
}

#[test]
fn check_flags_a_construction_hidden_inside_another_not_a_narrow_groove() {
    let s = sc("hidden");
    let hid = s.model(
        "hidden.ink",
        "(import \"std\")\n(def block (box 20 20 20))\n(def boss (move (sphere 3) 2 0 0))\n\
        (def hole (move (cylinder-z 2 40) 5 0 0))\n(body b (shape (subtract (min block boss) hole)))\n",
    );
    let w = warnings(&run(&s, &["check", &hid]), "forms none");
    assert!(w.len() == 1 && w[0].contains("'boss'"), "{w:?}");
    let groove = s.model(
        "groove.ink",
        "(import \"std\")\n(body bar (shape (subtract (move (box 400 12 8) 200 0 4)\n\
        \x20 (tag groove (move (cylinder-x 1.1 402) 200 6.45 5.75)))))\n",
    );
    let w = warnings(&run(&s, &["check", &groove]), "forms none");
    assert!(w.is_empty(), "{w:?}");
}

#[test]
#[ignore = "slow: owed for a change to check's unseen-name search"]
fn check_says_where_it_sought_a_name_it_did_not_see_and_bounds_nothing() {
    let s = sc("unseen");
    let f = s.model("cubed.ink", "(import \"std\")\n(body b (shape (tag cube (pow (box 10 10 10) 3))))\n");
    let w = warnings(&run(&s, &["check", &f]), "was not seen forming");
    assert!(w.len() == 1 && w[0].contains("'cube'") && w[0].contains("where it was sought") && w[0].contains("cells") && !w[0].contains("narrower"), "{w:?}");
}

#[test]
fn check_judges_a_moving_bodys_names_over_its_motion() {
    let s = sc("swung");
    let f = s.model(
        "swung.ink",
        "(import \"std\")\n(t-span 0 1s)\n(def u (* 2 (sin (* 0.2 y))))\n(def k (sin (* 360deg/s t)))\n\
        (def buried (move (sphere 2) 0 0 (* 2 k)))\n\
        (body b (shape (min (warp (box 40 20 10) (- x (* k u)) y z) buried)))\n",
    );
    let out = run(&s, &["check", &f]);
    let w = warnings(&out, "'u'");
    assert!(w.is_empty(), "{w:?}");
    let w = warnings(&out, "forms none");
    assert!(w.len() == 1 && w[0].contains("'buried'"), "{w:?}");
}

#[test]
fn check_says_how_a_density_it_measured_settled() {
    let s = sc("unsettled");
    let f = s.model(
        "plate.ink",
        "(import \"std\")\n(body plate (shape (max (box 60 60 1) (* (sin (* 20 x)) (sin (* 20 y))))))\n(body block (shape (move (box 10 10 10) 0 0 20)))\n\
        (assembly inner (attr mass 27g) (instance p plate))\n(assembly root (attr mass 100g) (instance i inner) (instance b block))\n",
    );
    let d = run(&s, &["check", &f]);
    let asm = |name: &str| d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()["mass"].clone();
    let (inner, root) = (asm("inner"), asm("root"));
    assert!(inner["met"] == true && inner["unsettled"]["inner.mass-density"].as_str().is_some_and(|w| w.contains("not measured to")), "{}", pretty(&inner));
    assert_eq!(root["met"], true, "{}", pretty(&root));
}

#[test]
fn a_void_count_stops_at_the_calls_time_limit() {
    let s = sc("voids-deadline");
    let f = s.model(
        "sealed.ink",
        "(import \"std\")\n(body sealed (shape (min (subtract (move (box 100 100 100) 0 0 50) (move (box 94 94 94) 0 0 50) (extrude-z (circle-2d 5) 96 101))\n\
        \x20 (extrude-z (circle-2d 6) 98.5 98.8))))\n",
    );
    let passed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let d = s.ink(["components", &f]).env("INK_DEADLINE", passed.to_string()).ok();
    let t = &d["targets"][0];
    assert!(t["cavities"].is_null() && t["proven"]["cavities"]["ended"] == "Stopped", "{}", pretty(t));
    assert!(d["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("time limit passed")), "{}", pretty(&d));
}

#[test]
#[ignore = "slow: owed for a change to the void count, its budget or its warnings"]
fn a_void_count_its_budget_stops_says_so() {
    let s = sc("voids-budget");
    let f =
        s.model("flush.ink", "(import \"std\")\n(body flush (shape (subtract (move (box 100 100 100) 0 0 50) (move (box 94 94 94) 0 0 50) (warp (extrude-z (circle-2d 5) 97 101) x y (- (+ z (* 3 y)) (* 3 y))))))\n");
    let d = run(&s, &["components", &f]);
    let c = &d["targets"][0]["proven"]["cavities"];
    assert!(c["ended"] == "Limit" && c["undecided"][0].as_f64().is_some_and(|a| a >= c["finest"].as_f64().unwrap()), "{}", pretty(c));
    let w: Vec<&str> = d["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains("cavities")).collect();
    assert!(w.len() == 1 && w[0].contains("budget") && w[0].contains("a finer res will not help"), "{w:?}");
}

#[test]
fn undefined_cases_are_reported_by_check_and_by_eval_by_row() {
    let s = sc("undefined");
    let m = s.model("undefined.ink", "(import \"std\")\n(body b (shape (max (box 12 12 12) (+ (box 10 10 10) (tag ratio (/ y (max x 0)))))))\n");
    let w = warnings(&run(&s, &["check", &m]), "division by zero");
    assert!(w.len() == 1 && w[0].contains("'ratio'"), "{w:?}");
    let pts = "[[0,1,0],[1,1,0]]";
    let t = &run(&s, &["eval", &m, "--points", pts, "--keys", "value"])["targets"][0]["results"];
    let und = t["undefined"].as_array().cloned().unwrap_or_default();
    assert!(
        strs(&t["columns"]) == ["value"]
            && t["rows"].as_array().unwrap().len() == 2
            && und.len() == 1
            && und[0][0] == 0
            && und[0][1][0].as_str().unwrap_or("").contains("division by zero"),
        "{}",
        pretty(t)
    );
}

#[test]
fn a_rotation_axis_zero_within_a_tolerance_band_is_refused_and_warned_of() {
    let s = sc("zero-axis");
    let m = s.model(
        "zero-axis.ink",
        "(import \"std\")\n(param a 1 (tol -2 2))\n(body ball (shape (sphere 1)))\n\
        (assembly root (instance b ball (at (rot a 0 0 60))))\n(require x (value 1 > 0))\n",
    );
    let w = warnings(&run(&s, &["check", &m]), "has zero length at a = 0 (squared length 0), within a in [-1, 3]");
    let e = refused(&s, &["require", &m]);
    assert!(w.len() == 1 && msg(&e).contains("(assembly root ...)"), "{w:?}\n{}", pretty(&e));
}

#[test]
fn check_lists_a_joint_and_a_limits_witness_gives_the_drive_and_limits() {
    let s = sc("joint");
    let m = s.model(
        "joint.ink",
        "(import \"std\")\n(param s 100)\n(body rail (shape (move (box 270 12 8) 135 0 4)) (frame top (at (move 0 0 8))))\n\
        (body car (shape (move (box 45 27 10) 0 0 5)) (frame base (at (rot-x 180))))\n\
        (assembly root (instance r rail) (instance c car (frame-of r top) base (slide x s) (limits 25 245)))\n",
    );
    let j = &run(&s, &["check", &m])["assemblies"][0]["instances"][1]["joint"];
    assert!(
        j["kind"] == "slide"
            && j["axis"] == "x"
            && j["drive"] == "s"
            && strs(&j["params"]) == ["s"]
            && j["reads_t"] == false
            && nums(&j["limits"]) == [25.0, 245.0]
            && j["claim"] == "limits:root/c",
        "{}",
        pretty(j)
    );
    let w = s.model("joint-t.ink", "(import \"std\")\n(body car (shape (box 2 4 6)))\n(assembly root (instance c car (at (move 0 0 0)) (turn z (* 40deg/s t)) (limits -10 30)))\n");
    let a = &run(&s, &["require", &w, "--t-span", "0:1"])["requirements"][0];
    let tm = &a["terms"];
    assert!(
        verdict(a) == "fails" && (f(&tm["drive"]) - 40.0 * f(&a["t"])).abs() < 1e-9 && f(&tm["drive"]) > 30.0 && f(&tm["lo"]) == -10.0 && f(&tm["hi"]) == 30.0,
        "{}",
        pretty(a)
    );
}

#[test]
fn check_resolves_parent_joints_through_exported_frames_per_instance() {
    let s = sc("parent-joint");
    s.model(
        "drive.ink",
        r#"(import "std")
        (body block (shape (box 6 3 2)) (frame shaft (at)))
        (assembly motor
          (instance stator block)
          (instance rotor block (at) (turn z (* 90deg/s t)) (limits -95 95))
          (frame output (frame-of rotor shaft)))"#,
    );
    let m = s.model(
        "head.ink",
        r#"(import "std")
        (import "drive.ink" as d)
        (t-span 0 1s)
        (assembly unit
          (instance pan d.motor)
          (instance yoke d.block (at (move 10 0 0) (frame-of pan output)))
          (instance fixed d.block (at (move 10 0 0) (frame-of pan/stator)))
          (instance slide d.block (frame-of yoke) (slide x (* 4mm/s t)))
          (instance load d.block (frame-of slide))
          (frame tip (frame-of load))
          (frame pickup (select (- t 0.5s) (at) (frame-of load))))
        (assembly root
          (instance left unit)
          (instance right unit (at (move 30 0 0)))
          (instance a d.block (frame-of left tip))
          (instance b d.block (frame-of right tip))
          (instance uncertain d.block (select (- t 0.5s) (frame-of a) (frame-of b)))
          (instance pickup d.block (frame-of left pickup))
          (instance outer d.block (at (frame-of a) (move 10 0 0)))
          (instance unused d.block (let ((other (frame-of b))) (frame-of a))))"#,
    );
    let check = |t| run(&s, &["check", &m, "--load", "--imports", "--t", t]);
    let rest = check("0");
    let moved = check("1");
    let instances = |d: &Value, name: &str| d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == name).unwrap()["instances"].clone();
    let unit = instances(&rest, "unit");
    assert_eq!(unit[1]["translation"], unit[2]["translation"]);
    assert_eq!(unit[1]["rotation"], unit[2]["rotation"]);
    assert_eq!(unit[1]["parent_joint"], "pan/rotor");
    assert!(unit[2].get("parent_joint").is_none());
    assert_eq!(unit[3]["parent_joint"], "pan/rotor");
    assert_eq!(unit[4]["parent_joint"], "slide");
    let at_one = instances(&moved, "unit");
    assert_eq!(f(&at_one[1]["translation"][1]), 10.);
    assert_eq!(at_one[2]["translation"], unit[2]["translation"]);
    assert_eq!(f(&at_one[4]["translation"][1]), 14.);
    for d in [&rest, &moved] {
        let root = instances(d, "root");
        assert_eq!(root[2]["parent_joint"], "left/slide");
        assert_eq!(root[3]["parent_joint"], "right/slide");
        for i in 4..=6 {
            assert_eq!(root[i].get("parent_joint"), Some(&Value::Null));
        }
        assert_eq!(root[7]["parent_joint"], "left/slide");
    }
    assert!(instances(&run(&s, &["check", &m, "--load"]), "unit")[1].get("parent_joint").is_none());
}

#[test]
fn an_imported_assemblys_params_are_listed_and_its_limits_are_the_driving_files_claims() {
    let s = sc("driven");
    s.model(
        "motor.ink",
        "(import \"std\")\n(body housing (shape (box 4 4 4)))\n(body rotor (shape (box 1 2 1)))\n\
        (assembly (motor (angle 0)) (instance h housing) (instance r rotor (at) (turn z angle) (speed-limits 0 6000rpm)))\n",
    );
    let w = s.model("driven.ink", "(import \"std\")\n(import \"motor.ink\" as m)\n(t-span 0 1s)\n(assembly root (instance a (m.motor (* 9000rpm t))))\n");
    let d = run(&s, &["check", &w, "--imports"]);
    let asm: BTreeMap<&str, &Value> = d["assemblies"].as_array().unwrap().iter().map(|a| (a["name"].as_str().unwrap(), a)).collect();
    assert!(
        asm["m.motor"]["params"] == serde_json::json!([{"name": "angle", "value": "0"}])
            && asm["root/a"]["of"] == "m.motor"
            && asm["root/a"]["params"] == serde_json::json!([{"name": "angle", "value": "(* 9000rpm t)"}])
            && nums(&asm["root/a"]["instances"][1]["joint"]["speed_limits"]) == [0.0, 36000.0],
        "{}",
        pretty(&d["assemblies"])
    );
    let d = run(&s, &["require", &w]);
    let a = d["requirements"].as_array().unwrap().iter().find(|a| a["name"] == "speed-limits:root/a/r").unwrap_or_else(|| panic!("{}", pretty(&d)));
    assert!(verdict(a) == "fails" && f(&a["terms"]["rate"]) == 54000.0 && a["from"].as_str().unwrap().ends_with("driven.ink:4"), "{}", pretty(a));
}

#[test]
fn a_body_modelled_outside_the_window_and_placed_in_it_is_analysed_without_warning() {
    let s = sc("ownframe");
    let m = s.model("ownframe.ink", "(import \"std\")\n(body outside (shape (move (sphere 2) 1000 0 0)))\n(assembly root (instance here outside (at (move -1000 0 0))))\n");
    let d = &run(&s, &["bounds", &m])["targets"][0];
    assert!((f(&d["min"][0]) + 2.0).abs() < 0.2 && (f(&d["max"][0]) - 2.0).abs() < 0.2, "was empty: {}", pretty(d));
    let d = &run(&s, &["mass", &m])["targets"][0];
    let ball = 32.0 * std::f64::consts::PI / 3.0;
    assert!((f(&d["volume"]["estimate"]) / ball - 1.0).abs() < 0.02 && d.get("unbounded").is_none(), "{}", pretty(d));
    let w = &run(&s, &["check", &m])["warnings"];
    assert!(w.as_array().is_some_and(Vec::is_empty), "{w}");
}

#[test]
fn instances_turned_by_t_are_analysed_once_in_the_bodys_frame() {
    let s = sc("turned");
    let inst: String = (0..3).map(|k| format!(" (instance b{k} block (at (rot-z (* {} (/ t 1s))) (move {} 0 0)))", 37 * k + 11, 10 * k)).collect();
    let m = s.model("turned.ink", &format!("(import \"std\")\n(body block (shape (box 2 4 6)) (attr material \"steel\"))\n(assembly root{inst})\n"));
    let c = run(&s, &["mass", &m, "--t", "0.3"]);
    let v: Vec<&Value> = c["targets"].as_array().unwrap().iter().map(|x| &x["volume"]).collect();
    assert!(v.iter().all(|x| (f(&x["estimate"]) / 48.0 - 1.0).abs() < 0.02 && *x == v[0]), "one volume, found in the body's frame, 48: {v:?}");
    for (k, x) in c["targets"].as_array().unwrap().iter().enumerate() {
        let p = nums(&x["center_of_mass"]);
        let d = ((p[0] - 10.0 * k as f64).powi(2) + p[1].powi(2) + p[2].powi(2)).sqrt();
        assert!(d < 1e-3, "centre of mass {k} where placed: {p:?}");
    }
    let b = run(&s, &["bounds", &m, "--t", "0.3"]);
    let b = b["targets"].as_array().unwrap();
    for k in 0..3 {
        let a = ((37 * k + 11) as f64 * 0.3).to_radians();
        let half = [a.cos().abs() + 2.0 * a.sin().abs(), a.sin().abs() + 2.0 * a.cos().abs(), 3.0];
        let c = [10.0 * k as f64, 0.0, 0.0];
        let (mn, mx) = (nums(&b[k]["min"]), nums(&b[k]["max"]));
        assert!((0..3).all(|i| mn[i] <= c[i] - half[i] && c[i] + half[i] <= mx[i]), "box {k} holds it: {mn:?} {mx:?}");
    }
    let d = run(&s, &["mesh", &m, "--t", "0.3", "--res", "0.5", "--out", &s.path("turned.stl")]);
    assert!(d["instances"] == 3 && d["distinct_meshes"] == 1, "one mesh: {} {}", d["instances"], d["distinct_meshes"]);
}

#[test]
fn an_axial_turn_preserves_mass_and_mesh_even_when_its_squared_axis_underflows() {
    let s = sc("tiny-axis");
    for angle in ["90", "(* 90 (/ t 1s))"] {
        let measure = |axis: &str, target: &str| {
            let m = s.model(
                "placed.ink",
                &format!("(import \"std\") (body b (shape (box 2 4 6))) (assembly root (instance b b (at (rot {axis} 0 0 {angle})))) (def world (shape-of root/b))"),
            );
            let at = ["--t", "1", "--target", target];
            let ms = run(&s, &[&["mass", &m][..], &at, &["--density", "7.85g/cm3"]].concat());
            let sh = run(&s, &[&["mesh", &m][..], &at, &["--res", "0.5", "--out", &s.path("placed.stl")]].concat());
            let (ms, sh) = (&ms["targets"][0], &sh["objects"][0]);
            (ms["mass"].clone(), ms["center_of_mass"].clone(), sh["mesh_volume"].clone(), sh["deviation"]["max"].clone())
        };
        for target in ["root/b", "world"] {
            assert_eq!(measure("1.6e-162", target), measure("1", target));
        }
    }
}

#[test]
fn number_claims_are_not_shapes() {
    let s = sc("scalar");
    let m = s.model("scalar.ink", "(require negative (value -1 < 0))\n(require zero (value 0 < 1))\n(require positive (value 1 < 2))\n");
    let r = short(&s, &[&m]);
    assert!(r.len() == 3 && r.values().all(|v| v == "holds"), "{r:?}");
}

#[test]
fn an_unbounded_shape_is_examined_in_the_window_and_what_needs_all_of_it_is_unknown() {
    let s = sc("half");
    let half = s.model(
        "half.ink",
        "(import \"std\")\n(body h (shape x))\n(require self (overlaps x x))\n(require lower (volume x > 1))\n\
        (require upper (volume x < 1e12))\n(require gone (empty x))\n(require cut (empty (max x (move (sphere 1) 2000 0 0))))\n",
    );
    assert_eq!(short(&s, &[&half, "--res", "10"]), map([("cut", "holds"), ("gone", "fails"), ("lower", "unknown"), ("self", "holds"), ("upper", "unknown")]));
    let b = run(&s, &["bounds", &half]);
    assert!(b["targets"][0].get("unbounded").is_some() && b["union"].is_null(), "{}", pretty(&b));
    let w = warnings(&run(&s, &["check", &half]), "'h' is not proven bounded");
    assert!(!w.is_empty(), "check warns about a body not proven bounded");
}

#[test]
fn a_shape_settled_far_out_only_beyond_inks_range_is_not_boxed_beyond_it() {
    let s = sc("bevel-far");
    let m = s.model(
        "bevel.ink",
        "(import \"std\")
(body g (shape (place (min (max (move (rotate-z (straight-bevel-gear 45 1.5 20 0 71.5651 25.578 35.5785) 4) 0 0 11.2487) (- -3.25128 z)) (sphere 5)) (at (rot-x -90)))))
(body pin (shape (move (cylinder-z 5 10) 100.9116 100.9116 -15.4469)))
(assembly w (instance g g (at (rot 0.577350269 0.577350269 0.577350269 120) (move 0 0 24.386200117))))
(assembly s (instance wheel w (at (rot -0.678598344 -0.281084638 -0.678598344 148.60028518) (move 0 0 -44.45))))
(assembly root (instance steer s (at (move 82.55 82.55 0))) (instance pin pin))
(require t (touches (max (shape-of root/pin) (move (box 6 6 6) 100.9116 100.9116 -15.4469)) (shape-of root/steer/wheel/g)))
",
    );
    assert_eq!(short(&s, &[&m]), map([("t", "fails")]));
}

#[test]
fn a_field_never_negative_is_empty_even_where_it_is_zero() {
    let s = sc("zero");
    let m = s.model("zero.ink", "(require none (empty 0))\n(require square (empty (square x)))\n(require some (empty (- 0 (square x))))\n");
    assert_eq!(short(&s, &[&m, "--res", "10"]), map([("none", "holds"), ("some", "fails"), ("square", "holds")]));
}

#[test]
fn seated_faces_hold_to_the_accuracy_at_cells_its_size_sets() {
    let s = sc("seat");
    let seat = s.model("seat.ink", "(import \"std\")\n(def f (max (box 2 2 2) (move (box 0.03 0.03 0.03) 1.015 0 0)))\n(require seated (empty f) (accuracy 0.01))\n");
    let a = run(&s, &["require", &seat])["requirements"][0].clone();
    let b = run(&s, &["require", &seat, "--res", "2e-4"])["requirements"][0].clone();
    assert!(a["accuracy"] == 0.01 && b["res_given"] == 2e-4 && verdict(&a) == "holds" && verdict(&b) == "holds", "{}\n{}", pretty(&a), pretty(&b));
    let flush = s.model("flush.ink", "(import \"std\")\n(def f (max (box 20 20 20) (move (box 10 10 10) 15 0 0)))\n(require seated (empty f))\n");
    let a = &run(&s, &["require", &flush])["requirements"][0];
    assert!(verdict(a) == "holds" && a["accuracy"] == 0.05 && f(&a["res"]) >= 0.025, "{}", pretty(a));
}

#[test]
fn a_placement_swaps_one_instance_of_an_assembly_and_keeps_its_motion() {
    let s = sc("swap");
    // A servo as a catalog part has it: a case, an output turned by its argument under a speed limit, frames read off both.
    s.model(
        "servo.ink",
        "(import \"std\")\n(body case (shape (box 40 20 30)) (attr density 1g/cm3) (frame mount (at (move 0 0 15))))\n\
         (body arm (shape (move (box 20 4 4) 10 0 2)) (attr density 1g/cm3))\n\
         (assembly (drive (angle 0))\n  (instance case case)\n  \
         (instance output arm (at (move 0 0 17) (frame-of case)) (turn z angle) (speed-limits -60deg/s 60deg/s))\n  \
         (frame mount (frame-of case mount))\n  (frame tap (frame-of output)))\n\
         (assembly still (instance case case) (instance output arm (at (move 0 0 17))))\n",
    );
    let car = |swaps: &str| {
        format!(
            "(import \"std\")\n(import \"servo.ink\" as sv)\n\
             (body cut (shape (box 40 20 20)) (attr density 1g/cm3) (frame mount (at (move 0 0 10))))\n\
             (body bare (shape (box 40 20 20)) (attr density 1g/cm3))\n(t-span 0 1s)\n\
             (assembly root\n  (instance s (sv.drive (* 90 (/ t 1s))) (at (move 100 0 0)) {swaps})\n  \
             (instance plain (sv.drive (* 30 (/ t 1s))) (at (move -100 0 0)))\n  (instance fixed sv.still (at (move 0 80 0)) (swap output cut)))\n"
        )
    };
    let f = s.model("car.ink", &car("(swap case cut)"));
    // The swapped servo is its case cut, its output where and as it was: the frame read off its case is the cut one's.
    let d = run(&s, &["check", &f]);
    let asm = |n: &str| d["assemblies"].as_array().unwrap().iter().find(|a| a["name"] == n).unwrap_or_else(|| panic!("no {n}: {}", pretty(&d))).clone();
    let child = |a: &Value, i: &str| a["instances"].as_array().unwrap().iter().find(|x| x["name"] == i).unwrap()["child"].clone();
    let (swapped, plain) = (asm("root/s"), asm("root/plain"));
    assert!(child(&swapped, "case") == "cut" && child(&plain, "case") != "cut" && child(&asm("root/fixed"), "output") == "cut", "{}", pretty(&d));
    let mount = |a: &Value| a["frames"].as_array().unwrap().iter().find(|x| x["name"] == "mount").unwrap()["frame"]["origin"][2].clone();
    assert!(mount(&swapped) == 10.0 && mount(&plain) == 15.0, "{}", pretty(&swapped));
    // Its output still turns under its speed limit: 90 deg/s past 60 fails there, 30 holds on the servo left whole.
    let st = statuses(&run(&s, &["require", &f]));
    assert!(st["speed-limits:root/s/output"] == "fails" && st["speed-limits:root/plain/output"] == "holds", "{st:?}");
    // What it swaps is one of its instances, for a child that has the frames it reads; an assembly's, not a body's.
    let e = refused(&s, &["check", &s.model("typo.ink", &car("(swap cas cut)"))]);
    assert!(msg(&e).contains("has no instance 'cas'"), "{}", pretty(&e));
    let e = refused(&s, &["check", &s.model("bare.ink", &car("(swap case bare)"))]);
    assert!(msg(&e).contains("'bare' has no frame 'mount'"), "{}", pretty(&e));
    let e = refused(&s, &["check", &s.model("twice.ink", &car("(swap case cut) (swap case bare)"))]);
    assert!(msg(&e).contains("'case' is swapped twice"), "{}", pretty(&e));
    let body = car("(swap case cut)").replace("(instance fixed sv.still (at (move 0 80 0)) (swap output cut))", "(instance fixed cut (at) (swap case bare))");
    let e = refused(&s, &["check", &s.model("body.ink", &body)]);
    assert!(msg(&e).contains("'cut' is a body: a swap replaces an instance of an assembly"), "{}", pretty(&e));
}
