use super::{LOAD, PD, PI, R, ROTOR, WR, bisect, held, lift, lift_src, pinned, run, states};
use crate::answers::near;
use crate::simulate::{self, Trajectory, simulate};
use crate::tests::REGISTRY;
use crate::{Model, gravity};
use ink_lang::Doc;
use std::path::Path;

#[test]
fn a_speed_turning_back_and_on_inside_a_step_is_met_at_its_first_turn() {
    // A place whose speed over the step is (x - 0.3)(x - 0.6): on, back from 0.3 to 0.6 of it, on again.
    let place = [0.0, 0.18, -0.45, 1.0 / 3.0, 0.0, 0.0];
    // Its least is at 0.45 of the step, read there and not at the nearest of a few moments looked at.
    let (at, least) = simulate::sticking::turned(&place, 1.0);
    assert!((at - 0.3).abs() < 1e-12 && (least + 0.0225).abs() < 1e-12, "{at} {least}");
    let (at, least) = simulate::sticking::turned(&place.map(|c| -c), -1.0);
    assert!((at - 0.3).abs() < 1e-12 && (least + 0.0225).abs() < 1e-12, "{at} {least}");
    assert_eq!(simulate::sticking::turned(&[0.0, 1.0, 0.5, 0.0, 0.0, 0.0], 1.0), (1.0, 1.0));
    // From rest and on: no turn. From rest and back: turned from the start.
    assert_eq!(simulate::sticking::turned(&[0.0, 0.0, 0.5, 0.0, 0.0, 0.0], 1.0), (1.0, 0.0));
    assert_eq!(simulate::sticking::turned(&[0.0, 0.0, -0.5, 0.0, 0.0, 0.0], 1.0), (0.0, -1.0));
}

/// A speed over the step of (x - 33/64)^2 - 1/16384 is above zero at every 32nd of it and below between 65/128
/// and 67/128: both crossings lie between two moments a scan of 32 looks at.
#[test]
fn a_speed_crossing_zero_twice_between_a_scans_moments_is_met_at_its_first_crossing() {
    use simulate::sticking::{Turn, turn, turned};
    let c = 1089.0 / 4096.0 - 1.0 / 16384.0;
    let speed = [c, -33.0 / 32.0, 1.0];
    let place = [0.0, c, -33.0 / 64.0, 1.0 / 3.0, 0.0, 0.0];
    let at = |x: f64| speed.iter().rev().fold(0.0, |y, a| y * x + a);
    assert!((1..=32).all(|k| at(f64::from(k) / 32.0) > 0.0), "above zero at each 32nd");
    let roots = simulate::trajectory::crossings(&speed);
    assert!(matches!(roots[..], [a, b] if (a - 65.0 / 128.0).abs() < 1e-12 && (b - 67.0 / 128.0).abs() < 1e-12), "{roots:?}");
    for way in [1.0, -1.0] {
        let (first, least) = turned(&place.map(|x| way * x), way);
        assert!((first - 65.0 / 128.0).abs() < 1e-12 && (least + 1.0 / 16384.0).abs() < 1e-15, "{first} {least}");
    }
    // On again by the step's end, 0.23: past its tolerance below zero inside, it turned at the first crossing.
    let (h, finest) = (1.0, 1e-9);
    assert!(matches!(turn(&place, 1.0, at(1.0), 1e-6, h, finest, false, false), Turn::At(x) if (x - 65.0 / 128.0).abs() < 1e-12));
    // A dip within its tolerance is no turn.
    assert_eq!(turn(&place, 1.0, at(1.0), 1e-3, h, finest, false, false), Turn::On);
    // (x - 0.3)(x - 1) - 1e-9 crosses at 0.3, falls to -0.12 and is back within the tolerance of zero by the end:
    // the turn is 0.7 of the step before its end, whatever the speed there, and whether or not the step was cut to it.
    let early = [0.0, 0.3 - 1e-9, -0.65, 1.0 / 3.0, 0.0, 0.0];
    for aimed in [false, true] {
        assert!(matches!(turn(&early, 1.0, -1e-9, 1e-6, h, finest, false, aimed), Turn::At(x) if (x - 0.3).abs() < 1e-8), "aimed: {aimed}");
    }
    // 1e-7 (0.5 - x) stays within the tolerance of zero: a step cut to reach the turn ends there, any other is cut to it.
    let slow = [0.0, 0.5e-7, -0.5e-7, 0.0, 0.0, 0.0];
    assert_eq!(turn(&slow, 1.0, -0.5e-7, 1e-6, h, finest, false, true), Turn::Ends);
    assert!(matches!(turn(&slow, 1.0, -0.5e-7, 1e-6, h, finest, false, false), Turn::At(x) if (x - 0.5).abs() < 1e-12));
    // Within the finest step of the end, or no nearer looked for: at the end.
    assert_eq!(turn(&early, 1.0, -1e-9, 1e-6, h, 0.71, false, false), Turn::Ends);
    assert_eq!(turn(&early, 1.0, -1e-9, 1e-6, h, finest, true, false), Turn::Ends);
}

#[test]
fn a_pd_lift_on_a_lossy_screw_sticks_where_it_overshoots() {
    let traj = run(lift(0.9, "0", PD, 1.0), 1.0, &[(0.0, 0.0)]);
    let spans = held(&traj, 0);
    // Its first turn, at 373 deg, is past what friction holds (the PD pulls back by 0.65 N mm): it comes back
    // without stopping, and stops for good on the way down.
    assert!(matches!(spans[..], [(from, 1.0)] if (from - 0.31609).abs() < 1e-5), "{spans:?}");
    let x = traj.at(0, 1.0).unwrap()[0];
    pinned(&traj, 0, &spans, &[362.598417], 1e-6);
    let drive = 1.5613 + 0.05 * (360.0 - x);
    assert!((2.0 - 1.0 / 0.9) * WR < drive && drive < WR / 0.9, "its drive there, {drive}, within what the screw's friction holds");
    assert!(traj.evaluations < 1200, "{} evaluations", traj.evaluations);
}

