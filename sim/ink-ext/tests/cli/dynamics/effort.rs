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
fn a_load_can_need_an_impulse_even_when_its_formula_folds_to_steady_drag() {
    let w = Scratch::new("effort-impulse");
    let src = r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 6s)
        (def q (clamp (/ (- t 2s) 1s) 0 2))
        (def cable (* 100mm q))
        (body cart (shape (box 50 50 50)) (attr mass 1kg))
        (assembly (axis (d 0mm))
          (instance cart cart (at) (slide x d) (effort-limits -2N 2N))
          (load leads cart (force (+ 1N (* -100g (diff (diff cable t) t))) 0N 0N)))
        (assembly root (instance j (axis (* t 10mm/s))))"#;
    let file = w.model("cable.ink", src);
    let d = w.ink(["effort", &file, "--series", "11"]).any();
    let a = &d["actuators"][0];
    assert_eq!(d["loaded_motion"]["status"], "unknown", "{d}");
    assert!(a["refused"].to_string().contains("jump") && a["margin"].is_null() && a["rms"].is_null(), "{a}");
    assert!(d["extremes"][0]["effort"]["proven"].is_null() && d["extremes"][0]["rate"]["proven"].is_array(), "{d}");
    assert!(by(&d["reactions"], "path", "root/j/cart")["refused"].to_string().contains("jump"), "{d}");
    let at = w.ink(["effort", &file, "--t", "2"]).any();
    assert!(at["actuators"][0]["effort"].is_null(), "{at}");
    let steady = w.ink(["effort", &file, "--t-span", "2.5:3"]).ok();
    assert_eq!(steady["loaded_motion"]["status"], "verified", "{steady}");

    let claim_file = w.model("reserve.ink", &format!("{src}\n(require reserve (value (effort-rms root/j/cart) < 2N))"));
    let rms = w.ink(["require", &claim_file, "--name", "reserve", "--t", "2.5"]).any();
    assert_eq!(claim(&rms, "reserve")["status"], "unknown", "{rms}");

    // Pass the cable as a moving argument. The local state polynomial
    // substituted during simulation has no trace of the speed jump.
    let placed = src
        .replace("(axis (d 0mm))", "(axis (d 0mm) (lead 0mm))")
        .replace("(axis (* t 10mm/s))", "(axis (* t 10mm/s) cable)")
        .replace("(diff cable t)", "(diff lead t)")
        .replace("-2N 2N)", "-2N 2N) (stiffness 1N/mm)");
    let spring = w.model("spring.ink", &format!("{placed}\n(springs)"));
    let after = w.ink(["effort", &spring, "--t-span", "2.5:3"]).any();
    assert!(after["actuators"][0]["margin"].is_null() && after["simulated"]["stopped"]["why"].to_string().contains("jump"), "{after}");
    let run = |t| w.ink(["require", &spring, "--name", "effort-limits:root/j/cart", "--t", t]).any();
    assert_eq!(run("0.5")["requirements"][0]["status"], "holds");
    assert_eq!(run("2.5")["requirements"][0]["status"], "unknown");

    // At a remote time origin adjacent t values are 1/128 s apart.
    // The finite acceleration between them must not hide a 100 mm/s step.
    let shifted = src
        .replace("0 6s", "35184372088832s 35184372088838s")
        .replace("(clamp (/ (- t 2s) 1s) 0 2)", "(/ (- t 35184372088835s) 1s)")
        .replace("(* 100mm q)", "(+ (* 100mm (max 0 q)) (* 8192mm q q))")
        .replace("(* t 10mm/s)", "(* (- t 35184372088832s) 10mm/s)");
    let file = w.model("shifted.ink", &shifted);
    let d = w.ink(["effort", &file]).any();
    assert!(d["actuators"][0]["refused"].to_string().contains("jump"), "{d}");

    // min(0, abs(x)) is identically zero. Differentiating its square
    // across both branches at once can invent a huge acceleration.
    let masked = src
        .replace("(clamp (/ (- t 2s) 1s) 0 2)", "(/ (- t 3s) 1s)")
        .replace("(def cable (* 100mm q))", "(def r (min 0 (abs q))) (def cable (+ (* 100mm (max 0 q)) (* 1e18mm r r)))");
    let file = w.model("masked.ink", &masked);
    let d = w.ink(["effort", &file]).any();
    assert!(d["actuators"][0]["refused"].to_string().contains("jump"), "{d}");

    let other = src.replace("(load leads", "(instance other cart (at (move 100 0 0)) (slide x d) (effort-limits -2N 2N)) (load leads");
    let file = w.model("shared.ink", &format!("{other}\n(load side root/j/other (force 4N 0N 0N))"));
    let shared = w.ink(["effort", &file]).any();
    assert_eq!(shared["loaded_motion"]["status"], "failed", "{shared}");
    assert!(shared["coordinates"][0]["refused"].to_string().contains("jump"), "{shared}");
    assert!(close(n(&by(&shared["actuators"], "path", "root/j/other")["rms"]), 4.0, 1e-6), "{shared}");

    let file = w.model("smooth.ink", &src.replace("100mm q", "50mm (- 1 (cos (* 3.141592653589793 q)))"));
    let d = w.ink(["effort", &file, "--series", "11"]).ok();
    let peak = 1.0 + 0.1 * 0.05 * PI * PI;
    assert!(close(n(&d["actuators"][0]["peak"]["effort"]).abs(), peak, 1e-5), "{d}");
    assert!(d["extremes"][0]["effort"]["proven"].is_null() && d["loaded_motion"]["status"] == "unknown", "{d}");
}

