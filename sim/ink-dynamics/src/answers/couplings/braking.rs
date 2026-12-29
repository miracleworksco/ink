//! What a drive loses lies between its lines and its wheels, never on a part its lines are clamped to or push: that part's
//! own free body balances the lines whole, whichever way power passes.

use super::super::{every_claim_at, model, near, reacting};
use ink_lang::claims::Status;

/// A 2 kg carriage with no friction, 0.4 m/s2 speeding up and then slowing down: its own balance is 0.8 N along its
/// travel either way, and no efficiency is in it. What its drive loses is between the lines and the wheels, so the motor
/// gives 1/0.9 of the ideal speeding up, and holds back 0.9 of it slowing down.
#[test]
fn a_carriages_lines_balance_its_own_load_whichever_way_power_passes() {
    let motion = "(* 400mm (+ (* 0.5 (square (min (/ t 1s) 1))) (max 0 (- (/ t 1s) 1)) (* -0.5 (square (max 0 (- (/ t 1s) 1))))))";
    let spans = |kind: &str, t0: &str| {
        format!(
            "(relate p c ({kind} (vec (vec 0 -10 0) (vec (+ 100 s) -10 0)) {t0} 0.9)) (relate c i ({kind} (vec (vec (+ 100 s) -10 0) (vec 900 -10 0)) {t0} 0.9))
             (relate i p ({kind} (vec (vec 900 10 0) (vec 0 10 0)) {t0} 0.9))"
        )
    };
    let drives = [("belt", spans("belt-span", "50N")), ("chain", spans("chain-span", "(held 50N)"))];
    for (name, relations) in drives {
        let m = model(&format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 2s)
            (body cart (shape (box 80 80 80)) (attr mass 2kg))
            (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g) (attr spin-inertia 0g*mm2))
            (assembly (axis (s 0mm))
              (instance p wheel (at) (turn z (* 1rad (/ s 10mm))) (effort-limits -100N*mm 100N*mm))
              (instance i wheel (at (move 900 0 0)) (turn z (* 1rad (/ s 10mm))))
              (instance c cart (at (move 100 -10 0)) (slide x s))
              {relations})
            (assembly root (instance a (axis {motion})))"#
        ));
        for (t, along, motor) in [(0.5, 0.8, 8.0 / 0.9), (1.5, -0.8, -8.0 * 0.9)] {
            let x = m.at_once(t);
            near(x.tensions[1] - x.tensions[0], along, 1e-5, &format!("{name}, t {t}: along the carriage's travel, N"));
            near(x.effort[0], motor, 1e-4, &format!("{name}, t {t}: the motor, N mm"));
        }
    }
}

/// A 2 kg load hung on a cord round a drum, with 19.62 N of weight at any steady speed: raised, held or let down, the
/// cord carries it all. The motor gives 1/0.8 of what that asks at the drum, or the ideal at rest, or holds back 0.8.
/// And a lid let down by a cord tied to its edge, which turns with it: its hinge's balance is the cord's pull alone.
#[test]
fn a_cord_carries_the_whole_load_raised_held_or_let_down() {
    let hoist = |v: &str| {
        model(&format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
            (body cart (shape (box 80 80 80)) (attr mass 2kg))
            (body drum (shape (cylinder-z 10 6)) (attr mass 0.001g) (attr spin-inertia 0g*mm2))
            (assembly (hoist (s 0mm))
              (instance d drum (at) (turn z (* -1rad (/ s 10mm))) (effort-limits -1000N*mm 1000N*mm))
              (instance c cart (at (move -10 -500 0)) (slide y s))
              (relate d c (cable-span (vec (vec -10 0 0) (vec -10 (+ -460 s) 0)) 0N 0.8)))
            (assembly root (instance h (hoist (* {v} t))))"#
        ))
        .at_once(0.5)
    };
    for (v, share) in [("20mm/s", 1.0 / 0.8), ("0mm/s", 1.0), ("-20mm/s", 0.8)] {
        let x = hoist(v);
        near(x.tensions[0], 19.62, 1e-6, &format!("{v}: the cord, N"));
        near(x.effort[0].abs(), 196.2 * share, 1e-4, &format!("{v}: the motor, N mm"));
    }
    // A 200 mm lid, 1 kg, level at t 0 and turning about z at the origin; its cord runs up to a drum above its edge.
    let lid = |v: &str| {
        model(&format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
            (body lid (shape (move (box 200 10 100) 100 0 0)) (attr mass 1kg))
            (body drum (shape (cylinder-z 10 6)) (attr mass 0.001g) (attr spin-inertia 0g*mm2))
            (def edge (lambda (a) (vec (* 200 (cos a)) (* 200 (sin a)) 0)))
            (def top (vec 200 400 0))
            (def far (lambda (a) (norm (- top (edge a)))))
            (assembly (box-lid (a 0deg))
              (instance l lid (at) (turn z a))
              (instance d drum (at (move 210 400 0)) (turn z (* 1rad (/ (- (far a) (far 0deg)) 10))) (effort-limits -1000N*mm 1000N*mm))
              (relate d l (cable-span (vec top (edge a)) 0N 0.8)))
            (assembly root (instance b (box-lid (* {v} t))))"#
        ))
        .at_once(0.0)
    };
    for (v, share) in [("5deg/s", 1.0 / 0.8), ("-5deg/s", 0.8)] {
        let x = lid(v);
        near(x.tensions[0], 4.905, 0.01, &format!("{v}: the lid's cord, half its weight, N"));
        near(x.effort[0].abs(), 10.0 * x.tensions[0] * share, 1e-4, &format!("{v}: its drum's motor, N mm"));
    }
}

/// A load let down through two belts: each carries what its own load's side asks, so the second's difference is the
/// first's less the first's loss, and the motor's is less the second's too.
#[test]
fn a_loss_past_a_carriage_is_carried_by_the_belts_after_it() {
    let at = |v: &str| {
        model(&format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
            (body cart (shape (box 80 80 80)) (attr mass 2kg))
            (body wheel (shape (cylinder-z 10 60)) (attr mass 0.001g) (attr spin-inertia 0g*mm2))
            (assembly (lift (s 0mm))
              (instance w wheel (at) (turn z (* -1rad (/ s 10mm))))
              (instance c cart (at (move -10 -500 0)) (slide y s))
              (instance m wheel (at (move 100 0 0)) (turn z (* -1rad (/ s 10mm))) (effort-limits -1000N*mm 1000N*mm))
              (relate w c (cable-span (vec (vec -10 0 0) (vec -10 (+ -460 s) 0)) 0N 0.8))
              (relate m w (belt-drive 10 10 50N 0.9)))
            (assembly root (instance l (lift (* {v} t))))"#
        ))
        .at_once(0.5)
    };
    for (v, cord, belt, motor) in [("20mm/s", 19.62, 19.62 / 0.8, 196.2 / 0.72), ("-20mm/s", 19.62, 19.62 * 0.8 * 0.9, 196.2 * 0.72)] {
        let x = at(v);
        near(x.tensions[0], cord, 1e-6, &format!("{v}: the cord, N"));
        near((x.tensions[1] - x.tensions[2]).abs(), belt, 1e-6, &format!("{v}: across the belt, N"));
        near(x.effort[0].abs(), motor, 1e-4, &format!("{v}: the motor, N mm"));
    }
}

/// A CoreXY braking on both axes at once: its two belts pull the head along the gantry by what the head needs, as they
/// would with no loss, and what the belts lose is done along each axis by moments on their wheels. No one motor's moment
/// does it for one axis alone, where a gantry its belt drives gives and another takes.
#[test]
fn a_corexys_belts_pull_its_head_by_what_it_needs_however_it_moves() {
    let fixture = std::fs::read_to_string("../tests/fixtures/dynamics/corexy.ink").unwrap().replace("\"stepper.ink\"", "\"../tests/fixtures/dynamics/stepper.ink\"");
    let src = |e: &str, (x, y): (&str, &str)| {
        let slowing = |v: &str| format!("(+ (* {v} (/ t 1s)) (* {v} -4 (square (/ t 1s))))");
        format!(
            "{} (gravity 0 0 -9.81m/s2) (t-span 0 0.2s) (assembly root (instance xy (corexy {} {})))",
            fixture.replace("(keeps 0.95)", &format!("(keeps {e})")),
            slowing(x),
            slowing(y)
        )
    };
    for way in [("300", "100"), ("300", "-100"), ("-100", "300"), ("300", "300"), ("300", "0")] {
        for t in [0.03, 0.18] {
            let head = |e: &str| {
                let m = model(&src(e, way));
                let x = m.at_once(t);
                assert!(x.coupling.is_none() && x.coupling_refusals.iter().all(Option::is_none), "{:?}", x.coupling);
                // What its motors give is refused, but where the gantry stands and they alone give: how the loss falls on its
                // wheels moves work from one belt to the other.
                let refused = |a: usize| m.refusal(a, &x).is_some_and(|w| w.contains("tighten together as one belt") && w.contains("For an answer"));
                let split = e == "1" || way == ("300", "0") && t == 0.18;
                assert!((0..x.effort.len()).all(|a| if split { m.refusal(a, &x).is_none() } else { refused(a) }), "{way:?}, t {t}: {:?}", m.refusal(0, &x));
                (x.tensions[0] - x.tensions[5]) - (x.tensions[6] - x.tensions[11])
            };
            let (lossy, ideal) = (head("0.95"), head("1"));
            assert!(ideal.abs() > 0.05, "the head is pulled: {ideal}");
            near(lossy, ideal, 1e-9, &format!("{way:?}, t {t}: along the gantry, N"));
            super::frictions_do_their_loss(&src("0.95", way), t);
        }
    }
}

