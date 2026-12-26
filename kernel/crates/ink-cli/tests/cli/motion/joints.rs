use super::*;

#[test]
fn a_block_sliding_on_a_grooved_rail_holds_and_a_stop_in_its_travel_is_found() {
    let s = Scratch::new("motion-rail");
    let rail = r#"(import "std")
(t-span 0 2s)
(def section (subtract (move (rect-2d 12 8) 0 4 0) (mirror-union-x (move (circle-2d 1) 6.5 5 0))))
(body rail (shape (min (subtract (extrude-x section 0 200) (pattern-linear (move (cylinder-z 1.5 20) 12.5 0 4) 8 25 0 0)) STOP)))
(body block (shape (min (subtract (move (box 30 20 8) 15 0 6) (extrude-x (- (move (rect-2d 12 8) 0 4 0) 0.2) -1 31)) (extrude-x (mirror-union-x (move (circle-2d RIDGE) 6.5 5 0)) 0 30))))
(assembly root (instance r rail) (instance b block (at) (slide x (* 40mm/s t))))
"#;
    let slide = |name: &str, stop: &str, ridge: &str| row(s.ink(["interfere", &s.model(name, &rail.replace("STOP", stop).replace("RIDGE", ridge))]));
    let nowhere = "(move (box 1 1 1) 0 0 -50)";
    let (clear, fat) = (slide("slide.ink", nowhere, "0.7"), slide("slide-fat.ink", nowhere, "1.3"));
    assert!(verdict(&clear) == "holds" && verdict(&fat) == "fails", "{}\n{}", pretty(&clear), pretty(&fat));
    let (hit, past) = (slide("slide-stop.ink", "(move (box 4 12 14) 60 0 7)", "0.7"), slide("slide-past.ink", "(move (box 4 12 14) 115 0 7)", "0.7"));
    assert!(verdict(&hit) == "fails" && (num(&hit["witness"][0]) - 60.0).abs() < 3.0 && verdict(&past) == "holds", "{}\n{}", pretty(&hit), pretty(&past));
}

const SHAFT: &str = r#"(import "std")
(t-span 0 1s)
(body shaft (shape (min (max (cylinder-z R 40) (- x 3.5)) (move (cylinder-z 8 4) 0 0 17))))
(body block (shape (subtract (box 20 20 10) (cylinder-z 4.3 12))))
(assembly root (instance blk block) (instance s shaft (at) (turn z (* 360deg/s t))))
"#;

