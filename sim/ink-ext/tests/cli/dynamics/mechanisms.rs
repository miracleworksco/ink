use super::*;

fn notes_have(c: &Value, what: &[&str]) -> bool {
    c["notes"].as_array().is_some_and(|ns| ns.iter().any(|x| what.iter().all(|w| s(x).contains(w))))
}

// Analytical energy-balance peak: 9169.65 N mm.
const SLIDER_TIGHT: &str = r#"(import "std")
(gravity 0 0 0)
(t-span 0 0.1s)
(def r 40) (def l 120)
(fn bar (len) (move (box len 10 5) (/ len 2) 0 0))
(body crank (shape (bar r)) (attr density 7.85g/cm3))
(body rod (shape (bar l)) (attr density 7.85g/cm3))
(body piston (shape (box 20 20 80)) (attr mass 500g))
(fn bx (q) (* r (cos (deg->rad q))))
(fn by (q) (* r (sin (deg->rad q))))
(fn px (q) (+ (bx q) (sqrt (- (* l l) (square (by q))))))
(assembly (sc (q 0))
  (instance crank crank (at) (turn z q) (effort-limits -9150N*mm 9150N*mm))
  (instance rod rod (at (rot-z (rad->deg (atan2 (neg (by q)) (- (px q) (bx q))))) (move (bx q) (by q) 0)))
  (instance piston piston (at) (slide x (px q))))
(assembly root (instance m (sc (* 3600 (/ t 1s)))))
(load gas root/m/piston (force -200N 0 0))
"#;

#[test]
fn a_peak_between_the_steps_is_found_where_the_effort_turns_back() {
    let w = Scratch::new("dyn-slider-peak");
    let f = w.model("tight.ink", SLIDER_TIGHT);
    let peak = n(&w.ink(["effort", &f]).ok()["actuators"][0]["peak"]["effort"]);
    assert!(close(peak.abs(), 9169.65, 1e-6), "the peak {peak} against 9169.65");
    let c = claim(&w.ink(["require", &f]).ok(), "effort-limits:root/m/crank").clone();
    assert!(c["status"] == "fails" && n(&c["value"]) < -19.0, "the 9150 N mm limit: {}", pretty(&c));
}

const GEARBOX: &str = r#"(import "std")
(gravity 0 -9.81m/s2 0)
(t-span 0 2s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 1 20 0) -4 4) (cylinder-z 2 20)))
(body rotor (shape (cylinder-z 5 30)) (attr density 7.85g/cm3) (attr spin-inertia 5000g*mm2))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body g60 (shape (gear 60)) (attr density 7.85g/cm3))
(body g15 (shape (gear 15)) (attr density 7.85g/cm3))
(body g45 (shape (gear 45)) (attr density 7.85g/cm3))
(body arm (shape (move (box 150 10 6) 75 0 0)) (attr density 7.85g/cm3) (frame tip (at (move 150 0 0))))
(body block (shape (box 20 20 80)) (attr mass 500g))
(assembly mid (instance a g60) (instance b g15 (at (move 0 0 10))))
(assembly out (instance g g45 (at (move 0 0 10))) (instance arm arm (at (move 0 0 25))) (instance block block (at (move 0 0 25) (frame-of arm tip))))
(fn mid-angle (a) (mesh-turn 20 60 0 a))
(fn out-angle (a) (mesh-turn 15 45 0 (mid-angle a)))
(assembly (box9 (a 0))
  (instance m rotor (at (move 0 0 -30)) (turn z a) (effort-limits -300N*mm 300N*mm))
  (instance p pinion (at (move 0 0 30) (frame-of m)))
  (instance i mid (at (move 40 0 0)) (turn z (mid-angle a)))
  (instance o out (at (move 70 0 0)) (turn z (out-angle a)))
  (relate p i/a (gear-mesh 20 60 1 20 0 E))
  (relate i/b o/g (gear-mesh 15 45 1 20 0 E)))
(fn cyc (amp T) (* amp (- (/ (/ t 1s) T) (/ (sin (* 2 pi (/ (/ t 1s) T))) (* 2 pi)))))
(assembly root (instance g (box9 DRIVE)))
"#;

