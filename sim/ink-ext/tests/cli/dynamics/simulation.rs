use super::*;

#[test]
fn a_speed_of_simulated_and_written_motion_together_is_not_read_at_the_simulations_moments() {
    let w = Scratch::new("dyn-compound-speed");
    let f = w.model(
        "compound.ink",
        "(import \"std\")\n(t-span 0 1s)\n(gravity 0 0 0)\n(body block (shape (box 100 100 100)) (attr mass 1kg))\n(body marker (shape (box 1 1 1)) (attr mass 0g))\n\
         (assembly (cart (s 0)) (instance block block (at) (slide x s))\n  (instance marker marker (at) (slide x (+ s (* (/ -50 (* 64 pi)) (cos (* 64 180deg/s t))))) (speed-limits 0 125mm/s)))\n\
         (assembly root (instance c (cart (simulate 0 100))))\n",
    );
    let name = "speed-limits:root/c/marker";
    let over = claim(&w.ink(["require", &f, "--name", name]).ok(), name).clone();
    assert!(verdict(&over) == "unknown" && s(&over["note"]).contains("the drive's rate cannot be bounded"), "{}", pretty(&over));
    let at = claim(&w.ink(["require", &f, "--name", name, "--t", "0.0078125"]).ok(), name).clone();
    assert!(verdict(&at) == "fails estimate" && close(n(&at["value"]), -25.0, 1e-6), "{}", pretty(&at));
}

#[test]
fn a_simulated_motion_says_which_coordinates_are_simulated_and_how() {
    let w = Scratch::new("dyn-effort-simulated");
    let sim = w.model(
        "sim.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))\n",
            "(assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle)))\n(assembly root (instance p (pendulum (simulate 60))))\n"
        ),
    );
    let d = w.ink(["effort", &sim, "--t", "0.5"]).ok();
    assert!(
        strs(&d["simulated"]["coordinates"]) == ["p.angle"] && d["simulated"].get("basis").is_none() && d.get("unpowered").is_none_or(|u| u == &serde_json::json!([])),
        "{}",
        pretty(&d)
    );
}

#[test]
fn a_simulations_springs_give_each_joints_following_error_and_ringing_mm_a_slide() {
    let w = Scratch::new("dyn-effort-springs");
    let spring = w.model(
        "spring.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 0.1s)\n(body b (shape (box 100 100 100)) (attr density 1g/cm3))\n",
            "(assembly (axis (c 0)) (instance b b (at) (slide x c) (stiffness 100N/mm)))\n(assembly root (instance a (axis (select (- (/ t 1s) 0.01) 5 0))))\n",
            "(springs) (def lag (following-error root/a/b))\n"
        ),
    );
    let j = w.ink(["effort", &spring]).ok()["simulated"]["springs"]["joints"][0].clone();
    assert!(
        j["joint"] == "root/a/b" && (n(&j["peak"]).abs() - 5.0).abs() < 1e-5 && (n(&j["ringing"]["frequency"]) - 50.329).abs() < 0.01 && j.get("units").is_none(),
        "{}",
        pretty(&j)
    );
}

#[test]
fn an_integrated_state_checks_cancelled_speeds_in_its_command_history() {
    let w = Scratch::new("integrated-command");
    let arm = include_str!("../../../../examples/simulated-arm.ink");
    let plain = w.model("arm.ink", arm);
    let d = w.ink(["require", &plain]).ok();
    let a = claim(&d, "speed-limits:root/a/s/output");
    assert!(a["status"] == "holds" && a["accuracy"].is_null(), "{}", pretty(a));
    assert!(d["requirements"].as_array().unwrap().iter().all(|r| r["name"] != "effort-limits:root/a/s/output"), "{}", pretty(&d));
    let commanded = "(- (* 40 (- 45 swing)) (* 1.2 (diff swing t)))";
    assert!(arm.contains(commanded));
    let bad = w.model("bad.ink", &arm.replace(commanded, "(* 0 (diff (select (- (/ t 1s) 0.53125) 0 10) t))"));
    for (t, result) in [("0.25", "holds"), ("0.75", "unknown")] {
        let d = w.ink(["require", &bad, "--t", t, "--name", "no-overshoot"]).any();
        let a = claim(&d, "no-overshoot");
        assert_eq!(a["status"], result, "{}", pretty(a));
        if result == "unknown" {
            assert!(s(&a["note"]).contains("may jump"), "{}", pretty(a));
        }
    }
}

