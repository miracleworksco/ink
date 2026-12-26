use super::*;

#[test]
fn sliding_contact_needs_support_between_poses() {
    let s = Scratch::new("sliding-contact");
    let m = s.model(
        "slide.ink",
        r#"(import "std")
(t-span 0 1s)
(body washer (shape (extrude-z (ring-2d 2.65 5) 0 1)))
(body pad (shape (box-bounds -0.5 0.5 -1 1 0 1)))
(def plate (box-bounds -10 42 -10 10 -3 0))
(def rails (subtract plate (box 100 5.5 10)))
; The pad clears both edges of this break at t=1/32, between the first two reads.
(def broken (subtract plate (move (box 1.5 30 10) 1 0 0)))
; Past x=24 only sheets remain. Every float on these rails makes u
; integral, while any open box also contains non-integral values.
(def u (* 2251799813685248 y))
(def sheets (max rails (select (- (floor u) u) (- x 24) -100)))
(assembly root
  (instance w washer (at) (slide x (* 32mm/s t)))
  (instance p pad (at) (slide x (* 32mm/s t))))
(require seated (touches (shape-of root/w) rails))
(require gap (touches (shape-of root/w) (move rails 0 0 -0.5)))
(require press (touches (shape-of root/w) (move rails 0 0 0.5)))
(require unsupported (touches broken (shape-of root/p)))
(require no-solid (touches (shape-of root/w) sheets))
"#,
    );
    let d = s.ink(["require", &m]).ok();
    let r = rows(&d);
    assert_eq!(verdict(&r[1]), "fails", "{}", pretty(&d));
    assert_eq!(verdict(&r[2]), "fails", "{}", pretty(&d));
    assert!(matches!(verdict(&r[3]).as_str(), "unknown" | "fails"), "{}", pretty(&d));
    assert!(matches!(verdict(&r[4]).as_str(), "unknown" | "fails"), "{}", pretty(&r[4]));
    let lost = row(s.ink(["require", &m, "--name", "unsupported", "--t-span", "0.03:0.0325"]));
    assert_eq!(verdict(&lost), "fails", "{}", pretty(&lost));
    assert!(verdict(&r[0]) == "holds" && r[0]["motion"]["how"] == "t ranged" && r[0]["covers"]["t"] == "every value", "{}", pretty(&r[0]));
}

#[test]
fn a_motor_riding_a_carriage_on_its_plate_touches_it_in_the_frame_they_rest_in() {
    let s = Scratch::new("motion-seated");
    let seat = s.model(
        "seated.ink",
        r#"(import "std")
(t-span 0 2s)
(body rail (shape (box 200 20 4)))
(body plate (shape (move (box 40 30 4) 0 0 4)))
(body motor (shape (move (box 20 20 20) 0 0 16)))
(assembly carriage (instance p plate) (instance m motor) (instance f motor (at (move 0 0 0.2)))
  (instance l motor (at) (slide z (* 0.5 (abs (- (/ t 1s) 1))))))
(assembly root (instance r rail) (instance c carriage (at) (slide x (* 40mm/s t))))
(require seated (touches (shape-of root/c/m) (shape-of root/c/p)))
(require floating (touches (shape-of root/c/f) (shape-of root/c/p)))
(require lifted (touches (shape-of root/c/l) (shape-of root/c/p)))
"#,
    );
    let d = s.ink(["require", &seat]).ok();
    let (seated, floating, lifted) = (&rows(&d)[0], &rows(&d)[1], &rows(&d)[2]);
    assert!(verdict(seated) == "holds", "{}", pretty(seated));
    assert!(verdict(floating) == "fails" && note(floating).contains("not touching"), "{}", pretty(floating));
    assert!(verdict(lifted) == "fails" && num(&lifted["t"]) != 1.0, "{}", pretty(lifted));
}

