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
fn screw_slip_uses_the_simulated_rate_only_for_a_single_drive() {
    let w = Scratch::new("simulated-screw");
    // A free turn isolates the slip check. A force coupling would refuse
    // to run as soon as the declared lead disagreed with the motion.
    let run = |lead: i32, offset: &str, speed: f64| {
        let f = w.model(
            "screw.ink",
            &format!(
                r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body screw (shape (cylinder-z 2 20)) (attr mass 2g))
        (body nut (shape (box 8 8 4)) (attr mass 1g))
        (assembly (lift (q 0))
          (instance a screw (at) (turn z (* 360 (/ q 8))))
          (instance b nut (at (move 0 0 {offset})) (slide z q))
          (relate a b (lambda (fa fb sa sb) (relation lead-screw (claim cancelled (* 0 (diff q t)) 0 0 (accuracy 1e-6)) (data lead {lead})))))
        (assembly root (instance m (lift (simulate 0 {speed}))))"#
            ),
        );
        let d = w.ink(["require", &f]).any();
        // The motion requirement belongs only to the generated slip claim,
        // even when another value on this drive also cancels exactly.
        assert_eq!(verdict(claim(&d, "relate:root/m/a~b/cancelled")), "holds estimate");
        assert_eq!(verdict(claim(&d, "relate:root/m/a~b/on-thread")), "unknown");
        claim(&d, "relate:root/m/a~b/screw-slip").clone()
    };
    let right = run(8, "6", 8.);
    assert_eq!(verdict(&right), "holds estimate", "{}", pretty(&right));
    assert_eq!(right["proven"], false);
    assert!(n(&right["motion"]["steps"]) >= 32., "{}", pretty(&right));
    for lead in [7, 8] {
        let still = run(lead, "6", 0.);
        assert_eq!(verdict(&still), "unknown", "{}", pretty(&still));
        assert!(s(&still["not_checked"]).contains("no relative screw motion"));
        assert!(n(&still["motion"]["steps"]) >= 32.);
    }
    // At a 1 mm/revolution mismatch, these straddle 1e-6 mm/s of slip.
    assert_eq!(verdict(&run(7, "6", 4e-6)), "holds estimate");
    assert_eq!(verdict(&run(7, "6", 16e-6)), "fails estimate");
    let wrong = run(7, "6", 8.);
    assert_eq!(verdict(&wrong), "fails estimate", "{}", pretty(&wrong));
    assert!(close(n(&wrong["terms"]["screw-slip"]), 1., 1e-6), "{}", pretty(&wrong));
    let mixed = run(8, "(select (- t 0.5s) 6 7)", 8.);
    assert_eq!(verdict(&mixed), "unknown", "{}", pretty(&mixed));
}

#[test]
fn a_screw_needs_travel_distinguishable_from_rest() {
    let w = Scratch::new("balanced-screw");
    // The nut's mass is integrated from its shape. The smaller force
    // balances its weight within that uncertainty despite nominal drift.
    let lift = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1.5625s)
        (body screw (shape (move (cylinder-z 2 200) 0 0 100)) (attr mass 2g) (attr spin-inertia 8000g*mm2))
        (body nut (shape (subtract (cylinder-z 20 50) (cylinder-z 2.1 60))) (attr density 1g/cm3))
        (def q (simulate 0))
        (assembly (lift (travel 0))
          (instance a screw (at) (turn z (* 360 (/ travel 8))))
          (instance b nut (at (move 0 0 40)) (slide z travel) (effort-limits -2N 2N))
          (relate a b (lead-screw 8 1)))
        (assembly root (instance m (lift q)))
        (command root/m/b 0.6096)"#;
    for (force, expected) in [("0.6096", "unknown"), ("0.62", "holds estimate")] {
        let f = w.model("balanced.ink", &lift.replace("0.6096", force));
        for args in [vec!["require", &f], vec!["require", &f, "--t", "1.5625"]] {
            let d = w.ink(args).any();
            let slip = claim(&d, "relate:root/m/a~b/screw-slip");
            assert_eq!(verdict(slip), expected, "{}", pretty(slip));
        }
    }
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
fn parts_a_simulation_moves_are_asked_whether_they_clash() {
    let w = Scratch::new("dyn-simulated-clearance");
    // A block carried round over a table by a free spin, past a post it meets a quarter turn on.
    let model = |post: &str| {
        format!(
            concat!(
                "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 0.3s)\n(body tab (shape (cylinder-z 100 10)) (attr mass 1kg))\n",
                "(body part (shape (box 80 80 80)) (attr mass 1kg))\n(body post (shape (box 20 20 20)))\n",
                "(assembly (rig (a 0deg)) (instance tab tab (at) (turn z a)) (instance p part (at (move 100 0 60) (frame-of tab))))\n",
                "(assembly root (instance m (rig (simulate 0deg 1500deg/s))) (instance post post (at (move 0 {} 60))))\n"
            ),
            post
        )
    };
    for (post, overlapping, verdict) in [("300", 0, "incomplete"), ("100", 1, "failed")] {
        let f = w.model("carried.ink", &model(post));
        let d = w.ink(["interfere", &f]).any();
        assert!(d["error"].is_null() && d["by_estimate"]["overlapping"] == overlapping && d["undecided_pairs"] == 0, "post at {post}: {}", pretty(&d));
        assert!(d["verdict"] == verdict, "a simulated motion is an estimate, post at {post}: {}", pretty(&d));
    }
}