/// The way a CoreXY's refusal gives to an answer, followed: each belt's efficiency 1, and on its motor's own wheel, against its
/// turn, 1/E - 1 of the power it then gives, or 1 - E of what it is given where the motors hold back. By hand, a gantry moved
/// against F asks F R / 2E of each motor, and one, or a head, that F moves F R E / 2.
#[test]
fn a_corexys_loss_as_loads_on_its_motors_is_by_hand() {
    let fixture = std::fs::read_to_string("../tests/fixtures/dynamics/corexy.ink").unwrap().replace("\"stepper.ink\"", "\"../tests/fixtures/dynamics/stepper.ink\"");
    let (e, half) = (0.7, 70.0 * 10.0 / std::f64::consts::PI);
    // Motor B turns with the head, and against the gantry.
    for (go, push, turn, want) in [
        ("0 (* 100 (/ t 1s))", "gantry (force 0 -70N 0)", [1.0, -1.0], half / e),
        ("0 (* 100 (/ t 1s))", "gantry (force 0 70N 0)", [1.0, -1.0], -half * e),
        ("(* 100 (/ t 1s)) 0", "head (force 70N 0 0)", [1.0, 1.0], -half * e),
    ] {
        let efforts = |keeps: f64, lost: f64| {
            let m = model(&format!(
                "{} (gravity 0 0 0) (t-span 0 1s) (assembly root (instance xy (corexy {go}))) (load cut root/xy/{push})
                 (load a root/xy/motorA/rotor (torque 0 0 {}N*mm)) (load b root/xy/motorB/rotor (torque 0 0 {}N*mm))",
                fixture.replace("(keeps 0.95)", &format!("(keeps {keeps})")),
                -lost * turn[0],
                -lost * turn[1]
            ));
            let x = m.at_once(0.25);
            ([m.refusal(0, &x), m.refusal(1, &x)], x.effort)
        };
        for why in efforts(e, 0.0).0 {
            let why = why.expect("a refusal");
            assert!(why.contains("They lose 1/E - 1 of the power they then give") && why.contains("1 - E of the power they are given"), "{why}");
        }
        let (refused, none_lost) = efforts(1.0, 0.0);
        assert_eq!(refused, [None, None]);
        let share = if want > 0.0 { 1.0 / e - 1.0 } else { 1.0 - e };
        let (refused, given) = efforts(1.0, none_lost[0].abs() * share);
        assert_eq!(refused, [None, None]);
        (0..2).for_each(|a| near(given[a], want * turn[a], 0.01, &format!("{go}, {push}: motor {a}, N mm")));
    }
}