#[test]
fn pairs_riding_one_carriage_are_still_questions_and_a_belt_reading_t_is_boxed_over_the_motion() {
    let s = Scratch::new("motion-riding");
    let group = s.model(
        "riding.ink",
        r#"(import "std")
(t-span 0 2s)
(body rail (shape (box 200 20 4)))
(body plate (shape (move (box 40 30 4) 0 0 4)))
(body motor (shape (move (box 20 20 20) 0 0 16)))
(body pad (shape (box 6 6 2)))
(body cube (shape (move (box 4 4 4) 0 0 3)))
(body belt (shape (move (box (+ 100 (* 20 (/ t 1s))) 6 1.4) 0 -100 0)))
(assembly carriage (instance p plate) (instance m motor (at (move 10 0 0))) (instance x motor (at (move -10.5 0 -1)))
  (instance pa pad (at (move -10 40 0))) (instance ca cube (at (move -10 40 0))) (instance pb pad (at (move 10 40 0))) (instance cb cube (at (move 10 40 0))))
(assembly root (instance r rail) (instance b belt) (instance c carriage (at) (slide x (* 40mm/s t))))
"#,
    );
    let d = s.ink(["interfere", &group]).ok();
    let riding = |p: &Value| p["pair"].as_array().unwrap().iter().all(|x| x.as_str().unwrap().starts_with("root/c/"));
    assert!(
        verdict(pair(&d, "root/c/p", "root/c/m")) == "holds"
            && verdict(pair(&d, "root/c/p", "root/c/x")) == "fails"
            && pair(&d, "root/c/pb", "root/c/cb")["cached"] == true
            && rows(&d).iter().all(|p| riding(p) != has(p, "motion")),
        "{}",
        pretty(&d)
    );
    assert!(!has(&d, "unbounded_items") && !rows(&d).iter().any(|p| p["pair"].as_array().unwrap().contains(&json!("root/b"))), "{}", pretty(&d));
}

/// A belt whose route follows a carriage is boxed over pieces of the span, each its own search: one box over
/// the whole span is as wide as everywhere the route goes, and its height was found no closer than that width
/// let a search tell (on the OSH Cut CoreXY, 27 mm for a 6 mm belt, so a wheel 3 mm above the other belt's plane
/// was searched for nine minutes). A block above the belt's plane is apart by its boxes; one the run reaches
/// only late in the travel is still a clash.
#[test]
fn a_belt_whose_route_follows_a_carriage_is_boxed_closely_and_still_meets_what_it_reaches_late() {
    let s = Scratch::new("motion-route-boxes");
    let m = s.model(
        "route.ink",
        r#"(import "std")
(t-span 0 2s)
(fn ramp (a) (clamp (- (/ t 1s) a) 0 1))
(def r (sync-pitch-r 2 24))
(def X (+ -70 (* 40 (- (ramp 0) (* 0.5 (ramp 1))))))
(def Y (+ 20 (* 80 (ramp 1))))
(def circles (vec (vec 0 Y r 1 1) (vec 0 200 r 1 1)))
(body belt (shape (belt-route gt2-2mm (vec X (- Y r)) circles (vec -90 (+ 200 r)) 6 0)))
(body block (shape (box 6 6 4)))
(assembly root (instance belt belt) (instance above block (at (move -20 85 6.5))) (instance late block (at (move -20 85 0))))
"#,
    );
    let d = s.ink(["interfere", &m]).any();
    let late = pair(&d, "root/belt", "root/late");
    assert!(verdict(late).starts_with("fails") && d["overlapping_pairs"] == 1 && d["undecided_pairs"] == 0, "{}", pretty(&d));
    assert!(!has(&d, "unbounded_items") && !rows(&d).iter().any(|p| p["pair"].as_array().unwrap().contains(&json!("root/above"))), "{}", pretty(&d));
}