#[test]
fn the_simulated_arm_ink_ships_with_has_every_pair_of_its_parts_answered() {
    let d = Scratch::new("dyn-shipped-arm").ink(["interfere", &crate::common::root("examples/simulated-arm.ink")]).any();
    assert!(
        d["error"].is_null() && d["by_estimate"]["pairs"] == 10 && d["by_estimate"]["overlapping"] == 0 && d["undecided_pairs"] == 0 && d["overlapping_pairs"] == 0,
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
            "(assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s)))))\n(springs) (require lag (value (abs (following-error root/a/c)) < 0.01)) (require cool (value (effort-rms root/a/c) < 1N))\n"
        ),
    );
    let a = w.ink(["effort", &f]).ok()["actuators"][0].clone();
    assert!(a["basis"] == "spring" && close(n(&a["peak"]["effort"]), 0.4, 1e-3) && close(n(&a["rigid"]["peak"]["effort"]), 0.2, 1e-9), "{}", pretty(&a));
    let checks = w.ink(["require", &f]).ok();
    let cool = claim(&checks, "cool");
    assert!(cool["status"] == "holds" && close(n(&cool["value"]), n(&a["rms"]) + n(&a["rms_band"]), 1e-10), "{cool} against {a}");
    let c = claim(&checks, "effort-limits:root/a/c").clone();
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
    assert!(d["actuators"][0]["rms"].is_null() && d["actuators"][0]["rms_band"].is_null() && d["motion"]["unchecked"].as_array().is_some_and(|u| !u.is_empty()), "{}", pretty(&d));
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

/// A solver reads what has no value as 0: a load that was refused weighed nothing, and the motor was "verified". Every
/// simulation asks for all it reads before it starts.
#[test]
fn a_simulation_of_what_is_refused_gives_no_number() {
    let w = Scratch::new("dyn-refused");
    let no = "(estimate-when 1 0 \"stop unavailable\")";
    let rig = |car: &str, more: &str| {
        format!(
            "(import \"std\")\n(gravity 0m/s2 0m/s2 -9.81m/s2)\n(t-span 0 1s)\n(body base (shape (box 10 10 10)) (attr density 1g/cm3))\n(body car (shape {car}) (attr density 1g/cm3))\n\
             (assembly (rig (q 0)) (instance base base) (instance s car (at) (slide z q) (effort-limits -1N 1N)))\n{more}\n"
        )
    };
    let driven = "(assembly root (instance r (rig (* 2 (/ t 1s)))))";
    let car = "(move (box 10 10 10) 0 0 20)";
    let bar = "(import \"std\")\n(def domain (move (box 40 4 20) 20 0 0))\n(study s (shape domain) (elastic (E 2000MPa) (nu 0.3)) (fix wall (- x 1)) (load tip (force 0 0 -200N) (region (- (+ 37 NO) x))) (res 2))\n(topology layout (study s) (volume-fraction 0.4) (iterations 2) (filter 5))\n";
    let feed = "(import \"std\")\n(def bore (max (- (len2 y z) (+ 1 NO)) (- (abs x) 10)))\n(flow feed (shape bore) (fluid (density 0.87g/cm3) (viscosity 40mPa*s)) (inlet in (region (+ x 9.5)) (flow-rate 2000mm3/s)) (outlet out (region (- 9.5 x))) (res 0.5))\n";
    let magnet = "(import \"std\")\n(body disc (shape (cylinder-z 10 5)) (attr density 7.5g/cm3) (attr magnetic (permanent-magnet (cylinder 10mm 5mm) (remanence 1.45))))\n(body mark (shape (box 1 1 1)) (frame centre (at)))\n(assembly root (instance low disc) (instance high disc (at (move 0 0 (* 40 NO)))) (instance mark mark (at (move 0 0 20))))\n(magnetics bias (region (sphere 1mm) (frame-of root/mark centre)))\n";
    let simulated = format!("(def q (simulate 5))\n(assembly root (instance r (rig q)))\n(command root/r/s (* 1N {no}))");
    for (what, ask, text) in [
        ("a shape", vec!["effort"], rig(&format!("(select {no} {car} (move (box 30 10 10) 0 0 20))"), driven)),
        ("a load", vec!["effort"], rig(car, &format!("{driven}\n(load push root/r/s (force 0 0 (* 0.5N {no})))"))),
        ("a command", vec!["bounds", "--t", "1", "--target", "root/r/s"], rig(car, &simulated)),
        ("a command", vec!["effort"], rig(car, &simulated)),
        ("a load's region", vec!["topology"], bar.replace("NO", no)),
        ("a fluid's shape", vec!["flow", "--setup"], feed.replace("NO", no)),
        ("a magnet's place", vec!["magnetics"], magnet.replace("NO", no)),
    ] {
        let f = w.model("refused.ink", &text);
        let d = w.ink([ask[0], &f].iter().chain(&ask[1..])).err();
        assert!(s(&d["error"]["message"]).contains("stop unavailable"), "{what}, {ask:?}: {}", pretty(&d));
    }
}