#[test]
fn a_self_locking_screw_holds_its_load_where_it_is_and_lifts_past_w_over_e() {
    let traj = run(lift(0.4, "123.456", "", 10.0), 10.0, &[(123.456, 0.0)]);
    assert_eq!(held(&traj, 0), vec![(0.0, 10.0)]);
    for k in 0..=1000 {
        assert_eq!(traj.at(0, 0.01 * f64::from(k)).unwrap(), [123.456, 0.0, 0.0, 0.0, 0.0], "at {k}");
    }
    assert!(traj.t.len() < 10 && traj.evaluations < 80, "{} steps, {} evaluations", traj.t.len(), traj.evaluations);
    assert_eq!(simulate::accelerations(&lift(0.4, "0", "", 1.0), 0.0, &[0.0], &[0.0], &[0.0]).unwrap(), [0.0]);
    // Just under W / E it still holds; past it, it lifts by what is left over.
    let under = run(lift(0.4, "0", &format!("(command root/l/rotor {})", 0.999 * WR / 0.4), 0.1), 0.1, &[(0.0, 0.0)]);
    assert_eq!(held(&under, 0), vec![(0.0, 0.1)]);
    let up = 1.2 * WR / 0.4;
    let traj = run(lift(0.4, "0", &format!("(command root/l/rotor {up})"), 0.1), 0.1, &[(0.0, 0.0)]);
    let alpha = (1e6 * (up - WR / 0.4) / (ROTOR + LOAD / 0.4)).to_degrees();
    let [x, v, a, ..] = traj.at(0, 0.1).unwrap();
    near(a, alpha, 1e-9 * alpha, "its acceleration past W / E");
    near(v, alpha * 0.1, 1e-9 * alpha, "its speed");
    near(x, 0.5 * alpha * 0.01, 1e-9 * alpha, "its angle");
}

#[test]
fn a_self_locking_screw_is_driven_down_where_its_inertia_stays_positive() {
    // EB = 2 - 1 / 0.4 = -0.5: lowering takes the motor's -0.5 W r, and leaves the inertia I - 0.5 m r^2.
    let (down, left) = (-5.0, ROTOR - 0.5 * LOAD);
    let traj = run(lift(0.4, "0", &format!("(command root/l/rotor {down})"), 0.1), 0.1, &[(0.0, 0.0)]);
    let alpha = (1e6 * (down + 0.5 * WR) / left).to_degrees();
    let [x, v, a, ..] = traj.at(0, 0.05).unwrap();
    near(a, alpha, 1e-9 * alpha.abs(), "its acceleration driven down");
    near(v, alpha * 0.05, 1e-9 * alpha.abs(), "its speed");
    near(x, 0.5 * alpha * 0.0025, 1e-9 * alpha.abs(), "its angle");
    // Let go running down at 720 deg/s, its load brakes it to a stop, where it holds.
    let traj = run(lift(0.4, "0 -720", "", 0.1), 0.1, &[(0.0, -720.0)]);
    let brake = (1e6 * 0.5 * WR / left).to_degrees();
    let spans = held(&traj, 0);
    assert!(matches!(spans[..], [(from, 0.1)] if (from - 720.0 / brake).abs() < 5e-9), "{spans:?} against {}", 720.0 / brake);
    pinned(&traj, 0, &spans, &[-720.0 * 720.0 / (2.0 * brake)], 1e-9);
    // A rotor too light to leave any: no motion of a rigid model, driven back from rest as at speed.
    let light = |start: &str| {
        states(&format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.5s)
            (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
            (body block (shape (box 80 80 80)) (attr mass 5kg))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -2000N*mm 2000N*mm))
              (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
              (relate rotor c (lead-screw 8 0.35)))
            (assembly root (instance l (lift (simulate {start}))))
            (command root/l/rotor -100)"#
        ))
    };
    let why = simulate(light("0"), (0.0, 0.5), &[(0.0, 0.0)]).err().unwrap();
    assert!(why.contains("driven back from rest, by more than its friction holds") && why.contains("negative"), "{why}");
    let why = simulate(light("0 -720"), (0.0, 0.5), &[(0.0, -720.0)]).err().unwrap();
    assert!(why.contains("driven back at speed") && why.contains("negative"), "{why}");
}

#[test]
fn a_ramp_lets_a_held_screw_go_as_it_passes_what_friction_holds() {
    let (e, c, q0) = (0.4, 10.0, 77.7);
    let traj = run(lift(e, "77.7", &format!("(command root/l/rotor (* {c} (/ t 1s)))"), 1.0), 1.0, &[(q0, 0.0)]);
    let breaks = WR / (e * c);
    let spans = held(&traj, 0);
    // Let go where the drive passes what holds it by the efforts' rounding (1.5e-8 of it here), 7 ns on.
    assert!(matches!(spans[..], [(0.0, let_go)] if (let_go - breaks).abs() < 2e-8), "{spans:?} against {breaks}");
    pinned(&traj, 0, &spans, &[q0], 0.0);
    let up = ROTOR + LOAD / e;
    for k in 40..=100 {
        let s = 0.01 * f64::from(k) - breaks;
        let [x, v, a, ..] = traj.at(0, breaks + s).unwrap();
        let rise = |power: i32, by: f64| (1e6 * c * s.powi(power) / (by * up)).to_degrees();
        near(x - q0, rise(3, 6.0), 1e-7 * rise(3, 6.0).max(1.0), &format!("its angle {s} s on"));
        near(v, rise(2, 2.0), 1e-7 * rise(2, 2.0).max(1.0), &format!("its speed {s} s on"));
        near(a, rise(1, 1.0), 1e-7 * rise(1, 1.0).max(1.0), &format!("its acceleration {s} s on"));
    }
    assert!(traj.evaluations < 200, "{} evaluations", traj.evaluations);
}

/// W r + amplitude sin(2 pi 2 t) on the screw of efficiency 0.8, which holds between 0.75 and 1.25 of W r:
/// the trajectory, the drive's rate (rad/s), and what the drive must pass either way (N mm).
fn swung(amplitude: f64) -> (Trajectory, f64, f64) {
    let w = 4.0 * PI;
    let command = format!("(command root/l/rotor (+ {WR} (* {amplitude} (sin (* {w} (/ t 1s))))))");
    (run(lift(0.8, "0", &command, 1.0), 1.0, &[(0.0, 0.0)]), w, 0.25 * WR)
}