/// A held 20 mm hub, belted to an elbow and an idler of 10 mm on an arm: with 1000 N mm on the elbow, which turns once
/// against the arm for each turn of it, the arm gives 1500 N mm; a lossless belt turning the arm carries just that, 75 N
/// at 20 mm.
#[test]
fn an_arm_carrying_a_belts_wheels_gives_what_they_lose() {
    let at = |load: f64| {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body arm (shape (move (box 120 10 60) 50 0 0)) (attr mass 1g))
            (body hub (shape (cylinder-z 20 6)) (attr mass 0.001g))
            (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
            (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
            (assembly (scara (a 0deg))
              (instance h hub (at))
              (instance k arm (at) (turn z a))
              (instance m hub (at (move 0 -300 0)) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
              (relate m k (belt-drive 20 20 200N 1))
              (instance e wheel (at (move 100 0 0) (frame-of k)) (turn z (* -2 a)))
              (instance i wheel (at (move 50 60 0) (frame-of k)) (turn z (* -2 a)))
              (relate h e (belt-span (vec (on a 2.0 -19.8997487421324) (on a 101.0 -9.9498743710662)) 80N 0.8))
              (relate e i (belt-span (vec (on a 107.68221279597375 6.4018439966448) (on a 57.682212795973754 66.4018439966448)) 80N 0.8))
              (relate i h (belt-span (vec (on a 43.2006884992641 67.33275958394658) (on a -13.598623001471799 14.665519167893175)) 80N 0.8)))
            (assembly root (instance s (scara (* 90deg (/ t 1s)))))
            (load drag root/s/e (torque 0 0 {load}N*mm))"#
        );
        super::frictions_do_their_loss(&src, 0.25);
        let x = model(&src).at_once(0.25);
        assert!(x.coupling.is_none(), "{:?}", x.coupling);
        (x.effort[0], (x.tensions[0] - x.tensions[1]).abs())
    };
    let (motor, across) = at(1000.0);
    near(motor, 1500.0, 1e-3, "the motor turning the arm, N mm");
    near(across, 75.0, 1e-4, "across its belt, N");
}

/// A chain from a wheel on the ground out along a turning arm, 10 mm wheels, pulled by a driven carriage on the arm: with
/// 1000 N mm on the elbow the run to it carries all the carriage gives, 100 / 0.8 = 125 N, and the elbow's wheel loses its fifth.
/// The arm gives the load's opposite whatever is lost on it.
#[test]
fn a_carriage_on_an_arm_gives_its_belt_all_it_pulls() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body arm (shape (move (box 120 10 60) 50 0 60)) (attr mass 1g)) (body car (shape (box 10 10 6)) (attr mass 0.001g))
        (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
        (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
        (assembly (reach (a 0deg) (s 0mm))
          (instance k arm (at) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
          (instance h wheel (at) (turn z (+ a (* 1rad (/ s 10mm)))))
          (instance e wheel (at (move 300 0 0) (frame-of k)) (turn z (* 1rad (/ s 10mm))))
          (instance c car (at (move 200 -10 0) (frame-of k)) (slide x s) (effort-limits -1e6N 1e6N))
          (relate h c (chain-span (vec (on a 0 -10) (on a (+ 200 s) -10)) 0N 0.8))
          (relate c e (chain-span (vec (on a (+ 200 s) -10) (on a 300 -10)) 0N 0.8))
          (relate e h (chain-span (vec (on a 300 10) (on a 0 10)) 0N 0.8)))
        (assembly root (instance r (reach (* 90deg (/ t 1s)) (* -100mm (/ t 1s)))))
        (load drag root/r/e (torque 0 0 1000N*mm))"#;
    super::frictions_do_their_loss(src, 0.25);
    let x = model(src).at_once(0.25);
    assert!(x.coupling.is_none() && x.unplaced.is_empty(), "{:?} {:?}", x.coupling, x.unplaced);
    near(x.effort[0], -1000.0, 0.01, "the arm, N mm");
    near(x.effort[1], -125.0, 1e-3, "the carriage, N");
    for (l, want) in [0.0, 125.0, 0.0].into_iter().enumerate() {
        near(x.tensions[l], want, 1e-3, "a run of the chain, N");
    }
}

/// The same belt, the idler on a second arm that turns with the first: no one arm's frame holds its wheels, so what it loses is
/// refused, with the way to an answer. As the arm that carries the elbow sees it, 1000 N mm there at 0.8 loses 1/0.8 - 1 of it, 250: as
/// a load on the elbow with its opposite on that arm, and nothing lost in the belt, the arms are asked 2 x 1250 less the 1000
/// N mm of the load, the 1500 one arm carrying both wheels is, however the two share it.
#[test]
fn a_belt_two_arms_carry_wheels_of_is_refused() {
    let read = |e: &str, lost: &str| {
        let m = model(&format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body arm (shape (move (box 120 10 60) 50 0 0)) (attr mass 1g))
            (body hub (shape (cylinder-z 20 6)) (attr mass 0.001g))
            (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
            (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
            (assembly (scara (a 0deg))
              (instance h hub (at))
              (instance k arm (at) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
              (instance j arm (at (move 0 0 100)) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
              (instance e wheel (at (move 100 0 0) (frame-of k)) (turn z (* -2 a)))
              (instance i wheel (at (move 50 60 -100) (frame-of j)) (turn z (* -2 a)))
              (relate h e (belt-span (vec (on a 2.0 -19.8997487421324) (on a 101.0 -9.9498743710662)) 80N {e}))
              (relate e i (belt-span (vec (on a 107.68221279597375 6.4018439966448) (on a 57.682212795973754 66.4018439966448)) 80N {e}))
              (relate i h (belt-span (vec (on a 43.2006884992641 67.33275958394658) (on a -13.598623001471799 14.665519167893175)) 80N {e})))
            (assembly root (instance s (scara (* 90deg (/ t 1s)))))
            (load drag root/s/e (torque 0 0 1000N*mm)) {lost}"#
        ));
        let at = m.at_once(0.25);
        ([m.refusal(0, &at), m.refusal(1, &at)], at.effort)
    };
    let (refused, effort) = read("1", "(load lost root/s/e (torque 0 0 250N*mm)) (load back root/s/k (torque 0 0 -250N*mm))");
    assert_eq!(refused, [None, None]);
    near(effort[0] + effort[1], 1500.0, 0.01, "the arms, N mm");
    for why in read("0.8", "").0 {
        let why = why.expect("a refusal");
        assert!(why.contains("which turns, carries only some of the parts it passes") && why.contains("load it with the opposite torque"), "{why}");
    }
}

/// A belt on two arms, its cart pulled back by 54 N and the wheel at its end by 2130 N mm, its motor meshed to that wheel at
/// 1 : 2.5 against 2030 N mm of its own: which run takes the slack turns on how its wheels share the loss, and shared by the
/// tighter side's pull neither run leaves it so. By hand the motor gives ((54 / 0.8 + 213) / 0.9 - 81.2) / 0.04 N mm.
#[test]
fn a_belt_whose_slack_run_turns_on_its_losses_is_answered() {
    let m = model(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn mesh (lines e) (lambda (fa fb sa sb) (relation mesh (couple lines 0 e))))
        (body arm (shape (move (box 120 10 4) 50 0 -40)) (attr mass 0.001g)) (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
        (body cart (shape (box 20 20 6)) (attr mass 0.001g)) (body gear (shape (cylinder-z 20 9)) (attr mass 0.1g))
        (def turned (lambda (a X Y) (vec (- (* X (cos a)) (* Y (sin a))) (+ (* X (sin a)) (* Y (cos a))) 0)))
        (def on (lambda (a g X Y) (let ((q (turned a X Y))) (turned g (+ (nth q 0) 80) (nth q 1)))))
        (assembly (rig (g 0deg) (s 0mm) (a 0deg))
          (instance o arm (at) (turn z g) (effort-limits -1e6N*mm 1e6N*mm))
          (instance k arm (at (move 80 0 0) (frame-of o)) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
          (instance u wheel (at (move 80 0 0) (frame-of o)) (turn z (+ (* 0.1rad (/ s 1mm)) a)))
          (instance v wheel (at (move 300 0 0) (frame-of k)) (turn z (* 0.1rad (/ s 1mm))))
          (instance c cart (at (move 185.840612715430723 -10 0) (frame-of k)) (slide x s))
          (instance m gear (at (move 324.269877712570519 13.96327453776062 0) (frame-of k)) (turn z (* -0.04rad (/ s 1mm))) (effort-limits -1e6N*mm 1e6N*mm))
          (relate u c (belt-span (vec (on a g 0 -10) (on a g (+ 185.840612715430723 s) -10)) (held 10N) 0.8))
          (relate v c (belt-span (vec (on a g 300 -10) (on a g (+ 185.840612715430723 s) -10)) (held 10N) 0.8))
          (relate v u (belt-span (vec (on a g 300 10) (on a g 0 10)) (held 10N) 0.8))
          (relate v m (mesh (vec (vec (on a g 306.934250775020132 3.989507010788749) (- (on a g 306.762093668184718 4.974576516238014) (on a g 306.934250775020132 3.989507010788749)))
                                 (vec (on a g 306.934250775020132 3.989507010788749) (- (on a g 307.699321242837698 3.345560445246666) (on a g 306.934250775020132 3.989507010788749)))) 0.9)))
        (assembly root (instance r (rig (* 2.88rad (- (/ t 1s) 0.5)) (* 337mm (- (/ t 1s) 0.5)) (* 1.8rad (- (/ t 1s) 0.5)))))
        (load wheel root/r/v (torque 0 0 -2130N*mm)) (load cart root/r/c (force -54N 0 0)) (load motor root/r/m (torque 0 0 -2030N*mm))"#,
    );
    let x = m.at_once(0.5);
    assert!(x.coupling.is_none(), "{:?}", x.coupling);
    let motor = -((54.0 / 0.8 + 213.0) / 0.9 - 81.2) / 0.04;
    for (a, want) in [4700.0, 4700.0, motor].into_iter().enumerate() {
        near(x.effort[a], want, 0.01, "an effort, N mm");
    }
}

/// A chain from a motor's wheel along a carriage to an idler and back, 10 mm wheels, E 0.9: 100 N mm turns the idler with
/// it, so its loss is all the 9 N run it pulls can lose, whatever the carriage pushes, and the motor's run carries that and
/// the push. The motor holds back 0.9 of the two.
#[test]
fn an_idler_that_gives_power_loses_its_own_and_no_more() {
    for push in [1.0, 20.0, 1000.0] {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g)) (body cart (shape (box 60 50 60)) (attr mass 1g))
            (assembly (rig (x 0))
              (instance m wheel (at) (turn z (rad->deg (/ x -10))) (effort-limits -1e6N*mm 1e6N*mm))
              (instance i wheel (at (move 1000 0 0)) (turn z (rad->deg (/ x -10))))
              (instance c cart (at (move 100 10 0)) (slide x x))
              (relate m c (chain-span (vec (vec 0 10 0) (vec (+ 100 x) 10 0)) 0N 0.9))
              (relate c i (chain-span (vec (vec (+ 100 x) 10 0) (vec 1000 10 0)) 0N 0.9))
              (relate i m (chain-span (vec (vec 1000 -10 0) (vec 0 -10 0)) 0N 0.9)))
            (assembly root (instance s (rig (* 600 (/ t 1s)))))
            (load a root/s/i (torque 0 0 -100N*mm)) (load b root/s/c (force {push}N 0N 0N))"#
        );
        super::frictions_do_their_loss(&src, 0.25);
        let x = model(&src).at_once(0.25);
        assert!(x.coupling.is_none() && x.unplaced.is_empty(), "{push}: {:?} {:?}", x.coupling, x.unplaced);
        for (l, want) in [push + 9.0, 9.0, 0.0].into_iter().enumerate() {
            near(x.tensions[l], want, 1e-3, "a run of the chain, N");
        }
        near(x.effort[0], 9.0 * (push + 10.0), 0.01, "the motor, N mm");
    }
}

/// A cord from a drum on the ground out along a turning arm, over an 8 mm wheel to a carriage pulled by 90 N, E 0.9: 100 N on
/// its first run and 90 on its second, along x, are all that act on the wheel's bearing across its axis, and the first alone
/// on the drum's. What each loses is a moment about it, with no force across the cord, as a gear's teeth would push.
#[test]
fn a_cords_friction_puts_no_side_force_on_its_wheel() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
        (body arm (shape (move (box 200 10 4) 90 0 -20)) (attr mass 0.001g)) (body car (shape (box 20 20 6)) (attr mass 0.001g))
        (body wheel (shape (cylinder-z 8 2)) (attr mass 0.001g))
        (assembly (rig (a 0rad) (s 0mm))
          (instance k arm (at) (turn z a) (effort-limits -1e7N*mm 1e7N*mm))
          (instance d wheel (at) (turn z (+ (* 1rad (/ s 8mm)) a)) (effort-limits -1e7N*mm 1e7N*mm))
          (instance c car (at (move 300 -8 0) (frame-of k)) (slide x s))
          (instance w wheel (at (move 150 -16 0) (frame-of k)) (turn z (* -1rad (/ s 8mm))))
          (relate d w (cable-span (vec (on a 0 -8) (on a 150 -8)) 0N 0.9))
          (relate w c (cable-span (vec (on a 150 -8) (on a (+ 300 s) -8)) 0N 0.9)))
        (assembly root (instance r (rig (* -0.36rad (- (/ t 1s) 0.5)) (* -100mm (- (/ t 1s) 0.5)))))
        (load pull root/r/c (force 90N 0N 0N))"#;
    let m = reacting(src, &["root/r/d"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let x = m.at_once(0.5);
    near(x.tensions[0], 100.0, 1e-3, "the first run, N");
    for (path, along) in [("root/r/w", 10.0), ("root/r/d", 100.0)] {
        let force = x.reactions[m.reactions.iter().position(|r| r.path == path).unwrap()].force;
        near(force[0].abs(), along, 1e-3, &format!("{path}: along the cord, N"));
        near(force[1], 0.0, 1e-3, &format!("{path}: across it, N"));
    }
}

/// A hub on a floor plate, and an arm turning at its axis on a bracket bolted there; the arm's end plate carries a 10 mm wheel
/// loaded by 200 N mm, on one run to the hub or a belt's two, E 0.8. Hauled in, the hub's motor gives 250 and loses 50, which
/// the arm and its bracket give back; let out, the hub gives 160 and what the wheel loses is between it and its plate. The
/// floor holds the load's 200 either way, whether the arm is one body or an assembly.
#[test]
fn what_holds_a_turning_arm_feels_what_its_hub_loses() {
    let run = "(relate d w (cable-span (vec (on a 0 -10) (on a 100 -10)) 0N 0.8))";
    let belt = "(relate d w (belt-span (vec (on a 0 -10) (on a 100 -10)) 50N 0.8)) (relate w d (belt-span (vec (on a 100 10) (on a 0 10)) 50N 0.8))";
    for (lines, arm, (v, wants)) in [run, belt]
        .into_iter()
        .flat_map(|l| ["bar", "arm"].map(|a| (l, a)))
        .flat_map(|(l, a)| [(-30, [-200.0, 50.0, 50.0, 0.0, -250.0]), (30, [-200.0, -40.0, -40.0, -40.0, -160.0])].map(|w| (l, a, w)))
    {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
            (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g)) (body bar (shape (move (box 20 5 4) 0 0 -30)) (attr mass 0.001g))
            (assembly arm (instance bar bar))
            (assembly (rig (a 0rad) (s 0mm))
              (instance floor bar (at)) (instance bracket bar (at (frame-of floor)))
              (instance k {arm} (at (frame-of bracket)) (turn z a) (effort-limits -1e4N*mm 1e4N*mm)) (instance plate bar (at (frame-of k)))
              (instance d wheel (at (frame-of floor)) (turn z (+ a (* 1rad (/ s 10mm)))) (effort-limits -1e4N*mm 1e4N*mm))
              (instance w wheel (at (move 100 0 0) (frame-of plate)) (turn z (* 1rad (/ s 10mm))))
              {lines})
            (assembly root (instance r (rig (* 0.7rad (/ t 1s)) (* {v}mm (/ t 1s)))))
            (load drag root/r/w (torque 0 0 200N*mm))"#
        );
        let paths = ["root/r/floor", "root/r/bracket", "root/r/k", "root/r/plate", "root/r/d"];
        let m = reacting(&src, &paths, false).unwrap_or_else(|e| panic!("{}", e.message));
        let x = m.at_once(0.5);
        for (path, want) in paths.into_iter().zip(wants) {
            let held = x.reactions[m.reactions.iter().position(|r| r.path == path).unwrap()].moment[2];
            near(held, want, 1e-3, &format!("{path}, {arm}, {v} mm/s, {lines}: about the axis, N mm"));
        }
    }
}

/// An arm or an elbow whose drive stands for now (`max`) holds what it carries as a bracket does. The hub and the arm stand on
/// brackets of one floor, and the elbow on the arm's end carries a 10 mm wheel loaded by 200 N mm, E 0.8. Arm stopped: a belt
/// hauled in pulls 200 N mm on hub and wheel, and let out 160, the arm holding the rest, 40. Arm turning, elbow stopped: what
/// the hub loses, 50, is the arm's to hold, and the elbow holds the wheel, 200 on it both ways.
#[test]
fn a_stopped_arm_holds_what_it_carries_as_a_bracket_does() {
    let still = "(max 0.6rad a)";
    let run = |a: &str| format!("(relate d w (cable-span (vec (on {a} 0 -10) (on {a} 100 -10)) 0N 0.8))");
    let belt = |a: &str| format!("(relate d w (belt-span (vec (on {a} 0 -10) (on {a} 100 -10)) 50N 0.8)) (relate w d (belt-span (vec (on {a} 100 10) (on {a} 0 10)) 50N 0.8))");
    for (a, v, lines, wants) in
        [(still, 30, belt(still), [-160.0, -40.0, -40.0, -40.0]), (still, -30, belt(still), [-200.0, 0.0, 0.0, 0.0]), ("a", -30, run("a"), [-250.0, 50.0, 50.0, 0.0])]
    {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
            (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g)) (body bar (shape (move (box 20 5 4) 0 0 -30)) (attr mass 0.001g))
            (assembly (rig (a 0rad) (s 0mm))
              (instance floor bar (at)) (instance under bar (at (frame-of floor))) (instance bracket bar (at (frame-of floor)))
              (instance d wheel (at (frame-of under)) (turn z (+ {a} (* 1rad (/ s 10mm)))) (effort-limits -1e4N*mm 1e4N*mm))
              (instance k bar (at (frame-of bracket)) (turn z {a}) (effort-limits -1e4N*mm 1e4N*mm))
              (instance elbow bar (at (move 100 0 0) (frame-of k)) (turn z (- {still} 0.6rad)) (effort-limits -1e4N*mm 1e4N*mm))
              (instance w wheel (at (frame-of elbow)) (turn z (* 1rad (/ s 10mm))))
              {lines})
            (assembly root (instance r (rig (* 1rad (/ t 1s)) (* {v}mm (/ t 1s)))))
            (load drag root/r/w (torque 0 0 200N*mm))"#
        );
        let paths = ["root/r/under", "root/r/bracket", "root/r/k", "root/r/elbow"];
        let m = reacting(&src, &paths, false).unwrap_or_else(|e| panic!("{}", e.message));
        let x = m.at_once(0.5);
        for (path, want) in paths.into_iter().zip(wants) {
            let held = x.reactions[m.reactions.iter().position(|r| r.path == path).unwrap()].moment[2];
            near(held, want, 1e-3, &format!("{path}, arm at {a}, {v} mm/s: about its axis, N mm"));
        }
    }
}