#[test]
fn a_wire_that_hangs_from_a_simulated_part_does_not_simulate_it_without_end() {
    let w = Scratch::new("dyn-simulated-wire");
    // A 0.5 g block on a slide, hanging on a spring of 1 N/mm: 0.0005 kg x 9.81 m/s2 = 0.0049 N, so it gives 0.0049 mm.
    let model = |slide: &str, wire: &str, u: &str, rest: &str| {
        format!(
            concat!(
                "(import \"std\")\n(gravity 0 9.81m/s2 0)\n(t-span 0 1s)\n",
                "(body p (shape (box-bounds -2 2 -2 2 -4 0)) (attr mass 0.5g) (port e (at) (pins a) (lead 4)))\n",
                "(assembly (h (u 0))\n  (instance a p (at (rot-y 90)) (slide y u) (limits -2 2) {})\n  (instance b p (at (rot-y -90) (move 100 0 0)))\n  {})\n",
                "(assembly root (instance c (h {})))\n{}\n"
            ),
            slide, wire, u, rest
        )
    };
    let wire = "(wiring w (wire l a/e b/e (fep-wire 24) (length 130)))";
    let asked = "(springs)\n(require give (value (following-error root/c/a) < 1))";
    for (what, wire) in [("bare", ""), ("wired", wire)] {
        let f = w.model("sprung.ink", &model("(stiffness 1N/mm)", wire, "(/ t 1s)", asked));
        let d = w.ink(["require", &f, "--name", "give"]).ok();
        let give = claim(&d, "give");
        assert!(verdict(give) == "holds estimate" && close(n(&give["value"]), 0.0005 * 9.81, 0.03), "{what}: {}", pretty(give));
        w.ink(["interfere", &f]).ok();
    }
    // A coordinate that is simulated itself: no such wire is laid yet, which is a refusal and no crash.
    let f = w.model("falls.ink", &model("(effort-limits -1N 1N)", wire, "(simulate 1)", ""));
    let d = w.ink(["effort", &f]).err();
    assert!(s(&d["error"]["message"]).contains("is not proven bounded"), "{}", pretty(&d));
}

#[test]
fn spring_travel_leaves_only_the_released_joints_limits_open() {
    let w = Scratch::new("spring-travel");
    // Gravity adds 0.4905 mm to a 0.01 mm command.
    let src = r#"(import "std")
(gravity 0 9.81m/s2 0)
(t-span 0 1s)
(body block (shape (box 4 4 4)) (attr mass 0.5g))
(def drive (* 0.01 (/ t 1s)))
(assembly (axis (u 0))
  (instance a block (at) (slide y u) (limits -2 0.3) (speed-limits -1mm/s 1mm/s) (stiffness 0.01N/mm))
  OTHER)
(assembly root (instance h (axis drive)))
(springs)"#;
    let single = src.replace("OTHER", "");
    let f = w.model("travel.ink", &format!("{single}\n(require loaded (value (+ drive (following-error root/h/a)) <= 0.3))"));
    let d = w.ink(["require", &f]).ok();
    assert_eq!(claim(&d, "loaded")["status"], "fails", "{}", pretty(&d));
    // The rigid drive shares the released drive's command and limits. A reused
    // expression must still have its own verdict in an unfiltered run.
    let rigid = "(instance b block (at (move 10 0 0)) (slide y u) (limits -2 0.3) (speed-limits -1mm/s 1mm/s))";
    let f = w.model("shared.ink", &src.replace("OTHER", rigid));
    let d = w.ink(["require", &f, "--imports"]).ok();
    for kind in ["limits", "speed-limits"] {
        let a = claim(&d, &format!("{kind}:root/h/a"));
        assert_eq!(a["status"], "unknown", "{}", pretty(&d));
        assert!(a.to_string().contains("following-error root/h/a"));
        assert_eq!(claim(&d, &format!("{kind}:root/h/b"))["status"], "holds");
    }
    let named = w.model("named.ink", &single.replace("(axis (u 0))", "axis").replace("slide y u", "slide y drive").replace("(axis drive)", "axis"));
    let d = w.ink(["require", &named, "--name", "limits:axis/a"]).ok();
    assert_eq!(claim(&d, "limits:axis/a")["status"], "unknown");
    assert!(claim(&d, "limits:axis/a").to_string().contains("following-error root/h/a"));
    let over = w.model("over.ink", &single.replace("(* 0.01", "(* 2"));
    let d = w.ink(["require", &over, "--name", "*limits:root/h/a"]).ok();
    for name in ["limits:root/h/a", "speed-limits:root/h/a"] {
        assert_eq!(claim(&d, name)["status"], "fails");
    }
}