#[test]
fn a_near_point_says_its_moment_where_the_frame_cancels_time() {
    let s = Scratch::new("motion-held-frame");
    let m = s.model(
        "pair.ink",
        "(import \"std\")\n(t-span 2s 3s)\n(body a (shape (box 10 10 10)))\n(body b (shape (box 10 10 10)))\n\
         (assembly root (instance a a (at) (slide x (* 10mm/s t))) (instance b b (at (move 9.95 0 0)) (slide x (* 10mm/s t))))\n\
         (require clear (disjoint (shape-of root/a) (shape-of root/b)) (accuracy 0.1))\n",
    );
    let d = s.ink(["require", &m]).ok();
    let a = &d["requirements"][0];
    let (t, x) = (num(&a["near"]["params"]["t"]), num(&a["near"]["at"][0]));
    assert!(verdict(a) == "holds" && a["held"] == "to the accuracy" && (2.0..=3.0).contains(&t) && (10.0 * t + 4.95 < x && x < 10.0 * t + 5.0), "{}", pretty(&d));
    assert!(!has(&a["param_spans"], "t"), "{}", pretty(&d));
}

#[test]
fn a_field_reading_t_only_times_a_param_at_zero_is_checked_once() {
    let s = Scratch::new("motion-still-belt");
    let belt = s.model(
        "still-belt.ink",
        r#"(import "std")
(param anim 0)
(t-span 0 10s)
(body belt (shape (box (+ 100 (* anim (sin (* 1rad/s t)))) 6 1.4)))
(body plate (shape (move (box 50 50 4) 0 0 -2.7)))
(require on (touches (shape-of belt) (shape-of plate)))
"#,
    );
    let still = row(s.ink(["require", &belt]));
    let moving = row(s.ink(["require", &belt, "--param", "anim=1"]));
    assert!(
        verdict(&still) == "holds" && !has(&still, "motion") && verdict(&moving) == "holds" && moving["motion"]["how"] == "t ranged" && moving["covers"]["t"] == "every value",
        "{}\n{}",
        pretty(&still),
        pretty(&moving)
    );
}

#[test]
fn a_part_still_over_its_span_is_checked_at_a_moment_of_it_not_at_t_zero() {
    let s = Scratch::new("motion-phase");
    let phase = r#"(import "std")
HEAD(body block (shape (box 10 10 10)))
(body wall (shape (move (box 10 10 10) 15 0 0)))
(assembly root (instance w wall) (instance b block (at) (slide x (* SLID (min 1 (/ t 1s)))) (limits 0 5)))
(require clear (disjoint (shape-of root/b) (shape-of root/w)))
(require seated (touches (shape-of root/b) (shape-of root/w)))
"#;
    let by_flag = s.model("phase.ink", &phase.replace("HEAD", "").replace("SLID", "10"));
    let by_file = s.model("phase-file.ink", &phase.replace("HEAD", "(t-span 1.5s 2s)\n").replace("SLID", "10"));
    for d in [s.ink(["require", &by_flag, "--t-span", "1.5:2"]).ok(), s.ink(["require", &by_file]).ok()] {
        assert!(verdicts(&d) == ["fails"; 3], "{}", pretty(&d));
    }
    let touch = s.model("phase-touch.ink", &phase.replace("HEAD", "").replace("SLID", "5"));
    let seat = row(s.ink(["require", &touch, "--t-span", "1.5:2", "--name", "seated"]));
    assert!(verdict(&seat) == "holds", "{}", pretty(&seat));
    let d = s.ink(["interfere", &by_flag, "--t-span", "1.5:2"]).ok();
    assert!(d["overlapping_pairs"] == 1 && d["pairs_apart_by_bounding_boxes"] == 0, "{}", pretty(&d));
}