/// The arm above at `a` as `given`, hauled in with 60 N mm of its own on it, on a belt or one run of cord of efficiency `e`,
/// its motor's limits `limits`.
fn hauled(a: &str, given: &str, belt: bool, e: f64, limits: &str) -> String {
    let run = |from: &str, to: &str, kind: &str, y: i32, (x, z): (i32, i32)| format!("(relate {from} {to} ({kind} (vec (on {a} {x} {y}) (on {a} {z} {y})) 50N {e}))");
    let lines = match belt {
        true => run("d", "w", "belt-span", -10, (0, 100)) + &run("w", "d", "belt-span", 10, (100, 0)),
        false => run("d", "w", "cable-span", -10, (0, 100)).replace("50N", "0N"),
    };
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
        (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g)) (body bar (shape (move (box 20 5 4) 0 0 -30)) (attr mass 0.001g))
        (assembly (rig (a 0rad) (s 0mm))
          (instance bracket bar (at)) (instance d wheel (at) (turn z (+ {a} (* 1rad (/ s 10mm)))) (effort-limits -1e4N*mm 1e4N*mm))
          (instance k bar (at (frame-of bracket)) (turn z {a}) (effort-limits {limits}))
          (instance w wheel (at (move 100 0 0) (frame-of k)) (turn z (* 1rad (/ s 10mm))))
          {lines})
        (assembly root (instance r (rig {given} (* -30mm (/ t 1s)))))
        (load drag root/r/w (torque 0 0 200N*mm)) (load own root/r/k (torque 0 0 60N*mm))"#
    )
}

/// The arm above, hauled in with 60 N mm of its own on it: bolted, it and its bracket hold 60 and no more, the hub's 50 lost in
/// the hub's own bearing. So they do parked, by a `max` or by the motion given. While it turns, E does not say whether the arm
/// holds that 50 or the bearing does: 10, or 60 as near a turn back as may be, and a limit between is not settled. An arm that
/// outruns its hub turns it the other way in its bearing, which could then only drive it: 10.
#[test]
fn a_parked_arm_holds_what_it_carries_as_a_bracket_does() {
    use Status::{Fails, Holds, Unknown};
    let arms = [
        ("(max 0.6rad a)", "(* 0.1rad (/ t 1s))", -60.0, [Fails, Holds]),
        ("a", "0.6rad", -60.0, [Fails, Holds]),
        ("a", "(+ 0.6rad (* 0.3rad (- (/ t 1s) 0.5137) (- (/ t 1s) 0.5137)))", -10.0, [Unknown, Holds]),
        ("a", "(* 9rad (/ t 1s))", -10.0, [Holds, Holds]),
    ];
    for ((a, given, want, limits), belt) in arms.into_iter().flat_map(|x| [(x, false), (x, true)]) {
        let asks = "(def held (abs (/ (nth (reaction root/r/bracket (at)) 5) 1N*mm))) (require tight (value held < 35)) (require loose (value held < 65))";
        let src = hauled(a, given, belt, 0.8, "-1e4N*mm 1e4N*mm") + asks;
        let m = reacting(&src, &["root/r/bracket", "root/r/k"], false).unwrap_or_else(|e| panic!("{}", e.message));
        let x = m.at_once(0.5);
        for r in &x.reactions[..2] {
            near(r.moment[2], want, 1e-3, &format!("arm at {a}, {given}: about its axis, N mm"));
        }
        near(x.effort[m.actuators.iter().position(|a| a.path == "root/r/d").unwrap()], -250.0, 1e-3, "the hub's motor, N mm");
        let claims = every_claim_at(&src, &[]);
        let status = ["tight", "loose"].map(|n| claims.iter().find(|c| c.0 == n).unwrap().1);
        assert_eq!(status, limits, "arm at {a}, {given}: {claims:?}");
    }
}

/// An arm no motor holds, `own` N mm on it, hauled in by two hubs, E 0.7: by its first line, a cord or a belt, to a wheel of a
/// motor, and by a cord that loses 60 N mm hauling 140. The limits are of the first wheel's motor and of the second hub's.
fn two_hubs(own: i32, belt: bool, limits: [&str; 2]) -> String {
    let line = |n: i32, z: i32, belt: bool| {
        let (hub, wheel) = (format!("(at (move 0 0 {z}))"), format!("(at (move 80 0 {z}) (frame-of k))"));
        let (given, motor) = if n == 1 { ("-1e4N*mm 1e4N*mm", format!("(effort-limits {})", limits[0])) } else { (limits[1], String::new()) };
        let run = |from: &str, to: &str, kind: &str, y: i32, (x, u): (i32, i32)| {
            format!("(relate {from}{n} {to}{n} ({kind} (vec (on a {x} {y} {z}) (on a {u} {y} {z})) {} 0.7))", if belt { "50N" } else { "0N" })
        };
        let lines = if belt { run("d", "w", "belt-span", -10, (0, 80)) + &run("w", "d", "belt-span", 10, (80, 0)) } else { run("d", "w", "cable-span", -10, (0, 80)) };
        format!(
            "(instance d{n} wheel {hub} (turn z (+ a (* 1rad (/ s 10mm)))) (effort-limits {given})) (instance w{n} wheel {wheel} (turn z (* 1rad (/ s 10mm))) {motor})
             {lines}"
        )
    };
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (def on (lambda (a x y z) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) z)))
        (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g)) (body bar (shape (move (box 20 5 4) 0 0 -30)) (attr mass 0.001g))
        (assembly (rig (a 0rad) (s 0mm)) (instance k bar (at) (turn z a)) {} {})
        (assembly root (instance r (rig (+ 0.6rad (* 0.3rad (/ t 1s))) (* -30mm (/ t 1s)))))
        (load own root/r/k (torque 0 0 {own}N*mm)) (load drag root/r/w2 (torque 0 0 140N*mm))"#,
        line(1, 0, belt),
        line(2, 100, false)
    )
}

/// An arm no motor holds, 200 N mm on it, hauled in by two hubs, E 0.7: its first cord holds it. With 60 N mm of the second
/// cord's loss on the arm and its own there too, 9.8 N; with either in its hub's bearing 14, and with both 20, which is more
/// than the two move it by one at a time.
#[test]
fn two_losses_that_move_one_cord_are_not_taken_one_at_a_time() {
    let src = two_hubs(200, false, ["-1e4N*mm 1e4N*mm"; 2]) + "(require under (value (nth (tension root/r/d1 root/r/w1) 0) < 19N))";
    let m = reacting(&src, &["root/r/k"], false).unwrap_or_else(|e| panic!("{}", e.message));
    near(m.at_once(0.5).tensions[0], 9.8, 1e-3, "both losses on the arm, N");
    let claims = every_claim_at(&src, &[]);
    assert_eq!(claims.iter().find(|c| c.0 == "under").unwrap().1, Status::Unknown, "20 N with both in their bearings: {claims:?}");
}

/// The hub loses 50 N mm. With 20 on the arm its joint reads +30 but can carry anything down to -20,
/// including zero. The slight eccentricity gives the spin a band too. The cord above reads 9.8 N but
/// can pull with 20. Even at one moment neither reading settles a limit inside.
#[test]
fn a_joint_or_line_fails_only_when_every_placement_of_the_loss_fails() {
    use Status::{Fails, Holds, Unknown};
    let turning = hauled("a", "(* 0.3rad (/ t 1s))", true, 0.8, "-1e4N*mm 1e4N*mm").replace("60N*mm", "20N*mm");
    let arm = turning.replace("(cylinder-z 10 4)", "(move (cylinder-z 10 4) 0.01 0 0)")
        + "(def m (nth (reaction root/r/k (at)) 5))
           (require inside (value (abs m) < 5N*mm)) (require opposite (value (abs m) > 5N*mm))
           (require outside (value m > 31N*mm)) (require clear (value m > -21N*mm))
           ; a limit it is past at 0.5 s alone, which is between the moments read, with the loss in the bearing: -20 there
           (require between (value (- m (- -19.9N*mm (* 20N*mm (abs (- (/ t 1s) 0.5))))) > 0N*mm))";
    let cord = two_hubs(200, false, ["-1e4N*mm 1e4N*mm"; 2])
        + "(def pull (nth (tension root/r/d1 root/r/w1) 0))
           (require inside (value pull > 14N)) (require opposite (value pull < 14N))
           (require outside (value pull > 21N)) (require clear (value pull > 9N))";
    for src in [arm, cord] {
        let motion = every_claim_at(&src, &[]);
        let point = super::claims_at_moment(&src, 0.5);
        for (name, want) in [("inside", Unknown), ("opposite", Unknown), ("outside", Fails), ("clear", Holds)] {
            assert_eq!(motion.iter().find(|c| c.0 == name).unwrap().1, want, "{name} over the motion: {src}");
            assert_eq!(point.iter().find(|c| c.0 == name).unwrap().1, want, "{name} at 0.5 s: {src}");
        }
        for c in motion.iter().filter(|c| c.0 == "between") {
            assert_eq!(c.1, Unknown, "over the motion: {src}");
        }
    }
}