#[test]
fn losses_of_stages_in_series_multiply_either_way_power_flows() {
    let w = Scratch::new("dyn-gearbox-stages");
    let effort = |name: &str, e: &str, drive: &str| {
        let f = w.model(name, &GEARBOX.replace(" E)", &format!(" {e})")).replace("DRIVE", drive));
        let d = w.ink(["effort", &f, "--t", "1"]).ok();
        let tooth = |k: usize| d["couplings"][k]["tensions"].as_array().unwrap().iter().map(n).fold(0.0, f64::max);
        (n(&d["actuators"][0]["effort"]), [tooth(0), tooth(1)])
    };
    let (lift, lower) = ("(- (* 9 (cyc 90 2)) 1512)", "(* 9 (cyc -90 2))");
    let ((ideal_up, ideal_teeth), (lossy_up, teeth)) = (effort("up1.ink", "1", lift), effort("up.ink", "0.5", lift));
    assert!(close(ideal_up, 787.73 / 9.0, 1e-3), "the ideal lift {ideal_up}");
    assert!(close(lossy_up, ideal_up / 0.25, 1e-9), "lifting through two 0.5 meshes: {lossy_up} against {}", ideal_up / 0.25);
    assert!(close(teeth[0], ideal_teeth[0] / 0.5, 1e-9), "lifting, the first mesh passes the second's loss: {teeth:?} against {ideal_teeth:?}");
    assert!(close(teeth[1], ideal_teeth[1], 1e-9), "and the second its ideal tooth force: {teeth:?} against {ideal_teeth:?}");
    let ((ideal_down, ideal_teeth), (lossy_down, teeth)) = (effort("down1.ink", "1", lower), effort("down.ink", "0.5", lower));
    assert!(ideal_down > 0.0 && close(lossy_down, ideal_down * 0.25, 1e-9), "lowering through two 0.5 meshes: {lossy_down} against {}", ideal_down * 0.25);
    assert!(close(teeth[1], ideal_teeth[1] * 0.5, 1e-9), "lowering, the second mesh passes 0.5: {teeth:?} against {ideal_teeth:?}");
    assert!(close(teeth[0], ideal_teeth[0] * 0.25, 1e-9), "and the first 0.25: {teeth:?} against {ideal_teeth:?}");
    let f = w.model("claim.ink", &GEARBOX.replace(" E)", " 0.5)").replace("DRIVE", lift));
    let c = claim(&w.ink(["require", &f, "--t", "1"]).ok(), "effort-limits:root/g/m").clone();
    assert!(c["status"] == "fails" && close(n(&c["value"]), 300.0 - lossy_up, 1e-9), "the 300 N mm limit: {}", pretty(&c));
}

#[test]
fn a_mesh_written_output_first_is_charged_where_power_enters() {
    let w = Scratch::new("dyn-gearbox-reversed");
    let first = GEARBOX.replace("(relate p i/a (gear-mesh 20 60 1 20 0 E))", "(relate i/a p (gear-mesh 60 20 1 20 0 E))");
    let second = GEARBOX.replace("(relate i/b o/g (gear-mesh 15 45 1 20 0 E)))", "(relate o/g i/b (gear-mesh 45 15 1 20 0 E)))");
    assert!(first != GEARBOX && second != GEARBOX);
    let effort = |name: &str, text: &str, e: &str, drive: &str| {
        let f = w.model(name, &text.replace(" E)", &format!(" {e})")).replace("DRIVE", drive));
        n(&w.ink(["effort", &f, "--t", "1"]).ok()["actuators"][0]["effort"])
    };
    let (lift, lower) = ("(- (* 9 (cyc 90 2)) 1512)", "(* 9 (cyc -90 2))");
    let (up, down) = (effort("up1.ink", GEARBOX, "1", lift), effort("down1.ink", GEARBOX, "1", lower));
    for (k, text) in [("first", &first), ("second", &second)] {
        let got = effort(&format!("{k}-up.ink"), text, "0.5", lift);
        assert!(close(got, up / 0.25, 1e-9), "{k} reversed, lifting: {got} against {}", up / 0.25);
        let got = effort(&format!("{k}-down.ink"), text, "0.5", lower);
        assert!(close(got, down * 0.25, 1e-9), "{k} reversed, lowering: {got} against {}", down * 0.25);
    }
}

