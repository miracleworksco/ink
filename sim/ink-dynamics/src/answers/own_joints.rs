//! Motors reading one coordinate, nothing declared joining them: each carries its own joint's load, as it does where each
//! has a coordinate of its own passed the same motion.

use super::bounded::every_moment_inside;
use super::{claims, every_claim_at, model};
use crate::Model;
use ink_lang::claims::Status;

/// `rig` with its motors reading `a` and `b`, both passed `motion`; or, `one`, all reading `a`.
fn rig(bodies: &str, joints: &str, motion: &str, one: bool) -> String {
    let (params, passed, joints) = match one {
        true => ("(a 0)", motion.to_string(), joints.replace("$b", "a")),
        false => ("(a 0) (b 0)", format!("{motion} {motion}"), joints.replace("$b", "b")),
    };
    format!(
        r#"(import "std") (gravity 0.4m/s2 -9.81m/s2 1m/s2) (t-span 0 1s)
        {bodies}
        (assembly (rig {params}) {})
        (assembly root (instance s (rig {passed})))"#,
        joints.replace("$a", "a")
    )
}

/// Every motor's effort, its band and its claim, one coordinate against two.
fn as_apart(what: &str, bodies: &str, joints: &str, motion: &str) -> (Model, Model) {
    let (mut one, two) = (model(&rig(bodies, joints, motion, true)), model(&rig(bodies, joints, motion, false)));
    for k in 0..=20 {
        let t = f64::from(k) / 20.0;
        let (m, n) = (one.over((0.0, 1.0), t), two.over((0.0, 1.0), t));
        for (a, act) in one.actuators.iter().enumerate() {
            assert_eq!((one.refusal(a, &m), two.refusal(a, &n)), (None, None), "{what}, {}", act.path);
            let (x, y) = (m.effort[a], n.effort[a]);
            let band = one.effort_band(a, &m) + two.effort_band(a, &n) + 1e-9 * y.abs().max(1.0);
            assert!((x - y).abs() <= band && band < 0.02 * y.abs().max(20.0), "{what}, {} at {t}: {x} on one coordinate, {y} on its own, within {band}", act.path);
            let real = one.at_once(t).effort[a];
            assert!((x - real).abs() <= one.effort_band(a, &m), "{what}, {} at {t}: read {x}, {real} at the moment itself", act.path);
        }
    }
    if one.couplings().is_empty() {
        for a in 0..one.actuators.len() {
            let width = every_moment_inside(&mut one, a, (0.0, 1.0), 400);
            assert!(width < 0.05, "{what}, {a}: its steps' bounds reach {width} of its peak past its range");
        }
    }
    (one, two)
}

/// A motor whose drive stands still while what it reads moves holds its own joint's load, as the same motor does on a coordinate
/// of its own passed the same motion. By hand, 1 kg level under 9.81 m/s2, 100 mm out.
#[test]
fn a_motor_standing_still_holds_its_joints_load() {
    // k's drive as written of `a`, or (`own`) of a coordinate of its own.
    let src = |gravity: &str, limit: &str, drive: &str, own: bool, parts: &str| {
        let (reads, passed) = if own { ("b".to_string(), drive.replace('$', "(/ t 1s)")) } else { (drive.replace('$', "a"), "0rad".into()) };
        format!(
            r#"(import "std") (gravity 0 {gravity} 0) (t-span 0 1s)
            (body link (shape (move (box 120 10 4) 50 0 0)) (attr mass 0.001g)) (body bob (shape (cylinder-z 40 40)) (attr mass 1kg))
            (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g))
            (assembly (rig (a 0) (b 0rad)) (instance k link (at) (turn z {reads}) (effort-limits {limit})) {})
            (assembly root (instance r (rig (/ t 1s) {passed})))"#,
            parts.replace('$', &reads)
        )
    };
    let read = |src: &str, t: f64| {
        let m = model(src);
        let x = m.over((0.0, 1.0), t);
        let claim = claims(src).into_iter().find(|c| c.0.ends_with("/k")).unwrap();
        (m.refusal(0, &x), x.effort[0], m.effort_band(0, &x), claim)
    };
    let (still, on_it) = ("(* 1rad (max 0 (- $ 2)))", "(instance m bob (at (move 100 0 0) (frame-of k)))");
    for (gravity, limit, effort, status) in [
        ("-9.81m/s2", "-970N*mm 970N*mm", 981.0, Status::Fails),
        ("-9.81m/s2", "-970N*mm 990N*mm", 981.0, Status::Holds),
        ("9.81m/s2", "-970N*mm 990N*mm", -981.0, Status::Fails),
        ("-9.81m/s2", "0N*mm 0N*mm", 981.0, Status::Fails),
        ("0", "-1N*mm 1N*mm", 0.0, Status::Holds),
    ] {
        for own in [false, true] {
            let (why, x, _, claim) = read(&src(gravity, limit, still, own, on_it), 0.3);
            assert!(why.is_none() && (x - effort).abs() < 1e-3 && claim.1 == status, "{gravity}, {limit}, {own}: {why:?} {x}, {claim:?}");
        }
    }
    // Its rate touches 0 for an instant, under an elbow that moves: no dip to 0 there.
    let elbow = "(instance e link (at (move 100 0 0) (frame-of k)) (turn z (* 2rad a)) (effort-limits -2N*m 2N*m)) (instance m bob (at (move 100 0 0) (frame-of e)))";
    let [(_, x, band, _), (_, y, more, _)] = [false, true].map(|own| read(&src("-9.81m/s2", "-3N*m 3N*m", "(* 1rad (- $ 0.5) (- $ 0.5))", own, elbow), 0.5));
    assert!((x - y).abs() <= band + more && y > 1000.0, "{x} against {y} within {}", band + more);
    // Placed by the same drive and carried by nothing declared, or put on it by a formula of t, the bob may be this motor's or not.
    for bob in ["(at (move 100 0 0) (rot-z $))", "(select (- t 0.6s) (at (move 300 0 0)) (at (move 100 0 0) (frame-of k)))"] {
        let (why, _, _, claim) = read(&src("-9.81m/s2", "-970N*mm 970N*mm", still, false, &format!("(instance m bob {bob})")), 0.3);
        assert!(why.is_some_and(|w| w.contains("root/r/m")) && claim.1 == Status::Unknown, "{claim:?}");
    }
    // Under an elbow that turns and that nothing drives, what the arm holds is no answer: the motion as written is held by nothing.
    for (limits, status) in [("(effort-limits -2N*m 2N*m)", Status::Holds), ("", Status::Unknown)] {
        let elbow = format!("(instance e link (at (move 100 0 0) (frame-of k)) (turn z (* 0.1rad a)) {limits}) (instance m bob (at (move 100 0 0) (frame-of e)))");
        let (why, _, _, claim) = read(&src("-9.81m/s2", "-3N*m 3N*m", still, false, &elbow), 0.3);
        assert!(claim.1 == status && why.is_some_and(|w| w.contains("no actuator supplies")) == limits.is_empty(), "{limits}: {claim:?}");
    }
    // A belt out along it to a wheel at its end, 200 N mm on that: nothing is the arm's where nothing is lost, and how much of a
    // loss is, is not known.
    for (efficiency, status) in [("1", Status::Holds), ("0.8", Status::Unknown)] {
        let belt = format!(
            "(instance h wheel (at) (turn z (* 3rad a)) (effort-limits -1N*m 1N*m)) (instance w wheel (at (move 100 0 0) (frame-of k)) (turn z (* 3rad a)))
             (relate h w (belt-span (vec (vec 0 -10 0) (vec 100 -10 0)) 50N {efficiency})) (relate w h (belt-span (vec (vec 100 10 0) (vec 0 10 0)) 50N {efficiency}))"
        );
        let on = src("0", "-30N*mm 30N*mm", still, false, &belt) + "(load q root/r/w (torque 0 0 200N*mm))";
        let (_, x, _, claim) = read(&on, 0.3);
        assert!(claim.1 == status && (status == Status::Unknown || x.abs() < 1e-3), "{efficiency}: {x}, {claim:?}");
    }
}