#[test]
fn a_swinging_drive_sticks_at_each_turn_and_lets_go_the_other_way() {
    let a = 0.6;
    let (traj, w, u) = swung(a);
    let (up, down) = (ROTOR + LOAD / 0.8, ROTOR + 0.75 * LOAD);
    // Phases of the drive: let go upward, stopped, let go downward, stopped, and round again.
    let x1 = (u / a).asin();
    let x2 = bisect(|x| a * (x1.cos() - x.cos()) - u * (x - x1), (PI - x1, 2.0 * PI));
    let x3 = PI + x1;
    let x4 = bisect(|x| a * (x3.cos() - x.cos()) + u * (x - x3), (2.0 * PI - x1, 3.0 * PI));
    let rise = (1e6 / (up * w * w) * (a * x1.cos() * (x2 - x1) - a * (x2.sin() - x1.sin()) - 0.5 * u * (x2 - x1).powi(2))).to_degrees();
    let fall = (1e6 / (down * w * w) * (a * x3.cos() * (x4 - x3) - a * (x4.sin() - x3.sin()) + 0.5 * u * (x4 - x3).powi(2))).to_degrees();
    assert!(a * x2.sin() > -u && a * x4.sin() < u, "the drive at each stop is within what friction holds");
    let spans = held(&traj, 0);
    let want = [(0.0, x1), (x2, x3), (x4, 2.0 * PI + x1), (2.0 * PI + x2, 2.0 * PI + x3)].map(|(a, b)| (a / w, b / w));
    assert_eq!(spans.len(), 4, "{spans:?}");
    for ((from, to), (stops, lets)) in spans.iter().zip(want) {
        assert!((from - stops).abs() < 5e-9 && (to - lets).abs() < 2e-8, "held {from}..{to} against {stops}..{lets}");
    }
    pinned(&traj, 0, &spans, &[0.0, rise, rise + fall, 2.0 * rise + fall], 1e-8 * rise);
    assert!(traj.evaluations < 1500, "{} evaluations", traj.evaluations);
}

#[test]
fn a_drive_past_what_friction_holds_at_the_turn_reverses_without_sticking() {
    let a = 1.0;
    let (traj, w, u) = swung(a);
    let (up, down) = (ROTOR + LOAD / 0.8, ROTOR + 0.75 * LOAD);
    let x1 = (u / a).asin();
    let x2 = bisect(|x| a * (x1.cos() - x.cos()) - u * (x - x1), (PI - x1, 2.0 * PI));
    assert!(a * x2.sin() < -u, "the drive at the turn is past what friction holds the other way");
    let rise = (1e6 / (up * w * w) * (a * x1.cos() * (x2 - x1) - a * (x2.sin() - x1.sin()) - 0.5 * u * (x2 - x1).powi(2))).to_degrees();
    let spans = held(&traj, 0);
    assert!(spans.iter().all(|s| s.1 < x2 / w || s.0 > x2 / w + 0.05) && (spans[0].1 - x1 / w).abs() < 2e-8, "{spans:?}: not held at the turn, {}", x2 / w);
    let [x, v, ..] = traj.at(0, x2 / w).unwrap();
    near(x, rise, 1e-8 * rise, "where it turns");
    near(v, 0.0, 1e-5, "its speed at the turn");
    // Coming down its loss turns with it: the inertia and what the drive must pass change at the turn.
    for ahead in [0.1, 0.3, 0.5] {
        let x = x2 + ahead;
        let fall = (1e6 / (down * w * w) * (a * x2.cos() * (x - x2) - a * (x.sin() - x2.sin()) + 0.5 * u * (x - x2).powi(2))).to_degrees();
        let speed = (1e6 / (down * w) * (a * (x2.cos() - x.cos()) + u * (x - x2))).to_degrees();
        let [at, rate, ..] = traj.at(0, x / w).unwrap();
        near(at, rise + fall, 1e-8 * rise, &format!("its angle {ahead} rad of the drive past the turn"));
        // The turn is found to the finest step, 1 ns, across which the acceleration jumps 8855 deg/s^2.
        near(rate, speed, 3e-5, &format!("its speed {ahead} rad of the drive past the turn"));
    }
}

/// A carriage (b) lifted by a force growing 20 N/s carries a screw (a) holding 1 kg by W r of torque: as the
/// carriage accelerates the load weighs more, and at g / 3 the screw's EB of it passes the torque.
#[test]
fn a_held_screw_rides_a_moving_carriage_until_its_load_outweighs_its_drive() {
    let (k, mass) = (20.0, 3.1);
    let m = states(&format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body car (shape (box 100 100 20)) (attr mass 2kg))
        (body rotor (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia 4000g*mm2))
        (body block (shape (box 50 50 50)) (attr mass 1kg))
        (def a (simulate 0))
        (def b (simulate 0))
        (assembly (rig (a 0) (b 0))
          (instance car car (at) (slide z b) (effort-limits -1000N 1000N))
          (instance rotor rotor (frame-of car) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance c block (frame-of car) (slide z (/ a 360)))
          (relate rotor c (lead-screw 1 0.8)))
        (assembly root (instance r (rig a b)))
        (command root/r/rotor {WR})
        (command root/r/car (+ {} (* {k} (/ t 1s))))"#,
        mass * 9.81
    ));
    let traj = run(m, 1.0, &[(0.0, 0.0), (0.0, 0.0)]);
    let breaks = mass * 9.81 / 3.0 / k;
    let spans = held(&traj, 0);
    assert!(matches!(spans[..], [(0.0, let_go)] if (let_go - breaks).abs() < 1e-7), "{spans:?} against {breaks}");
    pinned(&traj, 0, &spans, &[0.0], 0.0);
    // Held, the carriage lifts everything as one mass. Let go, the screw's nut slides back under its load:
    // (I + EB m r^2) a'' + EB m r b'' = (1 - EB) W r and m r a'' + M b'' = k t, both linear in t.
    let (a11, a12, a21, a22) = (ROTOR + 0.75 * LOAD, 0.75 * 1000.0 * R, 1000.0 * R, 1000.0 * mass);
    let det = a11 * a22 - a12 * a21;
    let (turn, lift, free) = (-1e6 * k * a12 / det, 1e6 * k * a11 / det, 1e3 * k / mass);
    for j in 1..=20 {
        let t = 0.05 * f64::from(j);
        let (a, b) = (traj.at(0, t).unwrap(), traj.at(1, t).unwrap());
        let s = (t - breaks).max(0.0);
        let (held, on) = (t.min(breaks), 0.5 * free * breaks * breaks * s + 0.5 * free * breaks * s * s);
        near(b[0], free * held.powi(3) / 6.0 + on + lift * s.powi(3) / 6.0, 1e-9 * b[0].max(1.0), &format!("the carriage at {t}"));
        near(a[0], (turn * s.powi(3) / 6.0).to_degrees(), 1e-7 * a[0].abs().max(1.0), &format!("the screw at {t}"));
    }
    assert!(traj.evaluations < 200, "{} evaluations", traj.evaluations);
}