#[test]
fn parts_following_each_other_on_a_track_are_apart_by_their_boxes_over_pieces_of_the_motion() {
    let s = Scratch::new("motion-track");
    let track = s.model(
        "track.ink",
        r#"(import "std")
(t-span 0 1s)
(body block (shape (box 2 2 2)))
(assembly root (instance lead block (at (move (* 100 (/ t 1s)) 0 0))) (instance next block (at (move (- (* 100 (/ t 1s)) 10) 0 0))))
"#,
    );
    let bob = s.model(
        "track-bob.ink",
        r#"(import "std")
(t-span 0 1s)
(body block (shape (box 2 2 2)))
(body bob (shape (move (box 2 2 2) 0 0 (* 0.1 (sin (* 360 (/ t 1s)))))))
(assembly root (instance lead block (at (move (* 100 (/ t 1s)) 0 0))) (instance next bob (at (move (- (* 100 (/ t 1s)) 10) 0 0))))
"#,
    );
    for m in [track, bob] {
        let d = s.ink(["interfere", &m]).ok();
        assert!(rows(&d).is_empty() && d["pairs_apart_by_bounding_boxes"] == 1, "{m}:\n{}", pretty(&d));
    }
}

#[test]
fn a_planet_placed_by_t_in_a_ring_is_asked_over_t_as_its_input() {
    let s = Scratch::new("motion-planet");
    for (orbit, want) in [("12", "holds"), ("13.5", "fails")] {
        let pl = s.model(
            &format!("planet-{orbit}.ink"),
            &format!(
                r#"(import "std")
(t-span 0 1s)
(body ring (shape (subtract (cylinder-z 30 6) (cylinder-z 20 8))))
(body planet (shape (subtract (min (cylinder-z 5 4) (move (box 4 1 4) 5 0 0)) (cylinder-z 1 8))))
(assembly root (instance r ring) (instance p planet (at (rot-z (* -720 (/ t 1s))) (move {orbit} 0 0) (rot-z (* 72 (/ t 1s))))))
(require apart (disjoint (shape-of root/r) (shape-of root/p)))
"#
            ),
        );
        let p = row(s.ink(["interfere", &pl]));
        assert!(verdict(&p) == want && !has(&p, "over"), "{orbit} out: {}", pretty(&p));
        let a = row(s.ink(["require", &pl]));
        let ok = verdict(&a) == want && (want == "holds" || (0.0..=1.0).contains(&num(&a["t"])));
        assert!(ok, "{orbit} out, asserted: {}", pretty(&a));
    }
}

#[test]
fn a_shaft_tilted_by_its_placement_in_a_still_bore_is_one_still_question_about_any_axis() {
    let s = Scratch::new("motion-tilted-shaft");
    let model = |axis: &str, r: &str| {
        let (bore, turn) = match axis {
            "y" => ("(move (cylinder-y 4 12) 0 0 15)", "(rot-x -90)"),
            _ => ("(move (cylinder-z 4 12) 0 0 15)", "(move 0 0 0)"),
        };
        let screw = if axis == "y" { "(move (cylinder-z 1.5 2) 0 0 20.4)" } else { "(move (cylinder-x 1.5 2) 5.4 0 15)" };
        let block = if axis == "y" { "(box 30 10 20)" } else { "(box 30 20 10)" };
        format!(
            "(import \"std\")\n(t-span 0 12s)\n(def tilt (* 35 (cos (* 30 (/ t 1s)))))\n\
             (body block (shape (min (subtract (move {block} 0 0 15) {bore}) {screw})))\n(body shaft (shape (cylinder-z {r} 300)))\n\
             (assembly carrier (instance s shaft (at {turn})))\n\
             (assembly root (instance b block (at (move 0 0 25))) (instance c carrier (at (rot-{axis} tilt) (move 0 0 40))))\n"
        )
    };
    for axis in ["y", "z"] {
        let p = row(s.ink(["interfere", &s.model(&format!("tilted-{axis}.ink"), &model(axis, "4"))]));
        let still = p["motion"]["how"] == "t ranged" && !has(&p["param_spans"], "t");
        assert!(verdict(&p) == "holds" && still, "about {axis}: {}", pretty(&p));
        let p = row(s.ink(["interfere", &s.model(&format!("tilted-{axis}-fat.ink"), &model(axis, "4.2"))]));
        assert!(verdict(&p) == "fails", "oversize, about {axis}: {}", pretty(&p));
    }
}