const FOUR_BAR_PIN: &str = r#"(import "std")
(gravity 0 -9.81m/s2 0)
(t-span 0 1s)
(def ga 100) (def la 30) (def lb 90) (def lc 70)
(fn bar (l) (move (box l 10 5) (/ l 2) 0 0))
(body crank (shape (bar la)) (attr density 7.85g/cm3))
(body coupler (shape (bar lb)) (attr density 7.85g/cm3) (frame mid (at (move (/ lb 2) 0 0))))
(body rocker (shape (bar lc)) (attr density 7.85g/cm3) (frame tip (at (move lc 0 0))))
(fn pin-b (q) (vec (* la (cos (deg->rad q))) (* la (sin (deg->rad q)))))
(fn pin-c (q)
  (let ((b (pin-b q)) (dx (- ga (nth b 0))) (dy (neg (nth b 1)))
        (d (sqrt (+ (* dx dx) (* dy dy))))
        (a2 (/ (+ (* lb lb) (neg (* lc lc)) (* d d)) (* 2 d)))
        (h (sqrt (- (* lb lb) (* a2 a2)))))
    (vec (+ (nth b 0) (* a2 (/ dx d)) (* -1 h (/ dy d)))
         (+ (nth b 1) (* a2 (/ dy d)) (* h (/ dx d))))))
(fn coupler-deg (q) (let ((b (pin-b q)) (c (pin-c q))) (rad->deg (atan2 (- (nth c 1) (nth b 1)) (- (nth c 0) (nth b 0))))))
(fn rocker-deg (q) (let ((c (pin-c q))) (rad->deg (atan2 (nth c 1) (- (nth c 0) ga)))))
(assembly (fourbar (q 0))
  (instance crank crank (at) (turn z q) (effort-limits -2000N*mm 2000N*mm))
  (instance coupler coupler (at (rot-z (coupler-deg q)) (move (nth (pin-b q) 0) (nth (pin-b q) 1) 0)))
  (instance rocker rocker (at (rot-z (rocker-deg q)) (move ga 0 0))))
(assembly root (instance m (fourbar (* 360 (/ t 1s)))))
(load push root/m/coupler (force 0 -50N 0) (at (frame-of root/m/coupler mid)))
(def d (reaction root/m/rocker))
(require pivot-d (value (len2 (nth d 0) (nth d 1)) < 5N))
"#;

#[test]
fn a_part_placed_by_t_through_no_coordinate_is_held_by_nothing_declared() {
    let w = Scratch::new("dyn-four-bar-pin-t");
    let text = FOUR_BAR_PIN
        .replace("\n  (instance rocker rocker (at (rot-z (rocker-deg q)) (move ga 0 0))))", ")")
        .replace(
            "(assembly root (instance m (fourbar (* 360 (/ t 1s)))))",
            "(assembly root (instance m (fourbar (* 360 (/ t 1s)))) (instance rocker rocker (at (rot-z (rocker-deg (* 360 (/ t 1s)))) (move ga 0 0))))",
        )
        .replace("(def d (reaction root/m/rocker))", "(def d (reaction root/rocker))");
    assert!(text.contains("(instance rocker rocker (at (rot-z (rocker-deg (* 360 (/ t 1s))))") && !text.contains("root/m/rocker") && !text.contains("(rocker-deg q)"), "{text}");
    let f = w.model("t.ink", &text);
    for span in [&["--t", "0.25"][..], &[]] {
        let mut args = vec!["require", f.as_str()];
        args.extend(span);
        let d = w.ink(args).ok();
        let c = claim(&d, "pivot-d");
        let why = s(&c["unavailable"]);
        assert!(verdict(c) == "unknown" && why.contains("root/rocker") && why.contains("driven_by_nothing"), "{span:?}: {}", pretty(c));
        let e = claim(&d, "effort-limits:root/m/crank");
        assert!(notes_have(e, &["root/rocker", "driven_by_nothing"]), "{span:?}: {}", pretty(e));
    }
}

