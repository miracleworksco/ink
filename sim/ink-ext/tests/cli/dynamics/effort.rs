use super::*;

fn pendulum(f: &str) -> (impl Fn(f64) -> f64, impl Fn(f64) -> f64, f64) {
    let bar = ink(["mass", f, "--target", "root/p/bar", "--keys", "mass,center_of_mass,inertia"])["targets"][0].clone();
    let m = n(&bar["mass"]) / 1000.0;
    let (cx, cz) = (n(&bar["center_of_mass"][0]), n(&bar["center_of_mass"][2]));
    let d2 = cx * cx + cz * cz;
    let io = n(&bar["inertia"][1][1]) + 1000.0 * m * d2;
    let theta = |t: f64| 60f64.to_radians() * (PI * t).sin();
    let tau = move |t: f64| io * 1e-6 * -(PI * PI) * theta(t) + m * 9.81 * d2.sqrt() * theta(t).sin();
    (theta, tau, io)
}

#[test]
fn an_actuators_effort_at_a_moment_is_its_bodys_inertia_and_weight_about_the_joint() {
    let w = Scratch::new("dyn-effort-moment");
    let f = w.model("effort.ink", EFFORT);
    let (theta, tau, io) = pendulum(&f);
    let d = w.ink(["effort", &f, "--t", "0.25"]).ok();
    let a = &d["actuators"][0];
    let e = n(&a["effort"]);
    assert!(
        a["path"] == "root/p/bar"
            && close(e, tau(0.25), 1e-3)
            && n(&d["t"]) == 0.25
            && s(&d["method"]).contains("at moment t")
            && d["target"] == "root"
            && same(&d["gravity"], &serde_json::json!([0, 0, -9.81])),
        "want {}:\n{}",
        tau(0.25),
        pretty(&d)
    );
    assert!(
        close(n(&a["rate"]), 60.0 * PI * (PI / 4.0).cos(), 1e-9)
            && n(&a["lo"]) == -150.0
            && n(&a["hi"]) == 150.0
            && (n(&a["margin"]) - (e + 150.0).min(150.0 - e)).abs() < 1e-6
            && close(n(&a["reflected_inertia"]), io, 1e-6)
            && a.get("units").is_none(),
        "{}",
        pretty(a)
    );
    let p = by(&d["coordinates"], "name", "p.angle");
    let names: Vec<&str> = d["coordinates"].as_array().unwrap().iter().map(|c| s(&c["name"])).collect();
    assert!(
        close(n(&p["value"]), theta(0.25).to_degrees(), 1e-9)
            && close(n(&p["rate"]), n(&a["rate"]), 1e-9)
            && close(n(&p["acceleration"]), -(PI * PI * theta(0.25)).to_degrees(), 1e-9)
            && close(n(&p["effort"]), e * PI / 180.0, 1e-9)
            && names.len() == 2
            && names.contains(&"p.angle")
            && names.contains(&"gate.angle"),
        "{}",
        pretty(&d["coordinates"])
    );
}

#[test]
fn effort_names_the_motion_no_actuator_supplies_and_says_what_it_rests_on() {
    let w = Scratch::new("dyn-effort-unpowered");
    let f = w.model("effort.ink", EFFORT);
    let d = w.ink(["effort", &f, "--t", "0.25"]).ok();
    let up = &d["unpowered"];
    assert!(
        up.as_array().is_some_and(|u| u.len() == 1)
            && up[0]["coordinate"] == "gate.angle"
            && n(&up[0]["effort"]) != 0.0
            && n(&up[0]["effort"]) == n(&by(&d["coordinates"], "name", "gate.angle")["effort"])
            && d.get("unpowered_note").is_none(),
        "{}",
        pretty(&d)
    );
    let spring = 7.85e-3 * 25.0 * (30.0 + 5.0 * (PI * 0.25).sin());
    assert!(
        strs(&d["driven_by_nothing"]) == ["root/planet"]
            && d["deforming"].as_array().is_some_and(|x| x.len() == 1)
            && d["deforming"][0]["target"] == "root/s"
            && close(n(&d["deforming"][0]["mass"]), spring, 0.02),
        "want spring {spring}: {} {}",
        d["driven_by_nothing"],
        d["deforming"]
    );
    let ms = &d["masses"];
    assert!(
        d["accuracy"].is_null()
            && ["basis", "left_out", "units", "reactions_note"].iter().all(|k| d.get(k).is_none())
            && n(&ms["bodies"]) == 3.0
            && n(&ms["published"]) == 0.0
            && strs(&ms["spin_inertia"]) == ["root/gate/leaf"]
            && ms["res"].as_array().is_some_and(|r| r.len() == 2)
            && same(&ms["unsettled"], &serde_json::json!([])),
        "{}",
        pretty(&d)
    );
}