/// A payload on a spring under the lift's block rings on while the screw is held: the simulation of springs (Radau
/// IIA throughout) holds the screw the same.
#[test]
fn a_held_screw_stays_put_while_its_sprung_payload_rings() {
    let doc = Doc::load_str_in(
        &REGISTRY,
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) (attr spin-inertia 4000g*mm2))
        (body block (shape (box 50 50 50)) (attr mass 1kg))
        (body payload (shape (box 30 30 30)) (attr mass 200g))
        (def a (simulate 0))
        (assembly (lift (a 0))
          (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance c block (at (move 0 0 100)) (slide z (/ a 360)))
          (instance p payload (frame-of c) (slide z 0) (stiffness 20N/mm))
          (relate rotor c (lead-screw 1 0.9)))
        (assembly root (instance l (lift a)))
        (springs) (def lag (following-error root/l/p))
        (command root/l/rotor (+ 1.874 (* 0.05 (- 360 a)) (* -0.0025 (diff a t))))"#,
        "sticking.ink",
        Path::new("."),
        &[],
    )
    .unwrap_or_else(|e| panic!("{} at {}", e.message, e.line));
    let reload = doc.reloader().unwrap();
    let m = crate::mechanism::states_model(reload.with_states("root").unwrap(), &reload, "root", gravity(&doc).unwrap(), true).unwrap_or_else(|e| panic!("{}", e.message));
    let traj = run(m, 1.0, &[(0.0, 0.0)]);
    assert!(traj.springs);
    let spans = held(&traj, 0);
    assert!(matches!(spans[..], [(from, 1.0)] if 0.3 < from && from < 0.35), "{spans:?}");
    pinned(&traj, 0, &spans, &[traj.at(0, 1.0).unwrap()[0]], 0.0);
    // 200 g on 20 N/mm sags 0.0981 mm and rings at 50.3 Hz about it, the screw held under it.
    let lag: Vec<f64> = (0..=500).map(|k| traj.at(1, 0.5 + 1e-3 * f64::from(k)).unwrap()[0]).collect();
    let (lo, hi) = lag.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |m, x| (m.0.min(*x), m.1.max(*x)));
    assert!(hi - lo > 1e-3 && (0.5 * (lo + hi) + 0.0981).abs() < 1e-3, "its following error swings {lo}..{hi}");
}

/// W r (1.26 - 0.8 (t - 0.5)^2) on the screw of efficiency 0.8 passes the 1.25 W r that holds it only from
/// 0.5 - a to 0.5 + a, a = sqrt(1 / 80): a drive the steps integrate exactly, so one step can span both moments.
#[test]
fn a_drive_past_what_holds_it_only_inside_a_step_lets_go_where_it_passes() {
    let command = format!("(command root/l/rotor (* {WR} (- 1.26 (* 0.8 (* (- (/ t 1s) 0.5) (- (/ t 1s) 0.5))))))");
    let traj = run(lift(0.8, "0", &command, 1.0), 1.0, &[(0.0, 0.0)]);
    let a = (1.0f64 / 80.0).sqrt();
    // Let go at -a (from the pulse's middle), its speed is k (0.01 (s + a) - 0.8 (s^3 + a^3) / 3): back to zero at 2 a.
    let k = 1e6 * WR / (ROTOR + LOAD / 0.8);
    let speed = |s: f64| (k * (0.01 * (s + a) - 0.8 * (s.powi(3) + a.powi(3)) / 3.0)).to_degrees();
    let place = |s: f64| (k * (0.01 * (0.5 * s * s + a * s + 0.5 * a * a) - 0.8 * (0.25 * s.powi(4) + a.powi(3) * s + 0.75 * a.powi(4)) / 3.0)).to_degrees();
    let rise = place(2.0 * a);
    let spans = held(&traj, 0);
    assert!(
        matches!(spans[..], [(0.0, lets), (stops, 1.0)] if (lets - (0.5 - a)).abs() < 5e-7 && (stops - (0.5 + 2.0 * a)).abs() < 5e-7),
        "{spans:?} against {} and {}",
        0.5 - a,
        0.5 + 2.0 * a
    );
    assert!(rise > 6.0, "it moves: {rise} deg");
    pinned(&traj, 0, &spans, &[0.0, rise], 1e-6 * rise);
    for j in 1..=8 {
        let s = -a + 3.0 * a * f64::from(j) / 9.0;
        let [x, v, ..] = traj.at(0, 0.5 + s).unwrap();
        near(x, place(s), 1e-6 * rise, &format!("its angle {s} s from the pulse's middle"));
        near(v, speed(s), 1e-6 * speed(0.0), &format!("its speed {s} s from the pulse's middle"));
    }
}

/// A self-locking screw (a: EB = -0.5, its rotor's inertia below 0.5 m r^2) rides a carriage a second screw (b)
/// lifts at 0.2 g, and `beside` them stand that many more self-locking lifts, each its own coordinate, none driven.
/// What the carriage's screw is lifted at (rad/s^2), and the mechanism.
fn nested(beside: usize) -> (f64, Model) {
    let (mass, drive) = (3.1, 4000.0);
    let up = 0.2 * 9810.0 / R;
    let torque = 1.2 * mass * WR / 0.8 + 1e-6 * drive * up;
    let each = |form: &dyn Fn(usize) -> String| (1..=beside).map(form).collect::<String>();
    let m = states(&format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.05s)
        (body drive (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) (attr spin-inertia {drive}g*mm2))
        (body car (shape (box 100 100 20)) (attr mass 2kg))
        (body rotor (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia 10g*mm2))
        (body block (shape (box 50 50 50)) (attr mass 1kg))
        (def a (simulate 0))
        (def b (simulate 0))
        {}
        (assembly (rig (a 0) (b 0))
          (instance drive drive (at (move 0 0 -100)) (turn z b) (effort-limits -1000N*mm 1000N*mm))
          (instance car car (at) (slide z (/ b 360)))
          (relate drive car (lead-screw 1 0.8))
          (instance rotor rotor (frame-of car) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance c block (frame-of car) (slide z (/ a 360)))
          (relate rotor c (lead-screw 1 0.4)))
        (assembly (lift (s 0))
          (instance rotor rotor (at (move 0 0 -40)) (turn z s) (effort-limits -100N*mm 100N*mm))
          (instance c block (at (move 0 0 100)) (slide z (/ s 360)))
          (relate rotor c (lead-screw 1 0.4)))
        (assembly root (instance r (rig a b)) {})
        (command root/r/rotor {})
        (command root/r/drive {torque})"#,
        each(&|k| format!("(def s{k} (simulate 0)) ")),
        each(&|k| format!("(instance l{k} (lift s{k}) (at (move {} 0 0))) ", 300 * k)),
        -0.55 * WR
    ));
    (up, m)
}

