//! What an answer says of the wires it leaves out. (What they pull with, no answer has.)
use super::*;

/// A bar that turns about z on a fixed post, weight along -y, a cart on a screw beside it, and what is wired.
fn rig(motion: &str, wires: &str) -> String {
    let moving = if motion.contains('t') { "(t-span 0 1s)" } else { "" };
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) {moving}
        (body bar (shape (min (box-bounds 0 200 -5 5 -5 5) (box-bounds 50 60 -5 5 4 25) (box-bounds 160 170 -5 5 4 25) (box-bounds 40 45 -5 5 4 25))) (attr density 2.7g/cm3)
          (port in (at (rot-y 90) (move 60 0 20)) (pins 1) (lead 4)) (port out (at (rot-y -90) (move 160 0 20)) (pins 1) (lead 4))
          (port near (at (rot-y -90) (move 40 0 20)) (pins 1) (lead 4)))
        (body post (shape (box-bounds -50 -40 -5 5 -5 25)) (attr density 2.7g/cm3) (port p (at (rot-y 90) (move -40 0 20)) (pins 1) (lead 4)))
        (assembly (rig (a 0)) (instance post post) (instance bar bar (at) (turn z a) (limits -20 20) (effort-limits -5000N*mm 5000N*mm (accuracy 1N*mm))) {wires})
        (assembly root (instance r (rig {motion})))"#
    )
}

const RIDES: &str = "(wiring loom (wire w bar/in bar/out (fep-wire 24)))";
const CROSSES: &str = "(wiring loom (wire w post/p bar/near (fep-wire 24) (length 100)))";
const PULL: &str = "how hard these wires pull or push as they bend where parts move apart, in a cable chain or hanging: root/r/loom/w";
const WEIGHT: &str = "what these wires weigh, for they hang between parts that move apart, are not laid, or are laid only as the model stands: root/r/loom/w";

/// Over a motion, at one moment and standing still: a joint's answer names the wire that crosses it, and one it carries that has no weight in it. One that hangs across it has neither.
#[test]
fn an_effort_names_the_wires_it_leaves_out() {
    let swings = "(* 20 (sin (* 180deg/s t)))";
    let short = |w: &str, mm: u32| w.replace("(length 100)", "").replace("(fep-wire 24)", &format!("(fep-wire 24) (length {mm})"));
    for (motion, wires, pull, weight) in [
        (swings, CROSSES.to_string(), true, true),
        ("5", CROSSES.into(), true, true),
        (swings, short(CROSSES, 70), true, true),
        ("5", short(CROSSES, 70), true, true),
        (swings, short(RIDES, 60), false, true),
        ("5", RIDES.into(), false, true),
        (swings, String::new(), false, false),
        ("5", String::new(), false, false),
    ] {
        let m = model(&rig(motion, &wires));
        let said = m.effort_wires(0).unwrap_or_default();
        assert_eq!((said.contains(PULL), said.contains(WEIGHT)), (pull, weight), "{motion} {wires}: {said}");
        // One end on the moving bar does not settle a crossing wire's weight.
        assert_eq!(m.wire_effect(0, &m.at(0.)).is_some(), weight, "{motion} {wires}");
        let mut v = view(&rig(motion, &wires), &[], 0.0);
        for a in run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.iter().filter(|a| a.name.starts_with("effort-limits:")) {
            let short = a.check.inexact.unsettled.iter().any(|(_, why)| why == &said);
            assert!(a.check.status != Status::Holds || short == (pull || weight), "{motion} {wires}: {:?}", a.check.inexact.unsettled);
        }
    }
}

#[test]
fn a_slider_on_a_wired_joint_still_has_an_effort() {
    let src = rig("angle", CROSSES).replace("(assembly root", "(param angle 5) (assembly root");
    let m = model(&src);
    let bare = model(&rig("5", ""));
    let torque = m.at(0.).effort[0];
    assert!(torque > 0. && torque == bare.at(0.).effort[0], "{torque}");
    let omitted = m.effort_wires(0).unwrap();
    assert!(omitted.contains(PULL) && omitted.contains(WEIGHT), "{omitted}");
}