/// A gear beside it holds the arm, 30 N mm on it one way, and the 60 a hub loses may be on the arm the other way: 30 either way
/// with the loss at either place, and nothing with half of it at each. Teeth push apart whichever way they drive, so the gear's
/// push away from the arm is 0.2 N or so at both ends of that and none between: no limit under those is settled.
#[test]
fn a_loss_that_turns_the_power_round_is_read_where_it_turns() {
    use Status::{Fails, Holds, Unknown};
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (def on (lambda (a x y z) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) z)))
        (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g)) (body bar (shape (move (box 20 5 4) 0 0 -30)) (attr mass 0.001g))
        (body gear (shape (extrude-z (involute-gear-2d 20 5 20 0) -4 4)) (attr mass 0.01g))
        (assembly (rig (a 0rad) (s 0mm)) (instance k bar (at) (turn z a)) (instance kg gear (at (frame-of k)))
          (instance g gear (at (move 100 0 0)) (turn z (- 0rad a)) (effort-limits -1e4N*mm 1e4N*mm)) (relate g kg (gear-mesh 20 20 5 20 0 0.8))
          (instance d wheel (at (move 0 0 100)) (turn z (+ a (* 1rad (/ s 10mm)))) (effort-limits -1e4N*mm 1e4N*mm))
          (instance w wheel (at (move 80 0 100) (frame-of k)) (turn z (* 1rad (/ s 10mm))))
          (relate d w (cable-span (vec (on a 0 -10 100) (on a 80 -10 100)) 0N 0.7)))
        (assembly root (instance r (rig (* 0.3rad (/ t 1s)) (* -30mm (/ t 1s)))))
        (load own root/r/k (torque 0 0 30N*mm)) (load drag root/r/w (torque 0 0 140N*mm))
        (def push (abs (nth (reaction root/r/g (at (rot-z (* 0.3rad (/ t 1s))))) 0)))
        (require inside (value push < 0.1N)) (require opposite (value push > 0.1N)) (require some (value push > 0.001N))
        (require outside (value push > 1N)) (require clear (value push < 1N))"#;
    let (motion, point) = (every_claim_at(src, &[]), super::claims_at_moment(src, 0.5));
    for (name, want) in [("inside", Unknown), ("opposite", Unknown), ("some", Unknown), ("outside", Fails), ("clear", Holds)] {
        assert_eq!(motion.iter().find(|c| c.0 == name).unwrap().1, want, "{name} over the motion: {motion:?}");
        assert_eq!(point.iter().find(|c| c.0 == name).unwrap().1, want, "{name} at 0.5 s: {point:?}");
    }
    // A bearing it is on may carry as much more as the push takes off it: x is the line between the gears.
    let m = super::super::reacting(src, &["root/r/g"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let g = m.reactions.iter().position(|r| r.path == "root/r/g").unwrap();
    let (push, moved) = (m.at(0.5).reactions[g].force[0].abs(), m.bearing_moves(g, 0.5).iter().map(|d| d.0[0].abs()).sum::<f64>());
    assert!(push > 0.1 && moved >= push - 1e-4, "{moved} of {push}");
}

/// Two gears of different ratio alone hold an elbow, a cord-turned wheel on each link. With both losses on the links the gears' motors
/// give 150 and -120 N mm, with either in its bearing -30 or 30 and 0, with both -150 and 120, and with half of each nothing at
/// all. So the teeth push the forearm out by 2.18 N at the most and by nothing at the least, which no loss moving alone finds: 0.182.
#[test]
fn losses_that_turn_the_power_round_in_two_couplings_at_once_are_not_settled_one_at_a_time() {
    use Status::{Holds, Unknown};
    let gear = |n: i32| format!("(body g{n} (shape (extrude-z (involute-gear-2d {n} 5 20 0) -4 4)) (attr mass 0.01g))");
    let src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (def at-k (lambda (a x) (vec (+ (* x (cos a)) (* 10 (sin a))) (- (* x (sin a)) (* 10 (cos a))) 50)))
        (def at-f (lambda (a b x) (vec (+ (* 100 (cos a)) (+ (* x (cos (+ a b))) (* 10 (sin (+ a b))))) (+ (* 100 (sin a)) (- (* x (sin (+ a b))) (* 10 (cos (+ a b))))) 100)))
        {} {} {} (body wheel (shape (cylinder-z 10 4)) (attr mass 0.001g)) (body bar (shape (move (box 20 5 4) 0 0 -300)) (attr mass 0.001g))
        (assembly (rig (a 0rad) (b 0rad) (c 0rad)) (instance k bar (at) (turn z a)) (instance f bar (at (move 100 0 0) (frame-of k)) (turn z b))
          (instance m1 g20 (at) (turn z (- a b)) (effort-limits -1e7N*mm 1e7N*mm)) (instance m2 g16 (at (move 0 0 20)) (turn z (- a (* 1.5 b))) (effort-limits -1e7N*mm 1e7N*mm))
          (instance f1 g20 (at (rot-z 9deg) (frame-of f))) (instance f2 g24 (at (rot-z 7.5deg) (move 0 0 20) (frame-of f)))
          (relate m1 f1 (gear-mesh 20 20 5 20 0 1)) (relate m2 f2 (gear-mesh 16 24 5 20 0 1))
          (instance d wheel (at (move 0 0 50)) (turn z (+ a c)) (effort-limits -1e7N*mm 1e7N*mm)) (instance w1 wheel (at (move 80 0 50) (frame-of k)) (turn z c))
          (relate d w1 (cable-span (vec (at-k a 0) (at-k a 80)) 0N 0.7))
          (instance p wheel (at (move 100 0 100) (frame-of k)) (turn z (+ b c)) (effort-limits -1e7N*mm 1e7N*mm)) (instance w2 wheel (at (move 80 0 100) (frame-of f)) (turn z c))
          (relate p w2 (cable-span (vec (at-f a b 0) (at-f a b 80)) 0N 0.7)))
        (assembly root (instance r (rig (+ 0.3rad (* 0.3rad (/ t 1s))) (+ 0.5rad (* 0.3rad (/ t 1s))) (* -3rad (/ t 1s)))))
        (load n1 root/r/k (torque 0 0 -140N*mm)) (load n2 root/r/f (torque 0 0 30N*mm)) (load n3 root/r/w1 (torque 0 0 140N*mm)) (load n4 root/r/w2 (torque 0 0 140N*mm))
        ; the cord on the forearm pulls it in with 14 N
        (def push (- (* 14N (cos (+ 0.5rad (* 0.3rad (/ t 1s))))) (nth (reaction root/r/f (at (rot-z (+ 0.3rad (* 0.3rad (/ t 1s)))))) 0)))
        (require under (value push < 0.17N)) (require over (value push > 0.17N))"#,
        gear(20),
        gear(16),
        gear(24)
    );
    let (motion, point) = (every_claim_at(&src, &[]), super::claims_at_moment(&src, 0.5));
    for (name, want) in [("under", Unknown), ("over", Unknown), ("effort-limits:root/r/d", Holds)] {
        assert_eq!(motion.iter().find(|c| c.0 == name).unwrap().1, want, "{name} over the motion: {motion:?}");
        assert_eq!(point.iter().find(|c| c.0 == name).unwrap().1, want, "{name} at 0.5 s: {point:?}");
    }
}

/// The motor that cord turns gives 10 mm of its pull, 98 to 200 N mm, and one at a time the losses leave it under 182. With 30 on
/// the arm and a belt, the second hub's loss on the arm has the belt drive its hub: in that hub's bearing the first drives, and
/// has a loss of its own to place, 30 N mm on the motor and 51.5 N in the belt, where one at a time it is 21 and 51.05. Past what
/// they do together it holds, as the second hub's motor, hauling its 140 at 200 whatever the others do, and beside another such
/// arm, whose losses move nothing here.
#[test]
fn losses_that_move_one_line_are_found_every_way_they_fall_together() {
    use Status::{Holds, Unknown};
    for (own, belt, limits, most, pull, want) in [
        (200, false, "-190N*mm 190N*mm", 190, 19.0, Unknown),
        (200, false, "-210N*mm 210N*mm", 206, 20.5, Holds),
        (30, true, "-1e4N*mm 25N*mm", 40, 51.3, Unknown),
        (30, true, "-1e4N*mm 33N*mm", 45, 51.6, Holds),
    ] {
        let asks = format!(
            "(load own2 root/q/k (torque 0 0 {own}N*mm)) (load drag2 root/q/w2 (torque 0 0 140N*mm))
             (require rms (value (/ (effort-rms root/r/w1) 1N*mm) < {most})) (require apart (value (/ (effort-rms root/r/d2) 1N*mm) < 210))
             (require pull (value (nth (tension root/r/d1 root/r/w1) 0) < {pull}N))"
        );
        let both = |src: String| src.replace("(assembly root ", "(assembly root (instance q (rig (+ 0.4rad (* 0.2rad (/ t 1s))) (* -20mm (/ t 1s)))) ");
        let claims = every_claim_at(&(both(two_hubs(own, belt, [limits, "-210N*mm 210N*mm"])) + &asks), &[]);
        let said = ["effort-limits:root/r/w1", "rms", "pull", "effort-limits:root/r/d2", "apart"].map(|n| claims.iter().find(|c| c.0 == n).unwrap().1);
        assert_eq!(said, [want, want, want, Holds, Holds], "{own} N mm on the arm, {limits}: {claims:?}");
    }
}