/// A self-locking screw (a: EB = -0.5, its rotor's inertia below 0.5 m r^2) rides a carriage a second screw
/// (b) lifts at 0.2 g. At rest its -0.55 W r is past the -0.5 W r its friction holds and the carriage's drive past
/// what holds that: let go together, the inner screw's inertia is negative and no motion balances. Held, it lies
/// within the -0.6 W r its friction holds once the carriage accelerates: that motion is the one there is.
#[test]
fn a_self_locking_screw_stays_held_where_only_the_carriage_under_it_lets_go() {
    let m = || nested(0);
    let up = m().0;
    const { assert!(10.0 < 0.5 * LOAD, "let go, the inner screw's inertia is negative") };
    let acc = simulate::accelerations(&m().1, 0.0, &[0.0, 0.0], &[0.0, 0.0], &[0.0, 0.0]).unwrap();
    assert_eq!(acc[0], 0.0, "the inner screw is held");
    near(acc[1], up.to_degrees(), 1e-9 * up.to_degrees(), "the carriage's screw, lifting it at 0.2 g");
    let traj = run(m().1, 0.05, &[(0.0, 0.0), (0.0, 0.0)]);
    let spans = held(&traj, 0);
    assert_eq!(spans, vec![(0.0, 0.05)]);
    pinned(&traj, 0, &spans, &[0.0], 0.0);
    for j in 1..=10 {
        let t = 0.005 * f64::from(j);
        let [x, v, a, ..] = traj.at(1, t).unwrap();
        near(a, up.to_degrees(), 1e-9 * up.to_degrees(), &format!("the carriage's acceleration at {t}"));
        near(v, (up * t).to_degrees(), 1e-9 * up.to_degrees(), &format!("its speed at {t}"));
        near(x, (0.5 * up * t * t).to_degrees(), 1e-9 * up.to_degrees(), &format!("its place at {t}"));
    }
    // The same inner drive with no carriage accelerating under it has no motion: driven back from rest past what its
    // friction holds, its inertia negative.
    let alone = states(&lift_src(0.4, "0", &format!("(command root/l/rotor {})", -0.55 * WR), 0.05).replace("4000g*mm2", "10g*mm2"));
    let why = simulate(alone, (0.0, 0.05), &[(0.0, 0.0)]).err().unwrap();
    assert!(why.contains("driven back from rest, by more than its friction holds") && why.contains("negative"), "{why}");
}

/// Nine more screws at rest beside that mechanism, each its own coordinate and none acting on it, are
/// no part of how its two are held: eleven at rest are past the ten whose every way is tried together, the two that
/// act on one another are not.
#[test]
fn screws_at_rest_beside_a_mechanism_are_no_part_of_the_search_for_how_its_own_are_held() {
    let (up, m) = nested(9);
    let acc = simulate::accelerations(&m, 0.0, &[0.0; 11], &[0.0; 11], &[0.0; 11]).unwrap();
    assert_eq!((acc[0], &acc[2..]), (0.0, &[0.0; 9][..]), "the inner screw is held, and the nine beside");
    near(acc[1], up.to_degrees(), 1e-9 * up.to_degrees(), "the carriage's screw, lifting it at 0.2 g");
    let traj = run(nested(9).1, 0.01, &[(0.0, 0.0); 11]);
    for i in (0..11).filter(|i| *i != 1) {
        assert_eq!(held(&traj, i), vec![(0.0, 0.01)], "coordinate {i}");
    }
    let [x, v, a, ..] = traj.at(1, 0.01).unwrap();
    near(a, up.to_degrees(), 1e-9 * up.to_degrees(), "the carriage's acceleration");
    near(v, (up * 0.01).to_degrees(), 1e-9 * up.to_degrees(), "its speed");
    near(x, (0.5 * up * 1e-4).to_degrees(), 1e-9 * up.to_degrees(), "its place");
}

/// A screw of E = 0.4 (EB = -0.5) whose turn lowers its load, its rotor 0.4 m r^2, lowering at x of free fall
/// (x g / r): the motor's torque is (0.5 - 0.1 x) W r up to x = 1, where the nut unloads, and (2.9 x - 2.5) W r past
/// it. At x = 0.99999 the inertia is -0.1 m r^2, though a difference reaching forward past x = 1 reads a positive one.
#[test]
fn a_screw_driven_back_is_refused_on_its_negative_inertia_however_near_its_nut_unloads() {
    let (x, fall) = (0.99999, (9810.0 / R).to_degrees());
    let at = |rotor: f64, torque: f64, x: f64| {
        let src = lift_src(0.4, "0 720", &format!("(command root/l/rotor {})", torque * WR), 0.1)
            .replace("4000g*mm2", &format!("{}g*mm2", rotor * LOAD))
            .replace("(slide z (/ a 360))", "(slide z (/ a -360))")
            .replace("(lead-screw 1 0.4)", "(lead-screw -1 0.4)");
        simulate::accelerations(&states(&src), 0.0, &[0.0], &[720.0], &[x * fall])
    };
    let why = at(0.4, 0.5 - 0.1 * x, x).unwrap_err();
    assert!(why.contains("driven back at speed") && why.contains("negative"), "{why}");
    // Past the nut's unloading the motor drives the load down, the inertia 2.9 m r^2: that motion is taken.
    near(at(0.4, 2.9 * 1.5 - 2.5, 1.5).unwrap()[0], 1.5 * fall, 1e-9 * fall, "its acceleration driving the load down");
    // A rotor of 0.6 m r^2 leaves 0.1 m r^2 short of it: that motion is the one there is, as near the unloading.
    near(at(0.6, 0.5 + 0.1 * x, x).unwrap()[0], x * fall, 1e-9 * fall, "its acceleration, as near the nut's unloading");
}