const LINKS: &str = r#"(body link (shape (move (box 120 14 9) 50 0 0)) (attr density 2.7g/cm3))
    (body bob (shape (box 60 48 50)) (attr mass 1kg))
    (body off (shape (move (cylinder-z 9 8) 0.02 0 0)) (attr density 7.8g/cm3))"#;

/// By hand: the bob 200 mm out from the shoulder and 100 from the elbow, 1 kg level under 9.81 m/s2.
#[test]
fn a_two_link_arm_on_one_parameter_loads_each_motor_with_its_own_joint() {
    let src = |limit: f64| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
        (body link (shape (move (box 120 10 4) 50 0 0)) (attr mass 0.001g))
        (body bob (shape (cylinder-z 40 40)) (attr mass 1kg))
        (assembly (arm (q 0))
          (instance shoulder link (at) (turn z (* 60deg q)) (effort-limits -{limit}N*mm {limit}N*mm))
          (instance elbow link (at (move 100 0 0) (frame-of shoulder)) (turn z (* -60deg q)) (effort-limits -{limit}N*mm {limit}N*mm))
          (instance b bob (at (move 100 0 0) (frame-of elbow))))
        (assembly root (instance s (arm (* 0.001 (/ t 1s)))))"#
        )
    };
    let m = model(&src(600.0));
    let e = m.at_once(0.0).effort;
    assert!((e[0] - 1962.0).abs() < 0.01 && (e[1] - 981.0).abs() < 0.01, "{e:?}");
    assert!(m.assumes(0).unwrap().contains("root/s/elbow") && m.assumes(1).unwrap().contains("relate"), "{:?}", m.assumes(0));
    for (limit, want) in [(600.0, [Status::Fails; 2]), (1500.0, [Status::Fails, Status::Holds]), (2100.0, [Status::Holds; 2])] {
        let c = claims(&src(limit));
        assert_eq!(
            [c[0].1, c[1].1],
            want,
            "{limit}: {:?}",
            c.iter().map(|x| x.3.chars().rev().take(700).collect::<String>().chars().rev().collect::<String>()).collect::<Vec<_>>()
        );
    }
}