/// So does its motor, its limits asked there: while the arm turns, however near a turn back and for however short a time the hub
/// turns so in its bearing, they hold only where they would at 10 and at 60, and fail only where all between is past them. Nothing
/// is left open where the hub loses nothing or the arm outruns it. Parked, friction may hold some of the 60.
#[test]
fn a_turning_arms_motor_is_held_to_its_limits_wherever_its_hub_loses() {
    use Status::{Fails, Holds, Unknown};
    let back = "(+ 0.6rad (* 0.3rad (- (/ t 1s) 0.5137) (- (/ t 1s) 0.5137)))";
    let slows = "(+ (* 2.9rad (/ t 1s)) (* 333rad (- (/ t 1s) 0.5137) (- (/ t 1s) 0.5137) (- (/ t 1s) 0.5137)))";
    let asked = [
        (back, 0.8, "-35N*mm 35N*mm", Unknown),
        (back, 0.8, "-35N*mm 1e4N*mm", Unknown),
        (back, 0.8, "-1e4N*mm 5N*mm", Holds),
        (back, 0.8, "-65N*mm 65N*mm", Holds),
        (back, 0.8, "-5N*mm 5N*mm", Fails),
        (back, 1.0, "-35N*mm 35N*mm", Fails),
        (slows, 0.8, "-35N*mm 35N*mm", Unknown),
        ("(* 9rad (/ t 1s))", 0.8, "-35N*mm 35N*mm", Holds),
        ("0.6rad", 0.8, "-35N*mm 35N*mm", Unknown),
        ("0.6rad", 0.8, "-65N*mm 65N*mm", Holds),
    ];
    let rms = [5, 35, 65].map(|n| format!("(require rms-{n} (value (/ (effort-rms root/r/k) 1N*mm) < {n}))")).concat();
    for ((given, e, limits, want), belt) in asked.into_iter().flat_map(|x| [(x, false), (x, true)]) {
        let claims = every_claim_at(&(hauled("a", given, belt, e, limits) + &rms), &[]);
        let said = |name: &str| claims.iter().find(|c| c.0 == name).unwrap();
        assert_eq!(said("effort-limits:root/r/k").1, want, "arm at {given}, E {e}, {limits}: {claims:?}");
        if (given, e) == (back, 0.8) {
            assert_eq!(["rms-5", "rms-35", "rms-65"].map(|n| said(n).1), [Fails, Unknown, Holds], "{claims:?}");
        }
        if given == slows {
            assert_eq!(said("rms-35").1, Holds, "open for 20 ms of the second alone: {claims:?}");
        }
    }
}

/// A wheel's share of a loss is as its lines' pull times its speed. A 2 kg carriage let down on a slack chain: its motor's
/// wheel takes it all, and the strand past the motor, to an idler nothing pulls on, stays slack. A table with a drive of
/// its own turning a sprocket that carries 1000 N mm, E 0.8: 1000 / 0.8 at 10 mm, 125 N, on one side and none on the
/// other, the slack idler taking nothing.
#[test]
fn a_wheel_on_slack_lines_loses_nothing() {
    let rig = |gravity: &str, v: &str, motor: &str, cart: &str, load: &str| {
        format!(
            r#"(import "std") (gravity {gravity}) (t-span 0 1s)
            (body cart (shape (box 80 80 80)) (attr mass 2kg)) (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
            (assembly (axis (s 0mm))
              (instance p wheel (at) (turn z (* 1rad (/ s 10mm))) {motor})
              (instance i wheel (at (move 0 -900 0)) (turn z (* 1rad (/ s 10mm))))
              (instance c cart (at (move 10 -500 0)) (slide y s) {cart})
              (relate c p (chain-span (vec (vec 10 (- s 500) 0) (vec 10 0 0)) 0N 0.8))
              (relate p i (chain-span (vec (vec -10 0 0) (vec -10 -900 0)) 0N 0.8))
              (relate i c (chain-span (vec (vec 10 -900 0) (vec 10 (- s 500) 0)) 0N 0.8)))
            (assembly root (instance a (axis (* {v}mm/s t)))) {load}"#
        )
    };
    let limits = |x: &str| format!("(effort-limits -1e6{x} 1e6{x})");
    let lowered = model(&rig("0 -9.81m/s2 0", "-100", &limits("N*mm"), "", "")).at_once(0.5);
    near(lowered.tensions[0], 19.62, 1e-3, "the load on its chain, N");
    near(lowered.tensions[1], 0.0, 1e-9, "past the motor, N");
    let table = model(&rig("0 0 0", "-100", "", &limits("N"), "(load drag root/a/p (torque 0 0 1000N*mm))")).at_once(0.5);
    assert!(table.coupling.is_none() && table.unplaced.is_empty(), "{:?}", table.coupling);
    near(table.tensions[2], 0.0, 1e-9, "the side let go, N");
    near(table.tensions[0], 125.0, 1e-6, "the side it pulls, N");
}

/// A belt on a base that moves at 100 mm/s, clamped to a jaw moving at 101 that a load pushes with 50 N: the loss charged
/// is of 50 N at 101 mm/s, and the wheels turn at 1 mm/s, where their lines pass a hundredth of it. Which body takes it is
/// not known, so the tensions are refused; the drive's effort does not rest on it.
#[test]
fn a_loss_the_wheels_cannot_pass_leaves_the_tensions_unsettled_and_the_effort_settled() {
    // The carriage and the jaw each on a coordinate of its own, or both on one.
    let at = |jaw: f64, apart: bool| {
        let rel = jaw - 100.0;
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body cart (shape (box 80 80 80)) (attr mass 2kg)) (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
            (assembly (jaws (w 0mm) (b 0mm))
              (instance k cart (at) (slide x (* 100 b)) (effort-limits -1e6N 1e6N))
              (instance v wheel (at (frame-of k)) (turn z (* 1rad (/ (* {rel} w) 10mm))) (effort-limits -1e6N*mm 1e6N*mm))
              (instance u wheel (at (move 400 0 0) (frame-of k)) (turn z (* 1rad (/ (* {rel} w) 10mm))))
              (instance q cart (at (move 200 -10 0)) (slide x (+ (* 100 b) (* {rel} w))))
              (relate v q (belt-span (vec (vec (* 100 b) -10 0) (vec (+ 200 (* 100 b) (* {rel} w)) -10 0)) 100N 0.8))
              (relate q u (belt-span (vec (vec (+ 200 (* 100 b) (* {rel} w)) -10 0) (vec (+ 400 (* 100 b)) -10 0)) 100N 0.8))
              (relate u v (belt-span (vec (vec (+ 400 (* 100 b)) 10 0) (vec (* 100 b) 10 0)) 100N 0.8)))
            (assembly root (instance a (jaws (* 1mm/s t) (* 1mm/s t)))) (load push root/a/q (force 50N 0N 0N))"#
        );
        let m = model(&if apart { src } else { src.replace("(* 100 b)", "(* 100 w)") });
        let x = m.at_once(0.5);
        (m.tension_refusal(&x, 0), m.refusal(0, &x), x)
    };
    let (tension, ..) = at(101.0, false);
    assert!(tension.as_deref().is_some_and(|w| w.contains("where it is lost")), "{tension:?}");
    let (tension_apart, effort, _) = at(101.0, true);
    assert!(tension_apart.is_some() && effort.is_none(), "{tension_apart:?} {effort:?}");
    let (tension, _, x) = at(300.0, false);
    assert!(tension.is_none(), "{tension:?}");
    near((x.tensions[0] - x.tensions[1]).abs(), 50.0, 1e-6, "across the jaw, N");
}

/// Whether a part's lines are tied to it is asked at each moment. A carriage moved by a crank, asked of a motion that
/// starts at the crank's dead centre, where nothing moves: 135 degrees on, its spans still differ by its whole 0.1396 N.
#[test]
fn a_motion_built_at_a_dead_centre_still_balances() {
    let s = "(* 40 (- 1 (cos a)))";
    let src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 2s)
        (body cart (shape (box 80 80 80)) (attr mass 2kg))
        (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g) (attr spin-inertia 0g*mm2))
        (assembly (axis (a 0deg))
          (instance p wheel (at) (turn z (* 1rad (/ {s} 10))) (effort-limits -100N*mm 100N*mm))
          (instance i wheel (at (move 900 0 0)) (turn z (* 1rad (/ {s} 10))))
          (instance c cart (at (move 100 -10 0)) (slide x {s}))
          (relate p c (belt-span (vec (vec 0 -10 0) (vec (+ 100 {s}) -10 0)) 50N 0.9))
          (relate c i (belt-span (vec (vec (+ 100 {s}) -10 0) (vec 900 -10 0)) 50N 0.9))
          (relate i p (belt-span (vec (vec 900 10 0) (vec 0 10 0)) 50N 0.9)))
        (assembly root (instance a (axis (* 90deg (/ t 1s)))))"#
    );
    let x = model(&src).at_once(1.5);
    let need = 2.0 * 0.04 * std::f64::consts::FRAC_PI_2.powi(2) * 135f64.to_radians().cos();
    near(x.tensions[1] - x.tensions[0], need, 1e-5, "braking, along the carriage's travel, N");
}