/// A shelf that slides up and down with a wire lying on it holds with 0.0005 N to spare, and the wire puts 0.0018 N on it.
#[test]
fn a_joint_is_told_of_a_wire_that_rests_on_what_it_moves() {
    let shelf = "(instance shelf shelf (at) (slide y b) (limits -20 20) (effort-limits -0.6362N 0.6362N))";
    let src = |rig: &str| {
        let bodies = format!("(body shelf (shape (box-bounds -30 30 -34 -24 0 40)) (attr density 2.7g/cm3)) {rig}");
        let bar = "(instance bar bar (at) (turn z a) (limits -20 20) (effort-limits -5000N*mm 5000N*mm (accuracy 1N*mm)))";
        self::rig("0", CROSSES).replace(bar, "(instance bar bar)").replace("(assembly (rig (a 0))", &bodies)
    };
    // Beside the wire, and one assembly further out than it.
    let beside = src(&format!("(assembly (rig (b 0)) {shelf}"));
    let further = src(&format!("(assembly (held (b 0)) {shelf}) (assembly (rig (a 0))")).replace("(assembly root ", "(assembly root (instance q (held 0)) ");
    for (src, joint) in [(beside, "root/r/shelf"), (further, "root/q/shelf")] {
        let mut v = view(&src, &[], 0.0);
        let answers = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts;
        let of = answers.iter().find(|a| a.name == format!("effort-limits:{joint}")).unwrap();
        assert!(of.check.status != Status::Holds, "{joint}: {:?}", of.check.inexact.unsettled);
    }
}

/// A shelf that slides, beside a wire none of what it moves holds: a yes with less to spare than the wire weighs is open, one with more says what it
/// leaves out, and a no stays one. Standing still, and rising and falling; and of one that turns, whose arm the weight is at.
#[test]
fn the_weight_of_a_wire_it_leaves_out_takes_a_thin_yes_and_no_more() {
    let bar = "(instance bar bar (at) (turn z a) (limits -20 20) (effort-limits -5000N*mm 5000N*mm (accuracy 1N*mm)))";
    let check = |motion: &str, joint: &str, shape: &str, limit: String| {
        let bodies = format!(
            "(body shelf (shape (box-bounds {shape} 0 40)) (attr density 2.7g/cm3)) (assembly (rig (b 0)) (instance shelf shelf {joint} (limits -20 20) (effort-limits -{limit} {limit}))"
        );
        let src = self::rig(motion, CROSSES).replace(bar, "(instance bar bar)").replace("(assembly (rig (a 0))", &bodies);
        let mut v = view(&src, &[], 0.0);
        let answers = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts;
        let c = answers.into_iter().find(|a| a.name == "effort-limits:root/r/shelf").unwrap().check;
        (c.status, c.inexact.left_out.join("; "), format!("{c:?}"))
    };
    // It weighs 0.635688 N, its middle 30 mm out from an axis at its edge: 19.07 N mm. The wire weighs 0.0039 N, and 0.234 N mm at its far edge.
    let swings = "(* 5 (sin (* 18deg/s t)))";
    for motion in ["0", swings] {
        for (joint, shape, unit, [no, thin, roomy]) in
            [("(at) (slide y b)", "-30 30 -34 -24", "N", [0.63, 0.637, 0.66]), ("(at (move -30 -29 0)) (turn z b)", "0 60 -5 5", "N*mm", [18.5, 19.17, 20.0])]
        {
            for (limit, status) in [(no, Status::Fails), (thin, Status::Unknown), (roomy, Status::Holds)] {
                let (is, left, all) = check(motion, joint, shape, format!("{limit}{unit}"));
                assert_eq!(is, status, "{motion} {joint} {limit}: {all}");
                assert!(status != Status::Holds || left.contains("root/r/loom/w, 0.") && left.contains(" g in all"), "{motion} {joint} {limit}: {left}");
            }
        }
    }
    // A long shaft that balances: 0.0039 N on its rim turns it by no more than its radius, not by its length.
    let shaft = "(body shelf (shape (extrude-z (circle-2d 6) -200 200)) (attr density 2.7g/cm3)) (assembly (rig (b 0)) (instance shelf shelf (at (move 0 -30 0)) (turn z b) (effort-limits -0.05N*mm 0.05N*mm))";
    for motion in ["0", swings] {
        let src = self::rig(motion, CROSSES).replace(bar, "(instance bar bar)").replace("(assembly (rig (a 0))", shaft);
        let answers = run_asserts(&mut view(&src, &[], 0.0), None, false, ClaimOptions::default()).unwrap().asserts;
        let c = &answers.iter().find(|a| a.name == "effort-limits:root/r/shelf").unwrap().check;
        assert_eq!(c.status, Status::Holds, "{motion}: {c:?}");

        // The shaft's mass can include the extension, but the short
        // shaft alone no longer encloses the places a wire can rest.
        let longer = src
            .replace("(body shelf", "(body tip (shape (box-bounds 0 100 -1 1 -1 1)) (attr density 0g/cm3)) (body shelf")
            .replace("(instance bar bar)", "(instance tip tip (at (frame-of shelf))) (instance bar bar)");
        let rating = &limits(&longer)[0].1;
        assert_eq!(rating.status, Status::Unknown, "{motion}: {rating:?}");
        assert!(format!("{rating:?}").contains("contact arm"), "{rating:?}");
    }
}