#[test]
fn motors_on_one_parameter_read_as_on_their_own() {
    let motion = "(+ (* 20 (sin (* 300deg/s t))) (* 35 (/ t 1s) (/ t 1s)))";
    let limits = "(effort-limits -4000N*mm 4000N*mm)";
    let arm = format!(
        "(instance shoulder link (at) (turn z $a) {limits})
         (instance elbow link (at (move 100 0 0) (rot-y 20) (frame-of shoulder)) (turn z (* -1.7 $b)) {limits})
         (instance b bob (at (move 100 0 0) (frame-of elbow)))"
    );
    as_apart("a skew arm", LINKS, &arm, motion);
    // Spun fast on the forearm by the shoulder's coordinate, a hair off its axis: its shake is in both bands.
    let spun = format!("{arm} (instance w off (at (move 60 0 12) (frame-of elbow)) (turn z (* 300 $a)) (effort-limits -4000N*mm 4000N*mm))");
    as_apart("a spinner on the arm", LINKS, &spun, motion);
    let lifts = "(instance l bob (at) (slide y $a) (effort-limits -40N 40N))
         (instance r link (at (move 200 0 0)) (slide y (* 2 $b)) (effort-limits -40N 40N))";
    as_apart("two lifts", LINKS, lifts, motion);
}