#[test]
fn a_d_shaft_turning_in_its_bore_holds_and_one_too_fat_fails() {
    let s = Scratch::new("motion-dshaft");
    let [fits, fat] = ["4", "4.6"].map(|r| row(s.ink(["interfere", &s.model(&format!("dshaft-{r}.ink"), &SHAFT.replace("R", r))])));
    assert!(verdict(&fits) == "holds" && fits["motion"]["how"] == "t ranged" && verdict(&fat) == "fails", "{}\n{}", pretty(&fits), pretty(&fat));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to joints, placements or interfere's t-ranged proof")]
fn a_d_shaft_placed_off_its_joints_axis_as_cad_places_one_holds() {
    let s = Scratch::new("motion-dshaft-cad");
    let cad = SHAFT
        .replace("(instance s shaft (at)", "(instance s line (at)")
        .replace("(assembly root", "(assembly line (instance s shaft (at (rot 1 0 0 0.00003) (move OFF 0 0))))\n(assembly root")
        .replace("R", "4");
    let [near, far] = ["0.0025", "0.02"].map(|o| row(s.ink(["interfere", &s.model(&format!("dshaft-cad-{o}.ink"), &cad.replace("OFF", o))])));
    assert!(
        verdict(&near) == "holds" && near["motion"]["how"] == "t ranged" && verdict(&far) == "holds" && far["motion"]["how"] == "t ranged",
        "{}\n{}",
        pretty(&near),
        pretty(&far)
    );
}

#[test]
fn a_cad_rollers_key_spinning_past_a_post_is_never_held_guaranteed() {
    let s = Scratch::new("motion-keyed-roller");
    let keyed = r#"(import "std")
(t-span 0 1s)
(body roller (shape (place (min (subtract (move (cylinder-z 12 30) -50.4 16.1 0) (move (cylinder-z 10 31) -50.4 16.1 0)) (move (box 2 2 10) -50.4 29 0)) (at (rot 0.57735 0.57735 0.57735 120)))))
(body arm (shape (move (box 100 6 4) 50 0 -20)))
(body post (shape (cylinder-z 0.5 40)))
(assembly line (instance tube roller (at (move 0 50.4003 -16.1) (rot 0.57735 0.57735 0.577351 240))))
(assembly swing (instance a arm) (instance l line (at (move 100 0 0))SPIN))
(assembly root (instance s swing (at) (turn z (* 60deg/s t))) (instance p post (at (move 97.860871 56.5 0))))
"#;
    let [spun, still] = [("spun", " (turn z (* 3600deg/s t))"), ("still", "")].map(|(k, spin)| {
        let d = s.ink(["interfere", &s.model(&format!("keyed-{k}.ink"), &keyed.replace("SPIN", spin))]).ok();
        rows(&d).iter().find(|p| p["pair"][1] == "root/p").cloned().unwrap_or_else(|| panic!("{}", pretty(&d)))
    });
    assert!(verdict(&spun) == "fails" && (0.4768..0.4797).contains(&num(&spun["t"])) && verdict(&still) == "holds", "{}\n{}", pretty(&spun), pretty(&still));
}

#[test]
fn a_boss_on_a_still_stator_fails_where_a_turning_rotors_lobes_reach_it() {
    let s = Scratch::new("motion-boss");
    let boss = s.model(
        "boss.ink",
        r#"(import "std")
(t-span 0 1s)
(body stator (shape (min (subtract (cylinder-z 30 6) (cylinder-z 20 8)) (move (box 6 6 6) 0 17.5 0))))
(body rotor (shape (max (repeat-polar (move (box 18 3 6) 7 0 0) 6) (cylinder-z 17 6))))
(assembly root (instance st stator) (instance ro rotor (at) (turn z (+ 100 (* 100 (/ t 1s))))))
"#,
    );
    let p = row(s.ink(["interfere", &boss]));
    assert!(verdict(&p) == "fails" && (13.0..47.0).contains(&((100.0 + 100.0 * num(&p["t"])) % 60.0)), "{}", pretty(&p));
}

const NEAR_PASS: &str = r#"(import "std")
(body arm (shape (move (box 35 4 4) 17.5 0 0)))
(body post (shape (move (cylinder-z 0.5 20) 36.2 0 0)))
(assembly root (instance arm arm (at (rot-z (* 360 (/ t 1s))))) POST)
(require clear (clearance (shape-of root/arm) (shape-of root/post) 0.2))
"#;

#[test]
fn a_near_pass_holds_t_ranged_the_post_still_or_turning() {
    let s = Scratch::new("motion-near-pass");
    let still = s.model("motion2.ink", &NEAR_PASS.replace("POST", "(instance post post)"));
    let turning = s.model("motion2-turning.ink", &NEAR_PASS.replace("POST", "(instance post post (at (rot-z (* 10 (/ t 1s)))))"));
    let a = row(s.ink(["require", &still, "--t-span", "0:1", "--res", "0.1"]));
    assert!(verdict(&a) == "holds" && a["motion"]["how"] == "t ranged", "{}", pretty(&a));
    let a = row(s.ink(["require", &turning, "--t-span", "0:1", "--res", "0.1"]));
    assert!(verdict(&a) == "holds", "{}", pretty(&a));
}

#[test]
fn an_arm_turning_about_its_own_axis_is_apart_by_its_boxes_or_proven_with_t_ranged() {
    let s = Scratch::new("motion-envelope");
    let on_axis = s.model("motion2.ink", &NEAR_PASS.replace("POST", "(instance post post)"));
    let d = s.ink(["interfere", &on_axis, "--t-span", "0:1"]).ok();
    assert!(rows(&d).is_empty() && d["pairs_apart_by_bounding_boxes"] == 1, "{}", pretty(&d));
    let at45 = s.model("motion3.ink", &NEAR_PASS.replace("POST", "(instance post post)").replace("36.2 0 0", "25.5973 25.5973 0"));
    let d = s.ink(["interfere", &at45, "--t-span", "0:1"]).ok();
    let p = &rows(&d)[0];
    assert!(rows(&d).len() == 1 && verdict(p) == "holds" && p["motion"]["how"] == "t ranged", "{}", pretty(&d));
}

#[test]
fn a_pin_joint_holds_over_the_eyes_motion_on_the_pin_and_an_oversized_pin_fails_there() {
    let s = Scratch::new("motion-pin");
    let pj = s.model(
        "pin.ink",
        r#"(import "std")
(param hole 3.4)
(def th (* 2 pi (/ t 1s))) (def bx (* 10 (cos th))) (def by (* 10 (sin th)))
(body crank (shape (min (extrude-z (move (rect-2d 16 8) 5 0 0) 0 4) (move (cylinder-z 3 6) 10 0 6))))
(body link (shape (max (extrude-z (move (rect-2d 50 10) 20 0 0) 5 8) (- hole (len2 x y)))))
(assembly root (instance crank crank (at (rot-z (* 360 (/ t 1s)))))
  (instance link link (at (rot-z (* (/ 180 pi) (atan2 (neg by) 60))) (move bx by 0))))
"#,
    );
    let d = s.ink(["interfere", &pj, "--t-span", "0:0.25"]).ok();
    assert!(d["overlapping_pairs"] == 0 && rows(&d).iter().all(|p| verdict(p) == "holds"), "{}", pretty(&d));
    let p = row(s.ink(["interfere", &pj, "--t-span", "0:0.25", "--param", "hole=2.7"]));
    let (w, t) = (nums(&p["witness"]), num(&p["t"]));
    let pin = [10.0 * (2.0 * std::f64::consts::PI * t).cos(), 10.0 * (2.0 * std::f64::consts::PI * t).sin()];
    let r = if w.len() == 3 { (w[0] - pin[0]).hypot(w[1] - pin[1]) } else { f64::NAN };
    assert!(verdict(&p) == "fails" && (2.7..=3.0).contains(&r), "{r}: {}", pretty(&p));
}

#[test]
fn a_hole_turning_about_its_axis_round_a_pin_holds_and_off_its_axis_hits_it() {
    let s = Scratch::new("motion-turning-hole");
    for (ecc, want) in [("0", "holds"), ("0.5", "fails")] {
        let rh = s.model(
            &format!("rotating-hole-{ecc}.ink"),
            &format!(
                r#"(import "std")
(body plate (shape (subtract (box 10 10 4) (move (cylinder-z 3.2 100) {ecc} 0 0))))
(body pin (shape (cylinder-z 3 20)))
(assembly root (instance plate plate (at (rot-z (* 360 (/ t 1s))))) (instance pin pin))
(require clear (disjoint (shape-of root/pin) (shape-of root/plate)))
"#
            ),
        );
        let a = row(s.ink(["require", &rh, "--t-span", "0:1"]));
        let ok = verdict(&a) == want && (want == "holds" || (0.0..=1.0).contains(&num(&a["t"])));
        assert!(ok, "{ecc} off: {}", pretty(&a));
    }
}

fn lever(pin: &str, post: &str, bore: &str, frame: &str) -> String {
    format!(
        r#"(import "std")
(t-span 0 1s)
(body base (shape (min (move (box 40 40 4) 0 0 -12) (move (cylinder-z {pin} 12) 0 0 -4){post})))
(body lever (shape (subtract (min (move (box 120 12 4) 60 0 0) (move (cylinder-z 6 4) 0 0 4)) (cylinder-z {bore} 4.0001))){frame})
"#
    )
}

const LEVER_JOINT: &str = "(assembly root (instance b base) (instance l lever (at) (turn z (* 120deg/s t))))\n";

fn levers(tag: &str, pin: &str, post: &str, want: &str) {
    let s = Scratch::new(tag);
    let offset =
        ("offset", "\n (frame pivot (at (rot-x 180) (move 0 0 2)))", "(assembly root (instance b base) (instance l lever (at (move 0 0 2)) pivot (turn z (* 120deg/s t))))\n");
    let tilted = ("tilted", "", "(assembly arm (instance b base) (instance l lever (at) (turn z (* 120deg/s t))))\n(assembly root (instance a arm (at (rot-x 30))))\n");
    for (name, frame, asm) in [("joint", "", LEVER_JOINT), offset, tilted] {
        let p = row(s.ink(["interfere", &s.model(&format!("lever-{name}.ink"), &(lever(pin, post, "3.6", frame) + asm))]));
        let ok = match want {
            "holds" => verdict(&p) == "holds",
            "fails" => verdict(&p) == "fails",
            _ => verdict(&p) == "fails" && (82.3..97.7).contains(&(120.0 * num(&p["t"]))),
        };
        assert!(ok, "a lever on a pin {pin}{post}, {name}: want {want}: {}", pretty(&p));
    }
}

#[test]
fn a_long_lever_on_a_pin_0_6_clear_of_its_bore_holds_however_placed() {
    levers("motion-lever-holds", "3", "", "holds");
}

#[test]
fn a_long_lever_on_a_pin_cutting_its_bore_fails_however_placed() {
    levers("motion-lever-fails", "4", "", "fails");
}

#[test]
fn a_long_lever_meets_a_post_where_its_turn_carries_it_however_placed() {
    levers("motion-lever-post", "3", " (move (cylinder-z 2 8) 0 60 -4)", "at the post");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to interfere over a motion, or to how an unknown says where")]
fn a_bore_cut_short_by_twice_the_accuracy_is_unknown_at_once_saying_where() {
    let s = Scratch::new("motion-press");
    let two = "(body block (shape (box 4 4 4)))\n(assembly arms (instance l lever (at) (turn z (* 120deg/s t))) (instance k block (at (rot-z (* -90 (/ t 1s))) (move 0 -40 0))))\n\
               (assembly root (instance b base) (instance m arms))\n(require apart (disjoint (shape-of root/b) (shape-of root/m)))\n";
    for (name, cmd, bore, text) in [("on its joint", "interfere", "2.9", LEVER_JOINT), ("over t", "require", "2.9", two)] {
        let model = s.model(&format!("press-{cmd}.ink"), &(lever("3", "", bore, "") + text));
        let p = if cmd == "interfere" {
            assert_eq!(verdict(&row(s.ink([cmd, &model]))), "fails");
            row(s.ink([cmd, &model, "--accuracy", "0.05"]))
        } else {
            row(s.ink([cmd, &model]))
        };
        assert!(verdict(&p) == "unknown" && has(&p["motion"], "undecided"), "{name}: {}", pretty(&p));
    }
}

#[test]
fn a_pulley_turned_by_t_about_its_axis_on_a_shaft_its_bore_touches_holds() {
    let s = Scratch::new("motion-own-turn");
    let ot = r#"(import "std")
(t-span 0 1s)
(body shaft (shape (min (move (box 40 40 4) 0 0 -12) (move (cylinder-z 2.5 30) 0 0 5))))
(body pulley (shape (subtract (min (move (cylinder-z 8 6) 0 0 3) (move (box 40 4 2) 20 0 3)) (cylinder-z 2.5 30))))
(assembly root (instance s shaft (at (move 10 0 0))) (instance p pulley (at (rot-z (* 720 (/ t 1s))) (move 10 0 0))))
"#;
    for (name, text) in [("own-turn.ink", ot.to_string()), ("own-turn-twice.ink", ot.replace("(rot-z (* 720 (/ t 1s)))", "(rot-z (* 360 (/ t 1s))) (rot-z (* 360 (/ t 1s)))"))] {
        let p = row(s.ink(["interfere", &s.model(name, &text)]));
        assert!(verdict(&p) == "holds", "{name}: {}", pretty(&p));
    }
}

#[test]
fn a_pin_a_turning_hole_leaves_fails_whichever_way_the_turn_is_shared() {
    let s = Scratch::new("motion-shared-turn");
    let disc = "(body disc (shape (subtract (cylinder-z 30 4) (move (cylinder-z 3 10) 10 0 0))))\n(body pin (shape (cylinder-z 2 20)))\n";
    for (name, asm, pin) in [
        ("own-turn-shared", "(assembly root (instance d disc (at (rot-z (* 90 (/ t 1s))))) (instance p pin (at (rot-z (* 90 (/ t 1s))) (move 10 0 0))))\n", "p"),
        (
            "own-turn-carrier",
            "(assembly carrier (instance p pin (at (rot-z (* 90 (/ t 1s))) (move 10 0 0))))\n(assembly root (instance d disc) (instance c carrier (at (rot-z (* 90 (/ t 1s))))))\n",
            "c/p",
        ),
        ("joints-same-drive", "(assembly root (instance d disc (at) (turn z (* 90deg/s t))) (instance p pin (at (move 10 0 0)) (turn z (* 90deg/s t))))\n", "p"),
    ] {
        let sh = s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(t-span 0 1s)\n{disc}{asm}(require apart (disjoint (shape-of root/d) (shape-of root/{pin})))\n"));
        let (p, a) = (row(s.ink(["interfere", &sh])), row(s.ink(["require", &sh])));
        assert!(verdict(&p) == "fails" && verdict(&a) == "fails" && num(&p["t"]) > 0.0 && num(&p["t"]) <= 1.0, "{name}:\n{}\n{}", pretty(&p), pretty(&a));
    }
}

const CRANK: &str = r#"(import "std")
(body arm (shape (move (box 20 2 2) 10 0 0)))
(body post (shape (move (cylinder-z 1 10) 0 15 0)))
(assembly (crank (a 0)) (instance post post) (instance arm arm (at) (turn z a) (limits -180 180)))
"#;

#[test]
fn a_pair_on_one_joint_clashes_where_the_drive_reaches_the_post() {
    let s = Scratch::new("motion-crank");
    s.model("crank.ink", CRANK);
    for (speed, want) in [(360.0, "fails"), (120.0, "fails"), (60.0, "holds")] {
        let f = s.model(
            &format!("crank-{speed}.ink"),
            &format!("(import \"std\")\n(import \"crank.ink\" as k)\n(t-span 0 1s)\n(assembly root (instance c (k.crank (* {speed} (/ t 1s))) (at (rot-x 20) (move 3 4 5))))\n"),
        );
        let p = row(s.ink(["interfere", &f]));
        let ok = verdict(&p) == want && (want == "holds" || (80.0..100.0).contains(&(speed * num(&p["t"]) % 360.0)));
        assert!(ok, "driven at {speed} deg/s: want {want}: {}", pretty(&p));
    }
}

#[test]
fn a_relation_without_a_zone_leaves_a_jointed_pairs_clash_and_one_with_a_zone_takes_it_off() {
    let s = Scratch::new("motion-crank-relation");
    for (name, rel) in [("crank-rel", "(relation near (data side 1))"), ("crank-zone", r#"(relation hit (zone "the post" (move (cylinder-z 1.5 12) 0 15 0)))"#)] {
        s.model(
            &format!("{name}-k.ink"),
            &format!(
                r#"(import "std")
(body arm (shape (move (box 20 2 2) 10 0 0)))
(body post (shape (move (cylinder-z 1 10) 0 15 0)))
(assembly (crank (a 0)) (instance post post) (instance arm arm (at) (turn z a) (limits -180 180))
  (relate post arm (lambda (fa fb sa sb) {rel})))
"#
            ),
        );
        let m =
            s.model(&format!("{name}.ink"), &format!("(import \"std\")\n(import \"{name}-k.ink\" as k)\n(t-span 0 1s)\n(assembly root (instance c (k.crank (* 360 (/ t 1s)))))\n"));
        let p = row(s.ink(["interfere", &m]));
        let kind = &p["relations"][0]["kind"];
        let ok = if name == "crank-rel" { verdict(&p) == "fails" && kind == "near" } else { verdict(&p) != "fails" && kind == "hit" };
        assert!(ok, "{name}: {}", pretty(&p));
    }
}

#[test]
fn a_stepper_rotor_and_a_pulley_on_its_shaft_hold() {
    let s = Scratch::new("motion-stepper");
    for part in ["motor.ink", "pulley.ink"] {
        std::fs::copy(fixture(part), s.join(part)).unwrap();
    }
    let pul = s.model(
        "pulley-rotor.ink",
        r#"(import "std")
(import "motor.ink" as stepper)
(import "pulley.ink" as pulley)
(t-span 0 1s)
(assembly (drv (a 0)) (instance rotor stepper.rotor (at) (turn z a)) (frame shaft (frame-of rotor shaft)))
(assembly root (instance m (drv (* 0.5 600rpm t (/ t 1s)))) (instance p pulley.part (at (move 0 0 -16) (frame-of m shaft)) hub))
"#,
    );
    let p = row(s.ink(["interfere", &pul]));
    assert!(verdict(&p) == "holds" && p["motion"]["how"] == "t ranged", "{}", pretty(&p));
    let st = s.model("rotor-stator.ink", "(import \"std\")\n(import \"motor.ink\" as stepper)\n(t-span 0 1s)\n(assembly root (instance m (stepper.drive (* 360 (/ t 1s)))))\n");
    let d = s.ink(["interfere", &st]).ok();
    let p = pair(&d, "root/m/stator", "root/m/rotor");
    assert!(verdict(p) == "holds", "{}", pretty(p));
}

#[test]
fn a_keyed_shaft_turning_in_its_bore_fails_at_an_angle_of_its_turn_at_the_moment_it_reaches_it() {
    let s = Scratch::new("motion-keyed-shaft");
    let key = s.model(
        "keyed.ink",
        r#"(import "std")
(body bore (shape (subtract (box 30 30 6) (min (cylinder-z 5 20) (move (box 3 2 20) 5 0 0)))))
(body shaft (shape (min (cylinder-z 4.9 10) (move (box 2 1.6 10) 5 0 0))))
(t-span 0 1s)
(assembly root (instance b bore) (instance s shaft (at) (turn z (* 360deg/s t))))
"#,
    );
    let p = row(s.ink(["interfere", &key]));
    let (at, w) = (360.0 * num(&p["t"]), nums(&p["witness"]));
    assert!(verdict(&p) == "fails" && at > 5.0 && at < 355.0 && w.len() == 3 && (4.9..6.1).contains(&w[0].hypot(w[1])), "{}", pretty(&p));
}

#[test]
fn a_lever_turned_by_t_to_short_of_its_stop_holds_over_the_span() {
    let s = Scratch::new("limits-cover");
    let m = s.model(
        "lever.ink",
        "(import \"std\")\n(t-span 0 44s)\n(def arm (subtract (min (move (box 100 8 6) 50 0 0) (cylinder-z 6 6)) (cylinder-z 2.7 10)))\n\
(body arm (shape arm))\n(body stop (shape (rotate-z (move (box 10 10 10) 90 9 0) 45)))\n\
(assembly root (instance stop stop) (instance arm arm (at) (turn z (* 1deg/s t)) (limits 0 45 (accuracy 0.00001))))\n\
(require clear (disjoint (shape-of root/arm) (shape-of root/stop)) (accuracy 0.01))\n",
    );
    let d = s.ink(["require", &m, "--name", "clear"]).ok();
    let o = &d["requirements"][0]["motion"];
    assert!(verdict(&d["requirements"][0]) == "holds" && o["span"] == serde_json::json!([0.0, 44.0]) && o["how"] == "t ranged", "{}", pretty(o));
}

#[test]
fn a_lever_turning_into_a_post_fails_at_its_moment() {
    let s = Scratch::new("joint-clash");
    let m = s.model(
        "lever.ink",
        "(import \"std\")\n(t-span 0 1s)\n(body lever (shape (move (box 60 12 5) 24 0 0)))\n(body post (shape (move (cylinder-z 3 10) 20 34.641 0)))\n\
         (assembly root (instance p post) (instance l lever (at) (turn z (* 90deg/s t)) (limits 0 95)))\n(require misses (disjoint (shape-of root/l) (shape-of root/p)))\n",
    );
    let d = ink(["require", &m, "--name", "misses"]);
    let a = &d["requirements"][0];
    assert!(verdict(a) == "fails" && (0.4..0.6).contains(&num(&a["t"])), "{}", pretty(a));
}

#[test]
fn a_pin_turning_in_a_toleranced_bore_is_proven_over_the_motion() {
    let s = Scratch::new("motion-toleranced-bore");
    let m = s.model(
        "bore.ink",
        r#"(import "std")
(param bore-d 8.4 (tol 0 0.036))
(param pin-d 7.969 (tol -0.018 0.018))
(t-span 0 1s)
(body bracket (shape (subtract (box 6 20 20) (cylinder-x (/ bore-d 2) 30))))
(body pin (shape (cylinder-z (/ pin-d 2) 10)))
(assembly root (instance b bracket) (instance p pin (at (rot-y 90)) (turn z (* 180deg/s t))))
(require runs-free (clearance (shape-of root/p) (shape-of root/b) 0.15))
"#,
    );
    let a = row(s.ink(["require", &m]));
    assert!(verdict(&a) == "holds" && a["motion"]["how"] == "t ranged" && has(&a["param_spans"], "bore-d"), "{}", pretty(&a));
}
