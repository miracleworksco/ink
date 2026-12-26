use super::*;

#[test]
fn speed_reads_survive_differentiation_warps_and_cancellation() {
    let s = Scratch::new("speed-reads");
    let model = s.model(
        "reads.ink",
        r#"
        (t-span 0 1s)
        (param p 0.5 (tol -0.5 0.5))
        (def travel (select (- (/ t 1s) 0.53125) 0 x))
        (def speed (diff (select (- (/ t 1s) 0.53125) 0 10) t))
        (require strain (value (warp (diff (diff travel t) x) 10 0 0) < 1))
        (require strain-at-origin (value (warp (diff (diff travel t) x) 0 0 0) < 1))
        (require sensitivity (value (diff (diff (select (- (/ t 1s) 0.53125) 0 p) t) p) < 1))
        (require frozen (value (warp speed x y z 0.53125) < 1))
        (require ranged-clock (value (warp speed x y z p) < 1))
        (require cancelled-coordinate (value (warp (- x x) speed y z) < 1))
        (require cancelled-clock (value (warp (- (/ t 1s) (/ t 1s)) x y z speed) < 1))
        (require same (value (- speed speed) <= 0))
        (require zero (value (* 0 speed) <= 0))
        (require acceleration (value (diff (diff (max 0 (- (/ t 1s) 0.25)) t) t) < 1))
        (require final (value (diff (select (- (/ t 1s) 1) 0 10) t) < 1))
        (require initial (value (diff (select (/ t 1s) 0 10) t) < 1))
        (require nested (value (warp (warp speed x y z (+ (/ t 1s) 2)) x y z (- (/ t 1s) 2)) < 1))
        (require follows-seam (value (warp (diff (select (- (/ t 1s) x) 0 10) t) t 0 0) < 1))
        (require away (value (warp speed x y z 2) < 1))
        (require unused (value (select -1 0 speed) < 1))
        (require independent (value 0 < 1))"#,
    );
    let d = s.ink(["require", &model]).any();
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.len(), 17);
    for a in rows {
        let status = if matches!(a["name"].as_str(), Some("away" | "unused" | "independent")) { "holds" } else { "unknown" };
        assert_eq!(a["status"], status, "{}", pretty(a));
    }
}

#[test]
fn a_speed_is_checked_only_where_the_claim_reads_it() {
    let s = Scratch::new("speed-scope");
    let cases = [
        ("inactive-branch", "(value (select (- tt 2) 0 (diff (floor tt) t)) < 1)", "holds"),
        ("inactive-nested", "(value (+ 1 (select (- tt 2) 0 (select (- tt 3) (diff (floor tt) t) 0))) < 2)", "holds"),
        ("in-region", "(range (diff (* x tt) t) -2 2 (box 2 2 2))", "holds"),
        ("written-constant", "(value (warp 0 (diff (floor tt) t) y z) < 1)", "holds"),
        ("active-branch", "(value (select (- tt 0.25) 0 (diff (floor (* 2 tt)) t)) < 1)", "unknown"),
        ("active-nested", "(value (+ 1 (select (- tt 2) (select (- 0.25 tt) (diff (floor (* 2 tt)) t) 0) 0)) < 2)", "unknown"),
        ("condition-speed", "(value (select (- (diff (floor (* 2 tt)) t) 1) 0 1) < 2)", "unknown"),
        ("jump-in-region", "(range (diff (floor (+ (/ x 1mm) tt)) t) -2 2 (box 2 2 2))", "unknown"),
        ("region-speed", "(range 0 -2 2 (move (box 2 2 2) (* 1mm (diff (floor (* 2 tt)) t)) 0 0))", "unknown"),
        ("cancelled-constant", "(value (warp (* 0 x) (diff (floor tt) t) y z) < 1)", "unknown"),
    ];
    let src: String = cases.iter().map(|(name, claim, _)| format!("(require {name} {claim})\n")).collect();
    let d = s.ink(["require", &s.model("scope.ink", &format!("(import \"std\") (t-span 0 1s) (def tt (/ t 1s))\n{src}"))]).any();
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    for (a, (name, _, want)) in rows.iter().zip(cases) {
        assert!(a["name"] == name && a["status"] == want, "{name}: {}", pretty(a));
    }
}

