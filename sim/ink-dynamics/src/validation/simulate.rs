use super::{O, diag, doc, simulated, states};
use crate::answers::near;
use crate::{Model, gravity, mechanism, simulate};
use std::path::Path;

fn sprung_block(start: &str, force: &str) -> Model {
    states(&format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (def u (simulate {start}))
        (assembly (axis (s 0)) (instance c block (at) (slide x s)))
        (assembly root (instance a (axis u)))
        (load spring root/a/c (force {force} 0 0))"#
    ))
}

#[test]
fn p4_simulated() {
    let mut m = states(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.5s)
        (def r (/ 60 pi))
        (body carriage (shape (box 40 40 20)) (attr density 1g/cm3))
        (body rotor (shape (cylinder-z 5 10)) (attr density 1g/cm3))
        (assembly (axis (x 0))
          (instance c carriage (at) (slide x x))
          (instance motor rotor (at (move 0 100 0)) (turn z (rad->deg (/ x r)))
            (effort-limits (dc-torque-min 1470.997N*mm 330rpm 1 1 (+ 0deg/s (diff (rad->deg (/ x r)) t)))
                           (dc-torque-max 1470.997N*mm 330rpm 1 1 (+ 0deg/s (diff (rad->deg (/ x r)) t))))))
        (assembly root (instance a (axis (simulate 0))))
        (command root/a/motor 1e9)"#,
    );
    m.set_mass("root/a/c", 1500.0, O, diag(1.0, 1.0, 1.0));
    m.set_mass("root/a/motor", 0.0, O, diag(0.0, 0.0, 0.0));
    let traj = simulated(m, (0.0, 0.5), &[(0.0, 0.0)]);
    let (r, ts, wf) = (60.0 / std::f64::consts::PI, 1470.997, 330.0 * 2.0 * std::f64::consts::PI / 60.0);
    let (vf, tau) = (wf * r, 1.5 * r * r * 1e-3 * wf / ts);
    for (t, x) in [(0.005, 0.56612), (0.01, 2.01327), (0.02, 6.50646), (0.05, 24.69008), (0.1, 57.520173)] {
        let got = traj.at(0, t).unwrap();
        let exact = vf * (t - tau * (1.0 - (-t / tau).exp()));
        near(got[0], exact, 1e-6 * exact.max(1.0), &format!("P4 x({t}) against the closed form"));
        near(got[0], x, 1e-5 * x, &format!("P4 x({t}) against its table"));
        near(got[1], vf * (1.0 - (-t / tau).exp()), 1e-6 * vf, &format!("P4 v({t})"));
    }
    near(traj.at(0, 0.467399050).unwrap()[0], 300.0, 1e-6 * 300.0, "P4 300 mm at 0.467399050 s");
}

#[test]
fn p7_simulated() {
    let mut m = states(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1.3s)
        (body load (shape (box 40 40 20)) (attr density 1g/cm3))
        (body drum (shape (cylinder-z 25 10)) (attr density 1g/cm3))
        (assembly (hoist (z 0))
          (instance load load (at) (slide z z))
          (instance drum drum (at (rot-x 90) (move 0 0 300)) (turn z (rad->deg (/ z 25)))
            (effort-limits (dc-torque-min 3334.261N*mm 100rpm 1 1 (+ 0deg/s (diff (rad->deg (/ z 25)) t)))
                           (dc-torque-max 3334.261N*mm 100rpm 1 1 (+ 0deg/s (diff (rad->deg (/ z 25)) t))))))
        (assembly root (instance h (hoist (simulate 0))))
        (command root/h/drum 1e9)"#,
    );
    m.set_mass("root/h/load", 5000.0, O, diag(1.0, 1.0, 1.0));
    m.set_mass("root/h/drum", 0.0, O, diag(0.0, 0.0, 0.0));
    let traj = simulated(m, (0.0, 1.3), &[(0.0, 0.0)]);
    for (t, x) in [(0.005, 0.17914), (0.01, 0.61711), (0.02, 1.89754), (0.05, 6.66129), (1.0, 163.892229)] {
        near(traj.at(0, t).unwrap()[0], x, 1e-5 * x.max(1.0), &format!("P7 x({t})"));
    }
    near(traj.at(0, 1.0).unwrap()[1], 165.51673, 1e-6 * 165.5, "P7 its steady speed");
    near(traj.at(0, 1.218151787).unwrap()[0], 200.0, 1e-6 * 200.0, "P7 200 mm at 1.218151787 s");
}