#[test]
fn a_stopped_simulation_says_where_and_why_and_its_efforts_are_partial() {
    let w = Scratch::new("dyn-effort-stopped");
    let f = w.model(
        "lift.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3))\n",
            "(body block (shape (box 50 50 50)) (attr mass 1kg))\n(def a (simulate 0))\n",
            "(assembly (lift (a 0))\n",
            "  (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -100N*mm (select (- (/ t 1s) 0.3) 100N*mm -200N*mm)))\n",
            "  (instance c block (at (move 0 0 100)) (slide z (/ a 360))) (relate rotor c (lead-screw 1 0.9)))\n",
            "(assembly root (instance l (lift a)))\n(command root/l/rotor (+ 1.5613 (* 0.05 (- 360 a)) (* -0.0025 (diff a t))))\n"
        ),
    );
    let d = w.ink(["effort", &f]).ok();
    let (sim, mo) = (&d["simulated"], &d["motion"]);
    let stop = n(&sim["stopped"]["t"]);
    let unchecked = mo["unchecked"].as_array().cloned().unwrap_or_default();
    assert!(
        (stop - 0.3).abs() < 1e-3
            && s(&sim["stopped"]["why"]).contains("its limits cross")
            && n(&sim["end"]) <= stop
            && stop - n(&sim["end"]) < 1e-6
            && mo["partial"] == true
            && unchecked.len() == 1
            && n(&unchecked[0][0]) <= stop + 1e-3
            && n(&unchecked[0][1]) == 1.0,
        "{}",
        pretty(&serde_json::json!({"simulated": sim, "motion": mo}))
    );
    // Its limits uncrossed, the lift overshoots and the screw's friction holds it there to the span's end.
    let still = w.model("still.ink", &std::fs::read_to_string(&f).unwrap().replace("(select (- (/ t 1s) 0.3) 100N*mm -200N*mm)", "100N*mm"));
    let d = w.ink(["effort", &still]).ok();
    assert!(d["simulated"]["stopped"].is_null() && n(&d["simulated"]["end"]) == 1.0 && d["motion"]["partial"] == false, "{}", pretty(&d["simulated"]));
}

#[test]
fn a_sprung_actuators_effort_is_its_springs_as_its_claim_reads_it() {
    let w = Scratch::new("dyn-effort-sprung");
    let f = w.model(
        "sprung.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(body cart (shape (box 100 30 30)) (attr mass 1kg))\n",
            "(assembly (axis (s 0)) (instance c cart (at) (slide x s) (effort-limits -1000N 1000N) (stiffness 100N/mm)))\n",
            "(assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s)))))\n(springs) (require lag (value (abs (following-error root/a/c)) < 0.01))\n"
        ),
    );
    let a = w.ink(["effort", &f]).ok()["actuators"][0].clone();
    assert!(a["basis"] == "spring" && close(n(&a["peak"]["effort"]), 0.4, 1e-3) && close(n(&a["rigid"]["peak"]["effort"]), 0.2, 1e-9), "{}", pretty(&a));
    let c = claim(&w.ink(["require", &f]).ok(), "effort-limits:root/a/c").clone();
    assert!((n(&c["value"]) - (n(&a["margin"]["margin"]) - n(&a["band"]))).abs() < 1e-6, "claim {} against {}", pretty(&c), pretty(&a));
    let at = w.ink(["effort", &f, "--t", "0.5"]).ok()["actuators"][0].clone();
    assert!(at["basis"] == "spring" && n(&at["effort"]) != n(&at["rigid"]["effort"]), "{}", pretty(&at));
    let c = claim(&w.ink(["require", &f, "--t", "0.5"]).ok(), "effort-limits:root/a/c").clone();
    assert!(at["band_kind"] == "measured" && (n(&c["value"]) - (n(&at["margin"]) - n(&at["band"]))).abs() < 1e-6, "claim {} against {}", pretty(&c), pretty(&at));
}

#[test]
fn a_loose_motion_is_read_by_every_aggregate_and_says_partial() {
    let w = Scratch::new("dyn-effort-loose");
    let f = w.model(
        "loose.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 1s)\n(body cart (shape (box 50 50 50)) (attr mass 1kg))\n",
            "(assembly (axis (s 0)) (instance c cart (at) (slide x s) (effort-limits -50N 50N)))\n",
            "(assembly root (instance a (axis (* 0.001 (sin (* 2000 180deg/s t))))))\n"
        ),
    );
    let d = w.ink(["effort", &f]).ok();
    let (a, mo) = (&d["actuators"][0], &d["motion"]);
    let (peak, rms) = (n(&a["peak"]["effort"]).abs(), n(&a["rms"]));
    let want = 0.001 * (2000.0 * PI).powi(2) * 0.001;
    assert!(
        mo["partial"] == true && !mo["loose"].as_array().unwrap().is_empty() && peak >= rms && close(peak, want, 0.01) && close(rms, want / 2f64.sqrt(), 0.01),
        "want peak {want}: {}",
        pretty(&serde_json::json!({"actuator": a, "motion": mo}))
    );
}