#[test]
fn a_speed_under_a_select_over_space_is_checked_only_where_its_side_is_read() {
    let s = Scratch::new("speed-space-scope");
    // `bad` jumps at tt = 0.5; `half` only for x below 5 mm.
    let cases = [
        ("space-unread", "(range (select (- x 10mm) 0 bad) -2 2 (box 8 2 2))", "holds"),
        ("space-below-unread", "(range (select (- x 10mm) bad 0) -2 2 (move (box 2 2 2) 15mm 0 0))", "holds"),
        ("space-half", "(range (select (- x 10mm) 0 half) -2 2 (move (box 20 2 2) 10mm 0 0))", "holds"),
        ("space-everywhere", "(empty (max (box 2 2 2) (select (- x 10mm) 1 half)))", "holds"),
        ("region-box", "(range (diff (floor (+ (+ 0.25 (* 0.5 tt)) (/ x 1000mm))) t) -2 2 (box 2 2 2))", "holds"),
        ("nested-unread", "(range (select (- x 10mm) bad (select (- tt 2) 0 bad)) -2 2 (move (box 2 2 2) 15mm 0 0))", "holds"),
        ("moving-condition", "(range (select (- x (* 20mm tt)) 0 bad) -2 2 (box 2 2 2))", "holds"),
        ("pole-unread", "(range (select (/ 1 (/ (- x 10mm) 1mm)) bad 0) -2 2 (move (box 2 2 2) 15mm 0 0))", "holds"),
        ("zero-unread", "(range (select (- 0 (sqrt (/ (- 10mm x) 1mm))) 0 bad) -2 2 (box 2 2 2))", "holds"),
        ("space-reached", "(range (select (- x 10mm) 0 bad) -2 2 (move (box 2 2 2) 15mm 0 0))", "unknown"),
        ("space-touching", "(range (select (- x 10mm) 0 bad) -2 2 (move (box 4 2 2) 8mm 0 0))", "unknown"),
        ("space-half-reached", "(range (select (- x 3mm) 0 half) -2 2 (move (box 20 2 2) 10mm 0 0))", "unknown"),
        ("space-everywhere-reached", "(empty (max (box 2 2 2) (select (- x 3mm) 1 half)))", "unknown"),
        ("region-box-far", "(range (diff (floor (+ (+ 0.25 (* 0.5 tt)) (/ x 1000mm))) t) -2 2 (move (box 2 2 2) 400mm 0 0))", "unknown"),
        ("nested-reached", "(range (select (- x 10mm) 0 (select (- tt 0.25) 0 bad)) -2 2 (move (box 2 2 2) 15mm 0 0))", "unknown"),
        ("pole-touching", "(range (select (/ 1 (/ (- x 10mm) 1mm)) 0 bad) -2 2 (move (box 4 2 2) 8mm 0 0))", "unknown"),
        ("zero-condition", "(range (select (- 0 (sqrt (/ (- 10mm x) 1mm))) 0 bad) -2 2 (move (box 2 2 2) 15mm 0 0))", "unknown"),
    ];
    let src: String = cases.iter().map(|(name, claim, _)| format!("(require {name} {claim})\n")).collect();
    let defs = "(def bad (diff (floor (+ 0.5 tt)) t))\n(def half (diff (floor (select (- x 5mm) (* 2 tt) (+ 0.25 (* 0.5 tt)))) t))";
    let d = s.ink(["require", &s.model("scope.ink", &format!("(import \"std\") (t-span 0 1s) (def tt (/ t 1s))\n{defs}\n{src}"))]).any();
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    for (a, (name, _, want)) in rows.iter().zip(cases) {
        assert!(a["name"] == name && a["status"] == want, "{name}: {}", pretty(a));
    }
}

#[test]
fn a_moving_repeat_has_a_speed_where_its_copies_meet() {
    let s = Scratch::new("moving-repeat-speed");
    let ring = |tile: &str| format!("(rotate-z (repeat-polar {tile} 12) (* 90 (/ t 1s)))");
    let a = "(- (mod (+ (atan2 y x) (/ pi 12)) (/ pi 6)) (/ pi 12))";
    let radians = format!("(rotate-z (warp y (* (len2 x y) (cos {a})) (* (len2 x y) (sin {a})) z) (* 90 (/ t 1s)))");
    let cases = [
        ("rack", "(move (repeat-x (box 4 4 4) 10) (* 10 (/ t 1s)) 0 0)".to_string(), "5 0 0", "holds"),
        ("swinging", "(move (repeat-x (box 4 4 4) 10) (* 10 (sin (/ t 1s))) 0 0)".into(), "5 0 0", "holds"),
        ("ring-cut", ring("(move (box 4 2 2) 10 0 0)"), "-10 0 0", "holds"),
        ("ring-edge", ring("(move (box 4 2 2) 10 0 0)"), "9.659 2.588 0", "holds"),
        ("gear", "(rotate-z (extrude-z (involute-gear-2d 15 1.5 20 0) -5 5) (* 90 (/ t 1s)))".into(), "-12 0 0", "holds"),
        ("offset", "(move (repeat-x (move (box 4 4 4) 1 0 0) 10) (* 10 (/ t 1s)) 0 0)".into(), "5 0 0", "unknown"),
        ("saw", "(move (repeat-x x 10) (* 5 (/ t 1s)) 0 0)".into(), "5 0 0", "unknown"),
        ("ring-off", ring("(move (box 4 2 2) 10 0.5 0)"), "9.659 2.588 0", "unknown"),
        ("radians", radians, "-10 0 0", "unknown"),
        ("kink", "(move (select x (- y x) y) (* 10 (/ t 1s)) 0 0)".into(), "0 1 0", "holds"),
        ("step", "(move (select x (- y x) (+ y 1)) (* 10 (/ t 1s)) 0 0)".into(), "0 1 0", "unknown"),
    ];
    let src: String = cases.iter().map(|(name, f, at, _)| format!("(def {name} {f})\n(require {name} (value (warp (diff {name} t) {at}) < 100))\n")).collect();
    let d = s.ink(["require", &s.model("speeds.ink", &format!("(import \"std\") (t-span 0 1s)\n{src}"))]).any();
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    for (a, (name, _, _, want)) in rows.iter().zip(cases) {
        assert!(a["name"] == name && a["status"] == want, "{name}: {}", pretty(a));
    }
}