#[test]
fn p1_released() {
    let mut m = states(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))
        (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle)))
        (assembly root (instance p (pendulum (simulate 60))))"#,
    );
    let (mass, l, w, h) = (162.0, 300.0, 20.0, 10.0);
    m.set_mass("root/p/bar", mass, [0.0, l / 2.0, 0.0], diag(mass * (l * l + h * h) / 12.0, mass * (w * w + h * h) / 12.0, mass * (l * l + w * w) / 12.0));
    let traj = simulated(m, (0.0, 2.0), &[(60.0, 0.0)]);
    let (io, mgd): (f64, f64) = (4.865400e-3, 0.162 * 9.81 * 0.15);
    let k = {
        let (mut a, mut g) = (1.0f64, (1.0f64 - 0.25).sqrt());
        for _ in 0..10 {
            (a, g) = (0.5 * (a + g), (a * g).sqrt());
        }
        std::f64::consts::FRAC_PI_2 / a
    };
    let half = 2.0 * (io / mgd).sqrt() * k;
    let energy = |t: f64| {
        let [th, w, ..] = traj.at(0, t).unwrap();
        0.5 * io * (w.to_radians()).powi(2) + mgd * (1.0 - th.to_radians().cos())
    };
    let e0 = energy(0.0);
    for t in [0.1, 0.37, half, 1.0, 1.5, 2.0] {
        near(energy(t), e0, 1e-7 * e0, &format!("P1 energy at {t} s"));
    }
    let [th, w, ..] = traj.at(0, half).unwrap();
    near(th, -60.0, 1e-5, "P1 at the far end of its swing");
    near(w, 0.0, 1e-4, "P1 at rest there");
}

#[test]
fn a_lossy_belt_drives_its_wheel_by_its_efficiency() {
    for e in [0.5, 0.4] {
        let traj = simulated(
            states(&format!(
                r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
                (body rotor (shape (cylinder-z 4 10)) (attr mass 0) (frame belt (at)))
                (body wheel (shape (cylinder-z 20 20)) (attr density 7.85g/cm3) (attr spin-inertia 100000g*mm2) (frame belt (at)))
                (assembly (drive (a 0))
                  (instance motor rotor (at) (turn z a) (effort-limits -1000N*mm 1000N*mm))
                  (instance output wheel (at (move 100 0 0)) (turn z a))
                  (relate motor output (belt-drive 10 10 0 {e})))
                (assembly root (instance d (drive (simulate 0 100))))
                (command root/d/motor 10)"#
            )),
            (0.0, 0.01),
            &[(0.0, 100.0)],
        );
        let alpha = (e * 10.0 / 1e-1f64).to_degrees();
        let [x, v, a, ..] = traj.at(0, 0.005).unwrap();
        near(a, alpha, 1e-9 * alpha, &format!("its acceleration at E = {e}"));
        near(v, 100.0 + alpha * 0.005, 1e-9 * v, &format!("its speed at E = {e}"));
        near(x, 0.5 + 0.5 * alpha * 0.005 * 0.005, 1e-9, &format!("its angle at E = {e}"));
    }
}

fn idler(at: &str, spin: &str, push: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
        (body idler (shape (cylinder-z 6 10)) (attr density 2.7g/cm3) (attr spin-inertia (* 1g*mm2 {spin})))
        (assembly (drive (a 0)) (instance idler idler {at} (turn z a) (effort-limits -1000N*mm 1000N*mm)))
        (assembly root (instance d (drive (simulate 0 100))))
        (command root/d/idler {push})"#
    )
}

#[test]
fn an_inertia_within_rounding_of_its_heft_is_none_whatever_its_sign() {
    let poses = [
        ("(at (rot-x 37) (move 600 0 0))", "0"),
        ("(at (rot-x 53) (rot-y 21.7) (move 123.4 56.7 89.1))", "0"),
        ("(at (move 600 0 0))", "0"),
        ("(at (rot-x 37) (move 600 0 0))", "1e-12"),
    ];
    let gm: Vec<f64> = poses.iter().map(|(at, spin)| states(&idler(at, spin, "1")).state_near(0.0, &[[0.0, 100.0, 0.0]]).gm[0][0]).collect();
    assert!(gm[0] > 0.0 && gm[1] < 0.0 && gm[2] == 0.0 && gm[3] > 0.0, "the poses' crumbs: {gm:?}");
    for (at, spin) in poses {
        let why = simulate::simulate(states(&idler(at, spin, "1")), (0.0, 0.01), &[(0.0, 100.0)]).err().unwrap_or_default();
        assert!(why.contains("nothing with mass moves along d.a"), "{at} {spin}: {why}");
        let [x, v, a, ..] = simulated(states(&idler(at, spin, "0")), (0.0, 0.01), &[(0.0, 100.0)]).at(0, 0.005).unwrap();
        assert!((x, v, a) == (0.5, 100.0, 0.0), "{at} {spin}: {x} {v} {a}");
    }
}