#[test]
fn spring_limits_follow_the_coupled_placement_of_a_shared_definition() {
    let w = Scratch::new("spring-coupled-travel");
    let src = r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly axle (instance drum b (at) (turn z 0) (limits -1 1)))
(assembly root
  (instance motor b (at) (turn z 0) (stiffness 20000N*mm))
  (instance left axle (at (move 100 0 0)))
  (instance right axle (at (move 200 0 0)))
  (relate motor left/drum (belt-drive 10 20 50N 0.95 (tensile-stiffness 1000N))))
(springs)"#;
    let f = w.model("belt.ink", &format!("{src}\n(require limits:root/motor (value 1 > 0))"));
    let d = w.ink(["require", &f]).ok();
    let row = claim(&d, "limits:axle/drum");
    assert_eq!(row["status"], "unknown");
    assert!(row.to_string().contains("following-error root/left/drum"));
    assert_eq!(claim(&d, "limits:root/motor")["status"], "holds");
    let bench = src.replace("assembly root", "assembly bench");
    let f = w.model("bench.ink", &format!("{bench}\n(assembly root (instance b b))"));
    let d = w.ink(["require", &f, "--name", "limits:axle/drum"]).ok();
    assert_eq!(claim(&d, "limits:axle/drum")["status"], "unknown");
    assert!(claim(&d, "limits:axle/drum").to_string().contains("bench/left/drum"));
}

#[test]
fn limits_in_an_unplaced_assembly_leave_a_rigid_frames_verdict_alone() {
    let w = Scratch::new("spring-unplaced-limit");
    let f = w.model(
        "unit.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly loose (instance a b (at) (slide x 0) (limits -1 1) (stiffness 1N/mm)))
(assembly root (instance b b (at (move 2 0 0))))
(springs)
(require fixed (value (nth (get (frame-of root/b) "origin") 0) > 1))"#,
    );
    let d = w.ink(["require", &f]).ok();
    assert_eq!(claim(&d, "limits:loose/a")["status"], "unknown");
    assert_eq!(claim(&d, "fixed")["status"], "holds");
}