/// The belt from a motor on the frame to a wheel on the arm: by hand the hub's motor holds the whole 400 N mm and the
/// arm's, with no loss, nothing of it.
#[test]
fn a_belt_out_along_an_arm_on_one_parameter_loads_its_own_motor() {
    let bodies = |load: &str| {
        format!(
            "(body arm (shape (move (box 120 10 4) 50 0 -30)) (attr density 2.7g/cm3))
        (body w10 (shape (cylinder-z 10 6)) (attr density 1e-3g/cm3))
        (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
        (load de root/s/e (torque 0 0 {load}))"
        )
    };
    let joints = |loss: &str| {
        let span = |from: &str, x: [f64; 2], y: f64| format!("(relate {from} (belt-span (vec (on (* 60deg $b) {} {y}) (on (* 60deg $b) {} {y})) 100N {loss}))", x[0], x[1]);
        format!(
            "(instance u w10 (at) (turn z (* 72deg $a)) (effort-limits -1e6N*mm 1e6N*mm))
             (instance k arm (at) (turn z (* 60deg $b)) (effort-limits -1e6N*mm 1e6N*mm))
             (instance e w10 (at (move 100 0 0) (frame-of k)) (turn z (- (* 72deg $a) (* 60deg $b))))
             {} {}",
            span("u e", [0.0, 100.0], -10.0),
            span("e u", [100.0, 0.0], 10.0)
        )
    };
    let (one, two) = as_apart("a belt along the arm", &bodies("400N*mm"), &joints("1"), "(* 0.2 (/ t 1s))");
    let still = one.at_once(0.0).effort[0];
    assert!((still + 400.0).abs() < 1.0, "{still}, by hand -400");
    assert_eq!(two.assumes(0), None);
}

/// Two motors geared to one shaft share its load by their limits, as they do alone; a third, joined to nothing, has its own.
#[test]
fn motors_geared_to_one_shaft_share_it_beside_one_that_is_not() {
    let bodies = "(body small (shape (cylinder-z 10 6)) (attr mass 1g)) (body big (shape (cylinder-z 30 6)) (attr mass 1g))
        (load drag root/s/shaft (torque 0 0 900N*mm)) (load pull root/s/far (torque 0 0 70N*mm))";
    let geared = "(instance shaft big (at) (turn z $a))
        (instance m small (at (move 40 0 0)) (turn z (* -3 $a)) (effort-limits -2000N*mm 2000N*mm))
        (instance n small (at (move -40 0 0)) (turn z (* -3 $a)) (effort-limits -1000N*mm 1000N*mm))
        (relate m shaft (gear-mesh 10 30 2 20 0 1)) (relate n shaft (gear-mesh 10 30 2 20 0 1))";
    let far = "(instance far small (at (move 0 200 0)) (turn z $a) (effort-limits -2000N*mm 2000N*mm))";
    let alone = model(&rig(bodies, &format!("{geared} {}", far.replace("$a", "$b")), "(* 10 (/ t 1s))", false));
    let beside = model(&rig(bodies, &format!("{geared} {far}"), "(* 10 (/ t 1s))", true));
    let (x, y) = (alone.at_once(0.4), beside.at_once(0.4));
    assert!((x.effort[0] - 4.0 * x.effort[1]).abs() < 1e-6 && (x.effort[2] + 70.0).abs() < 0.1, "{:?}", x.effort);
    for a in 0..3 {
        assert!(beside.refusal(a, &y).is_none() && (x.effort[a] - y.effort[a]).abs() < 1e-6, "{:?}, {:?}: {:?}", x.effort, y.effort, beside.refusal(a, &y));
    }
}

/// What a joint of theirs cannot be read to carry leaves them open, as nothing says which carries it: a bob placed by a
/// formula at the arm's end (by hand 1962 and 981, as where it rides the forearm), an elbow placed so, whatever unrelated
/// gears turn beside it, and a drive of fixed effort that may help either of two lifts.
#[test]
fn a_part_or_a_drive_no_joint_accounts_for_leaves_each_motors_share_open() {
    let bodies = "(body link (shape (move (box 120 10 4) 50 0 0)) (attr mass 0.001g)) (body bob (shape (cylinder-z 40 40)) (attr mass 1kg))
        (body small (shape (cylinder-z 10 6)) (attr mass 0.001g))
        (def tip (lambda (a) (vec (* 100 (cos (* 60deg a))) (* 100 (sin (* 60deg a))) 0)))";
    let limits = "(effort-limits -3000N*mm 3000N*mm)";
    let shoulder = format!("(instance k link (at) (turn z (* 60deg $a)) {limits})");
    let gears = "(instance p small (at (move 300 0 0)) (turn z (* 60deg $a))) (instance q small (at (move 320 0 0)) (turn z (* -60deg $a)))
        (relate q p (gear-mesh 10 10 2 20 0 1))";
    let bob = format!(
        "{shoulder} (instance e link (at (move 100 0 0) (frame-of k)) (turn z (* -60deg $b)) {limits})
         (instance b bob (at (move (+ 100 (nth (tip $a) 0)) (nth (tip $a) 1) 0)))"
    );
    let elbow = format!(
        "{shoulder} (instance e link (at (rot-z (* 60 $a)) (move (nth (tip $a) 0) (nth (tip $a) 1) 0)) (turn z (* -50deg $a)) {limits})
         (instance b bob (at (move 100 0 0) (frame-of e)))"
    );
    let lift = |n: &str, x: i32, own: &str| format!("(instance {n} {own} (at (move {x} 0 0)) (slide y $a) (effort-limits -15N 15N))");
    let helped = format!("{} {} (instance h small (at (move 400 0 0)) (slide y $a) (effort-limits -4N -4N))", lift("l", 0, "small"), lift("r", 400, "bob"));
    for (joints, names) in
        [(bob, "root/s/b moves"), (elbow.clone(), "nothing declared carries"), (format!("{elbow} {gears}"), "nothing declared carries"), (helped, "gives a fixed -4")]
    {
        let src = rig(bodies, &joints, "(* 0.1 (/ t 1s))", true);
        for c in claims(&src).iter().filter(|c| c.0.starts_with("effort-limits") && !c.0.ends_with("/h")) {
            assert!(c.1 == Status::Unknown && c.2.contains(names), "{joints}: {c:?}");
        }
        assert!(model(&src).at_once(0.3).effort.len() >= 2);
    }
    // What a joint carries is not read either where a part on another moves with it by a formula, coupled or not.
    for more in ["", gears] {
        let src = rig(bodies, &format!("{elbow} {more}"), "(* 0.1 (/ t 1s))", true) + "(require k (value (nth (reaction root/s/k (at)) 1) < 1N))";
        let k = every_claim_at(&src, &[]).into_iter().find(|c| c.0 == "k").unwrap();
        assert!(k.1 != Status::Holds, "{k:?}");
    }
}

/// A belt out along the arm loads the arm's bearing and not its motor. Two motors geared to its hub share 400 N mm between
/// them, 66.7 each by hand, and none of it is the arm's: the split among all three passed them at 65.
#[test]
fn motors_are_joined_by_what_loads_them_and_not_by_what_loads_their_bearings() {
    let bodies = "(body arm (shape (move (box 120 14 9) 50 0 0)) (attr mass 0.001g)) (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
        (body hub (shape (cylinder-z 30 6)) (attr mass 0.001g)) (load de root/s/e (torque 0 0 400N*mm))
        (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))";
    let belt = |hub: &str| {
        format!(
            "(relate {hub} e (belt-span (vec (on (* 60deg $b) 0 -10) (on (* 60deg $b) 100 -10)) 100N 1))
             (relate e {hub} (belt-span (vec (on (* 60deg $b) 100 10) (on (* 60deg $b) 0 10)) 100N 1))"
        )
    };
    let arm = "(instance k arm (at) (turn z (* 60deg $b)) (effort-limits -300N*mm 300N*mm))
        (instance e wheel (at (move 100 0 0) (frame-of k)) (turn z (- (* 72deg $a) (* 60deg $b))))";
    let geared = format!(
        "(instance h hub (at) (turn z (* 72deg $a)))
         (instance m wheel (at (move 40 0 0)) (turn z (* -216deg $a)) (effort-limits -65N*mm 65N*mm))
         (instance n wheel (at (move -40 0 0)) (turn z (* -216deg $a)) (effort-limits -65N*mm 65N*mm))
         (relate m h (gear-mesh 10 30 2 20 0 1)) (relate n h (gear-mesh 10 30 2 20 0 1)) {arm} {}",
        belt("h")
    );
    let twin = format!("(instance h wheel (at) (turn z (* 72deg $a)) (effort-limits -250N*mm 250N*mm)) {arm} {} {}", belt("h"), belt("h"));
    for (joints, past) in [(geared, ["root/s/m", "root/s/n"]), (twin, ["root/s/h"; 2])] {
        let of = |one: bool| {
            claims(&rig(bodies, &joints, "(* 0.1 (/ t 1s))", one)).into_iter().filter(|c| past.iter().any(|p| c.0.ends_with(p))).map(|c| (c.1, c.3)).collect::<Vec<_>>()
        };
        assert!(of(false).iter().all(|c| c.0 == Status::Fails), "{:?}", of(false));
        assert!(of(true).iter().all(|c| c.0 != Status::Holds), "{:?}", of(true));
    }
}

/// The forearm level all the way, its joint undoing the shoulder's turn: that turn is nothing but rounding, and following it
/// spends no steps.
#[test]
fn an_arm_whose_forearm_never_turns_is_followed_in_few_steps() {
    let joints = "(instance k link (at) (turn z (* 60deg $a)) (effort-limits -2100N*mm 2100N*mm))
        (instance e link (at (move 100 0 0) (frame-of k)) (turn z (* -60deg $b)) (effort-limits -2100N*mm 2100N*mm))
        (instance b bob (at (move 100 0 0) (frame-of e)))";
    let bodies = "(body link (shape (move (box 120 14 9) 50 0 0)) (attr mass 0.001g)) (body bob (shape (cylinder-z 40 40)) (attr mass 1kg))";
    let steps = |one: bool| model(&rig(bodies, joints, "(* 0.1 (/ t 1s))", one)).steps((0.0, 1.0));
    let (one, two) = (steps(true), steps(false));
    assert!(one.loose.is_empty() && one.ends.len() <= 2 * two.ends.len(), "{} steps on one coordinate, {} on two", one.ends.len(), two.ends.len());
}