#[test]
fn a_small_real_inertia_is_simulated() {
    let traj = simulated(states(&idler("(at (rot-x 37) (move 600 0 0))", "1e-5", "1e-8")), (0.0, 0.01), &[(0.0, 100.0)]);
    let alpha = 1000f64.to_degrees();
    let [x, v, a, ..] = traj.at(0, 0.005).unwrap();
    near(a, alpha, 1e-9 * alpha, "its acceleration");
    near(v, 100.0 + alpha * 0.005, 1e-9 * v, "its speed");
    near(x, 0.5 + 0.5 * alpha * 0.005 * 0.005, 1e-9, "its angle");
}

#[test]
fn a_simulation_stops_where_inverse_dynamics_refuses() {
    let belt = |turn: &str, kind: &str| {
        let m = states(&format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
            (body rotor (shape (cylinder-z 4 10)) (attr mass 0) (frame belt (at)))
            (body wheel (shape (cylinder-z 20 20)) (attr density 7.85g/cm3) (attr spin-inertia 100000g*mm2) (frame belt (at)))
            (assembly (drive (a 0))
              (instance motor rotor (at) (turn z a) (effort-limits -1000N*mm 1000N*mm))
              (instance output wheel (at (move 100 0 0)) (turn z {turn}))
              (relate motor output {kind}))
            (assembly root (instance d (drive (simulate 0 100))))
            (command root/d/motor 10)"#
        ));
        simulate::simulate(m, (0.0, 0.01), &[(0.0, 100.0)]).err().unwrap()
    };
    let unknown = belt("a", "(belt-drive 10 10 0)");
    assert!(unknown.contains("gives no efficiency, so its loss is unknown"), "{unknown}");
    let missing = belt("a", r#"(belt-drive 10 10 "unknown" 1)"#);
    assert!(missing.contains("unknown installed pretension"), "{missing}");
    let crossed = belt("(neg a)", "(belt-drive 10 10 0 0.9)");
    assert!(crossed.contains("does not match the joints' motion"), "{crossed}");
}

#[test]
fn a_pulse_is_not_stepped_over() {
    let traj = simulated(
        states(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body block (shape (box 50 50 50)) (attr mass 1000g))
            (assembly (axis (s 0)) (instance c block (at) (slide x s) (effort-limits -100N 100N)))
            (assembly root (instance a (axis (simulate 0))))
            (command root/a/c (select (- (/ t 1s) 0.4) 0 (select (- (/ t 1s) 0.5) 1 0)))"#,
        ),
        (0.0, 1.0),
        &[(0.0, 0.0)],
    );
    let [x, v, ..] = traj.at(0, 1.0).unwrap();
    near(v, 100.0, 1e-6 * 100.0, "its speed after the pulse");
    near(x, 55.0, 1e-6 * 55.0, "where it is at 1 s");
}

#[test]
fn a_self_locking_screw_lifts_by_its_efficiency_and_holds_by_friction() {
    let screw = |e: f64, command: &str| {
        states(&format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.02s)
            (body rotor (shape (cylinder-z 4 30)) (attr mass 0.001g))
            (body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr mass 0.001g))
            (body block (shape (box 80 80 80)) (attr mass 5kg))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -2000N*mm 2000N*mm))
              (instance screw screw (frame-of rotor))
              (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
              (relate screw c (lead-screw 8 {e})))
            (assembly root (instance l (lift (simulate 0))))
            {command}"#
        ))
    };
    for e in [0.49, 0.45, 0.35] {
        let traj = simulated(screw(e, "(command root/l/rotor 1500)"), (0.0, 0.02), &[(0.0, 0.0)]);
        let lead = 8.0 / (2.0 * std::f64::consts::PI);
        let alpha = 1e6 * (1500.0 - 5000.0 * 9.81e-3 * lead / e) / (5000.0 * lead * lead / e);
        let want = alpha.to_degrees();
        near(traj.at(0, 0.01).unwrap()[2], want, 1e-6 * want, &format!("its acceleration at E = {e}"));
        near(traj.at(0, 0.01).unwrap()[0], 0.5 * want * 1e-4, 1e-6 * want * 1e-4, &format!("its angle at 0.01 s at E = {e}"));
    }
    let held = simulated(screw(0.35, ""), (0.0, 0.02), &[(0.0, 0.0)]);
    assert!((0..=20).all(|k| held.at(0, 1e-3 * f64::from(k)).unwrap() == [0.0; 5]), "held where it is, its load driving it back");
}