/// A drive past what holds it by (x - 0.1)(x - 0.2)(x - 0.6) over a step: its readings at the step's
/// start and first third are within what holds it, and those after rise far above the little it passes by between
/// 0.1 and 0.2 of the step. It lets go at 0.1, where it first passes, not at 0.6 where the readings first say so.
#[test]
fn a_drive_passing_what_holds_it_early_in_a_step_lets_go_there_though_it_passes_further_later() {
    use simulate::sticking::{Holds, first_passing, peak};
    let drive = |x: f64| (x - 0.1) * (x - 0.2) * (x - 0.6);
    assert!(drive(0.0) < 0.0 && drive(1.0 / 3.0) < 0.0 && drive(2.0 / 3.0) > 10.0 * drive(0.15) && drive(0.15) > 0.0);
    let third = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0].map(drive);
    let top = (0.9 - 0.21f64.sqrt()) / 3.0;
    assert!(matches!(peak(third, 0.0), Some(x) if (x - top).abs() < 1e-12), "the cubic's peak, at {top}: {:?}", peak(third, 0.0));
    // A drive rising throughout, or level to its readings' rounding, has no peak to read.
    assert_eq!((peak([-3.0, -1.0, 2.0, 7.0], 0.0), peak([1.0, 1.0 + 1e-13, 1.0, 1.0 + 1e-13], 1e-12)), (None, None));
    // Passing on, then back: either end of what holds a coordinate ([what is left charged back, on, their rounding]).
    for back in [false, true] {
        let mut reads = 0;
        let mut over = |x: f64| -> Result<Holds, simulate::Fail> {
            reads += 1;
            Ok(vec![(0, if back { [-drive(x), -1.0, 0.0] } else { [1.0, drive(x), 0.0] })])
        };
        let (start, end) = (over(0.0).ok().unwrap(), over(1.0).ok().unwrap());
        let at = first_passing(&start, &end, 1e-9, &mut over).ok().unwrap().expect("it passes");
        assert!((at - 0.1).abs() <= 1e-9 && drive(at) > 0.0, "let go at {at} of the step");
        assert!(reads < 60, "{reads} readings");
    }
    // One within what holds it throughout, peak and all, holds.
    let mut under = |x: f64| -> Result<Holds, simulate::Fail> { Ok(vec![(0, [1.0, drive(x) - 0.3, 0.0])]) };
    let (start, end) = (under(0.0).ok().unwrap(), under(1.0).ok().unwrap());
    assert_eq!(first_passing(&start, &end, 1e-9, &mut under).ok().unwrap(), None);
}

/// A screw of E = 0.4 on a carriage, its rotor's inertia its load's m r^2 and all the carriage lifts
/// twice its load, turning with nothing driving either and no weight on its nut: its load is zero, and changes sign
/// with either acceleration, the two the opposite way. The inertia the loss leaves is [[1 + c, -c], [-1, 2]] m (in
/// the nut's travel and the carriage's), c = -0.5 to one side and 2.5 to the other: an acceleration costs effort on
/// both, and the motion (none: nothing drives it) is the one there is. A column of each side is the slope of neither.
#[test]
fn a_screw_on_a_carriage_with_no_load_on_its_nut_keeps_the_motion_either_way_of_its_loss_allows() {
    let m = states(&format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 0.1s)
        (body car (shape (box 100 100 20)) (attr mass 0.9kg))
        (body rotor (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia {LOAD}g*mm2))
        (body block (shape (box 50 50 50)) (attr mass 1kg))
        (def a (simulate 0 720))
        (def b (simulate 0))
        (assembly (rig (a 0) (b 0))
          (instance car car (at) (slide z b) (effort-limits -1000N 1000N))
          (instance rotor rotor (frame-of car) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance c block (frame-of car) (slide z (/ a -360)))
          (relate rotor c (lead-screw -1 0.4)))
        (assembly root (instance r (rig a b)))"#
    ));
    assert_eq!(simulate::accelerations(&m, 0.0, &[0.0, 0.0], &[720.0, 0.0], &[0.0, 0.0]).unwrap(), [0.0, 0.0]);
}

/// A drive past what holds it by 1 - 100 (x - 1/8)^2 over a step, each reading known to within
/// 0.01 + 16 x^4: within what holds it at each of the step's thirds, and past it by 1 an eighth of the way in, where
/// it is known to under 0.014. The last reading is known only to 16, and that is no part of what the peak before it
/// is read against. Nor is an early reading's, the step taken the other way round.
#[test]
fn a_drive_passing_what_holds_it_inside_a_step_is_not_hidden_by_another_readings_rounding() {
    use simulate::sticking::{Holds, first_passing};
    for mirrored in [false, true] {
        let along = |x: f64| if mirrored { 1.0 - x } else { x };
        let drive = |x: f64| 1.0 - 100.0 * (along(x) - 0.125) * (along(x) - 0.125);
        let rounding = |x: f64| 0.01 + 16.0 * along(x).powi(4);
        assert!([0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0].iter().all(|&x| drive(x) < -0.5), "within what holds it at every reading");
        let top = along(0.125);
        assert!(drive(top) == 1.0 && rounding(top) < 0.014 && rounding(along(1.0)) > 16.0, "past it by 1 at {top}, known to {}", rounding(top));
        // Where it first passes, on the near side of the peak.
        let first = bisect(|x| drive(x) - rounding(x), if mirrored { (0.7, 0.875) } else { (0.0, 0.125) });
        for back in [false, true] {
            let mut over = |x: f64| -> Result<Holds, simulate::Fail> { Ok(vec![(0, if back { [-drive(x), -1.0, rounding(x)] } else { [1.0, drive(x), rounding(x)] })]) };
            let (start, end) = (over(0.0).ok().unwrap(), over(1.0).ok().unwrap());
            let at = first_passing(&start, &end, 1e-9, &mut over).ok().unwrap().expect("it passes what holds it");
            assert!((at - first).abs() <= 1e-9 && drive(at) > rounding(at), "let go at {at} of the step, against {first}");
        }
    }
}