#[test]
fn named_and_placed_pieces_keep_the_drives_they_read() {
    let s = Scratch::new("speed-in-pieces");
    let model = s.model(
        "pieces.ink",
        r#"(import "std") (t-span 0 1s)
        (def speed (diff (select (- (/ t 1s) 0.53125) 0 (* 10 (/ t 1s))) t))
        (body b (shape (tag hole (sphere (warp speed x y z 0.53125)))))
        (body spacer (shape (box 2 2 2)))
        (assembly root (instance i b) (instance s spacer (at (move 30 0 0)))
          (instance hidden spacer (at (move (* 0 speed) 0 0))))
        (require body-piece (disjoint (shape-of b hole) (shape-of root/s)))
        (require placed-piece (disjoint (shape-of root/i hole) (shape-of root/s)))
        (require identity (disjoint (shape-of root/hidden) (shape-of root/s)))"#,
    );
    let d = s.ink(["require", &model]).any();
    let rows = d["requirements"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for a in rows {
        assert_eq!(a["status"], "unknown", "{}", pretty(a));
    }
}

#[test]
fn a_trapezoids_joins_require_exact_equality() {
    let s = Scratch::new("exact-motion-joins");
    let model = s.model(
        "profile.ink",
        r#"(import "std") (t-span 0 0.25s)
        (param top 200) (def u (- (/ t 1s) 0.01))
        (def ta (/ top 5000)) (def v (/ (real top) 5000))
        (def accel (* 2500 u u))
        (def cruise (+ (* 2500 v v) (* top (- u v))))
        (def rounded (select (- u ta) accel (+ (* 2500 ta ta) (* top (- u ta)))))
        (def tiny (select (- u v) accel (+ cruise 1e-25)))
        (def down (select (- u v) accel (- cruise 1e-25)))
        (def large (select (- u v) accel (+ cruise 1e-3)))
        (require profile (value (diff (trapezoid-position u 5000 top 20) t) < 300))
        (require rounded (value (diff rounded t) < 300))
        (require tiny (value (diff tiny t) < 300))
        (require down (value (diff down t) < 300))
        (require large (value (diff large t) < 300))
        (require coincident (value (diff (select (- u v) (select (- u v) 1e-25 0) 0) t) < 300))"#,
    );
    for top in ["top=200", "top=197.3"] {
        let d = s.ink(["require", &model, "--param", top]).any();
        let rows = d["requirements"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        for a in rows {
            let want = if a["name"] == "profile" { "holds" } else { "unknown" };
            assert_eq!(a["status"], want, "{top}: {}", pretty(a));
        }
    }
}

#[test]
fn a_speed_cannot_be_baked_into_load_time_numbers() {
    let s = Scratch::new("speed-at-load");
    let common = r#"(import "std") (t-span 0 1s) (def z0 (* 0 (diff (select (- (/ t 1s) 0.5) 0 10) t)))"#;
    for (name, expr) in
        [("condition", "(if (== z0 0) 1 2)"), ("grid", "(grid-bake (move (sphere 1) z0 0 0) (res 1))"), ("box", "(nth (nth (bounds (move (box 2 2 2) z0 0 0)) 1) 0)")]
    {
        let model = s.model(&format!("{name}.ink"), &format!("{common} (require result (value {expr} < 3))"));
        let error = s.ink(["require", &model]).err();
        let why = error["error"]["message"].as_str().unwrap();
        assert!(why.contains("load time") || why.contains("materialize"), "{}", pretty(&error));
    }
}

#[test]
fn a_pair_reading_unbounded_speed_is_neither_still_nor_apart_by_boxes() {
    let s = Scratch::new("speed-in-placement");
    let model = s.model(
        "motion.ink",
        r#"(import "std")
        (t-span 0 1s)
        (def speed (diff (select (- (/ t 1s) 0.53125) 0 10) t))
        (body cube (shape (box 2 2 2)))
        (assembly root
          (instance a cube (at (move (max speed 1) 0 0)))
          (instance b cube (at (move 10 0 0)))
          (instance c cube (at (move 1 0 0))))"#,
    );
    let d = s.ink(["interfere", &model]).any();
    assert!(d["pairs_apart_by_bounding_boxes"] == 1 && rows(&d).len() == 2, "{}", pretty(&d));
    let ac = pair(&d, "root/a", "root/c");
    assert!(verdict(ac) == "fails" && num(&ac["depth"]) > 0.0, "{}", pretty(ac));
    let ab = pair(&d, "root/a", "root/b");
    assert_eq!(verdict(ab), "unknown", "{}", pretty(ab));
    assert!(ab["motion"]["undecided"].as_array().unwrap().iter().any(|s| num(&s[0]) <= 0.53125 && 0.53125 <= num(&s[1])), "{}", pretty(ab));
    let at = s.ink(["interfere", &model, "--t", "0.53125"]).any();
    assert_eq!(verdicts(&at), ["unknown", "unknown"], "{}", pretty(&at));
}

#[test]
fn a_speed_read_at_a_second_jump_is_no_failure() {
    let s = Scratch::new("speed-second-jump");
    let spike = "(select (- (/ t 1s) 0.75) 0 (select (- 0.75 (/ t 1s)) 0 (* -2000 (/ t 1s))))";
    for (name, p) in [("both", format!("(+ (* 3000 (/ t 1s)) (select (- (/ t 1s) 0.25) 0 1) {spike})")), ("spike", format!("(+ (* 3000 (/ t 1s)) {spike})"))] {
        let model = s.model(&format!("{name}.ink"), &format!("(import \"std\") (t-span 0 1s)\n(def p {p})\n(require fast (value (abs (diff p t)) > 2000))"));
        let a = row(s.ink(["require", &model]));
        assert_eq!(verdict(&a), "unknown", "{name}: {}", pretty(&a));
    }
    let model = s.model(
        "real.ink",
        "(import \"std\") (t-span 0 1s)\n(def p (+ (* 3000 (/ t 1s)) (* -1000 (/ t 1s) (/ t 1s)) (select (- (/ t 1s) 0.25) 0 1)))\n(require fast (value (abs (diff p t)) > 2000))",
    );
    let a = row(s.ink(["require", &model]));
    assert!(verdict(&a) == "fails" && (num(&a["value"]) - 2000.0).abs() < 1e-9 && (num(&a["t"]) - 0.5).abs() < 1e-9, "{}", pretty(&a));
}

#[test]
fn a_pair_reading_unbounded_speed_through_its_contact_is_unknown_and_riding_one_frame_is_decided_there() {
    let s = Scratch::new("speed-in-pair");
    let start = r#"(import "std")
        (t-span 0 1s)
        (body cube (shape (box 2 2 2)))
        (def speed (diff (select (- (/ t 1s) 0.53125) 0 10) t))"#;
    let cubes = "(instance a cube) (instance b cube (at (move 1 0 0)))";
    for (name, scene, want) in [
        ("zone", format!("(assembly root {cubes} (contact a b (move (sphere 5) (max speed 1) 0 0)))"), "unknown"),
        ("riding", format!("(assembly pair {cubes}) (assembly root (instance p pair (at (move (+ (/ t 1s) (max speed 1)) 0 0))))"), "fails"),
        (
            "riding-apart",
            "(assembly pair (instance a cube) (instance b cube (at (move 10 0 0)))) (assembly root (instance p pair (at (move (+ (/ t 1s) (max speed 1)) 0 0))))".into(),
            "holds",
        ),
    ] {
        let model = s.model(&format!("{name}.ink"), &format!("{start}\n{scene}"));
        let d = s.ink(["interfere", &model]).any();
        assert_eq!(verdicts(&d), [want], "{name}: {}", pretty(&d));
    }
}

#[test]
fn a_belts_wrap_turning_with_its_pulley_holds_measured_and_a_slipping_one_fails() {
    let s = Scratch::new("motion-wrap");
    let wrap = r#"(import "std")
(t-span 0 1s)
(def n 12)
(def p 4)
(def r (/ (* n p) (* 2 pi)))
(def P (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) r (vec 0 1 0) pi) (path-line (vec 0 (neg r) 0) (vec 40 (neg r) 0))
  (path-arc (vec 40 0 0) (vec 0 0 1) r (vec 0 -1 0) pi) (path-line (vec 40 r 0) (vec 0 r 0))) (vec 0 0 1)))