#[test]
fn a_simulation_says_why_it_stops() {
    let pendulum = |command: &str, limits: &str| {
        states(&format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
            (body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))
            (def swing (simulate 60))
            (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits {limits})))
            (assembly root (instance p (pendulum swing)))
            (command root/p/bar {command})"#
        ))
    };
    let inf = simulate::simulate(pendulum("(exp 1000)", "(neg (exp 1000)) (exp 1000)"), (0.0, 1.0), &[(60.0, 0.0)]).err().unwrap();
    assert!(inf.contains("the command on root/p/bar is inf") && inf.contains("do not bound it"), "{inf}");
    let smooth = simulate::simulate(pendulum("(sqrt (- swing 59))", "-1e4N*mm 1e4N*mm"), (0.0, 1.0), &[(60.0, 0.0)]).unwrap();
    assert!(smooth.stopped.is_none() && smooth.evaluations < 4000, "{:?} {}", smooth.stopped, smooth.evaluations);
    let stiff = sprung_block("1", "(* -1e5N u)");
    let t0 = std::time::Instant::now();
    let traj = simulate::simulate(stiff, (0.0, 1.0), &[(1.0, 0.0)]).unwrap();
    let (at, why) = traj.stopped.unwrap();
    assert!(at < 1.0 && why.contains("stages evaluated") && t0.elapsed().as_secs_f64() < 20.0, "{at} {why}");
    let mixed = states(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (axes (x 0) (y 0)) (instance c block (at) (slide x x)) (instance d block (at (move 0 0 50)) (slide y y))
          (instance m block (at (move 0 0 100)) (slide z (+ x y)) (effort-limits -100N 100N)))
        (assembly root (instance a (axes (simulate 0) (* 10 (/ t 1s)))))
        (command root/a/m 1)"#,
    );
    let why = simulate::simulate(mixed, (0.0, 1.0), &[(0.0, 0.0)]).err().unwrap();
    assert!(why.contains("root/a/m moves the simulated coordinates and a.y, whose motion is written"), "{why}");
}

#[test]
fn the_time_limit_stops_a_simulation_where_it_got_to() {
    const SPAN: (f64, f64) = (0.0, 0.913);
    let pendulum = || {
        states(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.913s)
            (body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))
            (def swing (simulate 60))
            (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle)))
            (assembly root (instance p (pendulum swing)))"#,
        )
    };
    let whole = simulate::simulate(pendulum(), SPAN, &[(60.0, 0.0)]).unwrap();
    assert!(whole.stopped.is_none() && whole.evaluations > 400, "{:?} {}", whole.stopped, whole.evaluations);
    let sim = simulate::Simulation::start(pendulum(), SPAN, &[(60.0, 0.0)]).unwrap();
    let begun = sim.reach(0.0, |traj| traj.evaluations);
    let limit = begun + 100;
    let limited = simulate::LimitAfter::new(SPAN, limit);
    let late = sim.at(0, 0.9);
    let r = sim.stepped();
    assert!(sim.at(0, 0.01).is_ok() && sim.stepped().stopped == r.stopped);
    drop(limited);
    let (at, why) = r.stopped.clone().expect("stopped by the limit");
    assert!(at < 0.9 && r.end == at && why.contains("time limit"), "{at} {why}");
    assert!(r.evaluations >= limit && r.evaluations < limit + 20, "{} stages, the limit at {limit}", r.evaluations);
    let late = late.expect_err("no moment past where it stopped");
    assert!(late.contains("time limit"), "{late}");
    let x = sim.at(0, 0.9).unwrap();
    let r = sim.stepped();
    assert!(r.stopped.is_none() && r.end == SPAN.1, "{:?}", r.stopped);
    assert!((x[0] - whole.at(0, 0.9).unwrap()[0]).abs() < 1e-3, "{} against {}", x[0], whole.at(0, 0.9).unwrap()[0]);
}