/// Two rigs alike and apart, and nine lifts at rest beside them. In each a screw of E = 0.4 whose turn
/// lowers its load (its rotor 0.4 m r^2) turns at 720 deg/s under 0.3 W r, on a carriage a second screw holds at
/// rest. With its carriage held the least torque that balances it is 0.4 W r (at free fall, where its nut unloads):
/// none does. Its carriage let go downward at g / 2 (what its drive is commanded for), the least is 0.2 W r, and the
/// 0.3 turns it at 1.55 / 2.9 of free fall, driving its load down (the balance on that side of its nut's unloading,
/// looked for from there: from none, the rig's own other balance, driven back on a negative inertia, is met and
/// refused). Each rig's carriage must be let go for its own screw to balance, and neither's search may wait on the
/// other's.
#[test]
fn two_mechanisms_apart_each_let_go_their_own_carriage_whatever_the_other_has_yet_to() {
    let (fall, x) = ((9810.0 / R).to_degrees(), 1.55 / 2.9);
    // What bears on the carriage's nut, in kg of weight: the carriage and rotor (2.1 kg) at g / 2, the load at that less
    // its own lowering. Driven back by it the carriage's screw needs EB = 0.75 of its torque held back.
    let bears = 2.1 * 0.5 + (0.5 - x);
    let drive = 0.75 * bears * WR - 1e-6 * 4000.0 * 0.5 * 9810.0 / R;
    let each = |form: &dyn Fn(usize) -> String| (1..=9).map(form).collect::<String>();
    let m = states(&format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.01s)
        (body drive (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) (attr spin-inertia 4000g*mm2))
        (body car (shape (box 100 100 20)) (attr mass 2kg))
        (body rotor (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia {}g*mm2))
        (body still (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia 10g*mm2))
        (body block (shape (box 50 50 50)) (attr mass 1kg))
        (def a1 (simulate 0 720)) (def b1 (simulate 0)) (def a2 (simulate 0 720)) (def b2 (simulate 0))
        {}
        (assembly (rig (a 0) (b 0))
          (instance drive drive (at (move 0 0 -100)) (turn z b) (effort-limits -1000N*mm 1000N*mm))
          (instance car car (at) (slide z (/ b 360)))
          (relate drive car (lead-screw 1 0.8))
          (instance rotor rotor (frame-of car) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance c block (frame-of car) (slide z (/ a -360)))
          (relate rotor c (lead-screw -1 0.4)))
        (assembly (lift (s 0))
          (instance rotor still (at (move 0 0 -40)) (turn z s) (effort-limits -100N*mm 100N*mm))
          (instance c block (at (move 0 0 100)) (slide z (/ s 360)))
          (relate rotor c (lead-screw 1 0.4)))
        (assembly root (instance r1 (rig a1 b1)) (instance r2 (rig a2 b2) (at (move 0 600 0))) {})
        (command root/r1/rotor {turn}) (command root/r1/drive {drive})
        (command root/r2/rotor {turn}) (command root/r2/drive {drive})"#,
        0.4 * LOAD,
        each(&|k| format!("(def s{k} (simulate 0)) ")),
        each(&|k| format!("(instance l{k} (lift s{k}) (at (move {} 0 0))) ", 300 * k)),
        turn = 0.3 * WR,
    ));
    let rigs = |screw: f64, carriage: f64| -> Vec<f64> { (0..13).map(|i| [screw, carriage, screw, carriage].get(i).copied().unwrap_or(0.0)).collect() };
    let acc = simulate::accelerations(&m, 0.0, &[0.0; 13], &rigs(720.0, 0.0), &rigs(x * fall, -0.5 * fall)).unwrap();
    for rig in [0, 2] {
        near(acc[rig], x * fall, 1e-9 * fall, "a rig's screw, driving its load down past the carriage's fall");
        near(acc[rig + 1], -0.5 * fall, 1e-9 * fall, "its carriage's screw, let go downward at g / 2");
    }
    assert_eq!(acc[4..], [0.0; 9], "the nine lifts beside them are held");
}

/// Two couplings' loads, L1 = x + y and L2 = x + 2 y, change sign together at the origin, and what an
/// acceleration costs is I + c1 u u' + c2 v v' (u and v along the two loads' slopes), each c 2.75 but `back` where
/// its coupling is driven back: the first where L1 > 0, the second where L2 < 0. Along either axis the two loads take
/// one sign, and to those two sides an acceleration costs effort along every motion. Between the loads' changes, at
/// (1, -0.75), both are driven back, and with -0.75 for each an acceleration along u costs -0.425: the motion there
/// is not the only one, though no probe along an axis meets that side.
#[test]
fn loads_changing_sign_together_are_read_to_every_side_of_them_not_only_along_the_accelerations_axes() {
    use simulate::forces::Slope;
    let (u, v) = ([1.0, 1.0].map(|x: f64| x / 2f64.sqrt()), [1.0, 2.0].map(|x: f64| x / 5f64.sqrt()));
    let cost = |c: [f64; 2]| -> [[f64; 2]; 2] { std::array::from_fn(|i| std::array::from_fn(|j| f64::from(u8::from(i == j)) + c[0] * u[i] * u[j] + c[1] * v[i] * v[j])) };
    let slope = |back: f64| {
        let mut read = |acc: &[f64]| -> Result<(Vec<f64>, Vec<f64>), simulate::Fail> {
            let loads = [acc[0] + acc[1], acc[0] + 2.0 * acc[1]];
            let m = cost([if loads[0] > 0.0 { back } else { 2.75 }, if loads[1] < 0.0 { back } else { 2.75 }]);
            Ok(((0..2).map(|i| -(m[i][0] * acc[0] + m[i][1] * acc[1])).collect(), vec![loads[0], -loads[1]]))
        };
        Slope::at(&mut read, &[0.0, 0.0], &[0.0, 0.0], &[0.0, 0.0], &[0.0, 0.0], &[]).unwrap_or_else(|_| panic!("no slope"))
    };
    let at = slope(-0.75);
    assert!(at.edge && at.whole && at.beside.len() == 3, "the point is on both changes, a slope to each of the four sides of them");
    for c in [[-0.75, 2.75], [2.75, -0.75], [-0.75, -0.75], [2.75, 2.75]] {
        let m = cost(c);
        let own = |jac: &&Vec<Vec<f64>>| (0..2).all(|i| (0..2).all(|j| (jac[i][j] + m[i][j]).abs() < 1e-9));
        assert_eq!(std::iter::once(&at.jac).chain(&at.beside).filter(own).count(), 1, "the side that costs {c:?} is read, whole");
    }
    let along = cost([-0.75, -0.75]);
    let costs: f64 = (0..2).map(|i| (0..2).map(|j| u[i] * along[i][j] * u[j]).sum::<f64>()).sum();
    assert!((costs + 0.425).abs() < 1e-12 && !at.positive(), "between the two changes an acceleration along u costs {costs}");
    // Driven back at -0.2 each, an acceleration costs effort to all four sides.
    assert!(slope(-0.2).positive());
}