#[test]
fn parts_fixed_together_riding_a_motion_are_a_still_question() {
    let s = Scratch::new("motion-rigid-group");
    for (sunk, want) in [(0.0, "holds"), (0.5, "fails")] {
        let rg = s.model(
            &format!("rigid-group-{sunk}.ink"),
            &format!(
                r#"(import "std")
(t-span 0 1s)
(body plate (shape (box 20 20 2)))
(body block (shape (move (box 6 6 6) 0 0 {})))
(body post (shape (move (cylinder-z 0.3 20) 14.6 0 0)))
(assembly payload (instance plate plate) (instance block block))
(assembly root (instance post post) (instance p payload (at (rot-x (* 20 (/ t 1s))) (rot-z (* 90 (/ t 1s))))))
"#,
                4.0 - sunk
            ),
        );
        let d = s.ink(["interfere", &rg]).ok();
        let rigid = pair(&d, "root/p/plate", "root/p/block");
        let passing = rows(&d).iter().find(|p| p["pair"] == json!(["root/post", "root/p/plate"]));
        let at = s.ink(["interfere", &rg, "--t", "0.7"]).ok();
        assert!(
            verdict(rigid) == want && !has(rigid, "motion") && passing.is_none_or(|p| verdict(p) == "holds") && verdict(pair(&at, "root/p/plate", "root/p/block")) == want,
            "sunk {sunk}:\n{}\n{}",
            pretty(&d),
            pretty(&at)
        );
    }
}

#[test]
fn a_pair_far_out_whose_world_placements_round_together_is_checked_in_the_world() {
    let s = Scratch::new("motion-far");
    let far = s.model(
        "shared-frame-far.ink",
        r#"(import "std")
(t-span 0 0.001s)
(body cube (shape (box 0.4 0.4 0.4)))
(assembly (pair (q 0))
 (instance a cube (at) (turn z q))
 (instance b cube (at (move 1 0 0)) (turn z (* 2 q))))
(assembly root (instance p (pair (* 360 (/ t 1s))) (at (move 9007199254740992 0 0))))
"#,
    );
    let d = s.ink(["interfere", &far]).err();
    assert!(d["error"]["message"].as_str().is_some_and(|m| m.contains("a coordinate 9")), "{}", pretty(&d));
}

#[test]
fn a_witness_in_a_frame_far_out_is_no_failure_where_the_world_does_not_show_it() {
    let s = Scratch::new("motion-far-frame");
    let mo = s.model(
        "far.ink",
        r#"(import "std")
(t-span 0 1s)
(body a (shape (move (sphere 0.25) 1 0 0)))
(body b (shape (move (sphere 0.25) 1.1 0 0)))
(assembly root
 (instance a a (at (move (+ 1e16 (* 0.001 (/ t 1s))) 0 0)))
 (instance b b (at (move (+ 1e16 (* 0.001 (/ t 1s))) 0 0))))
(require apart (disjoint (shape-of root/a) (shape-of root/b)))
"#,
    );
    let a = row(s.ink(["require", &mo]));
    assert!(verdict(&a) != "fails", "{}", pretty(&a));
    let mo = s.model(
        "far-clearance.ink",
        r#"(import "std")
(t-span 0 1s)
(body a (shape (sphere 0.25)))
(body b (shape (move (sphere 0.25) 0.1 0 0)))
(assembly root
 (instance a a (at (move (+ 1e16 (* 0.001 (/ t 1s)) 1) 0 0)))
 (instance b b (at (move (+ 1e16 (* 0.001 (/ t 1s)) 1) 0 0))))
(require clear (clearance (shape-of root/a) (shape-of root/b) 0.5))
"#,
    );
    let a = row(s.ink(["require", &mo]));
    assert!(verdict(&a) != "fails", "{}", pretty(&a));
}