/// Two motors on one drum hoist its 4 kg by 392.4 N mm at 10 mm, 16 to 1 by their limits: the rope's pull is found, though
/// what each motor's coupling carries is theirs to share.
#[test]
fn motors_coupled_to_one_drum_share_its_ropes_load_by_their_limits() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
        (body drum (shape (cylinder-z 10 20)) (attr mass 0.001g)) (body plat (shape (box 100 60 100)) (attr mass 4kg))
        (def up (lambda (a) (* 10 (deg->rad a))))
        (assembly (rig (a 0))
          (instance m drum (at (move 0 200 -60)) (turn z a) (effort-limits -400N*mm 400N*mm))
          (instance n drum (at (move 0 200 60)) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance d drum (at (move 0 200 0)) (turn z a)) (instance p plat (at) (slide y (up a)))
          (relate m d (shaft-coupling)) (relate n d (shaft-coupling))
          (relate d p (cable-span (vec (vec 10 200 0) (vec 10 (+ 30 (up a)) 0)) 0N 1)))
        (assembly root (instance s (rig (* 20 (/ t 1s)))))"#;
    let m = model(src);
    let x = m.at_once(0.5);
    assert_eq!((m.refusal(0, &x), m.refusal(1, &x)), (None, None));
    assert!((x.effort[0] - 392.4 * 16.0 / 17.0).abs() < 1e-3 && (x.effort[1] - 392.4 / 17.0).abs() < 1e-3, "{:?}", x.effort);
}

/// A block falling beside the arm, its motion simulated, changes nothing of what the arm's motors carry.
#[test]
fn a_simulated_part_elsewhere_leaves_each_motor_its_own_joints_load() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.1s)
        (body link (shape (move (box 120 10 4) 50 0 0)) (attr mass 0.001g)) (body bob (shape (cylinder-z 40 40)) (attr mass 1kg))
        (assembly (arm (q 0))
          (instance k link (at) (turn z (* 60deg q)) (effort-limits -600N*mm 600N*mm))
          (instance e link (at (move 100 0 0) (frame-of k)) (turn z (* -60deg q)) (effort-limits -600N*mm 600N*mm))
          (instance b bob (at (move 100 0 0) (frame-of e))))
        (assembly (drop (y 0)) (instance f bob (at (move 500 0 0)) (slide y y)))
        (assembly root (instance s (arm (* 0.001 (/ t 1s)))) (instance d (drop (simulate 0))))"#;
    let c: Vec<_> = claims(src).into_iter().filter(|c| c.0.starts_with("effort-limits")).collect();
    assert!(c.len() == 2 && c.iter().all(|c| c.1 == Status::Fails), "{c:?}");
}

/// A 4 kg bed on two 8 mm screws, each with half its load and a motor of its own: 39.24 N at 8 mm a turn, over 0.4 and the
/// two of them, is 62.45 N mm each, however little of it the screws pass on.
#[test]
fn a_bed_on_two_screws_that_hold_it_unpowered_loads_each_motor_with_half() {
    let src = |e: f64| {
        let limits = "(effort-limits -80N*mm 80N*mm)";
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
            (body rod (shape (cylinder-z 4 300)) (attr mass 0.001g)) (body bed (shape (box 300 10 100)) (attr mass 4kg))
            (assembly (rig (a 0))
              (instance p rod (at (move -100 0 0) (rot-x -90)) (turn z a) {limits})
              (instance q rod (at (move 100 0 0) (rot-x -90)) (turn z a) {limits})
              (instance bed bed (at (move 0 40 0)) (slide y (* 8 (/ a 360))))
              (relate p bed (lead-screw 8 {e} (share 1))) (relate q bed (lead-screw 8 {e} (share 1))))
            (assembly root (instance s (rig (* 360 (/ t 1s)))))"#
        )
    };
    for (e, by_hand) in [(0.8, 31.226), (0.4, 62.452), (0.2, 124.904)] {
        let m = model(&src(e));
        let x = m.at_once(0.3);
        for a in 0..2 {
            assert_eq!(m.refusal(a, &x), None);
            assert!((x.effort[a].abs() - by_hand).abs() < 0.01 && m.effort_band(a, &x) < 0.01, "{e}: {} N mm, read to {}", x.effort[a], m.effort_band(a, &x));
        }
    }
}

const LIFTS: &str = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
    (body small (shape (cylinder-z 10 6)) (attr mass 0.001g)) (body big (shape (cylinder-z 30 6)) (attr mass 0.001g))
    (body kilo (shape (box 50 50 50)) (attr mass 1kg))"#;