(def band (move (rect-2d 0.8 4) -0.6 0 0))
(def tooth (move (rect-2d 1.2 1.2) 0 0.4 0))
(body (belt (q 0)) (shape (let ((R (path-features tooth p (* q (/ (* n p) 360)))))
  (path-pieces P (lambda (c i) (min (path-sweep-at band c) (max (path-repeat-at R P i c) (- (abs (nth c 2)) 2)))) 1.5))))
(body pulley (shape (min (subtract (cylinder-z (+ r 0.1) 6) (repeat-polar (move (box 3 1.6 8) r 0 0) n) (cylinder-z 1 10)) FILL)))
(def q (* 90 (/ t 1s)))
(assembly root (instance b (belt q)) (instance pul pulley (at) (turn z (* RATE q))))
"#;
    let nothing = "(move (box 1 1 1) 0 0 -50)";
    let [carried, filled, slips] = [("fits", nothing, "1"), ("filled", "(move (box 3 0.8 6) (neg r) 0 0)", "1"), ("slips", nothing, "2")]
        .map(|(k, f, rate)| row(s.ink(["interfere", &s.model(&format!("wrap-{k}.ink"), &wrap.replace("FILL", f).replace("RATE", rate)), "--accuracy", "0.05"])));
    assert!(verdict(&carried) == "holds" && carried["motion"]["how"] == "t ranged", "{}", pretty(&carried));
    assert!(verdict(&filled) == "fails", "{}", pretty(&filled));
    assert!(verdict(&slips) == "fails", "{}", pretty(&slips));
}

fn geared(wheel: Option<&str>, related: bool) -> String {
    let text = std::fs::read_to_string(fixture("geared-drive.ink")).unwrap();
    let text = if related { text } else { text.replace("  (relate p w (gear-mesh zp zw module 20 (* 2 backlash))))", "  )") };
    assert!(text.contains(GEAR_TURN), "geared-drive.ink no longer turns its wheel by {GEAR_TURN}");
    wheel.map_or(text.clone(), |w| text.replace(GEAR_TURN, w))
}

const GEAR_TURN: &str = "(turn z (mesh-turn zp zw 0 (motor-turn output-rpm)))";

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to gears, drives or measured motion claims")]
fn a_pinion_against_its_wheel_holds_measured_over_the_spin_up() {
    let s = Scratch::new("motion-geared-period");
    let unrelated = s.model("geared-unrelated.ink", &geared(None, false));
    let keyed =
        s.model("geared-keyed.ink", &geared(None, false).replace("(body pinion (shape (gear zp 8))", "(body pinion (shape (subtract (gear zp 8) (move (box 2 3 20) 4 0 0)))"));
    for (m, span) in [(unrelated, "0:1"), (keyed, "0:0.03")] {
        let d = s.ink(["interfere", &m, "--t-span", span, "--target", "root/fast"]).ok();
        let (p, rw) = (pair(&d, "root/fast/p", "root/fast/w"), pair(&d, "root/fast/m/rotor", "root/fast/w"));
        assert!(verdict(p).starts_with("holds") && verdict(rw).starts_with("holds"), "{m}:\n{}\n{}", pretty(p), pretty(rw));
    }
}