/// Three couplings in a row: the first turns with a simulated coordinate (0), the second with a joint
/// whose motion is written (2), the third with another simulated coordinate (1), and each one's loss feeds the next
/// one's load. How the first coordinate is held changes what its coupling loses, so what the written joint's carries
/// and loses, so what is left of the third's drive: the two simulated coordinates are of one group, though no
/// inertia lies between them and no two couplings next to one another both turn with a simulated coordinate.
#[test]
fn a_loss_fed_through_a_written_joints_coupling_joins_the_coordinates_at_its_two_ends() {
    use simulate::forces::{Turned, joined};
    let site = |with: &[usize], fed: &[usize]| Turned { with: with.to_vec(), fed: fed.to_vec() };
    let none = |_: usize, _: usize| false;
    let one = |group: Vec<usize>| group[0] == group[1];
    assert!(one(joined(&[0, 1], &[site(&[0], &[]), site(&[2], &[0]), site(&[1], &[1])], &none)), "the first's loss feeds the written joint's, and that the third's");
    // Whichever way round the sites are written, and through two written joints as through one.
    assert!(one(joined(&[0, 1], &[site(&[1], &[1]), site(&[2], &[2]), site(&[0], &[])], &none)));
    assert!(one(joined(&[0, 1], &[site(&[0], &[]), site(&[2], &[0]), site(&[3], &[1]), site(&[1], &[2])], &none)));
    // A written joint's coupling reads a coordinate through an inertia between the two as well: fed to the third, it
    // joins them, though the first coordinate has no coupling that feeds it.
    let rides = |k: usize, l: usize| (k, l) == (2, 0);
    assert!(one(joined(&[0, 1], &[site(&[2], &[]), site(&[1], &[0])], &rides)));
    // Where the chain is broken they are apart: the middle's loss feeding nothing, or charged on nothing stepped.
    assert!(!one(joined(&[0, 1], &[site(&[0], &[]), site(&[2], &[0]), site(&[1], &[])], &none)));
    assert!(!one(joined(&[0, 1], &[site(&[0], &[]), site(&[2], &[0]), site(&[1], &[])], &rides)));
    // And two mechanisms on one written base, an inertia from it to each: its acceleration is given, and with no
    // coupling charged on either that reads it, neither's balance asks the other's.
    let base = |k: usize, l: usize| k == 2 || l == 2;
    assert!(!one(joined(&[0, 1], &[site(&[0], &[]), site(&[1], &[])], &base)));
    // Two couplings next to one another, each turning with a simulated coordinate, as before; and an inertia alone.
    assert!(one(joined(&[0, 1], &[site(&[0], &[]), site(&[1], &[0])], &none)));
    assert!(one(joined(&[0, 1], &[], &|k, l| (k, l) == (1, 0))));
    assert_eq!(joined(&[0, 1, 5], &[site(&[0], &[]), site(&[1], &[])], &none), [0, 1, 2]);
}

/// Two couplings' loads, L1 = x + y and L2 = x + (1 + `tilt`) y, change sign together at the origin,
/// and what an acceleration costs is I + c1 u u' + c2 v v' (u and v along the two loads' slopes), each c 2.75 but
/// `back` where its coupling is driven back: the first where L1 > 0, the second where L2 < 0.
fn tilted(tilt: f64, back: f64) -> simulate::forces::Slope {
    let unit = |x: [f64; 2]| x.map(|c| c / x[0].hypot(x[1]));
    let (u, v) = (unit([1.0, 1.0]), unit([1.0, 1.0 + tilt]));
    let cost = |c: [f64; 2]| -> [[f64; 2]; 2] { std::array::from_fn(|i| std::array::from_fn(|j| f64::from(u8::from(i == j)) + c[0] * u[i] * u[j] + c[1] * v[i] * v[j])) };
    let mut read = |acc: &[f64]| -> Result<(Vec<f64>, Vec<f64>), simulate::Fail> {
        let loads = [acc[0] + acc[1], acc[0] + (1.0 + tilt) * acc[1]];
        let m = cost([if loads[0] > 0.0 { back } else { 2.75 }, if loads[1] < 0.0 { back } else { 2.75 }]);
        Ok(((0..2).map(|i| -(m[i][0] * acc[0] + m[i][1] * acc[1])).collect(), vec![loads[0], -loads[1]]))
    };
    simulate::forces::Slope::at(&mut read, &[0.0, 0.0], &[0.0, 0.0], &[0.0, 0.0], &[0.0, 0.0], &[]).unwrap_or_else(|_| panic!("no slope"))
}

/// With a tilt of 5e-8 the two changes are planes 2.5e-8 apart, nearer than any probe tells: to
/// either side of both, one coupling is driven back and the other not, and an acceleration costs effort along every
/// motion. In the wedge between them both are driven back, each at -0.75, and an acceleration along the first load's
/// slope costs 1 - 0.75 - 0.75 = -0.5: the balance there is not the only one. Taken for one plane, the wedge was
/// never asked and the balance stood as the only one.
#[test]
fn two_changes_of_sign_nearer_than_a_probe_tells_apart_are_not_taken_for_one() {
    let at = tilted(5e-8, -0.75);
    assert!(at.edge && !at.whole && !at.positive(), "the wedge between the two changes is not read, and the balance not known to be the only one");
    // The same two loads with no wedge between them (a coupling's two ends: one plane, to the bit) are read whole,
    // and an acceleration costs effort to both sides of it.
    let one = tilted(0.0, -0.75);
    assert!(one.edge && one.whole && one.beside.len() == 1 && one.positive(), "one plane, a side to either side of it");
    // And planes a probe does tell apart are each a change of their own: the wedge between them is read, and it
    // costs less than nothing there.
    let apart = tilted(1e-3, -0.75);
    assert!(apart.edge && apart.whole && apart.beside.len() == 3 && !apart.positive(), "four sides, the wedge among them");
    assert!(tilted(1e-3, -0.2).positive(), "driven back at -0.2 each, an acceleration costs effort to all four sides");
}

/// A -> B -> C: A turns with a simulated coordinate (0), B with a joint whose motion is written (2), C
/// with another simulated coordinate (1), A's loss feeding B's load and B's feeding C's. Where B loses nothing (its
/// efficiency 1: no loss whatever its load), nothing of A's loss reaches C through it, and the two coordinates are
/// apart: following B's gains joined them, and could take a group past the most searched every way at once.
#[test]
fn a_coupling_that_loses_nothing_passes_no_loss_between_the_coordinates_at_its_two_ends() {
    use crate::model::Site;
    use simulate::forces::{Turned, joined};
    let lossy = 1.0 / 0.9 - 1.0;
    let site = |with: usize, eff: f64, gain: &[usize]| {
        let mut s = Site::default();
        s.weights = (0..3).map(|k| f64::from(u8::from(k == with))).collect();
        (s.eff, s.worst) = (eff, if eff < 1.0 { lossy } else { 0.0 });
        s.gain = gain.iter().map(|&k| (k, 0.5)).collect();
        s
    };
    let none = |_: usize, _: usize| false;
    let one = |sites: &[Site]| {
        let group = joined(&[0, 1], &Turned::of(sites), &none);
        group[0] == group[1]
    };
    let chain = |b: f64| vec![site(0, 0.9, &[]), site(2, b, &[0]), site(1, 0.9, &[1])];
    assert!(one(&chain(0.9)), "B loses: A's loss moves B's, and B's what is left of C's coordinate's drive");
    assert!(!one(&chain(1.0)), "B loses nothing: A and C are apart");
    assert!(Turned::of(&chain(1.0))[1].with.is_empty() && Turned::of(&chain(1.0))[2].fed.is_empty(), "B is charged on nothing and feeds nothing");
    // A's loss reaching C's load through the tensions B passes is C's own gain on A: that joins them, B lossless or not.
    let mut direct = chain(1.0);
    direct[2].gain.push((0, 0.25));
    assert!(one(&direct), "C's load reads A's loss itself");
}