/// What begins late counts as it does from the start: 1 kg on a lift that a formula moves from half way, while two geared
/// motors take 1400 / 3 / 2 = 233 N mm each at the end; and two lifts that read two coordinates until one of those stops,
/// 96 N on the first of them after.
#[test]
fn what_begins_partway_through_the_motion_is_seen_from_its_start() {
    let late = format!(
        "{LIFTS} (assembly (rig (a 0))
          (instance shaft big (at) (turn z (* 100deg a)))
          (instance m small (at (move 40 0 0)) (turn z (* -300deg a)) (effort-limits -160N*mm 160N*mm))
          (instance n small (at (move -40 0 0)) (turn z (* -300deg a)) (effort-limits -160N*mm 160N*mm))
          (relate m shaft (gear-mesh 10 30 2 20 0 1)) (relate n shaft (gear-mesh 10 30 2 20 0 1))
          (instance l kilo (at (move 400 0 0)) (slide y (* 100 a)) (effort-limits -25N 25N))
          (instance x kilo (at (move 0 (* 100 (max 0 (- a 0.05))) 0) (frame-of l))))
        (assembly root (instance s (rig (* 0.1 (/ t 1s)))))
        (load drag root/s/shaft (torque 0 0 (* 1N*mm (+ 900 (* 10000 (max 0 (- (* 0.1 (/ t 1s)) 0.05)))))))"
    );
    for c in claims(&late) {
        assert!(c.1 == Status::Unknown && c.2.contains("root/s/x moves"), "{c:?}");
    }
    let stops = format!(
        "{LIFTS} (assembly (rig (a 0) (b 0))
          (instance l kilo (at) (slide z (* 100 a)) (effort-limits -60N 60N))
          (instance r small (at (move 300 0 0)) (slide z (+ (* 100 a) (* 100 (min b 0.05)))) (effort-limits -60N 60N)))
        (assembly root (instance s (rig (* 0.1 (/ t 1s)) (* 0.1 (/ t 1s)))))
        (load w root/s/l (force 0N 0N (* -240N (max 0 (- (/ t 1s) 0.6)))))"
    );
    let c = claims(&stops);
    assert_eq!((c[0].1, c[1].1), (Status::Fails, Status::Holds), "{c:?}");
}

/// A drive of a fixed effort helps the motors on its coordinate where what is declared passes it on, and leaves them open
/// where nothing does. By hand 900 N mm at 3 to 1 less its 100 is 100 each; with it on a joint of its own, 150.
#[test]
fn a_fixed_effort_helps_the_motors_it_is_coupled_to_alone() {
    let geared = |helper: &str| {
        let pinion = |n: &str, at: &str, own: &str| format!("(instance {n} small (at (move {at} 0)) (turn z (* -300deg a)) {own}) (relate {n} shaft (gear-mesh 10 30 2 20 0 1))");
        let limits = "(effort-limits -140N*mm 140N*mm)";
        format!(
            "{LIFTS} (assembly (rig (a 0)) (instance shaft big (at) (turn z (* 100deg a))) {} {} {helper})
            (assembly root (instance s (rig (* 0.1 (/ t 1s))))) (load drag root/s/shaft (torque 0 0 900N*mm))",
            pinion("m", "40 0", limits),
            pinion("n", "-40 0", limits)
        )
    };
    let coupled = model(&geared("(instance h small (at (move 0 40 0)) (turn z (* -300deg a)) (effort-limits 100N*mm 100N*mm)) (relate h shaft (gear-mesh 10 30 2 20 0 1))"));
    let x = coupled.at_once(0.3);
    assert!((0..2).all(|a| coupled.refusal(a, &x).is_none() && (x.effort[a] - 100.0).abs() < 1e-3), "{:?}, {:?}", x.effort, coupled.refusal(0, &x));
    let alone = "(instance h small (at (move 600 0 0)) (slide y (* 100 a)) (effort-limits -8N -8N))";
    for c in claims(&geared(alone)).iter().filter(|c| !c.0.ends_with("/h")) {
        assert!(c.1 == Status::Unknown && c.2.contains("root/s/h gives a fixed -8"), "{c:?}");
    }
    // Beside one motor it can reach nothing else: 9.81 N less 4, or 9.81, is all it leaves open, and that is settled where the
    // limits hold both or neither.
    for (limit, want) in [(5.0, Status::Fails), (7.0, Status::Unknown), (12.0, Status::Holds)] {
        let src = format!(
            "{LIFTS} (assembly (rig (a 0)) (instance l kilo (at) (slide y (* 100 a)) (effort-limits -{limit}N {limit}N))
              (instance h small (at (move 600 0 0)) (slide y (* 100 a)) (effort-limits 4N 4N)))
            (assembly root (instance s (rig (* 0.1 (/ t 1s)))))"
        );
        let c = claims(&src);
        assert!(c[0].1 == want && (want != Status::Unknown || c[0].2.contains("with its help")), "{limit}: {c:?}");
    }
}

/// Two winches pull an arm opposite ways, by two cables each: shared by their limits one would push its cables. By hand the
/// one that lifts carries the bob's 981 N mm at 3 to 1, 327, alone.
#[test]
fn winches_that_only_pull_do_not_share_what_one_of_them_would_have_to_push() {
    let cables = |n: &str, y: f64| {
        let line = |z: f64| {
            let (from, to) = ((9.949874371066, y), (29.849623, 3.0 * y));
            format!("(relate {n} arm (cable-span (vec (vec -200.99503719021 {} {z}) (vec -2.985112 {} {z})) 0N 1))", from.0 * from.1, to.0 * from.1)
        };
        format!("(instance {n} small (at (move -200 0 0)) (turn z (* 3 a)) (effort-limits -250N*mm 250N*mm)) {} {}", line(0.0), line(1.0))
    };
    let src = format!(
        "{LIFTS} (assembly (rig (a 0))
          (instance arm big (at) (turn z a)) (instance b kilo (at (move 100 0 0) (frame-of arm))) {} {})
        (assembly root (instance s (rig (* 3 (/ t 1s)))))",
        cables("u", 1.0),
        cables("v", -1.0)
    );
    for c in claims(&src) {
        assert!(c.1 == Status::Unknown && c.2.contains("would have to push"), "{c:?}");
    }
}