#[test]
fn a_linkages_pivot_reaction_summing_its_pins_push_is_unknown() {
    let w = Scratch::new("dyn-four-bar-pin");
    let joint = FOUR_BAR_PIN.replace("(instance rocker rocker (at (rot-z (rocker-deg q)) (move ga 0 0)))", "(instance rocker rocker (at (move ga 0 0)) (turn z (rocker-deg q)))");
    assert_ne!(joint, FOUR_BAR_PIN);
    for (name, text) in [("formula.ink", FOUR_BAR_PIN), ("joint.ink", joint.as_str())] {
        let f = w.model(name, text);
        for span in [&["--t", "0.25"][..], &[]] {
            let mut args = vec!["require", f.as_str()];
            args.extend(span);
            let d = w.ink(args).ok();
            let c = claim(&d, "pivot-d");
            let why = s(&c["unavailable"]);
            assert!(verdict(c) == "unknown" && why.contains("root/m/coupler") && why.contains("moves_with"), "{name} {span:?}: {}", pretty(c));
            assert!(d["all_yes"] != true, "{name} {span:?}: {}", pretty(&d));
        }
    }
}

#[test]
fn a_carriages_share_says_where_its_slides_drive_pulls_unless_a_belt_is_coupled() {
    let w = Scratch::new("dyn-reaction-carriage");
    let car = fixture("dynamics/carriage.ink");
    let f = w.model(
        "carriage.ink",
        &format!(
            concat!(
                "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n(import \"{car}\" as car)\n",
                "(body block (shape (box 50 50 50)) (attr mass 1500g))\n",
                "(assembly (axis (s 0)) (instance rail car.rail) (instance c car.carriage (frame-of rail) (slide x s) (effort-limits -100N 100N))\n",
                "  (instance block block (at (move 0 100 33) (frame-of c))))\n",
                "(assembly root (instance a (axis (+ 150 (* 50 (sin (* 360deg/s t)))))))\n",
                "(require static (value (carriage-static-ratio (nth (reaction root/a/c (by root/a/c)) 0) car.spec) < 0.5))\n"
            ),
            car = car
        ),
    );
    let c = claim(&w.ink(["require", &f, "--t", "0.25"]).ok(), "static").clone();
    assert!(verdict(&c) == "holds estimate" && notes_have(&c, &["slide's drive is taken along its axis"]), "{}", pretty(&c));
    let raw = w.model("carriage-turned.ink", &std::fs::read_to_string(&f).unwrap().replace("< 0.5))", "> 0.5))"));
    let c = claim(&w.ink(["require", &raw, "--t", "0.25"]).any(), "static").clone();
    assert!(close(n(&c["value"]), 1471.5 / 38220.0, 1e-6), "{}", pretty(&c));
    let b = w.model(
        "carriage-belt.ink",
        &format!(
            concat!(
                "(import \"std\")\n(gravity 0 0 0)\n(t-span 0 1s)\n(import \"{car}\" as car)\n",
                "(body drum (shape (cylinder-z 10 8)) (attr density 7.85g/cm3))\n",
                "(assembly (axis (s 0)) (instance rail car.rail) (instance c car.carriage (frame-of rail) (slide x s))\n",
                "  (instance d drum (at (rot-x -90) (move -200 0 30) (frame-of rail)) (turn z (rad->deg (/ s -10))) (effort-limits -1e4N*mm 1e4N*mm))\n",
                "  (relate d c (belt-span (vec (+ (get (frame-of rail) \"origin\") (vec -200 0 20)) (+ (get (frame-of c) \"origin\") (vec 0 0 20))) 0 0.95)))\n",
                "(assembly root (instance a (axis (+ 150 (* 10 (/ t 1s))))))\n(load drag root/a/c (force 100N 0 0))\n",
                "(require pitch (value (abs (nth (nth (reaction root/a/c (by root/a/c)) 0) 4)) > 0))\n",
                "(require pull (value (nth (tension root/a/d root/a/c) 0) > 0))\n"
            ),
            car = car
        ),
    );
    let d = w.ink(["require", &b, "--t", "0.25"]).ok();
    assert!(verdict(claim(&d, "pitch")) == "holds estimate" && verdict(claim(&d, "pull")) == "holds estimate", "{}", pretty(&d));
    let d = w.ink(["require", &w.model("carriage-belt-turned.ink", &std::fs::read_to_string(&b).unwrap().replace(") > 0))", ") < 0))")), "--t", "0.25"]).any();
    let (pitch, pull) = (claim(&d, "pitch"), claim(&d, "pull"));
    let e = w.ink(["effort", &b, "--t", "0.25"]).ok();
    let (drum, joint) = (by(&e["actuators"], "path", "root/a/d"), by(&e["reactions"], "path", "root/a/d"));
    // Sliding steadily under 100 N, the carriage is held by its belt alone: 100 N, 20 mm up. The drum's 5% of friction is
    // in its own bearing, and no moment on the carriage's guide.
    assert!(
        close(n(&pitch["value"]), 2000.0, 1e-9)
            && close(n(&pull["value"]), 100.0, 1e-9)
            && !notes_have(pitch, &["slide's drive"])
            && close(n(&drum["effort"]), n(&joint["moment"][2]), 1e-6)
            && n(&drum["effort"]).abs() > 900.0,
        "{}\n{}\ndrum {}\njoint {}",
        pretty(pitch),
        pretty(pull),
        pretty(drum),
        pretty(joint)
    );
}