#[test]
fn spring_clearance_keeps_a_commanded_clash_but_cannot_clear_a_gap() {
    let w = Scratch::new("spring-clearance");
    let src = r#"(import "std")
(gravity 0 9.81m/s2 0)
(t-span 0 1s)
(body block (shape (box 4 4 4)) (attr mass 0.5g))
(body stop (shape (box 2 2 2)) (attr mass 0.05g))
(assembly (axis (u 0))
  (instance a block (at) (slide y u) (limits -2 2) (stiffness 0.01N/mm)))
(assembly root
  (instance h (axis (* 0.01 (/ t 1s))))
  (instance stop stop (at (move 0 3.25 0))))
(springs)"#;
    let f = w.model("block.ink", src);
    let d = w.ink(["interfere", &f]).ok();
    assert_eq!(d["all_pairs_proven_clear"], false);
    assert_eq!(d["pairs"][0]["status"], "unknown");
    let proof = w.ink(["check", &f, "--stage", "proof"]).ok();
    assert_eq!(proof["verdict"], "incomplete");
    assert!(proof["not_checked"].to_string().contains("This file simulates springs"));
    let rigid = w.model("rigid.ink", &src.replace("(springs)", ""));
    assert_eq!(w.ink(["interfere", &rigid]).ok()["all_pairs_proven_clear"], true);
    let held = w.model("held.ink", &src.replace(" (stiffness 0.01N/mm)", ""));
    assert_eq!(w.ink(["interfere", &held]).ok()["all_pairs_proven_clear"], true);
    assert!(w.ink(["check", &f]).ok()["warnings"].to_string().contains("simulates springs"));
    let hit = w.model("hit.ink", &src.replace("(* 0.01 (/ t 1s))", "(+ 0.4905 (* 0.01 (/ t 1s)))"));
    assert_eq!(w.ink(["interfere", &hit]).ok()["overlapping_pairs"], 1);
    let close = w.ink(["distance", &hit, "root/h/a", "root/stop", "--min-clearance", "0", "--accuracy", "0.5"]).ok();
    assert_eq!(close["overlapping"], true);
    assert_eq!(close["clearance"]["status"], "unknown");
    let ask = w.model(
        "ask.ink",
        &format!(
            "{src}
(body envelope (shape (shape-of root/h/a)))
(require through-envelope (disjoint (shape-of envelope) (shape-of root/stop)))
(def here (get (frame-of root/h/a) \"origin\"))
(fn apart (a) (distance a (get (frame-of root/stop) \"origin\")))
(require centers (value (let ((o here)) (apart o)) > 3))
(require outside-stop (range (shape-of root/h/a) 0.1 100 (shape-of root/stop)))
(require gap (clearance (shape-of root/h/a) (shape-of root/stop) 0.1))
(require free (disjoint (shape-of root/h/a) (probe 0 2.25 0)))
(require placed (clearance (place (box 4 4 4) (frame-of root/h/a)) (shape-of root/stop) 0.1))"
        ),
    );
    let d = w.ink(["require", &ask]).ok();
    for n in ["gap", "free", "placed", "centers", "outside-stop", "through-envelope"] {
        assert_eq!(claim(&d, n)["status"], "unknown", "{}", pretty(&d));
    }
    assert_eq!(w.ink(["interfere", &f, "--min-clearance", "0.1"]).ok()["verdict"], "incomplete");
    for (gap, status) in [("0.1", "unknown"), ("1", "fails")] {
        let d = w.ink(["distance", &f, "root/h/a", "root/stop", "--min-clearance", gap]).ok();
        assert_eq!(d["clearance"]["status"], status, "{}", pretty(&d));
    }
    let keep = w.ink(["interfere", &f, "--target", "root/h/a", "--keepout-box", "away:4,4,4:6,6,6"]).ok();
    assert_eq!(keep["verdict"], "incomplete");
    let cable = w.model("cable.ink", &src.replace("3.25", "7.1").replace("(attr mass 0.05g)", "(attr flexible-cable true)"));
    let d = w.ink(["check", &cable, "--cable-clearance", "4"]).ok();
    assert_eq!(d["cable_clearance"]["findings"][0]["status"], "unknown", "{}", pretty(&d));
}

#[test]
fn spring_clearance_keeps_fixed_pairs_and_rigid_riders() {
    let w = Scratch::new("spring-riders");
    let f = w.model(
        "nested.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly cart (instance a b) (instance b b (at (move 5 0 0))))
(assembly (axis (u 0)) (instance inner cart (at) (slide y u) (stiffness 1N/mm)))
(assembly root
  (instance outer (axis (/ t 1s)) (at) (slide x (/ t 1s)))
  (instance stop b (at (move 10 0 0)))
  (instance wall b (at (move 20 0 0))))
(springs)"#,
    );
    let clear = |pair: &str| w.ink(["interfere", &f, "--target", pair]).ok()["all_pairs_proven_clear"].clone();
    assert_eq!(clear("root/outer/inner/a,root/outer/inner/b"), true);
    assert_eq!(clear("root/stop,root/wall"), true);
    assert_eq!(clear("root/outer/inner/a,root/stop"), false);
    let d = w.ink(["interfere", &f, "--min-clearance", "0.1"]).ok();
    assert_eq!(d["pairs_unchecked_by_springs"], 4, "{}", pretty(&d));
    assert_eq!(d["undecided_pairs"], 4);
    assert_eq!(d["min_clearance"]["undecided"], 4);
    assert_eq!(d["pairs"].as_array().unwrap().len(), 0);
    let d = w.ink(["distance", &f, "root/outer/inner/a", "root/outer/inner/b", "--min-clearance", "1"]).ok();
    assert_eq!(d["clearance"]["status"], "holds", "{}", pretty(&d));
}

#[test]
fn spring_clearance_distinguishes_a_distance_from_world_coordinates() {
    let w = Scratch::new("spring-distance");
    let src = r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly cart (instance a b) (instance b b (at (move 5 0 0))))
(assembly root (instance fixed cart) (instance slide cart (at) (slide x 0) (stiffness 1N/mm)))
(springs)
(require distance-on-cart (value (distance (get (frame-of root/slide/a) "origin") (get (frame-of root/slide/b) "origin")) > 4))
(require field-on-cart (range (shape-of root/slide/a) 1 10 (shape-of root/slide/b)))
(require moving (value (+ (nth (get (frame-of root/slide/a) "origin") 0) (nth (get (frame-of root/slide/b) "origin") 0)) > 4))
(require still (value (+ (nth (get (frame-of root/fixed/a) "origin") 0) (nth (get (frame-of root/fixed/b) "origin") 0)) > 4))"#;
    let f = w.model("cart.ink", src);
    let d = w.ink(["require", &f]).ok();
    for n in ["distance-on-cart", "field-on-cart", "still"] {
        assert_eq!(claim(&d, n)["status"], "holds", "{}", pretty(&d));
    }
    assert_eq!(claim(&d, "moving")["status"], "unknown", "{}", pretty(&d));
    let shadow = w.model("shadow.ink", &src.replace("(springs)", "(springs)\n(fn distance (a b) (+ (nth a 0) (nth b 0)))"));
    assert_eq!(claim(&w.ink(["require", &shadow]).ok(), "distance-on-cart")["status"], "unknown");
}

#[test]
fn spring_clearance_follows_a_local_seat_but_not_an_outer_move() {
    let w = Scratch::new("spring-seat");
    let f = w.model(
        "turn.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(body (bar (x 0)) (shape (box (+ x 1) 1 1)))
(body (rated (n 0)) (shape (box 1 1 1)) (attr rating n))
(assembly (axis (u 0))
  (instance rotor b (at) (turn z u) (stiffness 20000N*mm))
  (instance local b (at (move 8 0 0) (frame-of rotor)))
  (instance rated (rated u) (at (move 12 0 0) (frame-of rotor)))
  (instance outer b (at (frame-of rotor) (move 8 0 0)))
  (let ((width-add u) (alias width-add)) (instance bound (bar alias) (at (move 14 0 0) (frame-of rotor))))
  (for width-add (vec u) (instance looped (bar width-add) (at (move 16 0 0) (frame-of rotor))))
  (instance hidden (bar u) (at (move 10 0 0) (frame-of rotor))))
(assembly root (instance a (axis 0)))
(springs)"#,
    );
    for (part, clear) in [("local", true), ("rated", true), ("outer", false), ("hidden", false), ("bound", false), ("looped", false)] {
        let pair = format!("root/a/rotor,root/a/{part}");
        let d = w.ink(["interfere", &f, "--target", &pair]).ok();
        assert_eq!(d["all_pairs_proven_clear"], clear, "{part}: {}", pretty(&d));
    }
}

#[test]
fn spring_clearance_does_not_assume_a_coupled_assembly_is_fixed() {
    let w = Scratch::new("spring-belt");
    let f = w.model(
        "belt.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly (wheel (w 0)) (instance drum b (at) (turn z w)))
(assembly (axis (a 0))
  (instance motor b (at) (turn z a) (stiffness 20000N*mm))
  (instance wheel (wheel (/ a 2)) (at (move 100 0 0)))
  (relate motor wheel (belt-drive 10 20 50N 0.95)))
(assembly root (instance h (axis (/ t 1s))) (instance stop b (at (move 200 0 0))))
(springs)"#,
    );
    let d = w.ink(["interfere", &f, "--target", "root/h/wheel/drum,root/stop"]).ok();
    assert_eq!(d["pairs"][0]["status"], "unknown");
}

#[test]
fn spring_clearance_uses_the_assembly_being_checked() {
    let w = Scratch::new("spring-target");
    let unit = r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly (axis (u 0))
  (instance a b (at) (slide y u) (stiffness 1N/mm))
  (instance stop b (at (move 1.25 0 0))))
(springs)"#;
    w.model("unit.ink", unit);
    let bench = w.model("bench.ink", &format!("{unit}\n(assembly bench (instance h (axis (/ t 1s))))"));
    let proof = w.ink(["check", &bench, "--stage", "proof"]).ok();
    assert_eq!(proof["verdict"], "incomplete");
    assert!(proof["not_checked"].to_string().contains("This file simulates springs"));
    let outer = r#"(import "std")
(import "unit.ink" as m)
(t-span 0 1s)
(assembly root (instance h (m.axis (/ t 1s))))"#;
    let imported = w.model("imported.ink", outer);
    assert_eq!(w.ink(["interfere", &imported]).ok()["all_pairs_proven_clear"], true);
    let enabled = w.model("enabled.ink", &format!("{outer}\n(springs)"));
    for (file, target) in [(&bench, "axis"), (&enabled, "m.axis")] {
        let d = w.ink(["interfere", file, "--target", target]).ok();
        assert_eq!(d["pairs"][0]["status"], "unknown", "{}", pretty(&d));
    }
}

#[test]
fn spring_clearance_distinguishes_identical_commanded_fields() {
    let w = Scratch::new("spring-identical");
    let f = w.model(
        "copy.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(assembly root
  (instance fixed b (at))
  (instance sprung b (at) (slide y 0) (stiffness 1N/mm))
  (instance stop b (at (move 4 0 0))))
(springs)
(def moving (shape-of root/sprung))
(require rigid (disjoint (shape-of root/fixed) (shape-of root/stop)))
(require soft (disjoint moving (shape-of root/stop)))"#,
    );
    let d = w.ink(["require", &f]).ok();
    assert_eq!(claim(&d, "rigid")["status"], "holds");
    assert_eq!(claim(&d, "soft")["status"], "unknown");
}

#[test]
fn spring_clearance_does_not_assume_a_field_or_frame_is_fixed() {
    let w = Scratch::new("spring-field");
    let f = w.model(
        "belt.ink",
        r#"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(body (belt (x 0)) (shape (box (+ 1 x) 1 1)))
(assembly (axis (u 0))
  (instance a b (at) (slide y u) (stiffness 1N/mm))
  (instance b b (at (move 5 0 0)))
  (instance bar b (at (frame-of a) (frame-of b)))
  (instance tip b (frame-of bar))
  (instance span (belt u) (at (move 10 0 0))))
(assembly root (instance h (axis (/ t 1s))) (instance stop b (at (move 20 0 0))))
(springs)"#,
    );
    for target in ["root/h/tip,root/stop", "root/h/span,root/stop"] {
        let d = w.ink(["interfere", &f, "--target", target]).ok();
        assert_eq!(d["pairs"][0]["status"], "unknown", "{}", pretty(&d));
    }
}

#[test]
fn spring_clearance_neither_clears_a_seated_screw_nor_calls_it_a_clash() {
    let w = Scratch::new("spring-fastener");
    w.model("parts/fastener/T4762-M4x12.json", r#"{"family":"ISO4762","kind":"screw","geometry":{"size":"M4","length":12},"dimensions":{"d":4,"p":0.7,"dk":7,"b":12,"r":0.2}}"#);
    w.model(
        "parts/fastener/T4762-M4x12.ink",
        r#"(import "std")
(def record (read-json "T4762-M4x12.json"))
(body part (shape (min (extrude-z (circle-2d 3.5) 0 4) (extrude-z (circle-2d 2) -12 0.5))) (frame seat (at (rot-x 180))))"#,
    );
    let src = |plate: &str, screw: &str| {
        format!(
            r#"(import "std")
(import "parts/fastener/T4762-M4x12.ink" as m4)
(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.65) -11 1))) (frame hole (at)))
(body b (shape (box 1 1 1)))
(assembly root (instance plate plate {plate}) (instance screw m4.part {screw}) (instance block b (at (move 50 0 0)) (slide y 0) (stiffness 1N/mm)))
(t-span 0 1s)
(require fit (within-ratings root))"#
        )
    };
    // On its own spring, on a fixed plate's frame, on a sprung plate's frame.
    for (k, (plate, screw)) in
        [("", "(at) (slide z 0) (stiffness 1N/mm)"), ("", "(frame-of plate hole)"), ("(at) (slide z 0) (stiffness 1N/mm)", "(frame-of plate hole)")].into_iter().enumerate()
    {
        let rigid = w.model(&format!("rigid{k}.ink"), &src(plate, screw));
        assert_eq!(w.ink(["interfere", &rigid]).ok()["auto_fastener_contact_pairs"], 1);
        let f = w.model(&format!("sprung{k}.ink"), &format!("{}\n(springs)", src(plate, screw)));
        let d = w.ink(["interfere", &f, "--target", "root/plate,root/screw"]).ok();
        assert_eq!(d["overlapping_pairs"], 0, "{k}: {}", pretty(&d));
        assert_eq!(d["pairs"][0]["status"], if k == 0 { "unknown" } else { "holds" }, "{k}: {}", pretty(&d));
        let d = w.ink(["require", &f]).ok();
        assert_eq!(d["placement"]["clashes"].as_array().map_or(0, Vec::len), 0, "{k}: {}", pretty(&d));
        assert_ne!(d["verdict"], "passed", "{k}: {}", pretty(&d));
    }
    let plate = src("", "(frame-of plate hole)").replace("(body plate ", "(body (plate (width 19)) ").replace("(box 20", "(box width");
    for (i, child) in ["(plate 20)", "plate", "(plate (+ 18 2))"].iter().enumerate() {
        let model = plate.replace("instance plate plate", &format!("instance plate {child}"));
        for declared in [false, true] {
            let contact = if declared { "(contact plate screw (cylinder-z 2.1 30))" } else { "" };
            let model = model.replace("(instance block", &format!("{contact} (instance block"));
            let file = w.model(&format!("plate-{i}-{declared}.ink"), &format!("{model}\n(springs)"));
            let d = w.ink(["interfere", &file, "--target", "root/plate,root/screw"]).ok();
            assert_eq!(d["all_pairs_proven_clear"], true, "{}", pretty(&d));
            assert_eq!(d["auto_fastener_contact_pairs"], usize::from(!declared));
        }
    }
    let astray = w.model("astray.ink", &format!("{}\n(springs)", src("", "(at (move 4 0 0) (frame-of plate hole))")));
    assert_eq!(w.ink(["interfere", &astray, "--target", "root/plate,root/screw"]).ok()["overlapping_pairs"], 1);
}