#[test]
fn a_wheel_of_the_wrong_ratio_or_phase_fails_against_its_pinion_at_an_angle_the_motor_reaches() {
    let s = Scratch::new("motion-geared");
    let ratio = GEAR_TURN.replace("zp zw", "20 zw");
    let phase = format!("(turn z (+ 4 {}))", &GEAR_TURN[8..GEAR_TURN.len() - 1]);
    for (name, text) in [("geared-ratio", geared(Some(&ratio), false)), ("geared-phase", geared(Some(&phase), false)), ("geared-related-ratio", geared(Some(&ratio), true))] {
        let p = s.model(&format!("{name}.ink"), &text);
        let d = s.ink(["interfere", &p, "--t-span", "0:0.05", "--target", "root/fast"]).ok();
        let (p0, rw) = (pair(&d, "root/fast/p", "root/fast/w"), pair(&d, "root/fast/m/rotor", "root/fast/w"));
        let t = num(&p0["t"]);
        let mut ok = verdict(p0) == "fails" && (0.0..=0.05).contains(&t) && verdict(rw).starts_with("holds");
        if name == "geared-related-ratio" {
            ok &= p0["relations"][0]["kind"] == "gear-mesh" && !has(p0, "contact_zones");
        }
        assert!(ok, "{name}:\n{}\n{}", pretty(p0), pretty(rw));
    }
}

#[test]
fn drives_are_read_in_real_numbers_not_the_steps_their_floats_take() {
    let s = Scratch::new("motion-real-drives");
    let path = s.model(
        "float-shared-small.ink",
        r#"(import "std")
(t-span 0 1s)
(def q (* 4 (/ t 1s)))
(body cube (shape (box 0.4 0.4 0.4)))
(assembly root
 (instance a cube (at) (slide x q))
 (instance b cube (at (move 1 0 0)) (slide x (- (+ 9007199254740992 q) 9007199254740992))))
"#,
    );
    let p = row(s.ink(["interfere", &path]));
    assert!(verdict(&p) == "holds", "{}", pretty(&p));
    let path = s.model(
        "envelope-float.ink",
        r#"(import "std")
(t-span 0 1s)
(def q (* 4 (/ t 1s)))
(def d (- (- (+ 9007199254740992 q) 9007199254740992) q))
(body rotor (shape (cylinder-z 2 2)))
(body cube (shape (box 0.4 0.4 0.4)))
(assembly root
 (instance a rotor (at) (turn z q))
 (instance b cube (at (move 2.8 0 0)) (slide x d)))
"#,
    );
    let d = s.ink(["interfere", &path]).ok();
    assert!(rows(&d).is_empty() && d["pairs_apart_by_bounding_boxes"] == 1 && d["overlapping_pairs"] == 0, "{}", pretty(&d));
    let az = s.model(
        "affine-zero.ink",
        r#"(import "std")
(t-span 0.996s 1.004s)
(def a (* 2 (/ t 1s)))
(def b (* (- (+ (* 0.1 (/ t 1s)) (* 0.2 (/ t 1s))) (* 0.30000000000000004 (/ t 1s))) 3.6e16))
(body cube (shape (box 0.4 0.4 0.4)))
(assembly root
 (instance a cube (at) (slide x a))
 (instance b cube (at (move 3 0 0)) (slide x b)))
"#,
    );
    let d = s.ink(["interfere", &az]).err();
    assert!(d["error"]["message"].as_str().is_some_and(|m| m.contains("outside ink's range")), "{}", pretty(&d));
}