/// Two motors on one shaft, coupled straight to each other: 1 kg held 100 mm out is 981 N mm, 490.5 each, and beside a drive that
/// takes 300 the wrong way 1281 for the one that carries it. A coupling that lost some would leave its share open.
#[test]
fn motors_coupled_straight_to_each_other_share_their_shafts_load() {
    let shaft = |own: &str, other: &str| {
        format!(
            "{LIFTS} (assembly (rig (a 0)) (instance k small (at) (turn z a) (effort-limits {own})) (instance b kilo (at (move 100 0 0) (frame-of k)))
              (instance n small (at (move 0 0 40)) (turn z a) (effort-limits {other})) (relate n k (shaft-coupling)))
            (assembly root (instance s (rig (* 0.001 (/ t 1s)))))"
        )
    };
    for (own, other, want, holds) in [
        ("-700N*mm 700N*mm", "-700N*mm 700N*mm", [490.5, 490.5], Status::Holds),
        ("-400N*mm 400N*mm", "-400N*mm 400N*mm", [490.5, 490.5], Status::Fails),
        ("-1400N*mm 1400N*mm", "-300N*mm -300N*mm", [1281.0, -300.0], Status::Holds),
        ("-900N*mm 900N*mm", "-300N*mm -300N*mm", [1281.0, -300.0], Status::Fails),
    ] {
        let src = shaft(own, other);
        let m = model(&src);
        let x = m.at_once(0.3);
        assert!((0..2).all(|a| m.refusal(a, &x).is_none() && (x.effort[a] - want[a]).abs() < 0.5), "{:?}, {:?}", x.effort, m.refusal(0, &x));
        let c = claims(&src);
        assert!(c[0].1 == holds, "{own}: {c:?}");
    }
}

/// What the refusal says to declare gives the answer: a deck two screws lift, each nut on a slide of its own. By hand, the deck's
/// 0.5 kg halved and a nut's 0.05 kg under 9.81 m/s2, over an 8 mm lead at 0.9: 0.3 x 9.81 x 8 / 2 pi / 0.9 = 4.1635 N mm each.
#[test]
fn a_deck_between_two_lifts_is_answered_by_what_its_refusal_says_to_declare() {
    let lifts = |more: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 4 300)) (attr mass 100g))
        (body nut (shape (box 30 30 10)) (attr mass 50g)) (body plate (shape (box 230 60 5)) (attr mass 500g))
        (def angle (lambda (h) (* 360deg (/ h 8mm))))
        (assembly (lifts (h 0mm))
          (instance m1 rotor (at (move -100 0 0)) (turn z (angle h)) (effort-limits -50N*mm 50N*mm))
          (instance m2 rotor (at (move 100 0 0)) (turn z (angle h)) (effort-limits -50N*mm 50N*mm))
          (instance n1 nut (at (move -100 0 0)) (slide z h)) (instance n2 nut (at (move 100 0 0)) (slide z h))
          (relate m1 n1 (lead-screw 8 0.9)) (relate m2 n2 (lead-screw 8 0.9))
          (instance deck plate (at (move 0 0 10)) (slide z h)) {more})
        (assembly root (instance l (lifts (* 50mm (/ t 1s)))))"#
        )
    };
    let limits = |src: &str| claims(src).into_iter().filter(|c| c.0.starts_with("effort-limits")).collect::<Vec<_>>();
    let open = limits(&lifts(""));
    assert_eq!(open.len(), 2);
    for c in &open {
        assert!(c.1 == Status::Unknown && c.2.contains("declare what drives that (relate A B KIND") && c.2.contains("(share 1) on each such coupling"), "{c:?}");
    }
    let told = lifts("(relate m1 deck (lead-screw 8 0.9 (share 1))) (relate m2 deck (lead-screw 8 0.9 (share 1)))");
    let settled = limits(&told);
    assert!(settled.len() == 2 && settled.iter().all(|c| c.1 == Status::Holds), "{settled:?}");
    let two = model(&told);
    let m = two.at_once(0.5);
    for a in 0..2 {
        assert!((m.effort[a] - 4.1635).abs() < 1e-3, "{:?}", m.effort);
        let says = two.assumes(a).unwrap();
        assert!(says.contains("(share WEIGHT)") && !says.contains("nothing declared joins"), "{says}");
    }
}