#[test]
fn parts_riding_a_scaling_link_are_not_asked_once() {
    let s = Scratch::new("motion-riding-scale");
    let model = |a: &str, b: &str, axis: &str, claim: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(body a (shape {a}))\n(body b (shape {b}))\n(assembly pair (instance a a) (instance b b))\n\
             (assembly root (instance pair pair (at (rot 0 0 {axis} (* 180 (/ t 1s))))))\n(require gap {claim})\n"
        )
    };
    let models = [
        model("(move (sphere 1) -1.5 0 0)", "(move (sphere 1) 1.5 0 0)", "2.6e-162", "(clearance (shape-of root/pair/a) (shape-of root/pair/b) .95)"),
        model("(move (sphere 1) -.96 0 0)", "(move (sphere 1) .96 0 0)", "1.6e-162", "(disjoint (shape-of root/pair/a) (shape-of root/pair/b))"),
        model("(sphere 1)", "(move (sphere 1) 1000000000004 0 0)", "1.0000150000000001e-156", "(clearance (shape-of root/pair/a) (shape-of root/pair/b) 1000000000001.5)"),
    ];
    for (k, text) in models.iter().enumerate() {
        let a = row(s.ink(["require", &s.model(&format!("riding-{k}.ink"), text)]));
        assert!(verdict(&a) != "holds", "{text}\n{}", pretty(&a));
    }
}

#[test]
fn a_pair_over_its_joint_is_framed_only_by_a_rotation() {
    let s = Scratch::new("motion-joint-scaled");
    let mo = s.model(
        "scaled.ink",
        r#"(import "std")
(t-span 0 1s)
(body a (shape (move (sphere 1) 1.95 0 0)))
(body b (shape (sphere 1)))
(assembly root
 (instance a a (at (axes (origin 0 0 0) (x 2.6e-162 0 0) (z 0 0 1)) (move (* 10 (/ t 1s)) 0 0)))
 (instance b b (at (move (* 10.01 (/ t 1s)) 0 0))))
(require apart (disjoint (shape-of root/a) (shape-of root/b)))
"#,
    );
    let a = row(s.ink(["require", &mo]));
    assert!(verdict(&a) != "holds", "{}", pretty(&a));
}

#[test]
fn a_target_path_does_not_change_an_interference_answer() {
    let s = Scratch::new("motion-target-prefix");
    let mo = s.model(
        "prefix.ink",
        r#"(import "std")
(t-span 0 1s)
(body a (shape (sphere 1)))
(body b (shape (move (sphere 1) 1.82 0 0)))
(assembly pair
 (instance a a (at (move (* 10 (/ t 1s)) 0 0)))
 (instance b b (at (move (* 10.01 (/ t 1s)) 0 0))))
(assembly root
 (instance pair pair (at (axes (origin 0 0 0) (x 1.6e-162 0 0) (z 0 0 1)))))
"#,
    );
    let refused = |target: &str| s.ink(["interfere", &mo, "--target", target]).err()["error"]["message"].clone();
    let (inner, outer) = (refused("root/pair"), refused("root"));
    assert!(inner == outer && inner.as_str().is_some_and(|m| m.contains("1.6e-162")), "{inner} / {outer}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to how a turn's unchanged parts are placed (motion frames)")]