#[test]
fn a_folds_seam_is_not_proven_away() {
    let s = Scratch::new("motion-seam");
    for (name, r, off) in [("seam-12", 12.0, "1e-10"), ("seam-100", 100.0, "2.4e-10")] {
        let path = s.model(
            &format!("{name}.ink"),
            &format!(
                r#"(import "std")
(def p (+ (/ pi 2) {off}))
(def a (atan2 y x))
(def f (mod a p))
(def gate (max (- 5e-11 f) (- f 1.5e-10)))
(body rotor (shape (max (cylinder-z {r} 4) (select gate 1 -1))))
(body post (shape (sphere 0.2)))
(t-span 0 1s)
(assembly root (instance r rotor (at) (turn z (* 720deg/s t))) (instance p post (at (move {} 0 0))))
"#,
                -0.7 * r
            ),
        );
        let p = row(s.ink(["interfere", &path]));
        assert!(verdict(&p) == "fails", "{name}: {}", pretty(&p));
    }
    let spokes = s.model(
        "split-spokes.ink",
        r#"(import "std")
(def p (+ (/ pi 2) 1e-10))
(def a (atan2 y x))
(def f (mod a p))
(def gate (max (- 5e-11 f) (- f 1.5e-10)))
(def spoke (- (min f (- p f)) 0.02))
(body rotor (shape (min (cylinder-z 2 4) (max (cylinder-z 12 4) spoke (select gate 1 -1)))))
(body post (shape (box 0.4 0.4 0.4)))
(t-span 0 1s)
(assembly root (instance r rotor (at) (turn z (* 720deg/s t))) (instance p post (at (move 7 0 0))))
"#,
    );
    let p = row(s.ink(["interfere", &spokes]));
    assert!(verdict(&p) != "holds", "{}", pretty(&p));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to gears, drives or measured motion claims")]
fn geared_drives_rotor_holds_against_its_wheel() {
    let d = Ink::new(["interfere", &fixture("geared-drive.ink")]).ok();
    let rotors: Vec<&Value> = rows(&d)
        .iter()
        .filter(|r| {
            let (a, b) = (r["pair"][0].as_str().unwrap(), r["pair"][1].as_str().unwrap());
            a.ends_with("m/rotor") && b == a.replace("m/rotor", "w")
        })
        .collect();
    assert!(rotors.len() == 1 && rotors.iter().all(|r| verdict(r).starts_with("holds")), "{}", pretty(&d));
}

#[test]
fn rounding_a_period_cannot_move_the_witness_outside_the_motion() {
    let s = Scratch::new("rounded-period");
    let f = s.model("window.ink", "(t-span 4503599627370496s 4503599627370497s) (require lower (value (sin (deg->rad (* 480 (- (/ t 1s) 4503599627370496)))) >= -0.5))");
    let d = s.ink(["require", &f]).env("INK_NO_CACHE", "1").any();
    let c = &rows(&d)[0];
    assert_ne!(c["status"].as_str().unwrap(), "holds", "{}", pretty(c));
    assert!(c.get("t").is_none(), "{}", pretty(c));
    assert_eq!(c["motion"]["t_ranged"]["param_spans"]["t"], serde_json::json!([4503599627370496.0, 4503599627370497.0]));
}

#[test]
fn a_motion_repeats_only_over_its_real_period() {
    let s = Scratch::new("false-period");
    let f = s.model(
        "false-period.ink",
        "(param p 0.1)\n(def a (warp (sin (* (+ x 1) (/ t 1s))) p y z))\n(def b (sin (* 1.1000000000000001 (/ t 1s))))\n(t-span 0 100000000000000000s)\n(require same (value (abs (- a b)) < 0.001))\n",
    );
    let d = s.ink(["require", &f]).env("INK_NO_CACHE", "1").any();
    let c = &rows(&d)[0];
    assert!(d["all_proven"] == false && !(verdict(c) == "holds" && has(c, "accuracy")), "{}", pretty(&d));
}

#[test]
fn a_select_of_a_tolerance_is_real_in_a_period() {
    let s = Scratch::new("select-period");
    let f = s.model(
        "selected.ink",
        "(param c -1)\n(param q 0 (tol -1 1))\n(def a (sin (* (+ 1 (select c 0.1 q)) (/ t 1s))))\n(def b (sin (* 1.1000000000000001 (/ t 1s))))\n(t-span 0 100000000000000000s)\n(require same (value (abs (- a b)) < 0.001))\n",
    );
    let d = s.ink(["require", &f]).env("INK_NO_CACHE", "1").any();
    let c = &rows(&d)[0];
    assert!(d["all_proven"] == false && !(verdict(c) == "holds" && has(c, "accuracy")), "{}", pretty(&d));
}

#[test]
fn a_time_warp_moves_an_estimates_condition_with_its_value() {
    let s = Scratch::new("empirical-clock");
    let f = s.model(
        "clock.ink",
        r#"(def empirical (estimate-when (+ 1 (/ t 1s)) (< (/ t 1s) 1) "only before t=1"))
           (def nested (estimate-when (+ 4 (/ t 1s)) (> empirical 0) "needs a positive reading"))
           (require here (value nested > 0))
           (require later (value (warp nested x y z 2) > 0))
           (require earlier (value (warp empirical x y z .5) > 1))"#,
    );
    let d = s.ink(["require", &f]).any();
    let rows = d["requirements"].as_array().unwrap();
    let row = |name| rows.iter().find(|r| r["name"] == name).unwrap();
    assert_eq!(verdict(row("here")), "holds estimate");
    assert_eq!(row("later")["status"], "unknown");
    assert!(row("later")["unavailable"].as_str().unwrap().contains("only before t=1"));
    assert_eq!(verdict(row("earlier")), "holds estimate");
    assert_eq!(row("earlier")["value"], 1.5);
}

#[test]
fn a_marker_elsewhere_leaves_an_independent_derivative_bit_for_bit_unchanged() {
    let w = Scratch::new("unmarked-rate");
    let derivative = r#"(param a 1.23456789)
        (require rate (value (diff (* (sin a) (square a)) a) > 0))"#;
    let read = |name, prefix| {
        let f = w.model(name, &format!("{prefix}\n{derivative}"));
        let d = w.ink(["require", &f]).ok();
        let rate = &d["requirements"][0];
        assert_eq!(verdict(rate), "holds");
        rate["value"].as_f64().expect("numeric derivative").to_bits()
    };
    assert_eq!(read("plain.ink", ""), read("marked.ink", r#"(def unavailable (estimate-when t 0 "out"))"#));
}

#[test]
fn a_motion_over_t_says_its_units() {
    let s = Scratch::new("motion-units");
    let model = |joint: &str, drive: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(body bar (shape (move (box 20 100 10) 0 50 0)))\n\
             (assembly (arm (a 0)) (instance bar bar (at) ({joint} z a)))\n(assembly root (instance j (arm {drive})))\n"
        )
    };
    for (joint, drive, says, hint) in [
        ("turn", "(* 360 t)", "a turn's drive takes an angle (deg), and a is a time", "(* 360deg/s t)"),
        ("slide", "(* 5 t)", "a slide's drive takes a length (mm), and a is a time", "(* 360mm/s t)"),
        ("turn", "(* 40 (sin (* pi t)))", "'sin' takes an angle, and (* pi t) is a time", "(sin (* 180deg/s t))"),
        ("turn", "(* 2N t)", "a turn's drive takes an angle (deg), and a is g mm/s", "say each number's unit"),
    ] {
        let d = s.ink(["check", &s.model("bad.ink", &model(joint, drive)), "--load"]).err();
        let (m, h) = (d["error"]["message"].as_str().unwrap(), d["error"]["hint"].as_str().unwrap());
        assert!(m.starts_with(says) && h.contains(hint), "{drive}: {}", pretty(&d));
    }
    for (joint, drive) in [
        ("turn", "(* 360deg/s t)"),
        ("turn", "(* 60rpm t)"),
        ("turn", "(* 40deg (sin (* 180deg/s t)))"),
        ("turn", "(* 40 (sin (* 2rad/s t)))"),
        ("turn", "(* 90deg (/ t 0.5s))"),
        ("turn", "(trapezoid-position t 360deg/s2 180deg/s 90deg)"),
        ("turn", "45"),
        ("slide", "(* 5mm/s t)"),
        ("slide", "(* 10mm (* 2rad/s t))"),
        ("slide", "12"),
    ] {
        s.ink(["check", &s.model("good.ink", &model(joint, drive)), "--load"]).ok();
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to belts, couplings or claims over a motion")]
fn a_belt_drive_of_real_parts_is_proven_at_both_wheels_and_its_jaw() {
    let s = Scratch::new("motion-belt-drive");
    let src = r#"(import "std")
(def gt2 gt2-2mm)
(t-span 0 4s)
(def r (sync-pitch-r 2 20))
(def a (/ (* 88 (cos (* 90deg/s t))) r))
(fn turn (a) (* (/ 180 pi) a))
(def rim (extrude-z (gt-pulley-teeth-2d 20 2 0) -3.5 3.5))
(body wheel (shape (subtract rim (max (cylinder-z 2.5 10) (- x 2)))))
(body (belt (a 0)) (shape (sync-belt gt2 20 20 260 6 (neg (* a r)))))
(def n (- y (+ -40 (- r 0.254))))
(def rack (max n (neg (warp (gt-tooth-2d 2) (- (mod (- RACK x) 2) 1) (neg n) z))))
(def pocket (max (- n 0.63) (neg rack) (slab-z 7 13)))
(body jaw (shape (subtract (move (box 24 18 16) 0 -32.5 15) (- pocket 0.04))))
(assembly root
  (instance near wheel (at (rot-z (- (sync-belt-phase-a 2 20 20 260) (turn a))) (move 22.5 -40 10)))
  (instance far wheel (at (rot-z (- (+ PHASE (sync-belt-phase-b 2 20 20 260)) (* FAR (turn a)))) (move 282.5 -40 10)))
  (instance jaw jaw (at (move (+ 162.5 (* JAW a r)) 0 0)))
  (instance belt (belt a) (at (move 22.5 -40 10))))
(require near-clear (disjoint (shape-of root/belt) (shape-of root/near)))
(require far-clear (disjoint (shape-of root/belt) (shape-of root/far)))
(require jaw-clear (disjoint (shape-of root/belt) (shape-of root/jaw)))
"#;
    let made = |phase: &str, far: &str, jaw: &str| src.replace("PHASE", phase).replace("FAR", far).replace("JAW", jaw).replace("RACK", "424");
    let meshed = s.model("meshed.ink", &made("0", "1", "1"));
    let all = |a: Value| -> Vec<String> { a["requirements"].as_array().unwrap().iter().map(|r| format!("{} {}", r["name"].as_str().unwrap(), verdict(r))).collect() };
    assert_eq!(all(s.ink(["require", &meshed]).any()), ["near-clear holds", "far-clear holds", "jaw-clear holds"]);
    assert_eq!(all(s.ink(["require", &s.model("out.ink", &made("9", "1", "1.02"))]).any()), ["near-clear holds", "far-clear fails", "jaw-clear fails"]);
    // At a micron the teeth overlap both wheels slightly. Compare with require at its 0.05 mm accuracy.
    let fine = s.ink(["interfere", &meshed]).ok();
    assert_eq!(fine["overlapping_pairs"], 2, "{}", pretty(&fine));
    let p = s.ink(["interfere", &meshed, "--accuracy", "0.05"]).ok();
    let pairs: Vec<String> = p["pairs"].as_array().unwrap().iter().filter(|r| r["pair"].to_string().contains("belt")).map(verdict).collect();
    assert_eq!(pairs, ["holds", "holds", "holds"], "{}", pretty(&p));
}

#[test]
fn a_large_belt_shift_keeps_its_tooth_at_station_five() {
    let s = Scratch::new("belt-large-shift");
    let model = s.model(
        "teeth.ink",
        r#"(import "std")
(def P (path (vec (path-line (vec 0 0 0) (vec 10 0 0))) (vec 0 0 1)))
; 2^56 - 8 is exactly representable and leaves a remainder of 2 at pitch 3.
(body teeth (shape (path-repeat (rect-2d 1 1) P 3 72057594037927928)))"#,
    );
    let eval = s.ink(["eval", &model, "--points", "[[5,0,0]]", "--keys", "value"]).ok();
    assert_eq!(records(&eval["targets"][0]["results"])[0]["value"], -0.5, "{}", pretty(&eval));
}

#[test]
fn a_belt_on_its_pulley_repeats_every_tooth_however_far_it_runs() {
    let s = Scratch::new("motion-belt-period");
    let src = r#"(import "std")
(t-span 0 8s)
(def n 12)
(def p 4)
(def r (/ (* n p) (* 2 pi)))
(def P (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) r (vec 0 1 0) pi) (path-line (vec 0 (neg r) 0) (vec 40 (neg r) 0))
  (path-arc (vec 40 0 0) (vec 0 0 1) r (vec 0 -1 0) pi) (path-line (vec 40 r 0) (vec 0 r 0))) (vec 0 0 1)))
(def band (move (rect-2d 0.8 4) -0.6 0 0))
(def tooth (move (rect-2d 1.2 1.2) 0 0.4 0))
(body (belt (q 0)) (shape (let ((R (path-features tooth p (* q (/ (* n p) 360)))))
  (path-pieces P (lambda (c i) (min (path-sweep-at band c) (max (path-repeat-at R P i c) (- (abs (nth c 2)) 2)))) 1.5))))
(body pulley (shape (subtract (cylinder-z r 6) (repeat-polar (move (box 3 1.6 8) r 0 0) n) (cylinder-z 1 10))))
(def q (* 90 (/ t 1s)))
(assembly root (instance b (belt q)) (instance pul pulley (at) (turn z (* RATE q))))
(require clear (disjoint (shape-of root/b) (shape-of root/pul)))
"#;
    let a = row(s.ink(["require", &s.model("runs.ink", &src.replace("RATE", "1"))]));
    assert!(verdict(&a) == "holds" && a["motion"]["how"] == "t ranged" && a["note"].as_str().is_some_and(|n| n.contains("one period of the drive")), "{}", pretty(&a));
    let a = row(s.ink(["require", &s.model("slips.ink", &src.replace("RATE", "2"))]));
    assert!(verdict(&a).starts_with("fails"), "{}", pretty(&a));
    let p = row(s.ink(["interfere", &s.model("runs.ink", &src.replace("RATE", "1")), "--accuracy", "0.05"]));
    assert!(verdict(&p) == "holds" && p["motion"]["how"] == "t ranged", "{}", pretty(&p));
}