/// A rig at `at`, and in the root what is wired: `(instance zz bench)` is a wire of 0.0039 N between two posts of its own.
fn beside(rig: &str, wired: &str, at: &str) -> String {
    let moving = if at.contains('t') { "(t-span 0 1s)" } else { "" };
    let bench = "(assembly bench (instance p post) (instance q far) (wiring loom (wire w p/p q/p (fep-wire 24) (length 100))))";
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) {moving}
    (body post (shape (box-bounds -50 -40 -5 5 -5 25)) (attr density 2.7g/cm3) (port p (at (rot-y 90) (move -40 0 20)) (pins 1) (lead 4)))
    (body far (shape (box-bounds 40 50 -5 5 -5 25)) (attr density 2.7g/cm3) (port p (at (rot-y -90) (move 40 0 20)) (pins 1) (lead 4)))
    (body both (shape (min (box-bounds -50 -40 -5 5 -5 25) (box-bounds 40 50 -5 5 -5 25) (box-bounds -50 50 -5 5 -5 0))) (attr density 2.7g/cm3)
      (port p (at (rot-y 90) (move -40 0 20)) (pins 1) (lead 4)) (port q (at (rot-y -90) (move 40 0 20)) (pins 1) (lead 4)))
    (body rod (shape (cylinder-z 4 300)) (attr mass 100g)) (body bed (shape (box 300 10 100)) (attr mass 1kg))
    {bench} {rig} (assembly root {wired} (instance s (rig {at})))"#
    )
}

fn limits(src: &str) -> Vec<(String, ink_lang::claims::Check)> {
    let answers = run_asserts(&mut view(src, &[], 0.0), None, false, ClaimOptions::default()).unwrap().asserts;
    answers.into_iter().filter(|a| a.name.starts_with("effort-limits:")).map(|a| (a.name, a.check)).collect()
}

/// Motors that share a coordinate, a wire on no part of either beside them, or on the other's. What the weight does to one through a screw or
/// gear has no bound here, so its yes is open; what one carries is not in the other's effort, and a yes with less to spare than the wire weighs is open.
#[test]
fn the_weight_of_a_wire_reaches_each_of_two_motors_that_move_the_same() {
    let check = |rig: &str, wired: &str| limits(&beside(rig, wired, "90"));
    let screws = |limit: f64| {
        let rod = |n: &str, x: i32| {
            format!("(instance {n} rod (at (move {x} 0 0) (rot-x -90)) (turn z a) (effort-limits -{limit}N*mm {limit}N*mm)) (relate {n} bed (lead-screw 8 0.8 (share 1)))")
        };
        format!("(assembly (rig (a 0)) (instance bed bed (at (move 0 40 0)) (slide y (* 8 (/ a 360)))) {} {})", rod("p", -100), rod("q", 100))
    };
    // Each bears 6.245 N mm, half of what 9.81 N asks through a screw; the wire's 0.0039 N is 0.0031 N mm more.
    // At rest friction can hold the 6.24 N mm case. Keep the definite
    // overload on ideal screws and check the same load with friction.
    for (limit, efficiency, status) in [(6.24, "1", Status::Fails), (6.24, "0.8", Status::Unknown), (6.2465, "0.8", Status::Unknown), (6.26, "0.8", Status::Unknown)] {
        let of = check(&screws(limit).replace("8 0.8", &format!("8 {efficiency}")), "(instance zz bench)");
        assert_eq!(of.len(), 2, "{of:?}");
        for (name, c) in of {
            assert_eq!(c.status, status, "{name} {limit}: {c:?}");
        }
    }
    // The shelf's limit has 0.001 N to spare; the wire is held at both ends by the part beside it.
    let shelf = |limit: f64| {
        let turns = "(instance r both (at (move 0 200 0)) (turn y a) (effort-limits -1N*mm 1N*mm)) (wiring loom (wire w r/p r/q (fep-wire 24) (length 100)))";
        format!("(assembly (rig (a 0)) (instance k bed (at) (slide y a) (effort-limits -{limit}N {limit}N)) {turns})")
    };
    for (limit, status) in [(9.811, Status::Unknown), (9.83, Status::Holds)] {
        let of = check(&shelf(limit), "");
        let c = &of.iter().find(|a| a.0.ends_with("/k")).unwrap().1;
        assert_eq!(c.status, status, "{limit}: {c:?}");
        assert!(status != Status::Holds || c.inexact.left_out.iter().any(|l| l.contains("s/loom/w")), "{limit}: {c:?}");
    }
    // An elbow driven from the base through gears about the shoulder, so the two motors push against each other: 0.0039 N on the forearm is 1.8 N mm on
    // the arm, whose load is 50.05, though it hardly falls as the arm turns.
    let elbow = |limit: f64| {
        format!(
            "(body link (shape (move (box 120 14 9) 50 0 0)) (attr density 2.7g/cm3)) (body sun (shape (cylinder-z 77 6)) (attr mass 200g))
            (body fore (shape (min (cylinder-z 27 6) (move (box 120 14 6) 50 0 0))) (attr density 2.7g/cm3))
            (assembly (rig (a 0)) (instance k link (at) (turn z a) (effort-limits -{limit}N*mm {limit}N*mm))
              (instance u sun (at) (turn z (* 1.3 a)) (effort-limits -9N*m 9N*m)) (instance e fore (at (move 100 0 0) (frame-of k)) (turn z (* -0.9 a)))
              (relate u e (gear-mesh 75 25 2 20 0 1)))"
        )
    };
    for (limit, status) in [(49.9, Status::Fails), (51.0, Status::Unknown)] {
        let of = check(&elbow(limit), "(instance zz bench (at (move 0 0 900)))");
        let c = &of.iter().find(|a| a.0.ends_with("/k")).unwrap().1;
        assert_eq!(c.status, status, "{limit}: {c:?}");
    }
}