#[test]
fn a_sprung_drives_limit_outage_is_in_its_main_answer() {
    let w = Scratch::new("dyn-effort-sprung-dip");
    let f = w.model(
        "dip.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(body cart (shape (box 100 30 30)) (attr mass 1kg))\n",
            "(assembly (axis (s 0)) (instance c cart (at) (slide x s) (effort-limits -1000N (* 1N (select (- (abs (- (/ t 1s) 0.123456)) 0.0001) 0.1 1000))) (stiffness 100N/mm)))\n",
            "(assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s)))))\n(springs) (require lag (value (abs (following-error root/a/c)) < 0.01))\n"
        ),
    );
    let d = w.ink(["effort", &f]).ok();
    let a = &d["actuators"][0];
    assert!(
        a["basis"] == "spring" && n(&a["margin"]["margin"]) < 0.0 && (n(&a["margin"]["t"]) - 0.123456).abs() < 1e-4 && a["band_kind"] == "measured" && a["partial"] == true,
        "{}",
        pretty(a)
    );
    let m = s(&d["simulated"]["method"]);
    assert!(m.contains("Radau IIA throughout") && !m.contains("Dormand"), "{m}");
}

#[test]
fn an_rms_over_an_impulse_is_null_and_its_step_unchecked() {
    let w = Scratch::new("dyn-effort-impulse");
    let jump = w.model(
        "jump.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(body block (shape (box 50 50 50)) (attr mass 1000g))\n",
            "(assembly (cart (x 0)) (instance b block (at) (slide x x) (effort-limits -100N 100N)))\n(assembly root (instance c (cart (select (- (/ t 1s) 0.5) 0 10))))\n"
        ),
    );
    let d = w.ink(["effort", &jump]).ok();
    assert!(d["actuators"][0]["rms"].is_null() && d["motion"]["unchecked"].as_array().is_some_and(|u| !u.is_empty()), "{}", pretty(&d));
}

const MODES: &str = concat!(
    "(import \"std\")\n(body b (shape (box 100 100 100)) (attr density 1g/cm3))\n",
    "(assembly (axis (s 0)) (instance b b (at) (slide x s) (stiffness 100N/mm)))\n",
    "(assembly root (instance a (axis (* 10 (/ t 1s)))))\n",
);

#[test]
fn modes_give_a_mass_on_a_spring_its_natural_frequency_and_the_spring() {
    let w = Scratch::new("dyn-modes");
    let f = w.model("modes.ink", MODES);
    let d = w.ink(["effort", &f, "--modes", "--t", "0.5"]).ok();
    let m = &d["modes"];
    let want = (1e6 * 100.0 / 1000.0f64).sqrt() / (2.0 * PI);
    let sp = &d["springs"][0];
    assert!(
        m.as_array().is_some_and(|x| x.len() == 1)
            && s(&d["method"]).contains("linearised")
            && close(n(&m[0]["frequency"]), want, 2e-2)
            && same(&m[0]["moves"], &serde_json::json!([{"joint": "root/a/b", "motion": 1, "energy": 1}]))
            && same(&d["pose"], &serde_json::json!([{"name": "a.s", "value": 5}]))
            && d["springs"].as_array().is_some_and(|x| x.len() == 1)
            && sp["what"] == "joint root/a/b"
            && n(&sp["stiffness"]) == 100.0
            && sp["per"].is_null()
            && s(&sp["site"]).ends_with("/modes.ink:3")
            && sp.get("units").is_none()
            && d["accuracy"].is_null()
            && ["basis", "left_out", "units"].iter().all(|k| d.get(k).is_none()),
        "want {want} Hz: {}",
        pretty(&d)
    );
}

#[test]
fn modes_where_nothing_states_a_stiffness_are_refused_saying_how_to_give_one() {
    let w = Scratch::new("dyn-modes-unheld");
    let f = w.model("modes-unheld.ink", &MODES.replace(" (stiffness 100N/mm)", ""));
    let e = w.ink(["effort", &f, "--modes"]).err()["error"].clone();
    assert!(s(&e["message"]).contains("states a stiffness") && s(&e["hint"]).contains("(stiffness K)"), "{}", pretty(&e));
}