#[test]
fn a_simulation_holds_by_friction_steps_switches_and_names_negative_inertia() {
    let lift = |e: f64, inertia: &str| {
        states(&format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
            (body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) {inertia})
            (body block (shape (box 50 50 50)) (attr mass 1kg))
            (def a (simulate 0))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -100N*mm 100N*mm))
              (instance c block (at (move 0 0 100)) (slide z (/ a 360)))
              (relate rotor c (lead-screw 1 {e})))
            (assembly root (instance l (lift a)))
            (command root/l/rotor (+ 1.5613 (* 0.05 (- 360 a)) (* -0.0025 (diff a t))))"#
        ))
    };
    // It overshoots, comes back and stops 2.96 deg high, the PD's pull there within what the screw's friction holds.
    // Fix the axial moment used for that reference angle (g mm²), originally measured from the rotor.
    let held = simulated(lift(0.9, "(attr spin-inertia 3699.346336g*mm2)"), (0.0, 1.0), &[(0.0, 0.0)]);
    let stuck = held.at(0, 1.0).unwrap();
    assert!((stuck[0] - 362.9618).abs() < 1e-4 && stuck[1..] == [0.0; 4], "{stuck:?}");
    assert!(held.at(0, 0.3143).unwrap()[1] < 0.0 && held.at(0, 0.3145).unwrap() == stuck, "held from 0.3144 s");
    let free = simulate::simulate(lift(1.0, ""), (0.0, 1.0), &[(0.0, 0.0)]).unwrap();
    assert!(free.stopped.is_none() && (free.at(0, 1.0).unwrap()[0] - 360.0).abs() < 0.01, "{:?}", free.stopped);
    let pwm = simulate::simulate(
        states(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body block (shape (box 50 50 50)) (attr mass 1000g))
            (assembly (axis (s 0)) (instance c block (at) (slide x s) (effort-limits -100N 100N)))
            (assembly root (instance a (axis (simulate 0))))
            (command root/a/c (select (- (- (* (/ t 1s) 100) (floor (* (/ t 1s) 100))) 0.5) 1 0))"#,
        ),
        (0.0, 1.0),
        &[(0.0, 0.0)],
    )
    .unwrap();
    assert!(pwm.stopped.is_none() && pwm.evaluations < 10000, "{:?} {}", pwm.stopped, pwm.evaluations);
    near(pwm.at(0, 1.0).unwrap()[1], 500.0, 1e-6 * 500.0, "the PWM's speed at 1 s");
    near(pwm.at(0, 1.0).unwrap()[0], 251.25, 1e-6 * 251.25, "where the PWM has moved it at 1 s");
    let lower = states(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.5s)
        (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
        (body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr density 7.85g/cm3))
        (body block (shape (box 80 80 80)) (attr mass 5kg))
        (assembly (lift (a 0))
          (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -2000N*mm 2000N*mm))
          (instance screw screw (frame-of rotor))
          (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
          (relate screw c (lead-screw 8 0.35)))
        (assembly root (instance l (lift (simulate 0 -720))))
        (command root/l/rotor -53.53)"#,
    );
    let why = simulate::simulate(lower, (0.0, 0.5), &[(0.0, -720.0)]).err().unwrap();
    assert!(why.contains("driven back at speed") && why.contains("negative") && why.contains("write the motion"), "{why}");
}

#[test]
fn a_simulated_def_read_by_several_arguments_moves_them_all() {
    let at = |root: &str, defs: &str| {
        let m = states(&format!(
            r#"(import "std") (gravity 9.81m/s2 0 0) (t-span 0 0.1s) {defs}
            (body block (shape (box 50 50 50)) (attr mass 1kg))
            (assembly (sl (s 0)) (instance b block (at) (slide x s)))
            (assembly root {root})"#
        ));
        let n = m.simulated.len();
        (simulate::accelerations(&m, 0.0, &vec![0.0; n], &vec![0.0; n], &vec![0.0; n]).unwrap(), m.coords.len())
    };
    let th = "(def th (simulate 0))";
    let (double, _) = at("(instance p (sl th)) (instance q (sl (* 2 th)))", th);
    near(double[0], 5886.0, 1e-9 * 5886.0, "th and 2 th");
    let (mirror, _) = at("(instance p (sl th)) (instance q (sl (- 0 th)))", th);
    near(mirror[0], 0.0, 1e-9, "th and -th");
    let (sums, _) = at("(instance p (sl th)) (instance q (sl ph)) (instance r (sl (+ th ph)))", "(def th (simulate 0)) (def ph (simulate 0))");
    near(sums[0], 6540.0, 1e-9 * 6540.0, "th beside th + ph");
    near(sums[1], 6540.0, 1e-9 * 6540.0, "ph beside th + ph");
    let (twice, coords) = at("(instance p (sl th)) (instance q (sl th))", th);
    assert_eq!(coords, 1, "th passed twice is one coordinate");
    near(twice[0], 9810.0, 1e-9 * 9810.0, "th passed twice");
}