/// A cord tied to a post, its 10 mm drum on a turning arm with 200 N mm of drag, E 0.8: by hand 16 N let back, the drag
/// turning the drum, and 25 N pulled out, whichever end is written first. There Ink charges the loss on the post, which has
/// no bearing to lose it in, so that tension is refused; the arm's effort holds the moment of those 16 or 25 N, and the drag.
#[test]
fn a_cord_tied_to_the_ground_gives_its_arms_effort_whichever_way_it_runs() {
    let cord = |relation: &str, way: &str| {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body arm (shape (move (box 120 10 4) 50 0 -20)) (attr mass 0.001g))
            (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
            (body post (shape (move (box 10 10 6) 305 0 0)) (attr mass 1g))
            (def dx (lambda (a) (- 300 (* 100 (cos a))))) (def dy (lambda (a) (neg (* 100 (sin a)))))
            (def dd (lambda (a) (sqrt (+ (square (dx a)) (square (dy a))))))
            (def len (lambda (a) (sqrt (- (square (dd a)) 100))))
            (def beta (lambda (a) (+ (atan2 (dy a) (dx a)) (atan2 10 (len a)))))
            (def p (lambda (a) (vec (+ (* 100 (cos a)) (* 10 (sin (* 1rad (beta a))))) (- (* 100 (sin a)) (* 10 (cos (* 1rad (beta a))))) 0)))
            (assembly (rig (a 0deg))
              (instance o post (at))
              (instance k arm (at) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
              (instance d wheel (at (move 100 0 0) (frame-of k)) (turn z (- (* 1rad (+ (/ (len a) 10) (beta a))) a)))
              (relate {relation} 0N 0.8)))
            (assembly root (instance s (rig (+ 90deg (* {way}20deg (/ t 1s))))))
            (load drag root/s/d (torque 0 0 -200N*mm))"#
        );
        super::frictions_do_their_loss(&src, 0.25);
        let (m, a) = (model(&src), if way.is_empty() { 95f64 } else { 85.0 }.to_radians());
        let at = m.at_once(0.25);
        match (way, m.tension_refusal(&at, 0)) {
            ("", Some(why)) => assert!(why.contains("a turning part carries") && why.contains("efforts are"), "{why}"),
            ("-", None) => near(at.tensions[0], 16.0, 1e-5, &format!("{relation}: let back, N")),
            (_, why) => panic!("{relation}, {way}: {why:?}"),
        }
        assert!(m.refusal(0, &at).is_none(), "{:?}", m.refusal(0, &at));
        // The cord leaves the drum 10 mm off its centre along (cos b, sin b): its moment about the arm's pivot, less the drag's.
        let (dx, dy) = (300.0 - 100.0 * a.cos(), -100.0 * a.sin());
        let b = dy.atan2(dx) + 10f64.atan2((dx * dx + dy * dy - 100.0).sqrt());
        let across = 100.0 * (a.cos() * b.sin() - a.sin() * b.cos()) + 10.0;
        near(at.effort[0], 200.0 - if way.is_empty() { 25.0 } else { 16.0 } * across, 1e-3, &format!("{relation}: the arm's effort"));
    };
    for relation in ["d o (cable-span (vec (p a) (vec 300 0 0))", "o d (cable-span (vec (vec 300 0 0) (p a))"] {
        cord(relation, "");
        cord(relation, "-");
    }
}

/// A belt loses a share of all the power that enters it, by however many parts, seen as the part that carries its wheels turns.
/// A lift's cab of 10 kg raised as its 9.9 kg counterweight comes down, both it and the motor giving power: by hand 10 mm
/// x (98.1 / 0.8 - 97.119) N, 255.06 N mm, where 206.5 was once read; an efficiency of 1 and the fifth of 122.625 N it loses at
/// 10 mm, 245.25 N mm, as a load give it too. And two links turning at 60 and 40 deg/s, a wheel at the elbow turning at 100
/// belted 1:1 to one at the second's end that carries 400 N mm: by hand the shoulder holds 400 whatever is lost, and the
/// wheel at the elbow, 60 deg/s against the second link, takes 0.9 of it, as one drive between the two reads.
#[test]
fn a_belt_loses_of_all_that_enters_it_as_its_carrier_sees_it() {
    let lift = |e: &str, load: &str| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
            (body wheel (shape (cylinder-z 10 6)) (attr mass 1g))
            (body cab (shape (box 12 300 400)) (attr mass 10kg)) (body weight (shape (box 12 300 400)) (attr mass 9.9kg))
            (assembly (lift (s 0mm))
              (instance m wheel (at) (turn z (* -1rad (/ s 10mm))) (effort-limits -230N*mm 230N*mm))
              (instance i wheel (at (move 0 -900 0)) (turn z (* -1rad (/ s 10mm))))
              (instance cab cab (at (move -10 -600 0)) (slide y s))
              (instance cw weight (at (move 10 -300 0)) (slide y (neg s)))
              (relate m cab (belt-span (vec (vec -10 0 0) (vec -10 (- s 600) 0)) 60N {e}))
              (relate cab i (belt-span (vec (vec -10 (- s 600) 0) (vec -10 -900 0)) 60N {e}))
              (relate i cw (belt-span (vec (vec 10 -900 0) (vec 10 (- -300 s) 0)) 60N {e}))
              (relate cw m (belt-span (vec (vec 10 (- -300 s) 0) (vec 10 0 0)) 60N {e})))
            (assembly root (instance l (lift (* 200mm/s t))))
            {load}"#
        )
    };
    let arm = |belt: &str, elbow: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body arm (shape (move (box 120 10 4) 50 0 -30)) (attr mass 0.001g)) (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g))
            (def rr (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
            (def on (lambda (a b x y) (+ (rr a 100 0) (rr (+ a b) x y))))
            (assembly (rig (a 0deg) (b 0deg) (h 0deg))
              (instance k arm (at) (turn z a) (effort-limits -1e5N*mm 1e5N*mm))
              (instance j arm (at (move 100 0 0) (frame-of k)) (turn z b) (effort-limits -1e5N*mm 1e5N*mm))
              (instance u wheel (at (move 100 0 0) (frame-of k)) (turn z h) (effort-limits -1e5N*mm 1e5N*mm))
              (instance e wheel (at (move 80 0 0) (frame-of j)) (turn z (- h b)))
              {belt})
            (assembly root (instance s (rig (* 60deg (/ t 1s)) {elbow} (* 100deg (/ t 1s)))))
            (load drag root/s/e (torque 0 0 400N*mm))"#
        )
    };
    let spans = |e: &str| {
        format!(
            "(relate u e (belt-span (vec (on a b 0 -10) (on a b 80 -10)) 100N {e})) \
             (relate e u (belt-span (vec (on a b 80 10) (on a b 0 10)) 100N {e}))"
        )
    };
    let read = |src: &str| {
        let m = model(src);
        let at = m.at_once(0.25);
        for a in 0..at.effort.len() {
            assert!(m.refusal(a, &at).is_none() && m.refusal_lossless(a, &at).is_none() && m.point_effort(a, 0.25, 0.0).is_ok(), "{a}: {:?}\n{src}", m.refusal(a, &at));
        }
        (0..m.couplings().len()).for_each(|c| assert!(m.tension_refusal(&at, c).is_none(), "{:?}", m.tension_refusal(&at, c)));
        at.effort.clone()
    };
    near(read(&lift("0.8", ""))[0], -255.0625, 1e-2, "the lift's motor");
    near(read(&lift("1", "(load belt root/l/i (torque 0 0 245.25N*mm))"))[0], -255.0625, 1e-2, "the lift's motor, its loss a load");
    for elbow in ["(* 40deg (/ t 1s))", "0deg"] {
        let ideal = read(&arm(&spans("1"), elbow));
        near(ideal[0], -400.0, 1e-2, "the shoulder, nothing lost");
        for belt in [spans("0.9"), "(relate u e (belt-drive 10 10 100N 0.9))".to_string()] {
            let lossy = read(&arm(&belt, elbow));
            near(lossy[0], -400.0, 1e-2, "the shoulder");
            near(lossy[2], 0.9 * ideal[2], 1e-2, "the wheel at the elbow");
        }
    }
}

/// A carriage held at a steady speed by a belt on a 10 mm drum, 20 mm above its guide, under 100 N, E 0.95: by hand the
/// guide holds 2000 N mm. What the belt loses is the drum's friction in its own bearing.
#[test]
fn a_carriages_guide_feels_no_friction_of_its_drum() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body cart (shape (box 40 10 10)) (attr mass 0.001g)) (body drum (shape (cylinder-z 10 8)) (attr mass 0.001g))
        (assembly (axis (s 0mm))
          (instance c cart (at) (slide x s))
          (instance d drum (at (move -200 30 0)) (turn z (* 1rad (/ s 10mm))) (effort-limits -1e4N*mm 1e4N*mm))
          (relate d c (belt-span (vec (vec -200 20 0) (vec s 20 0)) 0 0.95)))
        (assembly root (instance a (axis (* 10mm/s t))))
        (load drag root/a/c (force 100N 0 0))"#;
    let m = model(src);
    let at = m.at_once(0.25);
    let guide = m.reactions.iter().position(|r| r.path == "root/a/c").unwrap();
    near(at.reactions[guide].in_frame(&at.reactions[guide].frame).1[2].abs(), 2000.0, 1e-3, "about the guide, N mm");
    // The same loss where the carriage carries its motor along a belt tied at both ends, on an arm that carries it all: the
    // lines and the load pass through its origin, so its guide holds no moment.
    let aboard = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body box (shape (box 20 20 6)) (attr mass 0.001g)) (body small (shape (cylinder-z 6 2)) (attr mass 0.001g)) (body big (shape (cylinder-z 24 2)) (attr mass 0.001g))
        (def on (lambda (a x y) (vec (- (* x (cos a)) (* y (sin a))) (+ (* x (sin a)) (* y (cos a))) 0)))
        (assembly (rig (a 0rad) (s 0mm))
          (instance k box (at) (turn z a) (effort-limits -1e7N*mm 1e7N*mm))
          (instance l box (at (move -400 0 0) (frame-of k))) (instance r box (at (move 400 0 0) (frame-of k)))
          (instance c box (at (frame-of k)) (slide x s))
          (instance i small (at (move -30 6 0) (frame-of c)) (turn z (* -1rad (/ s 6mm))))
          (instance m big (at (move 0 40 0) (frame-of c)) (turn z (* 1rad (/ s 24mm))) (effort-limits -1e7N*mm 1e7N*mm))
          (instance j small (at (move 30 6 0) (frame-of c)) (turn z (* -1rad (/ s 6mm))))
          (relate l i (belt-span (vec (on a -400 0) (on a (+ -30 (/ s 1mm)) 0)) 200N 0.8))
          (relate i m (belt-span (vec (on a (+ -24 (/ s 1mm)) 6) (on a (+ -24 (/ s 1mm)) 40)) 200N 0.8))
          (relate j m (belt-span (vec (on a (+ 24 (/ s 1mm)) 6) (on a (+ 24 (/ s 1mm)) 40)) 200N 0.8))
          (relate r j (belt-span (vec (on a 400 0) (on a (+ 30 (/ s 1mm)) 0)) 200N 0.8)))
        (assembly root (instance a (rig (* 1rad (/ t 1s)) (* 50mm/s t))))
        (load drag root/a/c (force -100N 0 0))"#;
    let m = model(&aboard.replace("(* 1rad (/ t 1s))", "(* 0rad (/ t 1s))"));
    let at = m.at_once(0.25);
    let guide = m.reactions.iter().position(|r| r.path == "root/a/c").unwrap();
    let motor = m.actuators.iter().position(|a| a.path == "root/a/m").unwrap();
    near(at.effort[motor].abs(), 100.0 * 24.0 / 0.8, 1e-2, "the motor aboard, N mm");
    near(at.reactions[guide].in_frame(&at.reactions[guide].frame).1[2].abs(), 0.0, 1e-2, "about the guide of the motor's carriage, N mm");
}