#[test]
fn spring_clearance_covers_an_imported_assembly_nothing_places() {
    let w = Scratch::new("spring-unplaced");
    w.model(
        "unit.ink",
        r#"(import "std")
(body b (shape (box 1 1 1)))
(assembly axis
  (instance a b (at) (slide y 0) (stiffness 1N/mm))
  (instance stop b (at (move 1.25 0 0))))
(def m.b (shape-of axis/a))
(fn field-value () (shape-of m.b))"#,
    );
    let bench = w.model(
        "unused.ink",
        r#"(import "std")
(import "unit.ink" as m)
(t-span 0 1s)
(assembly root (for i (range 300) (instance s-$i m.b (at (move (* i 10) 0 0)))))
(springs)"#,
    );
    let proof = w.ink(["check", &bench, "--stage", "proof"]).ok();
    assert!(proof["checks"]["load"].get("spring_motion").is_none());
    let d = &proof["checks"]["clearance"];
    assert_eq!(d["pairs_apart_by_bounding_boxes"], 44850, "{}", pretty(d));
    assert_eq!(d["undecided_pairs"], 0);
    let src = r#"(import "std")
(import "unit.ink" as m)
(t-span 0 1s)
(assembly bench (instance s1 m.b (at)) (instance s2 m.b (at (move 10 0 0))))
(def moving (shape-of m.axis/a))
(require soft (disjoint moving (shape-of m.axis/stop)))
(require field (disjoint (m.field-value) (shape-of m.axis/stop)))
(require free (disjoint (shape-of m.axis/a) (probe 0 0.75 0)))"#;
    let rigid = w.model("rigid.ink", src);
    let f = w.model("sprung.ink", &format!("{src}\n(springs)"));
    for (file, status) in [(&rigid, "holds"), (&f, "unknown")] {
        let d = w.ink(["require", file]).ok();
        for n in ["soft", "free", "field"] {
            assert_eq!(claim(&d, n)["status"], status, "{}", pretty(&d));
        }
    }
    assert!(w.ink(["check", &f]).ok()["warnings"].to_string().contains("simulates springs"));
    for target in [None, Some("m.axis")] {
        let mut ask = vec!["check", &f, "--stage", "proof"];
        ask.extend(target.iter().flat_map(|t| ["--target", t]));
        let proof = w.ink(ask).ok();
        assert_ne!(proof["verdict"], "passed");
        assert!(proof["not_checked"].to_string().contains("simulates springs"), "{}", pretty(&proof));
    }
}