#[test]
fn a_stiff_spring_the_motion_does_not_ring_on_takes_few_steps() {
    let m = sprung_block("0", "(* 1N (- (* 500 (- 1 (cos (* 360deg/s t)))) (* 1e5 u)))");
    let traj = simulated(m, (0.0, 1.0), &[(0.0, 0.0)]);
    let (f, k, w) = (1000.0f64, 1e5f64, 1e4f64);
    let r2 = (2.0 * std::f64::consts::PI / w).powi(2);
    let exact = |t: f64| f / (2.0 * k) * (1.0 - (2.0 * std::f64::consts::PI * t).cos() / (1.0 - r2)) + f / (2.0 * k) * r2 / (1.0 - r2) * (w * t).cos();
    for t in [0.1, 0.25, 0.5, 0.77, 1.0] {
        near(traj.at(0, t).unwrap()[0], exact(t), 2e-7, &format!("x({t}) against the closed form"));
    }
    assert!(traj.t.len() < 1000, "{} steps", traj.t.len());
}

#[test]
fn a_non_stiff_ringing_costs_no_more_than_it_did() {
    let k = 0.001 * (2.0 * std::f64::consts::PI * 40.0f64).powi(2);
    let traj = simulated(sprung_block("1", &format!("(* -{k}N u)")), (0.0, 1.0), &[(1.0, 0.0)]);
    near(traj.at(0, 1.0).unwrap()[0], 1.0, 1e-5, "x(1)");
    assert!(traj.evaluations <= 17251, "{} states", traj.evaluations);
}

#[test]
fn a_moment_of_stiffness_is_stepped_past() {
    let k = 0.001 * (2.0 * std::f64::consts::PI * 40.0f64).powi(2);
    let run = |c: &str| {
        let force = format!("(* 1N (- (* -{k} u) (* (select (- (/ t 1s) 0.1) 0 (select (- (/ t 1s) 0.11) {c} 0)) (diff u t))))");
        simulated(sprung_block("1", &force), (0.0, 1.0), &[(1.0, 0.0)])
    };
    let (plain, damped) = (run("0"), run("100"));
    assert!(damped.evaluations < plain.evaluations + 3000, "{} states against {}", damped.evaluations, plain.evaluations);
    let x = damped.at(0, 1.0).unwrap()[0];
    assert!(x.abs() < 1.0, "{x}");
}

/// Against reruns at either bound: within 13% where the band is 1/20 of its largest (first order; up to 1.8x one-sided).
#[test]
fn the_masses_band_is_what_each_measured_moment_moves_the_motion_by() {
    let springs = |src: &str| {
        let doc = doc(src);
        let reload = doc.reloader().unwrap();
        mechanism::states_model(reload.with_states("root").unwrap(), &reload, "root", gravity(&doc).unwrap(), true).unwrap_or_else(|e| panic!("{}", e.message))
    };
    let double = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body bar (shape (move (rounded-box 20 200 10 2) 0 100 0)) (attr density 2.7g/cm3) (frame end (at (move 0 200 0))))
        (body tip (shape (move (rounded-box 16 150 8 2) 0 75 0)) (attr density 7.8g/cm3))
        (def a (simulate 50))
        (def b (simulate -30))
        (assembly (double (p 0) (q 0)) (instance bar bar (at (rot-x -90)) (turn z p)) (instance tip tip (frame-of bar end) (turn z q)))
        (assembly root (instance d (double a b)))"#;
    let ringing = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.5s)
        (body b (shape (rounded-box 100 100 100 1)) (attr density 1g/cm3))
        (assembly (axis (c 0)) (instance b b (at) (slide x c) (stiffness 100N/mm)))
        (assembly root (instance a (axis (select (- (/ t 1s) 0.01) 5 0))))
        (springs) (def lag (following-error root/a/b))"#;
    let cases: [(&str, (f64, f64), Vec<(f64, f64)>, usize, f64); 2] = [(double, (0.0, 1.0), vec![(50.0, 0.0), (-30.0, 0.0)], 2, 0.13), (ringing, (0.0, 0.5), Vec::new(), 1, 0.004)];
    for (src, span, start, components, within) in cases {
        let model = || if start.is_empty() { springs(src) } else { states(src) };
        let build = |by: Option<(usize, f64)>| {
            let mut m = model();
            if let Some((j, by)) = by {
                m.move_source(j, by);
            }
            simulated(m, span, &start)
        };
        let traj = build(None);
        let n = model().mass_source_count();
        let moved: Vec<[simulate::Trajectory; 2]> = (0..n).map(|j| [build(Some((j, 1.0))), build(Some((j, -1.0)))]).collect();
        let at: Vec<f64> = (1..200).map(|k| span.0 + (span.1 - span.0) * k as f64 / 200.0).collect();
        for i in 0..components {
            for d in 0..2 {
                let band: Vec<f64> = at.iter().map(|&t| traj.mass_band(i, t)[d]).collect();
                let most = band.iter().fold(0.0f64, |a, b| a.max(*b));
                for (&t, &b) in at.iter().zip(&band).filter(|x| *x.1 >= 0.05 * most) {
                    let rerun: f64 = moved.iter().map(|[p, m]| 0.5 * (p.at(i, t).unwrap()[d] - m.at(i, t).unwrap()[d]).abs()).sum();
                    assert!((rerun / b - 1.0).abs() < within, "component {i}'s derivative {d} at {t}: reruns move it {rerun}, its band {b}");
                }
            }
        }
    }
}