fn a_turn_shared_by_part_of_a_shape_moves_only_that_part() {
    let s = Scratch::new("motion-pivot-shared");
    let model = |claim: &str| {
        format!(
            r#"(import "std")
(t-span 0 1s)
(def pulse (* 0.005 (square (sin (deg->rad (* 172800 (/ t 1s)))))))
(body anchor (shape (min (tag ball (sphere 2)) (tag axial (+ z 7)))))
(body pin (shape (sphere 1.5)))
(body axial (shape (+ z 7)))
(assembly root
 (instance a anchor (at (move (* 10 (/ t 1s)) 0 0)))
 (instance b pin (at (rot-z (* 5 (/ t 1s))) (move (* 10 (/ t 1s)) 0 pulse)))
 (instance c axial (at (rot-z (* 5 (/ t 1s))) (move (* 10 (/ t 1s)) 0 pulse))))
(def region (max (shape-of root/a ball) (- 1 (* 1000 (- (shape-of root/a axial) (shape-of root/c))))))
(require hit {claim})
"#
        )
    };
    for (k, claim) in ["(clearance region (shape-of root/b) 0.05)", "(disjoint region (shape-of root/b))", "(subset region (neg (shape-of root/b)))"].iter().enumerate() {
        let a = row(s.ink(["require", &s.model(&format!("shared-{k}.ink"), &model(claim))]));
        assert!(verdict(&a) != "holds", "{claim}: {}", pretty(&a));
    }
}

#[test]
fn a_turn_about_a_round_part_is_dropped_only_where_proven_a_rotation() {
    let s = Scratch::new("motion-pivot-scaled");
    let mo = s.model(
        "scaled.ink",
        r#"(import "std")
(t-span 0 1s)
(def pulse (square (sin (deg->rad (* 172800 (/ t 1s))))))
(body probe (shape (move (sphere 0.1) 1.15 0 0)))
(body pin (shape (cylinder-z 1 2)))
(assembly root
 (instance a probe (at (move (* 10 (/ t 1s)) 0 0)))
 (instance b pin (at (axes (origin 0 0 0) (x 1.8e-162 0 0) (z 0 0 1)) (rot-z (* 5 (/ t 1s))) (move (* 10 (/ t 1s)) 0 0))))
(def active (max (shape-of root/a) (- 0.5 pulse)))
(require hit (clearance active (shape-of root/b) 0.01))
"#,
    );
    let a = row(s.ink(["require", &mo]));
    assert!(verdict(&a) != "holds", "{}", pretty(&a));
}

#[test]
fn a_pair_placed_a_hair_from_a_rotation_is_not_proven_apart_by_its_partners_lever() {
    let s = Scratch::new("motion-partner-lever");
    let model = |a_axes: &str, b_local: &str, b_at: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(body a (shape (sphere 1)))\n(body b (shape (move (sphere 1) {b_local})))\n(assembly root\n (instance a a (at (axes (origin 0 0 0) {a_axes}) (move (* 100000 (/ t 1s)) 0 0)))\n (instance b b (at (move {b_at}))))\n(require apart (disjoint (shape-of root/a) (shape-of root/b)))\n"
        )
    };
    let models = [
        model("(x 2.2227587517078364e-162 0 0) (z 0 0 1)", "-999999998.5 0 0", "(+ 1000000000 (* 100000.01 (/ t 1s))) 0 0"),
        model("(x 2.2227609722438268e-162 0 0) (z 0 0 1)", "-999998.5 0 0", "(+ 1000000 (* 100000.01 (/ t 1s))) 0 0"),
        model("(x 2.2227609722438268e-162 0 0) (z 0 0 2.2227598608644524e-162)", "-999998.5 0 0", "(+ 1000000 (* 100000.01 (/ t 1s))) 0 0"),
        model("(x 1 0 1) (z 0 0 2.2227609722438268e-162)", "0 0 -999998.5", "(* 100000.01 (/ t 1s)) 0 1000000"),
    ];
    for (k, text) in models.iter().enumerate() {
        let a = row(s.ink(["require", &s.model(&format!("lever-{k}.ink"), text)]));
        assert!(verdict(&a) != "holds", "{text}\n{}", pretty(&a));
    }
}