#[test]
fn a_band_whose_carried_says_its_material_moves_is_carried_not_deforming() {
    let w = Scratch::new("dyn-effort-carried");
    let belt = w.model(
        "effort-belt.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(def r 10)\n",
            "(def P (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) r (vec 0 -1 0) pi) (path-line (vec 0 r 0) (vec -100 r 0))\n",
            "  (path-arc (vec -100 0 0) (vec 0 0 1) r (vec 0 1 0) pi) (path-line (vec -100 (neg r) 0) (vec 0 (neg r) 0))) (vec 0 0 1)))\n",
            "(body (band (a 0)) (shape (path-sweep (max (- (abs x) 0.5) (- (abs y) 3)) P)) (attr density 1g/cm3)\n",
            "  (attr carried (carried (max (- (abs y) 0.5) (- (abs z) 3)) P (path-length P) (* r (/ (* pi a) 180)))))\n",
            "(body hub (shape (cylinder-z 10 5)) (attr density 1g/cm3))\n",
            "(assembly (loop (a 0)) (instance b (band a)) (instance p hub (at) (turn z a)))\n(assembly root (instance l (loop (* 360 (/ t 1s) (/ t 1s)))))\n"
        ),
    );
    let c = w.ink(["effort", &belt, "--t", "0.5"]).ok();
    let band = 1e-3 * 6.0 * (2.0 * PI * 10.0 + 200.0);
    assert!(
        c["carried"].as_array().is_some_and(|x| x.len() == 1)
            && c["carried"][0]["target"] == "root/l/b"
            && close(n(&c["carried"][0]["mass"]), band, 0.02)
            && same(&c["deforming"], &serde_json::json!([])),
        "want band {band}: {}",
        pretty(&c)
    );
}

#[test]
fn effort_over_the_span_gives_each_actuators_peak_rms_and_least_margin() {
    let w = Scratch::new("dyn-effort-span");
    let f = w.model("effort.ink", EFFORT);
    let (_, tau, _) = pendulum(&f);
    let d = w.ink(["effort", &f]).ok();
    let (a, mo) = (&d["actuators"][0], &d["motion"]);
    let ts: Vec<f64> = (0..20000).map(|k| k as f64 / 20000.0 * 2.0).collect();
    let rms = (ts.iter().map(|&t| tau(t).powi(2)).sum::<f64>() / ts.len() as f64).sqrt();
    let peak = ts.iter().map(|&t| tau(t).abs()).fold(0.0, f64::max);
    let steps = n(&mo["steps"]);
    assert!(s(&d["method"]).contains("each step"), "{}", pretty(&d["method"]));
    assert!(
        same(&mo["span"], &serde_json::json!([0, 2]))
            && 16.0 < steps
            && steps < 4096.0
            && s(&mo["basis"]).contains("1%")
            && same(&mo["unchecked"], &serde_json::json!([]))
            && same(&mo["loose"], &serde_json::json!([])),
        "{}",
        pretty(mo)
    );
    let pk = &a["peak"];
    assert!(
        close(n(&pk["effort"]).abs(), peak, 0.01)
            && (n(&pk["t"]) % 1.0 - 0.5).abs() < 0.05
            && pk.get("rate").is_some()
            && pk.get("reflected_inertia").is_some()
            && close(n(&a["rms"]), rms, 0.01)
            && close(n(&a["margin"]["margin"]), 150.0 - n(&pk["effort"]).abs(), 0.01)
            && n(&a["margin"]["hi"]) == 150.0,
        "want peak {peak}, rms {rms}: {}",
        pretty(a)
    );
    let c = &by(&d["coordinates"], "name", "p.angle")["peak"];
    assert!(
        close(n(&c["effort"]).abs(), peak * PI / 180.0, 0.01) && (n(&c["value"]).abs() - 60.0).abs() < 1.0 && ["rate", "acceleration", "t"].iter().all(|k| c.get(k).is_some()),
        "{}",
        pretty(c)
    );
    assert!(
        d["unpowered"].as_array().is_some_and(|u| u.len() == 1) && d["unpowered"][0]["coordinate"] == "gate.angle" && d["unpowered"][0]["peak"].get("effort").is_some(),
        "{}",
        pretty(&d["unpowered"])
    );
}