/// One motor lowers an arm whose forearm two gears keep level. The forearm falls little as the arm turns, but what the gears lose is of all that lies at its
/// end, 2.65 N mm more on the motor for 0.0039 N: that has no bound here. A bed on one screw falls by all the screw bears, so there only a thin yes is open.
#[test]
fn the_weight_of_a_wire_reaches_a_motor_through_what_gears_lose() {
    let level = |efficiency: f64| {
        let rig = format!(
            "(body link (shape (move (box 120 14 9) 50 0 0)) (attr density 2.7g/cm3)) (body g25 (shape (cylinder-z 27 6)) (attr mass 60g))
            (body long (shape (min (cylinder-z 27 6) (move (box 620 14 6) 300 0 0))) (attr mass 100g))
            (assembly (rig (a 0)) (instance k link (at) (turn z a) (effort-limits -5N*m 5N*m)) (instance s0 g25 (at))
              (instance i g25 (at (move 50 0 0) (frame-of k)) (turn z a)) (instance e long (at (move 100 0 0) (frame-of k)) (turn z (* -1 a)))
              (relate s0 i (gear-mesh 25 25 2 20 0 {efficiency})) (relate i e (gear-mesh 25 25 2 20 0 {efficiency})))"
        );
        beside(&rig, "(instance zz bench (at (move 0 0 900)))", "(- 120 (* 60 (/ t 1s)))")
    };
    for (efficiency, status) in [(0.7, Status::Unknown), (1.0, Status::Holds)] {
        let c = &limits(&level(efficiency))[0].1;
        assert_eq!(c.status, status, "{efficiency}: {c:?}");
        assert!(status == Status::Holds || format!("{c:?}").contains("No finite allowance for wire weight is available. Wire support is unresolved"), "{c:?}");
    }
    let screw = |limit: f64| {
        let rig = format!(
            "(assembly (rig (a 0)) (instance bed bed (at (move 0 40 0)) (slide y (* 8 (/ a 360))))
              (instance p rod (at (move -100 0 0) (rot-x -90)) (turn z a) (effort-limits -{limit}N*mm {limit}N*mm)) (relate p bed (lead-screw 8 0.8)))"
        );
        beside(&rig, "(instance zz bench)", "(* 360 (/ t 1s))")
    };
    let needs = model(&screw(50.0)).at(0.5).effort[0].abs();
    for (spare, status) in [(-0.05, Status::Fails), (0.004, Status::Unknown), (0.1, Status::Holds)] {
        let c = &limits(&screw(needs + spare))[0].1;
        assert_eq!(c.status, status, "{needs} {spare}: {c:?}");
    }
    // Stacked slides, each on its own screw: the head rides on both joints, but neither motor moves the other's.
    let stacked = "(assembly (rig (a 0) (b 0))
          (instance bed bed (at (move 0 40 0)) (slide y (* 8 (/ a 360)))) (instance head rod (at (move 0 40 0) (frame-of bed)) (slide y (* 8 (/ b 360))))
          (instance p rod (at (move -100 0 0) (rot-x -90)) (turn z a) (effort-limits -5N*m 5N*m)) (relate p bed (lead-screw 8 0.8))
          (instance q rod (at (move 100 0 0) (rot-x -90) (frame-of bed)) (turn z b) (effort-limits -5N*m 5N*m)) (relate q head (lead-screw 8 0.8)))";
    let of = limits(&beside(stacked, "(instance zz bench)", "(* 360 (/ t 1s)) (* 90 (/ t 1s))"));
    assert!(of.len() == 2 && of.iter().all(|(_, c)| c.status == Status::Holds), "{of:?}");
}