#[test]
fn a_parts_stepper_is_held_by_the_stiffness_its_file_states_where_it_states_it() {
    let w = Scratch::new("dyn-modes-stepper");
    let held = w.model(
        "modes-stepper.ink",
        &format!(
            concat!(
                "(import \"std\")\n(import \"{}\" as m)\n",
                "(body arm (shape (move (box 100 10 10) 50 0 0)) (attr density 2.7g/cm3))\n",
                "(assembly root (instance d (m.drive 0)) (instance arm arm (frame-of d shaft)))\n"
            ),
            fixture("dynamics/stepper.ink")
        ),
    );
    let d = w.ink(["effort", &held, "--modes"]).ok();
    let motor: Vec<&Value> = d["springs"].as_array().unwrap().iter().filter(|x| x["what"] == "joint root/d/rotor").collect();
    assert!(
        d["modes"].as_array().is_some_and(|x| x.len() == 1)
            && motor.len() == 1
            && n(&motor[0]["stiffness"]) == 29500.0
            && motor[0]["per"] == "radian"
            && s(&motor[0]["site"]).ends_with("tests/fixtures/dynamics/stepper.ink:15"),
        "{}",
        pretty(&d)
    );
}

#[test]
fn a_simulated_coordinate_requires_density_valid_through_its_motion() {
    let w = Scratch::new("simulated-density");
    let design = |rho: &str| {
        w.model(
            "cart.ink",
            &format!(
                r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
        (body cart (shape (box 10 10 10)) (attr density {rho}))
        (def travel (simulate 0))
        (assembly (axis (q 0)) (instance cart cart (at) (slide x q) (effort-limits -2N 2N)))
        (assembly root (instance a (axis travel))) (command root/a/cart 1)
        (require travel-limit (value travel < 20)) (require independent (value 1 < 0))"#
            ),
        )
    };
    let bad = w.ink(["require", &design("(* 1g/mm3 (select (- (/ t 1s) 0.005) 0.0027 2.7))")]).any();
    assert_eq!(bad["requirements"][0]["status"], "unknown");
    assert!(s(&bad["requirements"][0]["unavailable"]).contains("density"), "{bad}");
    assert_eq!(bad["requirements"][1]["status"], "fails");
    let good = w.ink(["require", &design("2.7g/cm3")]).any();
    assert_eq!(good["requirements"][0]["status"], "holds");
    let v = n(&good["requirements"][0]["value"]);
    assert!(v > 18.5185 - 0.001 && v < 18.5185 * 1.02, "{v}");
}

#[test]
fn a_model_steps_the_whole_motion_so_an_estimates_condition_is_shown_over_all_of_it() {
    let sc = Scratch::new("effort-estimate-span");
    let src = r#"(import "std")
(gravity 0 -9.81m/s2 0)
(t-span 0 1s)
(body w (shape (box 10 10 10)) (attr mass 2g))
(assembly (lift (h 0)) (instance s w (at) (slide y h) (effort-limits -1000N 1000N)))
(assembly root (instance l (lift (estimate-when (* 10mm/s2 t t) (< t LIMIT) "startup only"))))
(require rms (value (effort-rms root/l/s) < 100N))
"#;
    let model = sc.model("lift.ink", &src.replace("LIMIT", ".25s"));
    for t in ["0.1", "0.5"] {
        let d = sc.ink(["require", &model, "--t", t]).any();
        assert!(statuses(&d)["rms"] == "unknown" && pretty(&d).contains("startup only"), "t {t}: {}", pretty(&d));
    }
    let e = sc.ink(["effort", &model]).any();
    assert!(e["ok"] == false && pretty(&e).contains("startup only") && pretty(&e).contains("every moment of t 0 to 1"), "{}", pretty(&e));
    let model = sc.model("whole.ink", &src.replace("LIMIT", "2s"));
    let d = sc.ink(["require", &model, "--t", "0.1"]).any();
    assert_eq!(statuses(&d)["rms"], "holds estimate", "{}", pretty(&d));
}

#[test]
fn a_simulated_part_is_shown_clear_between_the_simulations_steps() {
    let sc = Scratch::new("simulated-between");
    let src = r#"(import "std")
(gravity 0 -9.81m/s2 0)
(t-span 0 0.5s)
(body block (shape (box 2 2 2)) (attr density 2.7g/cm3))
(body wall (shape (box 20 0.2 20)))
(assembly (drop (h 0)) (instance b block (at) (slide y h)))
(assembly root (instance d (drop (simulate 0))) (instance w wall (at (move ASIDE -600 0))))
(require clear (disjoint (shape-of root/d/b) (shape-of root/w)))
"#;
    let d = sc.ink(["require", &sc.model("through.ink", &src.replace("ASIDE", "0"))]).any();
    assert_eq!(statuses(&d)["clear"], "fails estimate", "{}", pretty(&d));
    let t = d["requirements"][0]["t"].as_f64().unwrap_or(0.0);
    assert!((0.34..0.36).contains(&t), "{}", pretty(&d));
    let d = sc.ink(["require", &sc.model("aside.ink", &src.replace("ASIDE", "30"))]).any();
    assert_eq!(statuses(&d)["clear"], "holds estimate", "{}", pretty(&d));
}