#[test]
fn a_couplings_tensions_over_the_span_give_the_bound_of_a_departure_read_round() {
    let w = Scratch::new("dyn-coupling-bound");
    let f = w.model(
        "belt.ink",
        &format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s) (import "{ROOT}/tests/fixtures/dynamics/bearing.ink" as brg)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body disc (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body holed (shape (subtract (cylinder-z 20 6) (move (cylinder-z 6 10) 12 0 0))) (attr density 7.85g/cm3))
(body shaft (shape (move (cylinder-z 4 120) 0 0 60)) (attr density 7.85g/cm3))
(assembly (motor (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -4000N*mm 4000N*mm))
  (instance pulley disc (at (move 0 0 110) (frame-of rotor))))
(assembly spindle (instance shaft shaft) (instance pulley holed (at (move 0 0 110))))
(assembly (drive (a 0))
  (instance m (motor a))
  (instance b1 brg.bearing (at (move 100 0 10)))
  (instance b2 brg.bearing (at (move 100 0 70)))
  (instance s spindle (at (move 100 0 0)) (turn z a))
  (relate m/pulley s/pulley (belt-drive 20 20 100N 0.85)))
(assembly root (instance d (drive (* 36000 (/ t 1s)))))"#
        ),
    );
    let d = w.ink(["effort", &f]).ok();
    let c = &d["couplings"][0];
    let moment = 7.85e-3 * PI * 36.0 * 6.0 * 12.0 * 9.81e-3;
    let band = 2.0 * moment * 1.15 / 40.0;
    assert!(close(n(&c["bound"]), band, 0.1) && n(&c["bound"]) >= band * (1.0 - 1e-6), "want {band}: {}", pretty(c));
}