/// Two screws under one nut with no share stated: what each gives is not known, but by hand 4 kg over an 8 mm lead asks the two of
/// them for 4 x 9.81 x 8 / 2 pi = 49.96 N mm with no loss, so 24 N mm each is too little however they share it, and 26 is not known
/// to be, as they lose half of it.
#[test]
fn motors_that_share_a_load_no_way_is_known_are_past_it_where_all_together_are() {
    let bed = |gives: &str, motion: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 4 300)) (attr mass 100g)) (body bed (shape (box 200 40 40)) (attr mass 4kg))
        (assembly (lift (h 0mm))
          (instance a rotor (at (move -80 0 0)) (turn z (* 360deg (/ h 8mm))) (effort-limits {gives}))
          (instance b rotor (at (move 80 0 0)) (turn z (* 360deg (/ h 8mm))) (effort-limits {gives}))
          (instance bed bed (at) (slide z h)) (relate a bed (lead-screw 8 0.5)) (relate b bed (lead-screw 8 0.5)))
        (assembly root (instance l (lift {motion})))"#
        )
    };
    for (gives, motion, want) in [
        ("-10N*mm 10N*mm", "0mm", Status::Unknown),
        ("-24N*mm 24N*mm", "(* 5mm (/ t 1s))", Status::Fails),
        ("-26N*mm 26N*mm", "(* 5mm (/ t 1s))", Status::Unknown),
        // Going down, the load drives them, and what is lost helps to hold it.
        ("-24N*mm 24N*mm", "(* -5mm (/ t 1s))", Status::Unknown),
    ] {
        let c = claims(&bed(gives, motion));
        let limits: Vec<_> = c.iter().filter(|c| c.0.starts_with("effort-limits")).collect();
        assert!(limits.len() == 2 && limits.iter().all(|c| c.1 == want), "{gives} {motion}: {c:?}");
    }
    // A thrust split still leaves static friction on each thread open.
    let still = bed("-10N*mm 10N*mm", "0mm").replace("8 0.5", "8 0.4 -0.5 (share 1)");
    let checks = "(require cool (value (effort-rms root/l/a) < 10N*mm))
                  (require guide (value (abs (nth (reaction root/l/bed) 5)) < 10N*mm))";
    let c = every_claim_at(&format!("{still} {checks}"), &[]);
    for name in ["cool", "guide", "effort-limits:root/l/a", "effort-limits:root/l/b"] {
        assert_eq!(c.iter().find(|v| v.0 == name).unwrap().1, Status::Unknown, "{name}");
    }
}

/// At rest a screw's friction holds what it can. 10 N on an 8 mm lead asks 12.73 N mm with none, 0.3 efficient 42.44 creeping up,
/// and creeping down, an estimated (2 - 1 / 0.3) x 12.73 = -16.98: a motor of 10 may hold it. At 0.9 down asks 11.32, past 10.
#[test]
fn a_load_a_still_screws_friction_may_hold_is_not_called_too_much() {
    let jack = |eff: &str, motion: &str, gives: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body rotor (shape (cylinder-z 4 30)) (attr mass 10g)) (body nut (shape (box 30 30 10)) (attr mass 50g))
        (assembly (jack (h 0mm))
          (instance a rotor (at) (turn z (* 360deg (/ h 8mm))) (effort-limits -{gives}N*mm {gives}N*mm))
          (instance n nut (at (move 0 0 40)) (slide z h)) (relate a n (lead-screw 8 {eff})))
        (assembly root (instance j (jack {motion})))
        (load w root/j/n (force 0N 0N -10N))"#
        )
    };
    let still = "(* 0mm (/ t 1s))";
    for (eff, motion, gives, want) in [
        ("0.3", still, "10", Status::Unknown),
        ("0.3 -1", still, "10", Status::Holds),
        ("0.3 0.9", still, "10", Status::Fails),
        ("0.9 0", still, "10", Status::Holds),
        ("0.3", still, "13", Status::Holds),
        ("0.9", still, "10", Status::Fails),
        ("0.9", still, "12", Status::Unknown),
        ("1", still, "12", Status::Fails),
        ("0.3", "(* 5mm (/ t 1s))", "40", Status::Fails),
        ("0.3", "(* 5mm (/ t 1s))", "43", Status::Holds),
        ("0.3", "(* -5mm (/ t 1s))", "16", Status::Fails),
        ("0.3", "(* -5mm (/ t 1s))", "18", Status::Holds),
    ] {
        let c = claims(&jack(eff, motion, gives));
        let limit = c.iter().find(|c| c.0.starts_with("effort-limits")).unwrap();
        assert!(limit.1 == want, "{eff} {motion} {gives}: {c:?}");
        assert!(want != Status::Unknown || format!("{c:?}").contains("friction"), "{c:?}");
    }
    let opposite = jack("0.5 0", still, "10").replace("-10N)", "10N)");
    assert_eq!(claims(&opposite)[0].1, Status::Holds);
    assert_eq!(claims(&opposite.replace("0.5 0)", "0.5)"))[0].1, Status::Unknown);
    // Neither speed nor acceleration separates this reversal from a hold at its middle.
    let reverse = jack("0.3 -1", "(* 1mm (square (square (- (/ t 1s) 0.5))))", "10");
    let m = model(&reverse);
    assert!(m.point_effort(0, 0.5, 0.0).is_err());
    assert_eq!(claims(&reverse)[0].1, Status::Fails);
    let varying_efficiency = jack("(+ 0.3 (* 0.6 (/ t 1s)))", still, "10");
    assert!(model(&varying_efficiency).point_effort(0, 0.0, 0.0).is_err());
    assert_eq!(claims(&varying_efficiency)[0].1, Status::Fails);
    let variable = jack("0.3 -1", still, "10").replace("-10N)", "(* -10N (+ 1 (/ t 1s))))");
    assert_eq!(claims(&variable)[0].1, Status::Unknown);
}