#[test]
fn continuous_mesh_over_a_planets_full_orbit() {
    let s = Scratch::new("motion-planet-mesh");
    let m = s.model(
        "orbit.ink",
        r#"(import "std")
(t-span 0 2s)
(def angle (* 30rpm t))
(fn disc (r lo hi) (extrude-z (circle-2d r) lo hi))
(def blank (extrude-z (involute-gear-2d 24 2 20 .1) 122 132))
(body sun (shape (min blank (disc 5.4 131 136) (disc 4 135 190))))
(body planet (shape (subtract (min blank (disc 5.4 131 136)) (disc 4 120 138))))
(assembly root
  (instance fixed sun)
  (instance pinion planet (at (move (* 48 (cos angle)) (* 48 (sin angle)) 0)) (turn z (mesh-turn 24 24 angle 0))))
"#,
    );
    let p = row(s.ink(["interfere", &m, "--accuracy", "0.1"]));
    assert!(verdict(&p) == "holds" && p["accuracy"] == 0.1 && p["motion"]["how"] == "t ranged" && nums(&p["motion"]["span"]) == [0.0, 2.0], "{}", pretty(&p));
}

#[test]
fn a_turning_screw_tracks_a_sliding_nut_across_many_turns() {
    let s = Scratch::new("screw-stroke");
    let model = s.model(
        "stroke.ink",
        r#"
        (import "std")
        (t-span 0 1s)
        (param direction -1) (param offset 0) (param twist 0) (param lug 48)
        (def travel (* 24 (/ t 1s)))
        (def radius (len2 x y))
        (def angle (atan2 y x))
        (def phase (- z (* (/ 6 (* 2 pi)) angle)))
        (def q (abs (- phase (* 2 (floor (+ (/ phase 2) 0.5))))))
        (body screw (shape (min (move (box 2 1 1) 4 0 lug) (extrude-z (circle-2d 4) -3 2)
            (max (slab-z 2 50) (- radius (- 4 q))))))
        (def a (* 3 angle)) (def h (* pi z))
        (def w (/ (atan2 (abs (- (* (sin h) (cos a)) (* (cos h) (sin a))))
                          (+ (* (cos h) (cos a)) (* (sin h) (sin a)))) pi))
        (body nut (shape (max (slab-z 0 6) (- radius 6) (- (- 4.04 w) radius))))
        (assembly root
          (instance nut nut (at (rot-z twist) (move 0 0 (+ 6 offset))) (slide z travel))
          (instance screw screw (at) (turn z (* direction 360 (/ travel 6)))))
        (require fit (disjoint (shape-of root/nut) (shape-of root/screw)) (accuracy 0.01))"#,
    );
    let check = |p: &str| s.ink(["require", &model, "--param", p]).any()["requirements"][0].clone();
    let fit = check("direction=-1");
    assert!(fit["held"] == "outright" && fit["motion"]["how"] == "t ranged" && nums(&fit["motion"]["span"]) == [0., 1.] && fit["accuracy"] == 0.01, "{}", pretty(&fit));
    // An almost right rate accumulates phase error. Moving back a whole
    // lead keeps the thread phase but hits the plain shaft. A lug midway
    // along the screw only meets the nut in the interior of the stroke.
    for p in ["direction=1", "direction=-1.02", "offset=1", "twist=60", "offset=-6", "lug=21"] {
        let hit = check(p);
        assert!(hit["status"] == "fails" && hit["witness"].is_array() && hit["accuracy"] == 0.01, "{p}: {}", pretty(&hit));
    }
}
