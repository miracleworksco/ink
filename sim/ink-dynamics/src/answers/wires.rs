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
#[ignore]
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