#[test]
fn limits_bounded_over_speeds_hold_every_speed_in_them() {
    use ink_core::interval::I;
    let rate = "(+ 0deg/s (diff (rad->deg (/ x r)) t))";
    let notch = format!("(let ((s (/ (+ 0deg/s (abs {rate})) 1rpm))) (select (- s 300) 400 (select (- s 301) -1 400)))");
    let model = |limits: &str| {
        states(&format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (def r (/ 60 pi))
            (body carriage (shape (box 40 40 20)) (attr density 1g/cm3))
            (assembly (axis (x 0)) (instance c carriage (at) (slide x x))
              (instance m carriage (at (move 0 100 0)) (turn z (rad->deg (/ x r))) (effort-limits {limits})))
            (assembly root (instance a (axis (* 300 (/ t 1s)))))"#
        ))
    };
    let line = format!("(dc-torque-min 1470.997N*mm 330rpm 1 1 {rate}) (dc-torque-max 1470.997N*mm 330rpm 1 1 {rate})");
    for (limits, reads) in [(line, true), (format!("(* 1N*mm (neg {notch})) (* 1N*mm {notch})"), true), ("-400N*mm 400N*mm".to_string(), false)] {
        let m = model(&limits);
        assert_eq!(m.limits_read_state(), [reads], "{limits}");
        for (v0, v1) in [(0.0, 50.0), (-120.0, 80.0), (-700.0, -650.0), (590.0, 599.0), (599.0, 603.0), (600.5, 601.5), (603.0, 700.0), (1000.0, 1100.0)] {
            let state = |v: I| [[I::new(10.0, 12.0), v, I::point(0.0)]];
            let over = m.limits_over(0.5, &state(I::new(v0, v1))).unwrap()[0];
            let gap = m.limits_gap_over(0.5, &state(I::new(v0, v1))).unwrap()[0];
            for k in 0..=400 {
                let v = v0 + (v1 - v0) * k as f64 / 400.0;
                for x in [10.0, 11.0, 12.0] {
                    let (lo, hi) = m.limits_at(0.5, &[[x, v, 0.0]]).unwrap().0[0];
                    assert!(over.0.lo <= lo && lo <= over.0.hi && over.1.lo <= hi && hi <= over.1.hi, "{limits} over [{v0}, {v1}] at {v}: ({lo}, {hi}) outside {over:?}");
                    assert!(gap.lo <= hi - lo && hi - lo <= gap.hi, "{limits} gap over [{v0}, {v1}] at {v}: {} outside {gap:?}", hi - lo);
                }
            }
            if !reads {
                assert_eq!(over, (I::point(-400.0), I::point(400.0)), "a constant is its point");
                assert_eq!(gap, I::point(800.0), "a constant gap is its point");
            }
        }
        if limits.contains("select") {
            for (v0, v1) in [(599.0, 603.0), (590.0, 700.0), (-603.0, -599.0)] {
                let over = m.limits_over(0.5, &[[I::point(10.0), I::new(v0, v1), I::point(0.0)]]).unwrap()[0];
                assert!(over.0.hi > over.1.lo, "over [{v0}, {v1}] the band's limits cross: {over:?}");
            }
            let below = m.limits_over(0.5, &[[I::point(10.0), I::new(0.0, 599.0), I::point(0.0)]]).unwrap()[0];
            assert!(below.0.hi <= -399.0 && below.1.lo >= 399.0, "below the band all of it: {below:?}");
        }
    }
}