#[test]
fn damping_reads_the_integrated_speed_until_an_external_load_jumps() {
    let w = Scratch::new("damped-load");
    let file = w.model(
        "block.ink",
        r#"(import "std")
        (t-span 0 1s)
        (gravity 0 0 -9.81m/s2)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (def u (simulate 1))
        (def cable (* 100mm (max 0 (- (/ t 1s) 0.5))))
        (assembly (axis (s 0)) (instance c block (at) (slide x s)))
        (assembly root (instance a (axis u)))
        (load spring root/a/c (force (+ (* 1N (- (* -0.1 u) (* 0.01 (diff u t)))) (* 100g (diff (diff cable t) t))) 0 0))
        (require motion (value u < 3))"#,
    );
    for (t, status) in [("0.25", "holds"), ("0.75", "unknown")] {
        let r = w.ink(["require", &file, "--name", "motion", "--t", t]).any();
        let q = claim(&r, "motion");
        assert_eq!(q["status"], status, "{q}");
        if status == "unknown" {
            assert!(q["unavailable"].to_string().contains("jump"), "{q}");
        }
    }
}

#[test]
fn rms_includes_a_lead_accelerated_from_rest_without_certifying_the_join() {
    let w = Scratch::new("effort-rest");
    let src = r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 6s)
        (def q (clamp (/ (- t 2s) 1s) 0 2))
        (def d (* 50mm (- 1 (cos (* 3.141592653589793 q)))))
        (def pull (* -100g (diff (diff d t) t)))
        (body cart (shape (box 50 50 50)) (attr mass 1kg))
        (assembly (axis (a 0mm)) (instance cart cart (at) (slide x a) (effort-limits -1N 1N)))
        (assembly root (instance j (axis d)))
        (load leads root/j/cart (force pull 0N 0N))
        (require reserve (value (effort-rms root/j/cart) < 0.25N))
        (require near (value (effort-rms root/j/cart) < 0.221607N))
        (require overload (value (effort-rms root/j/cart) < 0.15N))
        (require separate (value (+ (effort-rms root/j/cart) pull) < 1N))"#;
    let file = w.model("duty.ink", src);
    let d = w.ink(["require", &file]).any();
    let q = claim(&d, "reserve");
    // The square of the cosine averages 1/2 for two of the six seconds.
    let rms = 1.1 * 0.05 * PI * PI / 6f64.sqrt();
    assert_eq!(q["status"], "holds", "{d}");
    assert!(q["proven"] == false && q["notes"].to_string().contains("appears to join without a speed jump within time resolution"), "{q}");
    let report = w.ink(["effort", &file]).ok();
    let a = &report["actuators"][0];
    assert!(rms <= n(&q["value"]) && n(&q["value"]) < 0.25, "{q}");
    assert!(close(n(&a["rms"]) + n(&a["rms_band"]), n(&q["value"]), 1e-9), "{a}");
    assert_eq!(claim(&d, "near")["status"], "unknown", "{d}");
    assert_eq!(claim(&d, "overload")["status"], "fails", "{d}");
    assert_eq!(claim(&d, "separate")["status"], "unknown", "{d}");

    let file = w.model("jump.ink", &src.replace("(diff d t)", "(diff (* 100mm q) t)"));
    for args in [vec![], vec!["--t", "2.5"], vec!["--t-span", "0:1"]] {
        let d = w.ink([vec!["require", &file, "--name", "reserve"], args].concat()).any();
        assert_eq!(claim(&d, "reserve")["status"], "unknown", "{d}");
    }
}