#[test]
fn an_actuators_effort_limits_claim_fails_where_the_effort_passes_a_limit() {
    let w = Scratch::new("dyn-effort-claim");
    let f = w.model("effort.ink", EFFORT);
    let d = w.ink(["require", &f]).ok();
    let a = &d["requirements"][0];
    let terms: Vec<&String> = a["terms"].as_object().map_or(vec![], |t| t.keys().collect());
    assert!(
        a["name"] == "effort-limits:root/p/bar"
            && verdict(a) == "fails estimate"
            && (n(&a["t"]) % 1.0 - 0.5).abs() < 0.1
            && terms.len() == 4
            && ["effort", "rate", "lo", "hi"].iter().all(|k| terms.iter().any(|t| t == k))
            && n(&a["terms"]["effort"]).abs() > 150.0
            && strs(&a["solved_inputs"]) == ["effort:root/p/bar"]
            && s(&a["motion"]["basis"]).contains("1%")
            && s(&a["from"]).ends_with("effort.ink:11"),
        "{}",
        pretty(a)
    );
}

#[test]
fn an_actuators_effort_says_which_moving_body_it_leaves_out() {
    let w = Scratch::new("dyn-effort-leaves-out");
    let lift = w.model(
        "lift.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(body rotor (shape (cylinder-z 3 10)) (attr density 7.8g/cm3))\n",
            "(body (blk (h 0)) (shape (move (box 50 50 50) 100 0 (+ 25 h))) (attr density 7.85g/cm3))\n",
            "(assembly (lift (z 0)) (instance r rotor (at) (turn z (* 45 z)) (effort-limits -1N*mm 1N*mm)) (instance b (blk z)))\n",
            "(assembly root (instance l (lift (* 50 (/ t 1s) (/ t 1s)))))\n"
        ),
    );
    let a = w.ink(["effort", &lift, "--t", "0.5"]).ok()["actuators"][0].clone();
    let out: Vec<&str> = strs(&a["leaves_out"]).into_iter().map(|x| x.split(" (").next().unwrap()).collect();
    assert!(out == ["root/l/b"], "{}", pretty(&a));
}

#[test]
fn without_gravity_effort_claims_are_not_made_and_effort_gives_the_motion_alone() {
    let w = Scratch::new("dyn-effort-gravity");
    let still = w.model("still.ink", &EFFORT.replace("(gravity 0 0 -9.81m/s2)\n", ""));
    let d = w.ink(["check", &still, "--load"]).ok();
    assert!(
        strs(&d["not_checked"]) == ["effort-limits:root/p/bar"]
            && s(&d["not_checked_note"]).contains("(gravity")
            && !d["requirements"].as_array().unwrap().iter().any(|x| s(&x["name"]).starts_with("effort")),
        "check --load: {}",
        pretty(&d)
    );
    let d = w.ink(["effort", &still]).ok();
    let a = &d["actuators"][0];
    assert!(d["gravity"].is_null() && s(&a["lacks"]).contains("(gravity gx gy gz)") && a["peak"]["effort"].is_null() && a["rms"].is_null(), "{}", pretty(&d));
    assert!((num(&a["peak"]["rate"]).abs() - 60.0 * std::f64::consts::PI).abs() < 1e-6, "{}", pretty(a));
    assert!(d["reactions"].as_array().unwrap().iter().all(|r| r["lacks"].is_string() && r["peak_force"].is_null()), "{}", pretty(&d));
    assert!(d["coordinates"].as_array().unwrap().iter().all(|c| c["lacks"].is_string() && c["peak"].is_null()) && d["unpowered"].is_null(), "{}", pretty(&d));
    let twice = w.model("twice.ink", &EFFORT.replace("(t-span", "(gravity 0 0 -9.8m/s2)\n(t-span"));
    let e = w.ink(["check", &twice]).err()["error"].clone();
    assert!(s(&e["message"]).contains("twice"), "gravity twice: {}", pretty(&e));
}

#[test]
fn an_unpowered_peak_over_the_span_carries_the_bound_of_what_it_reads_round() {
    let w = Scratch::new("dyn-effort-unpowered-bound");
    let f = root("examples/servo-arm-effort.ink");
    let gate = |d: &Value| by(&d["unpowered"], "coordinate", "gate.angle").clone();
    let span = gate(&w.ink(["effort", &f]).ok());
    let (peak, b) = (n(&span["peak"]["effort"]).abs(), span.get("bound").map_or(0.0, n));
    for t in ["0", "0.5", "1", "3"] {
        let at = n(&gate(&w.ink(["effort", &f, "--t", t]).ok())["effort"]).abs();
        assert!(at <= peak + b, "at t = {t} the gate needs {at}, past the span's peak {peak} and bound {b}: {}", pretty(&span));
    }
}