/// A pinion that 849.24 N mm drives, held back by its rack at 25 mm, E 0.9, with a chain idling round it and two wheels
/// nothing loads: every line of the chain is at 0 N, so no power enters it, and the rack holds 849.24 / 25 * 0.9 N.
#[test]
fn a_belt_that_carries_nothing_leaves_the_drive_beside_it_answered() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body wheel (shape (cylinder-z 10 6)) (attr mass 0.003g)) (body rack (shape (box 20 20 6)) (attr mass 0.003g))
        (fn mesh-at (lines e) (lambda (fa fb sa sb) (relation mesh-at (couple lines 0 e))))
        (assembly (rig (s 0mm))
          (instance p wheel (at) (turn z (* 0.1rad (/ s 1mm))))
          (instance r rack (at (move 0 -25 0)) (slide x (* 2.5 s)) (effort-limits -1e6N 1e6N))
          (instance q wheel (at (move 200 0 0)) (turn z (* 0.1rad (/ s 1mm))))
          (instance o wheel (at (move 100 120 0)) (turn z (* 0.1rad (/ s 1mm))))
          (relate p r (mesh-at (vec (vec (vec 0 -25 0) (vec 0.93969262078591 -0.342020143325669 0)) (vec (vec 0 -25 0) (vec -0.939692620785907 -0.342020143325669 0))) 0.9))
          (relate q p (chain-span (vec (vec 200 -10 0) (vec 0 -10 0)) 0N 0.8))
          (relate q o (chain-span (vec (vec 207.682212795973754 6.401843996644799 0) (vec 107.682212795973754 126.4018439966448 0)) 0N 0.8))
          (relate o p (chain-span (vec (vec 92.317787204026246 126.4018439966448 0) (vec -7.682212795973759 6.401843996644799 0)) 0N 0.8)))
        (assembly root (instance a (rig (* -196.28mm (- (/ t 1s) 0.5)))))
        (load w root/a/p (torque 0 0 -849.24122876794479N*mm))"#;
    let m = model(src);
    let at = m.at_once(0.5);
    assert!(m.refusal(0, &at).is_none(), "{:?}", m.refusal(0, &at));
    near(at.effort[0].abs(), 849.241_228_767_944_8 / 25.0 * 0.9, 1e-3, "the rack, N");
}

/// A motor turning 1000 N mm through a belt of three wheels, E 0.8, all slowing at 10 rad/s2. Its idler, 40 g at 10 mm,
/// gives back 0.02 N mm, so the motor gives 1000 / 0.8 = 1250 less that. Helped by 100 N mm on the idler it gives 100 less.
#[test]
fn an_idler_that_slows_or_drives_helps_by_all_it_gives() {
    let read = |help: &str| {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body wheel (shape (cylinder-z 10 6)) (attr mass 0.001g)) (body idle (shape (cylinder-z 10 6)) (attr mass 40g))
            (assembly (rig (s 0mm))
              (instance p wheel (at) (turn z (* 0.1rad (/ s 1mm))) (effort-limits -1e6N*mm 1e6N*mm))
              (instance q wheel (at (move 200 0 0)) (turn z (* 0.1rad (/ s 1mm))))
              (instance o idle (at (move 100 120 0)) (turn z (* 0.1rad (/ s 1mm))))
              (relate q p (belt-span (vec (vec 200 -10 0) (vec 0 -10 0)) 200N 0.8))
              (relate q o (belt-span (vec (vec 207.682212795973754 6.401843996644799 0) (vec 107.682212795973754 126.4018439966448 0)) 200N 0.8))
              (relate o p (belt-span (vec (vec 92.317787204026246 126.4018439966448 0) (vec -7.682212795973759 6.401843996644799 0)) 200N 0.8)))
            (assembly root (instance a (rig (* 1mm (- (* 200 (/ t 1s)) (* 50 (square (/ t 1s))))))))
            (load w root/a/q (torque 0 0 -1000N*mm)) (load h root/a/o (torque 0 0 {help}))"#
        );
        let m = model(&src);
        let at = m.at_once(0.25);
        assert!(m.refusal(0, &at).is_none() && at.loss_bound[0] == 0.0, "{:?} within {}", m.refusal(0, &at), at.loss_bound[0]);
        at.effort[0]
    };
    near(read("0N*mm"), 1250.0 - 0.02, 1e-3, "the motor past an idler that slows, N mm");
    near(read("100N*mm"), 1150.0 - 0.02, 1e-3, "the motor past an idler that drives, N mm");
}

/// Two reductions of 4 on 10 and 40 mm pulleys, 1600 N mm on the last shaft, `first` and `last` the two belts' relations.
fn two_stages(turns: &str, first: &str, last: &str, asked: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body small (shape (cylinder-z 10 10)) (attr mass 5g)) (body big (shape (cylinder-z 40 10)) (attr mass 20g))
        (assembly (box (a 0deg))
          (instance m small (at) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
          (instance j big (at (move 150 0 0)) (turn z (/ a 4))) (instance o big (at (move 300 0 0)) (turn z (/ a 16)))
          {first} {last})
        (assembly root (instance b (box (* {turns} (/ t 1s)))))
        (load work root/b/o (torque 0 0 -1600N*mm))
        {asked}"#
    )
}

/// The two runs of the open belt from `a` at `x` to `b` 150 mm on, each its own.
fn two_runs(a: &str, b: &str, x: f64, more: &str) -> String {
    let run = |from: &str, to: &str, p: (f64, f64), q: (f64, f64)| format!("(relate {from} {to} (belt-span (vec (vec {} {} 0) (vec {} {} 0)) {more}))", p.0, p.1, q.0, q.1);
    let (near, far) = ((x - 2.0, 96f64.sqrt()), (x + 142.0, 16.0 * 6f64.sqrt()));
    run(a, b, (near.0, -near.1), (far.0, -far.1)) + &run(b, a, far, near)
}

/// A belt written as its two runs answers for both: (tension A B) gives the one from A to B, then the one back. The last
/// belt takes 1600 / 0.9 at its small pulley, so the first's runs differ by 444.44 / 40 N about their 80.
#[test]
fn a_belt_written_as_two_runs_is_asked_of_both() {
    let asked = "(def runs (tension root/b/m root/b/j)) (def back (tension root/b/j root/b/m))
        (require both-low (value (max (nth runs 0) (nth runs 1)) < 84.9N)) (require both-high (value (max (nth runs 0) (nth runs 1)) < 85.6N))
        (require out (value (abs (- (nth runs 0) 74.4444N)) < 0.001N)) (require back (value (abs (- (nth back 0) 85.5556N)) < 0.001N))
        (require out-of-back (value (abs (- (nth back 1) 74.4444N)) < 0.001N))";
    let src = two_stages("720deg", &two_runs("m", "j", 0.0, "80N 0.8"), &two_runs("j", "o", 150.0, "80N 0.9"), asked);
    let all = every_claim_at(&src, &[]);
    for (name, want) in [("both-low", Status::Fails), ("both-high", Status::Holds), ("out", Status::Holds), ("back", Status::Holds), ("out-of-back", Status::Holds)] {
        let c = all.iter().find(|c| c.0 == name).unwrap();
        assert_eq!(c.1, want, "{c:?}");
    }
}

/// The load drives both stages back: 1600 N mm gives the middle shaft 1600 / 4 x 0.8 = 320, which gives the motor
/// 320 / 4 x 0.8 = 64. The first belt's runs differ by 256 / 40 = 6.4 N about a slack side of 40, whether it is written run by
/// run, past an idler, or as one drive.
#[test]
fn a_belt_of_runs_the_next_stage_drives_back_passes_what_that_leaves() {
    let asked = "(require tight (value (max (nth (tension root/b/j root/b/m) 0) 0N) < 46.2N))
        (require shaft (value (abs (nth (reaction root/b/j) 0)) < 1e6N))";
    let last = "(relate j o (belt-drive 10 40 (held 40N) 0.8))";
    let idler = "(instance i small (at (move 75 -60 0)) (turn z a)) (relate m i (belt-span (vec (vec -6.2469504755442 -7.8086880944303 0) (vec 68.7530495244558 -67.8086880944303 0)) (held 40N) 0.8))
        (relate i j (belt-span (vec (vec 78.4953780783397 -69.3692225979247 0) (vec 163.9815123133589 -37.4768903916986 0)) (held 40N) 0.8))
        (relate j m (belt-span (vec (vec 142 39.1918358845308 0) (vec -2 9.7979589711327 0)) (held 40N) 0.8))";
    for first in [idler.to_string(), two_runs("m", "j", 0.0, "(held 40N) 0.8")] {
        let src = two_stages("-720deg", &first, last, asked);
        for (src, tight) in [(src.clone(), Status::Fails), (src.replace("46.2N", "46.41N"), Status::Holds)] {
            let all = every_claim_at(&src, &[]);
            for (name, want) in [("tight", tight), ("shaft", Status::Holds)] {
                let c = all.iter().find(|c| c.0 == name).unwrap();
                assert_eq!(c.1, want, "{c:?}");
            }
        }
        near(model(&src).at_once(0.5).effort[0].abs(), 64.0, 1e-6, "the motor, N mm");
    }
    let one = two_stages(
        "-720deg",
        "(relate m j (belt-drive 10 40 (held 40N) 0.8))",
        last,
        &asked.replace("(nth (tension root/b/j root/b/m) 0) 0N", "(nth (tension root/b/j root/b/m) 0) (nth (tension root/b/j root/b/m) 1)"),
    );
    let tight = |src: &str| every_claim_at(src, &[]).into_iter().find(|c| c.0 == "tight").unwrap();
    assert_eq!(tight(&one).1, Status::Fails);
    assert_eq!(tight(&one.replace("46.2N", "46.41N")).1, Status::Holds);
    near(model(&one).at_once(0.5).effort[0].abs(), 64.0, 1e-6, "the motor, N mm");
}