#[test]
fn effort_names_its_estimated_inputs_and_keeps_overloads() {
    let w = Scratch::new("estimated-effort");
    let slide = r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
        (body cart (shape (box 50 50 50)) (attr density 8g/cm3))
        (assembly (axis (d 0)) (instance cart cart (at) (slide x d) (effort-limits -20N 20N)))
        (assembly root (instance j (axis (* t 10mm/s))))
        (load drag root/j/cart (force -10N 0 0))"#;
    for (input, replacement, status) in [
        ("", "", "verified"),
        ("8g/cm3", "8g/cm3", "unknown"),
        ("-10m/s2", "-10m/s2", "unknown"),
        ("(box 50 50 50)", "(box 50 50 50)", "unknown"),
        ("-10N", "-10N", "unknown"),
        ("-10N", "-30N", "failed"),
        ("10mm/s", "10mm/s", "unknown"),
    ] {
        let src = if input.is_empty() { slide.to_string() } else { slide.replace(input, &format!("(tag \"estimated: test input\" {replacement})")) };
        let file = w.model("slide.ink", &src);
        let d = w.ink(["effort", &file, "--series", "11"]).any();
        let limits = &d["extremes"][0];
        let motion = &d["loaded_motion"];
        assert_eq!(motion["status"], status, "{motion}");
        assert_eq!(motion["reasons"].to_string().contains("test input"), status != "verified", "{motion}");
        for quantity in ["effort", "power_w"] {
            assert_eq!(limits[quantity]["proven"].is_null(), status != "verified", "{limits}");
            assert!(limits[quantity]["estimated"].is_array(), "{limits}");
        }
        assert_eq!(limits["rate"]["proven"].is_null(), matches!(input, "10mm/s" | "-10m/s2"), "{limits}");
    }
}