#[test]
fn check_reports_a_massless_definition_once_for_both_motors() {
    let w = Scratch::new("dyn-shared-mass");
    let file = w.model(
        "pair.ink",
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body paddle (shape (box 20 300 10)))
        (assembly (motor (angle 0)) (instance shaft paddle (at) (turn z angle) (effort-limits -150N*mm 150N*mm)))
        (assembly root (instance left (motor (* 30deg/s t))) (instance right (motor (* 60deg/s t))))"#,
    );
    let d = w.ink(["check", &file]).ok();
    let warnings = strs(&d["warnings"]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let warning = warnings[0];
    assert_eq!(warning.matches("paddle").count(), 1, "{warning}");
    assert!(warning.contains("root/left/shaft") && warning.contains("root/right/shaft") && warning.contains("material or density"), "{warning}");
    let d = w.ink(["require", &file]).ok();
    let claims = d["requirements"].as_array().unwrap();
    assert_eq!(claims.len(), 2);
    assert!(claims.iter().all(|c| verdict(c) == "unknown" && s(&c["unavailable"]).contains("no mass")), "{}", pretty(&d));
}

#[test]
fn a_moving_body_without_mass_takes_its_own_effort_and_leaves_its_claim_unknown() {
    let w = Scratch::new("dyn-effort-bare");
    let bare =
        w.model("bare.ink", &EFFORT.replace("(body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))", "(body bar (shape (move (box 20 300 10) 0 150 0)))"));
    let d = w.ink(["effort", &bare]).ok();
    let a = &d["actuators"][0];
    assert!(strs(&d["without_mass"]) == ["root/p/bar"] && s(&a["lacks"]).contains("no mass: bar (root/p/bar)") && a["peak"]["effort"].is_null(), "{}", pretty(&d));
    assert!((num(&a["peak"]["rate"]).abs() - 60.0 * std::f64::consts::PI).abs() < 1e-6, "{}", pretty(a));
    let (d, whole) = (w.ink(["effort", &bare, "--t", "0.3"]).ok(), w.ink(["effort", &w.model("whole.ink", EFFORT), "--t", "0.3"]).ok());
    assert!(!d["unpowered"][0]["effort"].is_null() && same(&d["unpowered"], &whole["unpowered"]), "{}", pretty(&d));
    assert!(d["actuators"][0]["effort"].is_null() && !whole["actuators"][0]["effort"].is_null() && same(&d["actuators"][0]["rate"], &whole["actuators"][0]["rate"]));
    let a = w.ink(["require", &bare]).ok()["requirements"][0].clone();
    assert!(verdict(&a) == "unknown" && s(&a["unavailable"]).contains("no mass") && a["motion"]["steps"] == 0, "{}", pretty(&a));
}

#[test]
fn an_actuator_whose_drive_reads_no_coordinate_is_refused_saying_how_to_write_one() {
    let w = Scratch::new("dyn-effort-no-coordinate");
    let f = w.model(
        "no-coordinate.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(body bar (shape (box 10 10 10)) (attr density 1g/cm3))\n",
            "(assembly root (instance j bar (at) (turn z (* 90deg/s t)) (effort-limits -1N*mm 1N*mm)))\n"
        ),
    );
    let e = w.ink(["effort", &f]).err()["error"].clone();
    assert!(s(&e["message"]).contains("reads no coordinate") && s(&e["hint"]).contains("(assembly (arm (angle 0))"), "{}", pretty(&e));
}

#[test]
fn a_root_an_import_defines_moves_its_actuators_under_the_callers_gravity() {
    let w = Scratch::new("dyn-effort-imported-root");
    w.model(
        "slide.ink",
        "(import \"std\")\n(body weight (shape (box 100 100 100)) (attr density 1g/cm3))\n\
         (assembly (lift (height 0)) (instance weight weight (at) (slide z height) (effort-limits -2N 2N)))\n",
    );
    w.model("mount.ink", "(import \"slide.ink\" as s)\n(assembly (mount (pos 0)) (instance lift (s.lift pos)))\n(assembly root (instance mount (mount 0)))\n");
    w.model("again.ink", "(import \"mount.ink\")\n");
    let world = "(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n";
    for (tag, imports, target) in [
        ("own", "(import \"mount.ink\" as m)\n(assembly root (instance mount (m.mount 0)))\n", "root"),
        ("inherited", "(import \"mount.ink\")\n", "root"),
        ("inherited-twice", "(import \"again.ink\")\n", "root"),
        ("namespaced", "(import \"mount.ink\" as m)\n", "m.root"),
    ] {
        let f = w.model(&format!("{tag}.ink"), &format!("{imports}{world}"));
        let d = w.ink(["effort", &f, "--target", target]).ok();
        let lift = by(&d["actuators"], "path", &format!("{target}/mount/lift/weight"));
        let coordinate = by(&d["coordinates"], "name", "mount.pos");
        assert!(close(n(&lift["peak"]["effort"]), 9.81, 1e-9) && close(n(&lift["margin"]["margin"]), -7.81, 1e-9), "{tag}: {}", pretty(&d));
        assert!(close(n(&coordinate["peak"]["effort"]), 9.81, 1e-9), "{tag}: {}", pretty(&d));
    }
}