#[test]
fn unknown_pretension_withholds_loads_but_keeps_speed_and_independent_effort() {
    let w = Scratch::new("dyn-belt-unknown");
    let f = w.model(
        "installed.ink",
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body wheel (shape (box 20 20 5)) (attr density 2.7g/cm3))
(assembly (axis (a 0) (b 0))
  (instance m wheel (at) (turn z a) (effort-limits -500N*mm 500N*mm))
  (instance out wheel (at (move 100 0 0)) (turn z a))
  (relate m out (belt-drive 10 10 "unknown" 1))
  (instance other wheel (at (move 0 100 0)) (turn z b) (effort-limits -500N*mm 500N*mm)))
(assembly root (instance d (axis (* 360deg/s t) (* -180deg/s t))))
(load brake root/d/out (torque 0 0 -100N*mm))
(load drag root/d/other (torque 0 0 200N*mm))
(require pull (value (nth (tension root/d/m root/d/out) 0) < 1000N))
(require bearing (value (nth (reaction root/d/m) 0) < 1000N))
(require rms (value (effort-rms root/d/m) < 500N*mm))"#,
    );
    for e in [w.ink(["effort", &f, "--t", "0"]).ok(), w.ink(["effort", &f]).ok()] {
        let motor = by(&e["actuators"], "path", "root/d/m");
        let other = by(&e["actuators"], "path", "root/d/other");
        let at = |j: &Value, key: &str| j[key].as_f64().or_else(|| j["peak"][key].as_f64());
        assert_eq!(at(motor, "rate"), Some(360.0));
        assert!(at(motor, "effort").is_none() && motor["rms"].is_null() && s(&motor["lacks"]).contains("pretension"), "{}", pretty(motor));
        let coordinate = by(&e["coordinates"], "name", "d.a");
        assert!(at(coordinate, "effort").is_none() && s(&coordinate["lacks"]).contains("pretension"), "{}", pretty(coordinate));
        assert!(close(at(other, "effort").unwrap(), -200.0, 1e-9), "{}", pretty(other));
        let belt = &e["couplings"][0];
        assert!(belt["tensions"].is_null() && belt["peak"].is_null() && belt["refused"].to_string().contains("pretension"), "{}", pretty(belt));
        let bearing = by(&e["reactions"], "path", "root/d/m");
        assert!(bearing["force"].is_null() && bearing["refused"].to_string().contains("pretension"), "{}", pretty(bearing));
    }
    let d = w.ink(["require", &f]).any();
    assert_eq!(d["all_yes"], false);
    for name in ["pull", "bearing", "rms", "effort-limits:root/d/m"] {
        let c = claim(&d, name);
        assert!(c["status"] == "unknown" && c.to_string().contains("pretension"), "{name}: {}", pretty(c));
    }
    let other = claim(&d, "effort-limits:root/d/other");
    assert_eq!(verdict(other), "holds estimate", "{}", pretty(other));
    assert!(s(&other["motion"]["basis"]).contains("within its limits at every moment of the span"), "{}", pretty(other));

    let crossed = std::fs::read_to_string(&f).unwrap().replace("(turn z a))", "(turn z (neg a)))");
    let bad = w.model("crossed.ink", &crossed);
    let e = w.ink(["effort", &bad, "--t", "0"]).ok();
    let mismatch = "does not match the joints' motion";
    for row in [by(&e["actuators"], "path", "root/d/m"), by(&e["reactions"], "path", "root/d/m"), &e["couplings"][0]] {
        assert!(row["lacks"].is_null() && row["refused"].to_string().contains(mismatch), "{}", pretty(row));
    }
    let d = w.ink(["require", &bad]).any();
    for name in ["pull", "bearing", "rms", "effort-limits:root/d/m"] {
        let c = claim(&d, name);
        assert!(c.to_string().contains(mismatch) && !c.to_string().contains("unknown installed pretension"), "{name}: {}", pretty(c));
    }
}

/// One `(drive ...)` is its runs' couplings (std.ink, drives): a carriage on a loop round a motor's pulley and an
/// idler, each run a belt-span at the tension stated. At rest every run carries it; the belt's own body lies on
/// its runs, so no reaction is refused for it.
#[test]
fn a_drives_runs_are_couplings_at_its_tension() {
    let w = Scratch::new("drive-couplings");
    let f = w.model(
        "drive.ink",
        concat!(
            "(import \"std\")\n(gravity 0 0 -9.81m/s2)\n(t-span 0 1s)\n",
            "(fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10)))\n",
            "(body p20 (shape (wheel 20)) (attr density 2.7g/cm3))\n(body slab (shape (box 16 16 7)) (attr density 2.7g/cm3))\n",
            "(def r (sync-pitch-r 2 20))\n",
            "(assembly (axis (a 0))\n  (instance motor p20 (at) (turn z (neg (* (/ 180 pi) a))) (effort-limits -400N*mm 400N*mm))\n",
            "  (instance far p20 (at (move 180 0 0)))\n  (instance carriage slab (at (move 60 20 0)) (slide x (* a r)))\n",
            "  (drive belt (timing-belt gt2-2mm 6) (pulley motor 20) (pulley far 20) (clamp carriage (vec 0 (- r 20) 0))\n",
            "    (teeth 200) (tension 15lbf 0.95) (attr density 1.31g/cm3)))\n",
            "(assembly root (instance axis (axis (* 0.5 (/ t 1s)))))\n",
            "(require closes (value (abs (- (nth (tension root/axis/motor root/axis/far) 0) 15lbf)) < 0.01N))\n"
        ),
    );
    let e = w.ink(["effort", &f, "--t", "0.5"]).ok();
    let couplings: Vec<&str> = e["couplings"].as_array().unwrap().iter().map(|c| c["relation"].as_str().unwrap()).collect();
    assert_eq!(
        couplings,
        ["root/axis/carriage~root/axis/motor (belt-span)", "root/axis/motor~root/axis/far (belt-span)", "root/axis/far~root/axis/carriage (belt-span)"],
        "a held loop's runs, from its clamp round to its clamp: {}",
        pretty(&e)
    );
    for c in e["couplings"].as_array().unwrap() {
        // A constant-speed traverse: each run at the 15 lbf it was installed at.
        assert!(close(n(&c["tensions"][0]), 66.7233242289075, 1e-4) && c.get("unseparated").is_none(), "{}", pretty(c));
    }
    assert!(e["reactions"].as_array().unwrap().iter().all(|r| r.get("refused").is_none()), "the belt lies on its runs: {}", pretty(&e));
    let d = w.ink(["require", &f, "--t", "0.5"]).ok();
    assert!(verdict(claim(&d, "closes")).starts_with("holds"), "{}", pretty(&d));
}