#[test]
fn the_validation_reference_names_only_tests_that_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let doc = std::fs::read_to_string(root.join("docs/DYNAMICS-VALIDATION.md")).unwrap();
    let named: Vec<&str> = doc.split('`').skip(1).step_by(2).filter(|w| w.contains('_') && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')).collect();
    assert!(!named.is_empty(), "the reference names no tests: was it moved?");
    let mut fns = std::collections::HashSet::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let (path, name) = (e.path(), e.file_name());
            if path.is_dir() && name != "target" && !name.to_string_lossy().starts_with('.') {
                dirs.push(path);
            } else if path.extension().is_some_and(|x| x == "rs") {
                let src = std::fs::read_to_string(&path).unwrap();
                fns.extend(src.split("fn ").skip(1).filter_map(|s| s.split('(').next()).map(|s| s.trim().to_string()));
            }
        }
    }
    let missing: Vec<&&str> = named.iter().filter(|n| !fns.contains(**n)).collect();
    assert!(missing.is_empty(), "docs/DYNAMICS-VALIDATION.md names tests that are not here: {missing:?}");
}

/// A hoist: a massless drum of 10 mm winding a cord of efficiency 1/3 up, its 1 kg load `rising` at 10 mm/s (or at rest).
fn lossy_hoist(command: &str, loads: &str) -> Model {
    let mut m = states(&format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.1s)
        (body drum (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
        (body cart (shape (box 20 20 6)) (attr density 7.85g/cm3))
        (assembly (hoist (a 0))
          (instance drum drum (at (move 100 0 0)) (turn z a) (effort-limits -1e15N*mm 1e15N*mm))
          (instance up cart (at (move 110 -100 0)) (slide y (* 10 (/ (* a pi) 180))))
          (relate drum up (cord 10 (/ 1 3))))
        (assembly root (instance h (hoist (simulate 0 57.29577951308232))))
        (command root/h/drum {command}) {loads}"#
    ));
    m.set_mass("root/h/up", 1000.0, O, diag(1.0, 1.0, 1.0));
    m.set_mass("root/h/drum", 0.0, O, diag(0.0, 0.0, 0.0));
    m
}

/// The cord holds T0 + m a, T0 the load's 9.81 N, and winding it up at efficiency 1/3 takes the drum three times that
/// through its 10 mm. Commanded T0's own 98.1 N mm, the forces balance where the load falls back at 2 g / 3 (the cord at
/// T0 / 3). From a guess of none, the step by the inertia alone lands at -2 g, where the cord would push: that
/// evaluation's refusal was the simulation's, though forces are found at the guess and all the way to -g. The step is cut
/// back to where they are, and the search finds the balance from there.
#[test]
fn a_step_by_the_inertia_alone_that_lands_where_a_cord_pushes_is_cut_back() {
    let (g, lifting) = (9810.0, [57.29577951308232]);
    let m = lossy_hoist("98.1", "");
    let pushes = simulate::accelerations(&m, 0.0, &[0.0], &lifting, &[(-2.0 * g / 10.0f64).to_degrees()]).unwrap_err();
    assert!(pushes.contains("to push, by 9.81"), "at -2 g the cord would push by the load's weight: {pushes}");
    let found = simulate::accelerations(&m, 0.0, &[0.0], &lifting, &[0.0]).unwrap_or_else(|why| panic!("{why}"));
    let want = (-2.0 * g / 3.0 / 10.0f64).to_degrees();
    near(found[0], want, 1e-9 * want.abs(), "the drum's acceleration, the load falling back at 2 g / 3");
    // Beside two loads of 1e12 N mm that cancel, a guess of none is balanced within their rounding (the 196 N mm it is
    // off by is 1e-10 of them): it is kept or bettered, and no step from it is refused for where it lands.
    let beside = lossy_hoist("98.1", "(load one root/h/drum (torque 0 0 1e12N*mm)) (load other root/h/drum (torque 0 0 -1e12N*mm))");
    let kept = simulate::accelerations(&beside, 0.0, &[0.0], &lifting, &[0.0]).unwrap_or_else(|why| panic!("{why}"));
    let slack = (-g / 10.0f64).to_degrees();
    assert!(kept[0] <= 0.0 && kept[0] >= slack * (1.0 + 1e-9), "between the guess and where the cord goes slack ({slack}): {}", kept[0]);
}