#[test]
fn spring_clearance_does_not_assume_a_belt_or_harness_is_fixed() {
    let w = Scratch::new("spring-made");
    let src = r##"(import "std")
(t-span 0 1s)
(body b (shape (box 1 1 1)))
(body wheel (shape (extrude-z (gt-pulley-teeth-2d 20 2 0) -3.5 3.5)))
(def pair (wire-bundle (cable-port (vec 0 40 12) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (vec 80 40 12) (vec -1 0 0) 4 (vec 0 1 0)) inf 2.5 .8 .35 8 (vec "#C42A1E" "#1C1D20")))
(assembly root
  (instance motor wheel (at) (turn z 0) (stiffness 20000N*mm))
  (instance far wheel (at (move 100 0 0)) (turn z 0))
  (instance stop b (at (move 50 0 0)))
  (instance wall b (at (move 50 -40 0)))
  (drive belt (timing-belt gt2-2mm 6) (pulley motor 20) (pulley far 20) (teeth 120) (attr density 1.31g/cm3))
  (harness loom (vec pair)))"##;
    let rigid = w.model("rigid.ink", src);
    let f = w.model("sprung.ink", &format!("{src}\n(springs)"));
    for (part, status) in [("root/belt", "unknown"), ("root/loom/wire-1", "unknown"), ("root/wall", "holds")] {
        let pair = format!("{part},root/stop");
        assert_eq!(w.ink(["interfere", &rigid, "--target", &pair]).ok()["all_pairs_proven_clear"], true, "{part}");
        let d = w.ink(["interfere", &f, "--target", &pair]).ok();
        assert_eq!(d["all_pairs_proven_clear"], status == "holds", "{part}: {}", pretty(&d));
    }
}