#[test]
fn a_products_unverified_mass_cannot_supply_a_motor_margin() {
    let w = Scratch::new("effort-product-mass");
    w.model("weight.json", r#"{"mpn":"TEST","mass-g":1000,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    let slide = r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
        (param height 50) (def spec (read-json "weight.json"))
        (body cart (shape (box 50 50 height)) (attr mass (* 1g (get spec "mass-g"))))
        (assembly (axis (d 0)) (instance cart cart (at) (slide z d) (effort-limits -20N 20N)))
        (body other (shape (box 50 50 50)) (attr density 8g/cm3))
        (assembly (side (dx 0)) (instance c other (at) (slide x dx) (effort-limits -20N 20N)))
        (assembly root (instance j (axis (* t 10mm/s))) (instance s (side (* t 5mm/s)) (at (move 200 0 0))))
        (load push root/s/c (force 10N 0 0))"#;
    let file = w.model("slide.ink", slide);
    let base = w.ink(["effort", &file]).ok();
    assert_eq!(base["loaded_motion"]["status"], "verified", "{base}");
    let changed = w.ink(["effort", &file, "--param", "height=150"]).any();
    let a = &changed["actuators"][0];
    assert!(a["refused"]["why"].as_str().is_some_and(|s| s.contains("root/j/cart") && s.contains("mass-params")), "{a}");
    assert!(a["margin"].is_null() && a["rms"].is_null() && a["peak_incomplete"]["effort"].is_number(), "{a}");
    assert_eq!(changed["loaded_motion"]["status"], "unknown", "{changed}");

    let file = w.model("split.ink", &slide.replace("(box 50 50 height)", r#"(tag "estimated: size" (box 50 50 height))"#));
    let split = w.ink(["effort", &file, "--series", "11"]).any();
    assert_eq!(split["loaded_motion"]["status"], "unknown", "{split}");
    assert!(split["extremes"][0]["effort"]["proven"].is_null() && split["extremes"][1]["effort"]["proven"].is_array(), "{split}");

    let file = w.model("hold.ink", &slide.replace("(slide x dx) (effort-limits -20N", "(slide x dx) (effort-limits 20N"));
    let held = w.ink(["effort", &file, "--param", "height=150"]).any();
    assert_eq!(held["loaded_motion"]["status"], "failed", "{held}");
    assert!(held["loaded_motion"]["reasons"].to_string().contains("root/s/c exceeds"), "{held}");
}

#[test]
fn spring_effort_never_inherits_rigid_bounds_or_supplies_missing_weight() {
    let w = Scratch::new("spring-effort-evidence");
    w.model("weight.json", r#"{"mpn":"CART","mass-g":1500,"source-fields":{"mass-g":{"source":"drawing"}}}"#);
    let src = r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
        (param h 30) (def spec (read-json "weight.json"))
        (body cart (shape (box 100 30 h)) (attr mass (* 1g (get spec "mass-g"))))
        (assembly (axis (s 0)) (instance c cart (at) (slide x s) (effort-limits -1N 1N) (stiffness 100N/mm)))
        (assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s))))) (springs)"#;
    let file = w.model("sprung.ink", src);
    let base = w.ink(["effort", &file, "--series", "11"]).ok();
    let ex = &base["extremes"][0];
    // 1.5 kg at 0.2 m/s² takes 0.3 N rigidly. The undamped spring reaches twice that.
    assert!(close(n(&base["actuators"][0]["peak"]["effort"]), 0.6, 1e-3), "{base}");
    assert!(n(&ex["effort"]["estimated"][1]) > 0.5 && ex["rate"]["proven"].is_array(), "{ex}");
    assert!(ex["effort"]["proven"].is_null() && ex["power_w"]["proven"].is_null(), "{ex}");
    let changed = w.ink(["effort", &file, "--param", "h=90"]).any();
    let a = &changed["actuators"][0];
    assert!(a["refused"].to_string().contains("mass-params") && a["margin"].is_null() && a["rms"].is_null(), "{a}");

    let file = w.model("no-span.ink", &src.replace("(t-span 0 1s)", ""));
    let refused = w.ink(["effort", &file, "--t-span", "0:1", "--series", "11"]).any();
    assert_eq!(refused["loaded_motion"]["status"], "unknown", "{refused}");
    assert!(refused["actuators"][0]["refused"].to_string().contains("t-span") && !refused["series"]["actuators"][0]["effort"].is_array(), "{refused}");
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

/// A number beside a refusal is read as the answer: an effort that is not found is empty, what was found of it named for what it is.
#[test]
fn a_refused_effort_is_no_number_and_one_past_its_limits_is() {
    let w = Scratch::new("dyn-effort-refused");
    let lift = |cord: &str, limits: &str| {
        format!(
            "(import \"std\")\n(gravity 0 0 -10m/s2)\n(t-span 0 1s)\n(body wheel (shape (cylinder-z 10 5)) (attr mass 1g))\n(body weight (shape (box 60 60 60)) (attr mass 1kg))\n\
             (assembly (lift (up 0mm)) (instance drum wheel (at (rot-y 90)) (turn z (* (/ up -10mm) 1rad)) {limits})\n\
             (instance weight weight (at (move 0 -10 -130)) (slide z up))\n\
             (relate drum weight (cable-span (vec (vec 0 -10 0) (vec 0 -10 (- up 100mm))) 0N {cord})))\n\
             (assembly root (instance l (lift (* 20mm (/ t 1s)))))\n"
        )
    };
    let read = |name: &str, cord: &str, limits: &str| {
        let f = w.model(name, &lift(cord, limits));
        let d = w.ink(["effort", &f, "--series", "3"]).ok();
        (w.ink(["effort", &f, "--t", "0.8"]).ok()["actuators"][0].clone(), d["actuators"][0].clone(), d["series"]["actuators"][0].clone(), d["extremes"][0].clone())
    };
    // 10 N on 10 mm.
    let wide = "(effort-limits -1000N*mm 1000N*mm)";
    let (now, over, ..) = read("known.ink", "1", wide);
    assert!(close(n(&now["effort"]).abs(), 100.0, 1e-6) && close(n(&over["peak"]["effort"]).abs(), 100.0, 1e-6), "{}", pretty(&now));
    assert!(now.get("effort_incomplete").is_none() && over.get("peak_incomplete").is_none(), "{} {}", pretty(&now), pretty(&over));
    // The cord does not say what it loses.
    let (now, over, series, extremes) = read("unknown.ink", "", wide);
    assert!(now["effort"].is_null() && s(&now["refused"]).contains("loss is unknown") && close(n(&now["effort_incomplete"]).abs(), 100.0, 1e-6), "{}", pretty(&now));
    assert!(over.get("peak").is_none() && over["rms"].is_null() && close(n(&over["peak_incomplete"]["effort"]).abs(), 100.0, 1e-6), "{}", pretty(&over));
    assert!(series.get("effort").is_none() && extremes.get("effort").is_none() && series.get("rate").is_some(), "{} {}", pretty(&series), pretty(&extremes));
    // Its limits cross at 0.5 s, and it needs 100 N mm all the same.
    let (now, over, series, _) = read("crossed.ink", "1", "(effort-limits -1000N*mm (* 1000N*mm (- -0.5 (/ t 1s))))");
    assert!(s(&now["refused"]).contains("cross") && now["margin"].is_null() && close(n(&now["effort"]).abs(), 100.0, 1e-6), "{}", pretty(&now));
    assert!(close(n(&over["peak"]["effort"]).abs(), 100.0, 1e-6) && series["effort"].as_array().unwrap().iter().all(|e| close(n(e).abs(), 100.0, 1e-6)), "{}", pretty(&over));
}

/// Limits that cross leave no effort only where they say one: they split a load two motors share, not one each carries.
#[test]
fn crossed_limits_leave_no_effort_only_where_they_split_a_load() {
    let w = Scratch::new("dyn-effort-crossed");
    let arms = |root: &str| {
        format!(
            "(import \"std\")\n(gravity 0 0 -10m/s2)\n(t-span 0 1s)\n(body arm (shape (move (box 100 30 30) 50 0 0)) (attr mass 1kg))\n(body rotor (shape (cylinder-z 10 5)) (attr mass 1g))\n\
             (def wide 1000N*mm) (def ends (* 10000N*mm (- 0.5 (/ t 1s))))\n{root}\n"
        )
    };
    let read = |f: &str| (w.ink(["effort", f, "--t", "0.8"]).ok()["actuators"].clone(), w.ink(["effort", f, "--series", "3"]).ok());
    // Two motors on one shaft: past 0.6 s nothing says what either gives.
    for other in ["(effort-limits (neg wide) wide)", "(effort-limits 100N*mm 100N*mm)"] {
        let f = w.model(
            "shared.ink",
            &arms(&format!(
                "(assembly (s (a 0deg)) (instance m1 arm (at (rot-x 90)) (turn z a) (effort-limits (neg wide) ends)) (instance m2 rotor (at (rot-x 90) (move 0 20 0)) (turn z a) {other}) (relate m1 m2 (shaft-coupling)))
                 (assembly root (instance s (s (* 20deg (/ t 1s)))))"
            )),
        );
        let (now, over) = read(&f);
        for k in 0..2 {
            assert!(now[k]["effort"].is_null() && now[k]["refused"].is_string() && now[k].get("effort_incomplete").is_some_and(|e| e.is_number()), "{}", pretty(&now));
            assert!(over["actuators"][k].get("peak").is_none() && over["actuators"][k]["peak_incomplete"].is_object(), "{}", pretty(&over["actuators"]));
            let series = &over["series"]["actuators"][k];
            assert!(series["effort"][0].is_number() && series["effort"][2].is_null() && series["power_w"][2].is_null(), "{}", pretty(series));
        }
    }
    // Two motors that each turn by both coordinates, as a CoreXY's: each arm's weight is its own motor's.
    let f = w.model(
        "each.ink",
        &arms(
            "(assembly (s (a 0deg) (b 0deg)) (instance m1 arm (at (rot-x 90)) (turn z (+ a b)) (effort-limits (neg wide) ends)) (instance m2 arm (at (rot-x 90) (move 0 50 0)) (turn z (- a b)) (effort-limits (neg wide) wide)))
             (assembly root (instance s (s (* 20deg (/ t 1s)) (* 10deg (/ t 1s)))))",
        ),
    );
    let (now, over) = read(&f);
    for (k, at) in [(0, 24f64), (1, 8.)] {
        // 10 N, 50 mm out.
        assert!(now[k].get("effort_incomplete").is_none() && close(n(&now[k]["effort"]).abs(), 500. * at.to_radians().cos(), 1e-6), "{}", pretty(&now));
        assert!(over["actuators"][k]["peak"].is_object() && over["series"]["actuators"][k]["effort"][2].is_number(), "{}", pretty(&over["actuators"]));
    }
}

/// A motor the simulation refuses still turns as written, within the limits written.
#[test]
fn a_sprung_motor_refused_keeps_its_speed_and_limits() {
    let w = Scratch::new("dyn-effort-sprung-refused");
    let f = w.model(
        "lift.ink",
        "(import \"std\")\n(gravity 0 0 -10m/s2)\n(t-span 0 1s)\n(springs)\n(body wheel (shape (cylinder-z 10 5)) (attr mass 1g))\n(body weight (shape (box 60 60 60)) (attr mass 1kg))\n\
         (assembly (lift (up 0mm)) (instance drum wheel (at (rot-y 90)) (turn z (* (/ up -10mm) 1rad)) (effort-limits -1000N*mm 1000N*mm))\n\
         (instance weight weight (at (move 0 -10 -130)) (slide z up))\n\
         (relate drum weight (cable-span (vec (vec 0 -10 0) (vec 0 -10 (- up 100mm))) 0N 1 (tensile-stiffness 5000N))))\n\
         (assembly root (instance l (lift (* 20mm (/ t 1s)))))\n",
    );
    let now = w.ink(["effort", &f, "--t", "0.5"]).ok()["actuators"][0].clone();
    assert!(now["refused"].is_string() && now.get("effort").is_none() && close(n(&now["rate"]), -2f64.to_degrees(), 1e-6) && now["hi"] == 1000., "{}", pretty(&now));
    let over = w.ink(["effort", &f, "--series", "3"]).ok();
    let (series, extremes) = (&over["series"]["actuators"][0], &over["extremes"][0]);
    assert!(
        series.get("effort").is_none() && series["rate"].as_array().is_some_and(|r| r.len() == 3) && series["lo"].is_array() && extremes["rate"].is_object(),
        "{} {}",
        pretty(series),
        pretty(extremes)
    );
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

/// One call answers what `--t` does at each moment, and says of every peak whether it is proven.
#[test]
fn a_series_is_what_each_moment_gives_with_the_extremes_beside_it() {
    let w = Scratch::new("dyn-effort-series");
    let f = w.model("effort.ink", EFFORT);
    let d = w.ink(["effort", &f, "--series", "9"]).ok();
    let (series, t) = (&d["series"], &d["series"]["t"]);
    assert!(same(t, &serde_json::json!([0, 0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2])) && s(&series["reads"]).contains("none is a proof"), "{}", pretty(series));
    let bar = by(&series["actuators"], "path", "root/p/bar");
    let held = by(&series["reactions"], "path", "root/p/bar");
    // Nothing drives the gate, so its joint's load is refused here as at a moment.
    let gate = by(&series["reactions"], "path", "root/gate/leaf");
    assert!(gate.get("force").is_none() && s(&gate["refused"]["why"]).contains("no actuator supplies"), "{}", pretty(gate));
    for k in [1, 3, 6] {
        let one = w.ink(["effort", &f, "--t", &t[k].to_string()]).ok();
        let a = by(&one["actuators"], "path", "root/p/bar");
        for key in ["effort", "rate", "lo", "hi"] {
            assert!((n(&bar[key][k]) - n(&a[key])).abs() <= 1e-6 * n(&a[key]).abs() + 1e-9, "{key} at {}: {} against {}", t[k], bar[key][k], a[key]);
        }
        let power = n(&a["effort"]) * n(&a["rate"]) * PI / 180.0 / 1000.0;
        assert!((n(&bar["power_w"][k]) - power).abs() <= 1e-6 * power.abs() + 1e-9, "{} W against {power}", bar["power_w"][k]);
        let load = n(&by(&one["reactions"], "path", "root/p/bar")["force"][1]);
        assert!(close(n(&held["force"][1][k]), load, 1e-6), "{} N against {load}", held["force"][1][k]);
    }
    let (_, tau, _) = pendulum(&f);
    let peak = (0..=20000).map(|k| tau(k as f64 / 10000.0).abs()).fold(0.0, f64::max);
    let e = &by(&d["extremes"], "path", "root/p/bar")["effort"];
    let most = n(&e["proven"][1]);
    assert!(most >= peak && most <= 1.03 * peak && close(n(&e["estimated"][1]), peak, 1e-3), "the peak is {peak}: {}", pretty(e));
}

/// The narrow peak the samples miss is in what is proven, and in the table beside them.
#[test]
fn a_peak_between_the_samples_is_in_the_extremes_and_the_table() {
    let w = Scratch::new("dyn-effort-series-peak");
    let f = w.model(
        "bump.ink",
        "(import \"std\") (gravity 0 0 0) (t-span 0 1s)
         (body block (shape (box 50 50 50)) (attr mass 1000g))
         (assembly (axis (s 0)) (instance c block (at) (slide x s) (effort-limits -20N 20N)))
         (assembly root (instance m (axis (* 10mm/s t))))
         (load push root/m/c (force (* 1N (+ 10 (* 5 (exp (neg (square (/ (- t 0.3141s) 0.0002s))))))) 0 0))",
    );
    let table = w.join("out/loads.csv");
    let d = w.ink(["effort", &f, "--series", "11", "--out", &table.to_string_lossy()]).ok();
    let e = &d["extremes"][0]["effort"];
    assert!(n(&e["proven"][0]) <= -15.0 && n(&e["proven"][0]) >= -15.5 && d["series"]["t"].is_null() && d["series"]["points"] == 11, "{}", pretty(&d));
    let text = std::fs::read_to_string(&table).unwrap();
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split(',').collect()).collect();
    let column = |name: &str| rows[0].iter().position(|h| h.starts_with(name)).unwrap_or_else(|| panic!("no {name} in {:?}", rows[0]));
    let (sampled, proven) = (column("root/m/c effort sampled [N]"), column("root/m/c effort proven least [N]"));
    assert_eq!(rows.len(), 12, "{text}");
    for row in &rows[1..] {
        assert!((row[sampled].parse::<f64>().unwrap() + 10.0).abs() < 1e-3 && row[proven].parse::<f64>().unwrap() <= -15.0, "{row:?}");
    }
}

#[test]
fn a_series_needs_a_span_and_a_count() {
    let w = Scratch::new("dyn-effort-series-asked");
    let f = w.model("effort.ink", EFFORT);
    for (args, why) in [(["--series", "5", "--t", "1"], "a series is over a span"), (["--series", "1", "--t-span", "0:1"], "from 2 to 10000")] {
        let r = w.ink([&["effort", &f][..], &args[..]].concat()).run();
        assert!(r.code == Some(1) && r.stdout.contains(why), "{args:?}: {}", r.stdout);
    }
}

#[test]
fn undeclared_wire_support_leaves_force_and_power_open_but_preserves_speed() {
    let w = Scratch::new("wire-support");
    let src = r#"(import "std")
    (t-span 0 1s)
    (gravity 0 -9.81m/s2 0)
    (body post (shape (box-bounds -50 -40 -5 5 -5 25)) (attr density 2.7g/cm3) (port p (at (rot-y 90) (move -40 0 20)) (pins 1) (lead 4)))
    (body far (shape (box-bounds 40 50 -5 5 -5 25)) (attr density 2.7g/cm3) (port p (at (rot-y -90) (move 40 0 20)) (pins 1) (lead 4)))
    (body shelf (shape (box-bounds -30 30 -34 -24 0 40)) (attr density 2.7g/cm3))
    (assembly (rig (b 0))
      (instance p post) (instance q far)
      (instance shelf shelf (at) (slide y b) (limits -20 20) (effort-limits -0.637N 0.637N))
      (wiring loom (wire w p/p q/p (fep-wire 24) (length 100))))
    (assembly root (instance r (rig (* t 1mm/s))))
    (require heat (value (effort-rms root/r/shelf) <= 0.637N))
    (require load (value (abs (nth (reaction root/r/shelf (at)) 1)) <= 0.637N))"#;
    let file = w.model("shelf.ink", src);
    let d = w.ink(["effort", &file, "--series", "11"]).any();
    let limits = &d["extremes"][0];
    assert_eq!(d["loaded_motion"]["status"], "unknown", "{d}");
    assert!(limits["effort"]["proven"].is_null() && limits["power_w"]["proven"].is_null() && limits["rate"]["proven"].is_array(), "{limits}");
    assert!(limits["effort"]["why"].to_string().contains("root/r/loom/w"), "{limits}");
    let a = &d["actuators"][0];
    assert!(n(&a["rms"]) < 0.637 && n(&a["rms"]) + n(&a["rms_band"]) > 0.637, "{a}");
    let req = w.ink(["require", &file]).any();
    for name in ["effort-limits:root/r/shelf", "heat", "load"] {
        assert_eq!(claim(&req, name)["status"], "unknown", "{req}");
    }
    let short = w.model("short.ink", &src.replace("0.637N", "0.635N"));
    let overloaded = w.ink(["effort", &short]).any();
    assert_eq!(overloaded["loaded_motion"]["status"], "failed", "{overloaded}");
    let heat = w.ink(["require", &short, "--name", "heat"]).any();
    assert_eq!(claim(&heat, "heat")["status"], "fails", "{heat}");

    // The last 8 micronewtons are over the limit only at the endpoint.
    let end = src.replace("0.637N", "0.63768N") + "\n(load tail root/r/shelf (force 0N (* -0.002N (/ t 1s)) 0N))";
    let end = w.model("endpoint.ink", &end);
    let motion = w.ink(["effort", &end]).any();
    assert_eq!(motion["loaded_motion"]["status"], "failed", "{motion}");

    // At 100 m/s², a wire following the lift could use 0.044 N.
    let fast = src.replace("0 1s)", "0 0.01s)").replace("(* t 1mm/s)", "(* 5mm (/ t 0.01s) (/ t 0.01s))").replace("0.637N", "7.13N");
    let fast = w.model("fast.ink", &fast);
    let motion = w.ink(["effort", &fast]).any();
    let a = &motion["actuators"][0];
    assert!(n(&a["rms"]) < 7.13 && n(&a["rms"]) + n(&a["rms_band"]) > 7.13, "{a}");
}