/// A roller chain's runs are couplings on its mean line (std.ink, drives): a motor's 16 tooth sprocket turning a
/// 32 tooth one that carries a bar off its axis. The run the load pulls on carries it all, the other none, and
/// the motor's torque is that pull at its sprocket's teeth times the pitch over 2 pi: the ratio is the teeth's.
/// The chain is given a hundredth of its mass: its own weight, hung on the wraps either side, loads the tight run too.
/// Its connecting link, a part riding it, is the chain's own where the wheels' reactions are asked.
#[test]
fn a_chains_tight_run_carries_its_load_and_its_slack_run_none() {
    let w = Scratch::new("drive-chain-couplings");
    let f = w.model(
        "chain.ink",
        concat!(
            "(import \"std\")\n(gravity 0 -9.81m/s2 0)\n(t-span 0 1s)\n",
            "(fn wheel (n) (subtract (extrude-z (roller-sprocket-2d ANSI-25 n) -1.397 1.397) (cylinder-z 3 10)))\n",
            "(body s16 (shape (wheel 16)) (attr density 7.85g/cm3))\n(body s32 (shape (wheel 32)) (attr density 7.85g/cm3))\n",
            "(body bar (shape (move (box 60 8 8) 40 0 8)) (attr density 7.85g/cm3))\n",
            "(body link (shape (move (roller-chain-plates ANSI-25 1) 3.175 0 0)) (attr density 0.06g/cm3))\n",
            "(def c (roller-chain-center-distance ANSI-25 16 32 48))\n",
            "(assembly (stage (a 0))\n  (instance motor s16 (at) (turn z (* (/ 180 pi) a)) (effort-limits -2N*m 2N*m))\n",
            "  (instance driven s32 (at (move c 0 0)))\n",
            "  (drive chain (chain ANSI-25) (sprocket motor 16) (sprocket driven 32) (links 48)\n",
            "    (advance (* a (sync-pitch-r 6.35 16))) (tension 0N 1) (connecting-link link) (attr density 0.06g/cm3))\n",
            "  (instance load bar (frame-of driven)))\n",
            "(assembly root (instance stage (stage (* 0.4 (/ t 1s)))))\n"
        ),
    );
    let e = w.ink(["effort", &f, "--t", "0.5"]).ok();
    let couplings: Vec<&str> = e["couplings"].as_array().unwrap().iter().map(|c| c["relation"].as_str().unwrap()).collect();
    assert_eq!(couplings, ["root/stage/motor~root/stage/driven (chain-span)", "root/stage/driven~root/stage/motor (chain-span)"], "{}", pretty(&e));
    let tensions: Vec<f64> = e["couplings"].as_array().unwrap().iter().map(|c| n(&c["tensions"][0])).collect();
    let (tight, slack) = (tensions[0].max(tensions[1]), tensions[0].min(tensions[1]));
    assert!(slack == 0.0 && tight > 0.05, "the slack run carries nothing: {tensions:?}");
    // The motor's torque over 16 pitches a turn, with nothing lost.
    let effort = n(&e["actuators"][0]["effort"]).abs();
    let mean_r = 16.0 * 6.35 / std::f64::consts::TAU;
    assert!(close(tight * mean_r, effort, 1e-2 * effort), "{tight} N at {mean_r} mm against {effort} N*mm");
    // The bar: 60 x 8 x 8 mm of steel, 40 mm out on a sprocket turning half as fast, its weight's moment halved at the motor.
    let (bar, turned) = (7.85e-3 * 60.0 * 8.0 * 8.0 * 1e-3 * 9.81 * 40.0, n(&e["coordinates"][0]["value"]));
    assert!(effort <= 0.5 * bar * 1.03 && turned == 0.2, "{effort} N*mm for a bar of {bar} N*mm at most, the motor {turned} rad round");
    assert!(e["actuators"][0].get("refused").is_none() && e["reactions"].as_array().unwrap().iter().all(|r| r.get("refused").is_none()), "{}", pretty(&e));
    assert!(e["couplings"].as_array().unwrap().iter().all(|c| c.get("unseparated").is_none()), "the link rides the chain: {}", pretty(&e));
}