#[test]
fn a_placement_no_isometry_is_not_swept_forward() {
    let s = Scratch::new("motion-swept-nonrigid");
    let m = s.model(
        "swept.ink",
        r#"(import "std")
(t-span 0 1s)
(body a (shape (move (sphere 1) 100 0 0)))
(body b (shape (move (sphere 1) 123.5 0 0)))
(assembly root
 (instance a a (at (axes (origin 0 0 0) (x 1.8e-162 0 0) (z 0 0 1)) (move (* 0.1 (/ t 1s)) 0 0)))
 (instance b b))
(require apart (disjoint (shape-of root/a) (shape-of root/b)))
"#,
    );
    let d = s.ink(["interfere", &m, "--target", "root"]).err();
    assert!(d["error"]["message"].as_str().is_some_and(|e| e.contains("1.8e-162")), "{}", pretty(&d));
    assert!(verdict(&row(s.ink(["require", &m]))) == "unknown");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to which moving parts are asked once (isometries over the span)")]
fn parts_riding_a_translation_infinite_at_a_moment_are_not_asked_once() {
    let s = Scratch::new("motion-nonfinite-riding");
    let pair = |claim: &str, b: &str, at: &str| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)))\n(assembly pair (instance a ball) (instance b ball (at (move {b} 0 0))))\n(assembly root (instance pair pair (at (move {at} 0 0))))\n(require it ({claim} (shape-of root/pair/a) (shape-of root/pair/b)))\n"
        )
    };
    let roots = "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere 1)))\n(assembly root (instance a ball (at (move (ln (square (- (/ t 1s) 0.5))) 0 0))) (instance b ball (at (move (+ 1 (ln (square (- (/ t 1s) 0.5)))) 0 0))))\n(require it (overlaps (shape-of root/a) (shape-of root/b)))\n";
    for (k, text) in [
        pair("overlaps", "1", "(ln (square (- (/ t 1s) 0.5)))"),
        pair("touches", "2", "(ln (square (- (/ t 1s) 0.5)))"),
        pair("touches", "2", "(ln (- 1 (/ t 1s)))"),
        roots.to_string(),
    ]
    .iter()
    .enumerate()
    {
        let a = row(s.ink(["require", &s.model(&format!("nonfinite-{k}.ink"), text)]));
        assert!(verdict(&a) != "holds" && a["motion"]["how"] != "asked once", "{text}\n{}", pretty(&a));
    }
}

#[test]
fn shapes_carried_round_one_axis_repeat_in_the_frame_that_goes_round_with_them() {
    let s = Scratch::new("motion-carried-round");
    let src = r#"(import "std")
(t-span 0 SPAN)
(body wheel (shape WHEEL))
(def c (* 10deg/s t))
(assembly root
  (instance sun wheel (at) (turn z (* 30deg/s t)))
  (instance planet wheel (at (move 20 0 0) (rot-z c)) (turn z (* SPIN t))))
(require clear (disjoint (shape-of root/sun) (shape-of root/planet)))
"#;
    let lobed = "(min (cylinder-z 8 4) (max (repeat-polar (move (box 6 2 4) 8 0 0) 6) (cylinder-z 9.5 4)))";
    let a = row(s.ink(["require", &s.model("six.ink", &src.replace("SPAN", "36s").replace("WHEEL", lobed).replace("SPIN", "-20deg/s"))]));
    assert!(verdict(&a) == "holds" && a["motion"]["how"] == "t ranged" && num(&a["param_spans"]["t"][1]) < 3.01, "{}", pretty(&a));
    let one = "(min (cylinder-z 8 4) (move (box 6 2 4) 8 0 0))";
    let a = row(s.ink(["require", &s.model("one.ink", &src.replace("SPAN", "100s").replace("WHEEL", one).replace("SPIN", "-15deg/s"))]));
    assert!(verdict(&a) == "fails" && (num(&a["t"]) - 36.0).abs() < 1.0, "{}", pretty(&a));
    let window = &a["param_spans"]["t"];
    assert!((num(&window[1]) - num(&window[0]) - 72.0).abs() < 1e-6, "{}", pretty(&a));
    let a = row(s.ink(["require", &s.model("short.ink", &src.replace("SPAN", "30s").replace("WHEEL", one).replace("SPIN", "-15deg/s"))]));
    assert!(verdict(&a) == "holds", "{}", pretty(&a));
}