/// Two tendons pulling one joint against each other (std.ink, drives): a motor's drum winds one in as it pays
/// the other out, each ending on the drum and on the joint's pulley. Installed at 20 N, they share the bar's
/// weight: their tensions differ by its moment over the pulley's radius, and sum to twice what they were
/// installed at.
#[test]
fn two_tendons_pulling_against_each_other_share_a_joints_load_about_their_pretension() {
    let w = Scratch::new("drive-tendons");
    let f = w.model(
        "pair.ink",
        concat!(
            "(import \"std\")\n(gravity 0 -9.81m/s2 0)\n(t-span 0 1s)\n",
            "(body drum (shape (subtract (cylinder-z 9 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n",
            "(body pulley (shape (subtract (cylinder-z 12 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))\n",
            "(body bar (shape (move (box 100 10 10) 70 0 12)) (attr density 2.7g/cm3))\n",
            "(def rd 9.3) (def rj 12.3)\n",
            "(assembly (wrist (a 0))\n  (instance drum drum (at) (turn z a) (effort-limits -1N*m 1N*m))\n",
            "  (instance pulley pulley (at (move 80 0 0)) (turn z (* (/ rd rj) a)))\n  (instance hand bar (frame-of pulley))\n",
            "  (drive flexor (tendon 0.6 wire-rope-7x19) (anchor drum (vec -9 0 0)) (capstan drum -9) (capstan pulley -12) (anchor pulley (vec 12 0 0))\n",
            "    (tension 20N 1) (attr density 7.85g/cm3))\n",
            "  (drive extensor (tendon 0.6 wire-rope-7x19) (anchor drum (vec -9 0 0)) (capstan drum 9) (capstan pulley 12) (anchor pulley (vec 12 0 0))\n",
            "    (tension 20N 1) (attr density 7.85g/cm3)))\n",
            "(assembly root (instance wrist (wrist (* 40 (- (* 2 (/ t 1s)) 1)))))\n"
        ),
    );
    // Each keeps its length as the drum winds 9.3 mm a radian and the pulley turns 12.3.
    let d = w.ink(["require", &f]).ok();
    for name in ["drive:root/wrist/flexor/closure", "drive:root/wrist/extensor/closure"] {
        assert!(verdict(claim(&d, name)).starts_with("holds"), "{name}: {}", pretty(&d));
    }
    let e = w.ink(["effort", &f, "--t", "0.5"]).ok();
    let t: Vec<f64> = e["couplings"].as_array().unwrap().iter().map(|c| n(&c["tensions"][0])).collect();
    assert_eq!(t.len(), 2, "a run each, drum to pulley: {}", pretty(&e));
    assert!(e["couplings"].as_array().unwrap().iter().all(|c| c["relation"].as_str().unwrap().ends_with("(cable-span)")), "{}", pretty(&e));
    // The bar: 100 x 10 x 10 mm of aluminium, 27 g, 70 mm out, level at t = 0.5 s.
    let moment = 0.027 * 9.81 * 70.0;
    assert!(close(t[0] + t[1], 40.0, 0.05) && close((t[0] - t[1]).abs() * 12.3, moment, 0.03 * moment), "{t:?} against a moment of {moment} N*mm");
    // The same tension difference acts at the motor drum. Pretension cancels.
    let torque = n(&e["actuators"][0]["effort"]).abs();
    assert!(close(torque, (t[0] - t[1]).abs() * 9.3, 0.03), "{torque} N*mm for {t:?} N at 9.3 mm");
    assert!(t[0] > t[1], "the flexor, over the top, holds the bar up: {t:?}");
    assert!(e["actuators"][0].get("refused").is_none(), "{}", pretty(&e));
}
