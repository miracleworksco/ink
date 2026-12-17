use super::{LOAD, PD, PI, R, ROTOR, WR, band_against_reruns, held, lift_src, moved_run, run, states};
use crate::answers::near;
use crate::simulate::{self, Trajectory};

/// The masses' band through a turn and a stop, against reruns with each measured moment moved a hundredth of its
/// bounds: the band is what they move it (each moment's change read through the coupling's loss).
#[test]
fn the_masses_band_follows_a_motion_through_its_turn_and_its_stop() {
    let src = lift_src(0.9, "0", PD, 1.0).replace(" (attr spin-inertia 4000g*mm2)", "");
    let build = |by: Option<(usize, f64)>| moved_run(&src, 1.0, &[(0.0, 0.0)], by);
    let traj = build(None);
    let spans = held(&traj, 0);
    let &[(stops, _)] = &spans[..] else { panic!("{spans:?}") };
    let turns = traj.moments(0, (0.0, stops))[0];
    assert!(0.1 < turns && turns < stops - 0.1, "it turns back at {turns} and stops at {stops}");
    let moved: Vec<[Trajectory; 2]> = (0..states(&src).mass_source_count()).map(|j| [build(Some((j, 0.01))), build(Some((j, -0.01)))]).collect();
    let at: Vec<f64> = (1..=200).map(|k| 0.005 * f64::from(k)).filter(|t| (t - turns).abs() > 1e-3 && (t - stops).abs() > 1e-3).collect();
    for d in 0..2 {
        let band: Vec<f64> = at.iter().map(|&t| traj.mass_band(0, t)[d]).collect();
        let most = band.iter().fold(0.0f64, |a, b| a.max(*b));
        for (&t, &b) in at.iter().zip(&band) {
            let rerun: f64 = moved.iter().map(|[p, m]| 50.0 * (p.at(0, t).unwrap()[d] - m.at(0, t).unwrap()[d]).abs()).sum();
            assert!(b.is_finite(), "at {t}");
            if b >= 0.25 * most {
                assert!((b / rerun - 1.0).abs() < 0.02, "derivative {d} at {t}: reruns move it {rerun}, its band {b}");
            }
            if t > stops {
                assert_eq!((d == 0 || b == 0.0, rerun == 0.0 || d == 0), (true, true), "held at {t}: a place's band, no speed's");
                assert_eq!(b, traj.mass_band(0, 1.0)[d], "the band where it is held, at {t}");
            }
        }
    }
    let rest = traj.mass_band(0, 0.9);
    assert!(rest[0] > 0.01 && rest[1..] == [0.0; 4], "{rest:?}");
}

/// Two lifts side by side turn back in the same step and stop within nanoseconds: each one's band is its own, as alone.
#[test]
fn two_coordinates_stopping_at_once_keep_their_masses_bands() {
    let src = lift_src(0.9, "0", PD, 1.0).replace(" (attr spin-inertia 4000g*mm2)", "");
    let alone = run(states(&src), 1.0, &[(0.0, 0.0)]);
    let pair = src
        .replace("(def a (simulate 0))", "(def a (simulate 0)) (def b (simulate 0))")
        .replace("(assembly root (instance l (lift a)))", "(assembly root (instance l (lift a)) (instance m (lift b) (at (move 500 0 0))))")
        + &PD.replace("root/l/rotor", "root/m/rotor").replace(" a)", " b)").replace("(diff a t)", "(diff b t)");
    let both = run(states(&pair), 1.0, &[(0.0, 0.0), (0.0, 0.0)]);
    // Alike to the steps' tolerance, not the bit: they turn within the finest steps of each other.
    let (one, two) = (held(&both, 0), held(&both, 1));
    assert!(one.len() == 1 && two.len() == 1 && (one[0].0 - two[0].0).abs() < 5e-9, "{one:?} {two:?}");
    for t in [0.1, 0.2, 0.3, 0.4, 1.0] {
        for i in 0..2 {
            let (one, two) = (alone.mass_band(0, t), both.mass_band(i, t));
            assert!(two[0].is_finite() && (two[0] / one[0] - 1.0).abs() < 1e-3, "coordinate {i} at {t}: {two:?} against {one:?} alone");
        }
    }
}

/// A held lift's rotor and load are one group of the masses' band: held, neither moves it. Let go by a ramp, the
/// load's mass changes the torque that lifts it at once and the rotor's inertia nothing until it accelerates: each
/// is forced as its own from the moment it lets go.
#[test]
fn the_masses_band_gives_each_moment_its_own_forcing_from_where_a_held_lift_lets_go() {
    let src = lift_src(0.4, "0", "(command root/l/rotor (* 10 (/ t 1s)))", 1.0)
        .replace(" (attr spin-inertia 4000g*mm2)", "")
        .replace("(body block (shape (box 50 50 50)) (attr mass 1kg))", "(body block (shape (cylinder-z 30 45)) (attr density 7.85g/cm3))");
    let build = |by: Option<(usize, f64)>| moved_run(&src, 1.0, &[(0.0, 0.0)], by);
    let lets = held(&build(None), 0)[0].1;
    assert!(0.35 < lets && lets < 0.45, "let go at {lets}");
    let at: Vec<f64> = (1..=100).map(|k| 0.01 * f64::from(k)).filter(|t| *t > lets + 0.02).collect();
    let shares = band_against_reruns(&build, states(&src).mass_source_count(), 0, &at, 3);
    assert!(shares[..10].iter().sum::<f64>() > 0.2 && shares[10..].iter().sum::<f64>() > 0.2, "the rotor's inertia and the load's mass each move it: {shares:?}");
    // Each body's own part of the band, against its own reruns: the load's is carried apart from the rotor's.
    let traj = build(None);
    for t in [0.5, 0.7, 1.0] {
        let rerun = |j: usize| 50.0 * (build(Some((j, 0.01))).at(0, t).unwrap()[0] - build(Some((j, -0.01))).at(0, t).unwrap()[0]).abs();
        let (rotor, load): (f64, f64) = ((0..10).map(rerun).sum(), (10..20).map(rerun).sum());
        let parts = traj.mass_parts(0, t);
        let all: f64 = parts.iter().sum();
        assert!(parts.iter().any(|p| (p / load - 1.0).abs() < 0.02 && ((all - p) / rotor - 1.0).abs() < 0.02), "at {t}: the load moves it {load}, the rotor {rotor}: {parts:?}");
    }
}

/// Lowering on a screw of E = 0.4 whose rotor is about 0.6 m r^2 (measured: a cylinder), under a constant
/// torque: the inertia its loss leaves is the rotor's less 0.5 m r^2, a sixth of the rotor's, and that is what a
/// change of the rotor's inertia moves the motion through, not the 1.6 m r^2 of the two together.
#[test]
fn the_masses_band_of_a_screw_driven_back_is_by_the_inertia_its_loss_leaves() {
    let src = lift_src(0.4, "0 -720", &format!("(command root/l/rotor {})", -0.55 * WR), 0.01).replace(
        "(body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) (attr spin-inertia 4000g*mm2))",
        &format!("(body rotor (shape (cylinder-z 3 10)) (attr density {}g/cm3))", 1e3 * 0.6 * LOAD / (0.5 * PI * 81.0 * 10.0)),
    );
    let build = |by: Option<(usize, f64)>| moved_run(&src, 0.01, &[(0.0, -720.0)], by);
    let traj = build(None);
    assert!(held(&traj, 0).is_empty(), "it is driven down throughout");
    // (I - 0.5 m r^2) a'' = -0.55 W r + 0.5 W r: what its measured rotor leaves, within a tenth of 0.1 m r^2.
    let left = -0.05 * 1e6 * WR / traj.at(0, 0.005).unwrap()[2].to_radians();
    assert!((left / (0.1 * LOAD) - 1.0).abs() < 0.1, "the inertia left, {left} g mm^2, against {}", 0.1 * LOAD);
    let at: Vec<f64> = (1..=10).map(|k| 0.001 * f64::from(k)).collect();
    let shares = band_against_reruns(&build, states(&src).mass_source_count(), 0, &at, 3);
    assert!(shares[..10].iter().sum::<f64>() > 0.99 && shares[10..].iter().all(|s| *s == 0.0), "the rotor's inertia alone moves it: {shares:?}");
}

/// Two alike screws on one carriage (a and c; the carriage, b, no loss turns with) slow to rest at one moment.
/// Each one's stop changes how hard the carriage is pushed and so how fast the other slows: a load a little heavier
/// stops its screw first, a little lighter last, and the carriage's speed after is one slope in that mass one way
/// and another the other. The band is the larger, whichever screw is written first.
#[test]
fn speeds_turning_back_at_one_moment_take_the_masses_band_of_either_order() {
    let src = |first: &str, second: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.01s)
            (body car (shape (box 100 100 20)) (attr mass 200g))
            (body rotor (shape (cylinder-z 10 30)) (attr mass 50g) (attr spin-inertia 20g*mm2))
            (body block (shape (cylinder-z 30 45)) (attr density 7.85g/cm3))
            (def {first} (simulate 0 18000))
            (def {second} (simulate 0 18000))
            (def b (simulate 0))
            (assembly (rig (a 0) (c 0) (b 0))
              (instance car car (at) (slide z b) (effort-limits -1000N 1000N))
              (instance r1 rotor (frame-of car) (turn z a) (effort-limits -100N*mm 100N*mm))
              (instance p1 block (frame-of car) (slide z (/ a 360)))
              (relate r1 p1 (lead-screw 1 0.8))
              (instance r2 rotor (frame-of car) (turn z c) (effort-limits -100N*mm 100N*mm))
              (instance p2 block (frame-of car) (slide z (/ c 360)))
              (relate r2 p2 (lead-screw 1 0.8)))
            (assembly root (instance r (rig a c b)))
            (command root/r/car 22.54)"#
        )
    };
    let start = [(0.0, 18000.0), (0.0, 18000.0), (0.0, 0.0)];
    let build = |src: &str, by: Option<(usize, f64)>| moved_run(src, 0.01, &start, by);
    let written = src("a", "c");
    let traj = build(&written, None);
    // Each screw slows, turns back (no drive holds it) and runs down, both at one moment; the carriage moves on.
    let turns: Vec<f64> = (0..2).map(|i| traj.moments(i, (0.0, 0.01))[0]).collect();
    assert!((turns[0] - turns[1]).abs() < 1e-10 && 0.003 < turns[0] && turns[0] < 0.005, "{turns:?}");
    assert!(held(&traj, 0).is_empty() && traj.at(0, 0.01).unwrap()[1] < -1000.0 && traj.at(1, 0.01).unwrap()[1] < -1000.0, "they run down");
    // Reruns with each moment a thousandth of its bounds either way: one way a load's screw turns first, the other
    // last. The band is no less than either way moves it.
    let n = states(&written).mass_source_count();
    let moved: Vec<[Trajectory; 2]> = (0..n).map(|j| [build(&written, Some((j, 0.001))), build(&written, Some((j, -0.001)))]).collect();
    let parted = moved.iter().filter(|[p, _]| (p.moments(0, (0.0, 0.01))[0] - p.moments(1, (0.0, 0.01))[0]).abs() > 1e-8).count();
    assert!(parted >= 2, "a load moved parts the two turns in time: {parted} reruns' turns apart");
    for t in [0.006, 0.008, 0.01] {
        for i in 0..3 {
            let (base, band) = (traj.at(i, t).unwrap()[1], traj.mass_band(i, t)[1]);
            let ways: [f64; 2] = [0, 1].map(|way| moved.iter().map(|m| 1000.0 * (m[way].at(i, t).unwrap()[1] - base).abs()).sum());
            assert!(band.is_finite() && band > 0.0, "coordinate {i} at {t}");
            for way in ways {
                assert!((band / way - 1.0).abs() < 0.01, "coordinate {i}'s speed at {t}: reruns move it {ways:?}, its band {band}");
            }
        }
    }
    // Written the other way round, the same band: the second screw's is the first's, the carriage's its own.
    let swapped = build(&src("c", "a"), None);
    for t in [0.002, 0.006, 0.01] {
        for (i, j) in [(0, 1), (1, 0), (2, 2)] {
            let (one, other) = (traj.mass_band(i, t), swapped.mass_band(j, t));
            assert!((0..3).all(|d| (one[d] / other[d] - 1.0).abs() < 1e-6), "coordinate {i} at {t}: {one:?} against {other:?} written the other way");
        }
    }
}

/// One coordinate turns two screws of E = 0.8: the first lifts a stage, the second, on the stage, lowers a payload by
/// as much, so the payload stays where it is, whatever it weighs.
const OPPOSED: &str = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.2s)
        (body rotor (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia 4000g*mm2))
        (body stage (shape (box 100 100 20)) (attr mass 1kg))
        (body payload (shape (cylinder-z 30 45)) (attr density 7.85g/cm3))
        (def a (simulate 0))
        (assembly (rig (a 0))
          (instance r1 rotor (at (move 0 0 -100)) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance stage stage (at) (slide z (/ a 360)))
          (relate r1 stage (lead-screw 1 0.8))
          (instance r2 rotor (frame-of stage) (turn z a) (effort-limits -100N*mm 100N*mm))
          (instance p payload (frame-of stage) (slide z (/ a -360)))
          (relate r2 p (lead-screw -1 0.8)))
        (assembly root (instance r (rig a)))
        (command root/r/r1 3)"#;

/// One coordinate turns two screws of E = 0.8: the first lifts a stage, the second, on the stage,
/// lowers a payload by as much, so the payload stays where it is and asks nothing of the coordinate, whatever it
/// weighs. Its weight still loads both: lifted through the first at 1 / E of it and let down by the second at EB of
/// it, half its W r of torque is lost to it, and under a torque little past what lifts them a heavier payload rises
/// slower by that.
#[test]
fn the_masses_band_takes_a_payload_two_opposed_screws_keep_still_by_what_its_weight_loses_in_them() {
    let build = |by: Option<(usize, f64)>| moved_run(OPPOSED, 0.2, &[(0.0, 0.0)], by);
    // The payload's ten moments are the last: none changes what the coordinate needs, moving as it is, and some
    // what the payload asks of the nut under it.
    let m = states(OPPOSED);
    let n = m.mass_source_count();
    let sources = m.mass_sources(0.1, &[[10.0, 50.0, 30.0]], &[]).unwrap();
    assert!(n == 40 && sources[30..].iter().all(|s| s.needs == [0.0]) && sources[30..].iter().any(|s| s.loads), "the payload asks nothing of the coordinate");
    // The stage and its rotor (1.1 kg) are lifted through 1 / E. The stationary payload costs half its W r
    // in losses and contributes no inertia. The drive left over accelerates the 1.1 kg and turns both rotors.
    let traj = build(None);
    let (payload_g, _) = m.measured_mass("root/r/p");
    let left = 3.0 - (1.1 / 0.8 + 0.5 * payload_g / 1000.0) * WR;
    let turned = 2.0 * ROTOR + 1.1 / 0.8 * LOAD;
    assert!(held(&traj, 0).is_empty() && 0.05 < left && left < 0.1, "it rises from the start, on {left} N mm");
    near(traj.at(0, 0.1).unwrap()[2].to_radians(), 1e6 * left / turned, 1e-8 * 1e6 * left / turned, "its acceleration");
    let at: Vec<f64> = (1..=20).map(|k| 0.01 * f64::from(k)).collect();
    let shares = band_against_reruns(&build, n, 0, &at, 3);
    assert!(shares[30] > 0.5, "the payload's weight moves it: {shares:?}");
}

fn one_step_run(src: &str, by: Option<(usize, f64)>) -> Trajectory {
    let mut m = states(src);
    if let Some((j, by)) = by {
        m.move_source(j, by);
    }
    let sim = simulate::Simulation::start(m, (0.0, 1.0), &[(0.0, 0.0)]).unwrap();
    sim.progress.lock().unwrap().h = 1.0;
    sim.reach(1.0, |_| ());
    let traj = sim.progress.into_inner().unwrap().traj;
    assert!(traj.stopped.is_none(), "{:?}", traj.stopped);
    traj
}

fn assert_bands_match_alone(with: &Trajectory, alone: &Trajectory) {
    assert!(with.lost.is_none(), "{:?}", with.lost);
    for k in 0..=20 {
        let t = 0.05 * f64::from(k);
        let (one, other) = (with.mass_band(0, t), alone.mass_band(0, t));
        assert!((0..5).all(|d| one[d].is_finite() && (one[d] - other[d]).abs() <= 1e-9 * other[d]), "at {t}: {one:?} against {other:?} with no payload beside");
    }
    assert!(with.mass_band(0, 0.2)[0] > 1e-3, "and the lift's own masses move it: {:?}", with.mass_band(0, 0.2));
}

fn unloading_cylinder_lift() -> (String, crate::Model, usize, f64, f64) {
    let src = lift_src(0.4, "0 -720", "", 0.05).replace("(body block (shape (box 50 50 50)) (attr mass 1kg))", "(body block (shape (cylinder-z 30 45)) (attr density 7.85g/cm3))");
    let free = states(&src);
    let need = free.state_near(0.0, &[[0.0; 3]]).f_ideal[0];
    let (mass, more) = free.mass_sources(0.0, &[[0.0; 3]], &[]).unwrap().iter().map(|s| s.needs[0]).enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    (src, free, mass, 360.0 * need, 360.0 * more)
}

/// Lowering on a screw of E = 0.4 a load an outside force lifts by a little more than it weighs: the
/// nut pushes it down, by 0.3 of what the far side of its mass's bounds adds to its weight, and the motor's torque
/// is that through 1 / E. At the far side of those bounds the load weighs more than the force lifts, the nut holds
/// it back, and its torque is through EB: the change over the whole of the bounds is 0.16 of the slope here, which
/// a change of a hundredth of them either way reads.
#[test]
fn the_masses_band_of_a_screw_near_unloading_is_by_the_way_power_passes_it_there() {
    let (src, free, mass, weight, heavier) = unloading_cylinder_lift();
    // The measured interval contains the weight of the solid cylinder and moving the mass source adds the measured weight uncertainty.
    let exact_weight = PI * 30.0f64.powi(2) * 45.0 * 7.85e-6 * 9.81;
    let (_, dm) = free.measured_mass("root/l/c");
    assert!(mass == 10 && heavier > 0.0 && heavier / weight < 3e-3, "{mass}: {weight} N and {heavier} N more");
    near(weight, exact_weight, heavier, "the cylinder's weight");
    near(heavier, dm * 9.81e-3, 1e-12, "the weight added at the mass bound");
    let lifted = format!("{src} (load lift root/l/c (force 0 0 {}N))", weight + 0.3 * heavier);
    let build = |by: Option<(usize, f64)>| moved_run(&lifted, 0.05, &[(0.0, -720.0)], by);
    // Here the nut pushes down 0.3 of it through 1 / E; at the far side the load bears 0.7 of it on a nut that
    // self-locks. Either slows the screw.
    let load = 1e5 * weight / 981.0 * R * R;
    let slows = |by: Option<(usize, f64)>| build(by).at(0, 0.025).unwrap()[2].to_radians();
    near(slows(None), 1e6 * 0.3 * heavier * R / (0.4 * ROTOR + load), 1e-4, "its slowing, the nut pushing its load down");
    near(
        slows(Some((mass, 1.0))),
        1e6 * 0.5 * 0.7 * heavier * R / (ROTOR - 0.5 * (load + 1e5 * heavier / 981.0 * R * R)),
        1e-4,
        "its slowing at the far side, the nut holding it back",
    );
    let at: Vec<f64> = (1..=10).map(|k| 0.005 * f64::from(k)).collect();
    let shares = band_against_reruns(&build, free.mass_source_count(), 0, &at, 3);
    assert!(shares[mass] > 0.99, "its mass moves it: {shares:?}");
}

/// A free rotor under 0.6 t (1 - t) N mm of torque over one second: the steps take its quartic whole,
/// here in one step, at whose ends no torque turns it and its inertia forces nothing. What its inertia moves the
/// motion by is all forced between them.
#[test]
fn the_masses_band_follows_a_pulse_of_torque_one_step_takes_whole() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3))
        (def a (simulate 0))
        (assembly (spin (a 0)) (instance rotor rotor (at) (turn z a) (effort-limits -100N*mm 100N*mm)))
        (assembly root (instance s (spin a)))
        (command root/s/rotor (* 0.6 (* (/ t 1s) (- 1 (/ t 1s)))))"#;
    let build = |by: Option<(usize, f64)>| {
        let traj = one_step_run(src, by);
        assert!(traj.t == [0.0, 1.0], "one step: {:?}", traj.t);
        traj
    };
    let traj = build(None);
    // Its inertia, from the speed the pulse leaves it: 0.1 N mm s over it.
    let inertia = 1e5 / traj.at(0, 1.0).unwrap()[1].to_radians();
    assert!((inertia / 3700.0 - 1.0).abs() < 0.01, "{inertia} g mm^2");
    for k in 0..=10 {
        let t = 0.1 * f64::from(k);
        let [x, v, a, ..] = traj.at(0, t).unwrap();
        let by = |c: f64| (1e6 * 0.6 * c / inertia).to_degrees();
        near(a, by(t * (1.0 - t)), 1e-9 * by(1.0), &format!("its acceleration at {t}"));
        near(v, by(t * t / 2.0 - t.powi(3) / 3.0), 1e-9 * by(1.0), &format!("its speed at {t}"));
        near(x, by(t.powi(3) / 6.0 - t.powi(4) / 12.0), 1e-9 * by(1.0), &format!("its angle at {t}"));
    }
    let at: Vec<f64> = (1..=10).map(|k| 0.1 * f64::from(k)).collect();
    band_against_reruns(&build, states(src).mass_source_count(), 0, &at, 3);
    let end = traj.mass_band(0, 1.0);
    assert!(end[0] > 1e-3 && end[1] > 1e-3 && end[2] < 1e-9, "its place and speed are moved, its acceleration at the end not: {end:?}");
}

/// The payload the two opposed screws keep still, written where it stays (a joint of its own that
/// does not read the coordinate) and its mass not measured (a density published with no bounds): it asks nothing of
/// the coordinate whatever it weighs, and its weight still loads both screws, which lose half its W r of torque to
/// it. What its mass moves the motion by is not known, and the band says so.
#[test]
fn a_payload_two_opposed_screws_keep_still_and_no_one_measured_leaves_the_masses_band_unknown() {
    let mut m = states(&OPPOSED.replace("(instance p payload (frame-of stage) (slide z (/ a -360)))", "(instance p payload (at (move 0 0 50)) (slide z 0))"));
    m.unmeasure("root/r/p");
    let sources = m.mass_sources(0.1, &[[10.0, 50.0, 30.0]], &[]).unwrap();
    let payload = sources.last().expect("the payload's mass");
    assert!(sources.len() == 31 && payload.needs == [0.0] && payload.loads, "it asks nothing of the coordinate, and loads what carries it");
    let traj = run(m, 0.2, &[(0.0, 0.0)]);
    assert!(held(&traj, 0).is_empty(), "it rises from the start");
    for t in [0.0, 0.1, 0.2] {
        assert_eq!(traj.mass_band(0, t), [f64::INFINITY; 5], "at {t}");
    }
    assert!(traj.lost.as_ref().is_some_and(|l| l.0 == 0.0 && l.1.contains("not measured")), "{:?}", traj.lost);
}

/// Lowering on a screw of E = 0.4 under the torque that turns its rotor (measured, about m r^2) at free
/// fall: its nut carries nothing. A rotor a little heavier turns slower, the load bears on the nut and drives it
/// back, and the motion changes by the 0.5 m r^2 that leaves; a little lighter, the nut pushes the load down, and
/// it changes by the 3.5 m r^2 of that side: seven times less. No one slope says both, so there is no band to give.
#[test]
fn the_masses_band_is_given_up_where_a_nut_carries_nothing_and_the_masses_move_the_motion_two_ways() {
    let fall = (9810.0 / R).to_degrees();
    let src = |torque: f64| {
        lift_src(0.4, "0 720", &format!("(command root/l/rotor {torque})"), 0.01)
            .replace(
                "(body rotor (shape (cylinder-z 10 30)) (attr density 7.85g/cm3) (attr spin-inertia 4000g*mm2))",
                &format!("(body rotor (shape (cylinder-z 3 10)) (attr density {}g/cm3))", 1e3 * LOAD / (0.5 * PI * 81.0 * 10.0)),
            )
            .replace("(slide z (/ a 360))", "(slide z (/ a -360))")
            .replace("(lead-screw 1 0.4)", "(lead-screw -1 0.4)")
    };
    // Its rotor's inertia, from how 3 W r turns it, the nut pushing the load down through 1 / E.
    let hard = simulate::accelerations(&states(&src(3.0 * WR)), 0.0, &[0.0], &[720.0], &[2.0 * fall]).unwrap()[0].to_radians();
    let rotor = 1e6 * (3.0 + 2.5) * WR / hard - 2.5 * LOAD;
    assert!((rotor / LOAD - 1.0).abs() < 0.1, "its rotor, {rotor} g mm^2, about m r^2 = {LOAD}");
    let torque = 1e-6 * rotor * 9810.0 / R;
    near(simulate::accelerations(&states(&src(torque)), 0.0, &[0.0], &[720.0], &[fall]).unwrap()[0], fall, 1e-9 * fall, "it turns at free fall");
    let at_torque = src(torque);
    let build = |by: Option<(usize, f64)>| moved_run(&at_torque, 0.01, &[(0.0, 720.0)], by);
    let traj = build(None);
    let speed = |traj: &Trajectory| traj.at(0, 0.01).unwrap()[1];
    near(speed(&traj), 720.0 + 0.01 * fall, 1e-6 * fall, "its speed, at free fall throughout");
    // The moment of its rotor that moves the motion most, a hundredth of its bounds either way: the two ways differ
    // sevenfold.
    let moved: Vec<[f64; 2]> = (0..10).map(|j| [0.01, -0.01].map(|by| (speed(&build(Some((j, by)))) - speed(&traj)).abs())).collect();
    let [one, other] = *moved.iter().max_by(|a, b| a[0].max(a[1]).total_cmp(&b[0].max(b[1]))).unwrap();
    assert!(one.min(other) > 1e-6 && (one.max(other) / one.min(other) / 7.0 - 1.0).abs() < 0.02, "a heavier rotor and a lighter move its speed {one} and {other} deg/s");
    for t in [0.0, 0.005, 0.01] {
        assert_eq!(traj.mass_band(0, t), [f64::INFINITY; 5], "at {t}");
    }
    assert!(traj.lost.as_ref().is_some_and(|l| l.0 == 0.0 && l.1.contains("changes sign")), "{:?}", traj.lost);
}

/// A slider (measured) on a base whose motion is written, `base` its place, pushed along it by `force`.
fn ridden(base: &str, force: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body base (shape (box 100 100 20)) (attr mass 1kg))
        (body slider (shape (cylinder-z 30 45)) (attr density 7.85g/cm3))
        (def q (simulate 0))
        (assembly (rig (q 0) (b 0))
          (instance base base (at) (slide x b))
          (instance s slider (frame-of base) (slide x q)))
        (assembly root (instance r (rig q {base})))
        (load push root/r/s (force {force} 0 0))"#
    )
}

/// A slider (measured) rides a base whose written motion accelerates it by 1e5 p(t) mm/s^2,
/// p = t (1 - t) (t - 1/2)^2, under a force of its own mass times that: it stays where it is on the base, its
/// acceleration zero throughout, and the steps' error control sees nothing to resolve. A mass a share e heavier is
/// left behind by e 1e5 p(t), which is zero at the ends and the middle of the one-second span: by its end its speed
/// is off by e 1e5 / 120 and its place by e 1e5 / 240, all of it forced between those three moments.
#[test]
fn the_masses_band_follows_a_pulse_that_is_zero_at_a_steps_ends_and_its_middle() {
    let tau = "(/ t 1s)";
    let (grams, dm) = states(&ridden("0", "1N")).measured_mass("root/r/s");
    let mass = grams / 1000.0;
    assert!((mass / 0.9988 - 1.0).abs() < 1e-3, "{mass} kg");
    // The base's place, whose second derivative is 1e5 p: 1e5 (t^3 / 24 - 5 t^4 / 48 + t^5 / 10 - t^6 / 30).
    let base = format!("(* 1e5 {tau} {tau} {tau} (+ {} (* {tau} (+ {} (* {tau} (+ 0.1 (* {} {tau})))))))", 1.0 / 24.0, -5.0 / 48.0, -1.0 / 30.0);
    let force = format!("(* {}N {tau} (- 1 {tau}) (- {tau} 0.5) (- {tau} 0.5))", 1e2 * mass);
    let src = ridden(&base, &force);
    let build = |by: Option<(usize, f64)>| one_step_run(&src, by);
    let traj = build(None);
    for k in 0..=10 {
        let [x, v, a, ..] = traj.at(0, 0.1 * f64::from(k)).unwrap();
        assert!(x.abs() < 1e-7 && v.abs() < 1e-7 && a.abs() < 1e-7, "it stays on the base at {k}: {x} {v} {a}");
    }
    let at: Vec<f64> = (1..=10).map(|k| 0.1 * f64::from(k)).collect();
    band_against_reruns(&build, states(&src).mass_source_count(), 0, &at, 3);
    // The first-order forcing is (dm / m) times the base acceleration. Its two integrals give the end state.
    let end = traj.mass_band(0, 1.0);
    let displacement = dm / grams * 1e5 / 240.0;
    assert!(displacement > 0.0);
    near(end[0], displacement, 1e-6 * displacement, "the displacement band at the end of the pulse");
    assert!((end[1] / end[0] - 2.0).abs() < 1e-3 && end[2] < 1e-6 * end[1], "its place and speed by e 1e5 / 240 and / 120: {end:?}");
}

/// A payload no one measured stands beside a lift on a lossy screw, on a screw of its own that loses
/// nothing and whose place is written (it does not move): it asks nothing of the lift's coordinate whatever it
/// weighs, and its weight, which it does ask of what carries it, reaches no coupling of the lift's. The lift's band
/// is its own, as with no payload there.
#[test]
fn a_payload_no_one_measured_standing_beside_a_lift_leaves_the_lifts_band_its_own() {
    let lift = lift_src(0.9, "0", PD, 1.0).replace(" (attr spin-inertia 4000g*mm2)", "");
    let beside = lift
        .replace("(def a (simulate 0))", "(body payload (shape (cylinder-z 30 45)) (attr density 7.85g/cm3)) (def a (simulate 0))")
        .replace("(assembly root (instance l (lift a)))", "(assembly (stand (b 0)) (instance d rotor (at (move 500 0 -40)) (turn z b) (effort-limits -100N*mm 100N*mm)) (instance p payload (at (move 500 0 50)) (slide z (/ b 360))) (relate d p (lead-screw 1 1))) (assembly root (instance l (lift a)) (instance s (stand 0)))");
    let mut m = states(&beside);
    m.unmeasure("root/s/p");
    let sources = m.mass_sources(0.1, &[[10.0, 50.0, 30.0]], &[]).unwrap();
    assert!(sources.iter().filter(|s| !s.known).count() == 1, "the payload's mass alone is not measured");
    let payload = sources.iter().find(|s| !s.known).expect("the payload's mass");
    assert!(payload.needs == [0.0, f64::INFINITY] && payload.loads, "it asks nothing of the lift's coordinate, and its weight something of what carries it: {:?}", payload.needs);
    let (with, alone) = (run(m, 1.0, &[(0.0, 0.0)]), run(states(&lift), 1.0, &[(0.0, 0.0)]));
    assert_bands_match_alone(&with, &alone);
}

/// A nut's load L = -1e-9 - a + 0.01 mu (1 - a), mu the share of the way a mass is to the far side of
/// its bounds, at the balance a = 0: 1e-9 short of its change of sign, which no acceleration tried is within 1e-6 of
/// its own change of (the point is not on the change, and has one slope). Every share toward the far side, down to
/// the least tried, crosses it, where the mass changes what is left of the drive six times as fast; any share away
/// from it stays, and reads the slope the balance has.
#[test]
fn a_mass_whose_every_move_one_way_crosses_a_loads_change_of_sign_is_read_the_other_way() {
    use simulate::masses::change;
    let load = |a: f64, mu: f64| -1e-9 - a + 0.01 * mu * (1.0 - a);
    // The point is off the change: the slope there is read on its own ways, no side beside it.
    let mut read = |acc: &[f64]| -> Result<(Vec<f64>, Vec<f64>), simulate::Fail> { Ok((vec![-acc[0]], vec![load(acc[0], 0.0)])) };
    let slope = simulate::forces::Slope::at(&mut read, &[0.0], &[0.0], &[0.0], &[load(0.0, 0.0)], &[]).unwrap_or_else(|_| panic!("no slope"));
    assert!(!slope.edge && slope.whole && slope.jac == [[-1.0]], "the balance is not on the load's change of sign");
    // What is left of the drive: 0.5 mu on the load's own side of its change, 3 mu across it.
    let (mut toward, mut away) = (0, 0);
    let mut left = |mu: f64| -> Result<(Vec<f64>, Vec<bool>), String> {
        *if mu > 0.0 { &mut toward } else { &mut away } += 1;
        let enters = load(0.0, mu) > 0.0;
        Ok((vec![if enters { 3.0 * mu } else { 0.5 * mu }], vec![enters]))
    };
    let moved = change(&[0.0], &[false], &mut left).unwrap();
    assert_eq!(moved, Some(vec![0.5e6]), "the slope on the load's own side");
    assert_eq!((toward, away), (1, 1), "the whole way toward crosses, the whole way away does not");
    assert!((0..7).all(|k| load(0.0, 0.125f64.powi(k)) > 0.0), "every share toward the far side crosses");
    // A load on its change of sign to both sides (any move of the mass crosses it) has no one slope.
    let mut on = |mu: f64| -> Result<(Vec<f64>, Vec<bool>), String> { Ok((vec![mu.abs()], vec![mu != 0.0])) };
    assert_eq!(change(&[0.0], &[false], &mut on).unwrap(), None);
}

/// Lowering on a screw of E = 0.4 a load an outside force lifts by its weight and a
/// millionth of what the far side of its mass's bounds adds to it. The nut pushes it down by that little; the least
/// share of the bounds tried toward the far side (3.8e-6 of them) weighs more than the force lifts, and the nut holds
/// it back. Away from the far side the nut pushes harder, through 1 / E as here: that slope is the band.
#[test]
fn the_masses_band_of_a_screw_a_millionth_of_its_bounds_from_unloading_is_read_on_its_own_side() {
    let (src, _, mass, weight, heavier) = unloading_cylinder_lift();
    let lifted = format!("{src} (load lift root/l/c (force 0 0 {:.15}N))", weight + 1e-6 * heavier);
    let build = |by: Option<(usize, f64)>| moved_run(&lifted, 0.05, &[(0.0, -720.0)], by);
    let traj = build(None);
    assert!(traj.lost.is_none(), "{:?}", traj.lost);
    // A share mu lighter, the nut pushes mu of `heavier` more, through 1 / E: what slows the screw by.
    let load = 1e5 * weight / 981.0 * R * R;
    let slope = (1e6 * heavier * R / (0.4 * ROTOR + load)).to_degrees();
    for t in [0.0, 0.025, 0.05] {
        let band = traj.mass_band(0, t)[2];
        assert!((band / slope - 1.0).abs() < 1e-3, "its acceleration's band at {t}: {band} against {slope}");
    }
    // Against reruns a hundredth of the bounds lighter, on the same side of the unloading.
    let lighter = build(Some((mass, -0.01)));
    for t in [0.025, 0.05] {
        let (band, rerun) = (traj.mass_band(0, t), 100.0 * (lighter.at(0, t).unwrap()[1] - traj.at(0, t).unwrap()[1]).abs());
        assert!((band[1] / rerun - 1.0).abs() < 0.02, "its speed's band at {t}: {} against a rerun's {rerun}", band[1]);
    }
}

/// The slider on its written base again, the base accelerating it by 1e3 p(t) mm/s^2,
/// p = 120 (t - 1/2)^2 + (t - 1/2)^4 + 1/80, under a force of its own mass times that: it stays where it is on the
/// base. A mass a share e heavier is left behind by e 1e3 p, a quartic the forcing's rule takes exactly: by the
/// span's end its speed is off by 10.025 e 1e3 and its place by half that, and the parabola through the forcing at
/// a step's ends and middle is within 1 / 1200 of that over the whole span, so no step is cut for it. The quintic
/// through the whole span's ends has an acceleration of 120.3 (t - 1/2)^2: nothing at the middle, where the masses
/// force 1 / 80.
#[test]
fn the_masses_band_kept_over_a_step_is_the_forcing_at_its_middle_too() {
    let u = "(- (/ t 1s) 0.5)";
    let mass = 1e3 / simulate::accelerations(&states(&ridden("0", "1N")), 0.0, &[0.0], &[0.0], &[0.0]).unwrap()[0];
    let base = format!("(* 1e3 (+ (* 10 {u} {u} {u} {u}) (* {} {u} {u} {u} {u} {u} {u}) (* {} {u} {u})))", 1.0 / 30.0, 1.0 / 160.0);
    let force = format!("(* {}N (+ (* 120 {u} {u}) (* {u} {u} {u} {u}) 0.0125))", mass);
    let src = ridden(&base, &force);
    let traj = one_step_run(&src, None);
    assert!(traj.lost.is_none(), "{:?}", traj.lost);
    for k in 0..=10 {
        let [x, v, a, ..] = traj.at(0, 0.1 * f64::from(k)).unwrap();
        assert!(x.abs() < 1e-7 && v.abs() < 1e-7 && a.abs() < 1e-7, "it stays on the base at {k}: {x} {v} {a}");
    }
    // e 1e3, from the speed's band at the end; the place's is half of it.
    let end = traj.mass_band(0, 1.0);
    let forced = end[1] / 10.025;
    assert!(forced > 0.5 && (end[0] / end[1] - 0.5).abs() < 1e-6, "its place and speed by 5.0125 and 10.025 e 1e3: {end:?}");
    let p = |t: f64| 120.0 * (t - 0.5).powi(2) + (t - 0.5).powi(4) + 0.0125;
    // At each step's middle the band kept is the forcing there, to the share of it the steps are cut by.
    for w in traj.t.windows(2) {
        let t = 0.5 * (w[0] + w[1]);
        let band = traj.mass_band(0, t)[2];
        assert!((band / (forced * p(t)) - 1.0).abs() < 2e-3, "its acceleration's band at {t}, the middle of {w:?}: {band} against {}", forced * p(t));
    }
    // And at the span's middle, where the forcing is least: no longer nothing.
    let band = traj.mass_band(0, 0.5)[2];
    assert!((band / (forced * p(0.5)) - 1.0).abs() < 0.1, "its acceleration's band at the span's middle: {band} against {}", forced * p(0.5));
}

/// Beside the lift on a lossy screw, a payload no one measured on a mechanism whose motion is written,
/// pushed up by 1.5 times its weight and held down by a one-way line from a drum. At its own mass the line pulls by
/// half its weight; moved by its own size (twice the mass) it would push, and no tension is found, the lift's with
/// the rest. That payload reaches no coupling of the lift's, whatever it weighs: the lift's band is its own, as with
/// no payload there, and not unknown for a line beside it that a heavier payload would have push.
#[test]
fn a_payload_no_one_measured_whose_line_would_push_if_heavier_leaves_a_lift_beside_it_its_own_band() {
    let lift = lift_src(0.9, "0", PD, 1.0).replace(" (attr spin-inertia 4000g*mm2)", "");
    let beside = |up: f64| {
        lift.replace("(def a (simulate 0))", "(body payload (shape (cylinder-z 30 45)) (attr density 7.85g/cm3)) (def a (simulate 0))").replace(
            "(assembly root (instance l (lift a)))",
            &format!(
                "(assembly (stand (b 0)) (instance d rotor (at (move 500 0 0)) (turn x b) (effort-limits -1e5N*mm 1e5N*mm)) \
                 (instance p payload (at (move 500 10 50)) (slide z (* 10 (/ (* b pi) 180)))) \
                 (relate d p (belt-span (vec (vec 500 10 0) (vec 500 10 50)) 0N 0.9))) \
                 (assembly root (instance l (lift a)) (instance s (stand 0))) (load up root/s/p (force 0 0 {up:.15}N))"
            ),
        )
    };
    // The payload's weight, from its line's tension under two forces up.
    let (low, high) = (states(&beside(1000.0)).at_once(0.0).tensions, states(&beside(2000.0)).at_once(0.0).tensions);
    let line = (0..low.len()).find(|&l| (high[l] - low[l] - 1000.0).abs() < 1e-6).expect("the payload's line");
    let weight = 1000.0 - low[line];
    assert!(weight > 1.0, "{weight}");
    let mut m = states(&beside(1.5 * weight));
    m.unmeasure("root/s/p");
    let at = m.beside(0.0, &[[0.0; 3]]).unwrap();
    let j = m.mass_sources(0.0, &[[0.0; 3]], &[]).unwrap().iter().position(|s| !s.known).expect("the payload's mass");
    let here = m.state_moved(0.0, &at, None);
    assert!(here.coupling.is_none() && (here.tensions[line] / weight - 0.5).abs() < 1e-9, "it pulls by half the weight: {:?} {:?}", here.coupling, here.tensions);
    let heavy = m.state_moved(0.0, &at, Some((j, 1.0)));
    // A heavier payload's belt-span line would need to push: the per-coupling refusal carries the
    // reason. Under partial-failure scoping, `heavy.coupling` stays None on a partial failure
    // (the lift, independent, is not poisoned), and the refusal is routed through
    // `coupling_refusals` instead so an independent healthy train keeps answering.
    let pushed = heavy.coupling_refusals.iter().any(|r| r.as_deref().is_some_and(|w| w.contains("to push")));
    assert!(pushed && heavy.coupling.is_none(), "twice as heavy, no tension is found, the lift's too (coupling={:?}, refusals={:?})", heavy.coupling, heavy.coupling_refusals);
    assert!(!m.source_couples(j), "and it reaches no coupling that moves the lift");
    let (with, alone) = (run(m, 1.0, &[(0.0, 0.0)]), run(states(&lift), 1.0, &[(0.0, 0.0)]));
    assert_bands_match_alone(&with, &alone);
}

/// A load that changes sign half the way to the far side of a mass's bounds (power enters past mu =
/// 0.5), and a one-way line pulling by 1 + 2 mu, which no tension keeps taut past mu = -0.5. The whole way toward the
/// far side crosses the load's change; the whole way away finds no tension; an eighth of the way toward it keeps the
/// ways and reads the slope there. The refusal of one share is not the answer while another is left to try.
#[test]
fn a_share_of_a_masss_bounds_that_finds_no_tension_leaves_the_next_one_to_be_tried() {
    use simulate::masses::change;
    let mut asked = Vec::new();
    let mut left = |mu: f64| -> Result<(Vec<f64>, Vec<bool>), String> {
        asked.push(mu);
        if 1.0 + 2.0 * mu < 0.0 {
            return Err("the motion needs line 1 to push".into());
        }
        Ok((vec![if mu > 0.5 { 3.0 * mu } else { 0.25 * mu }], vec![mu > 0.5]))
    };
    assert_eq!(change(&[0.0], &[false], &mut left).unwrap(), Some(vec![0.25e6]), "the slope on the load's own side");
    assert_eq!(asked, [1.0, -1.0, 0.125], "the whole way each way, then an eighth toward the far side");
    // Where every share finds no tension, that is the answer; where some cross and the rest find none, no share keeps
    // the ways, and there is no one slope.
    let mut never = |_: f64| -> Result<(Vec<f64>, Vec<bool>), String> { Err("no tension".into()) };
    assert_eq!(change(&[0.0], &[false], &mut never).unwrap_err(), "no tension");
    let mut crosses = |mu: f64| -> Result<(Vec<f64>, Vec<bool>), String> { if mu > 0.0 { Ok((vec![mu], vec![true])) } else { Err("no tension".into()) } };
    assert_eq!(change(&[0.0], &[false], &mut crosses).unwrap(), None);
}

/// One coordinate over a step of 1 s from rest, forced by 1 throughout, its acceleration's rate of
/// change by its speed -1 at the step's start and 1 at its end: the rule's mean is 0. The band kept is the quintic
/// through each end's own acceleration, 1 and 2, and at the middle its acceleration is 0.75, where the equation by the
/// mean gives 1. The quintic through the same ends with both accelerations by the mean (1, 1) is the equation's at
/// the middle to the bit, and was what was asked: the band kept was never held to it.
#[test]
fn the_band_asked_at_a_steps_middle_is_the_one_kept() {
    use simulate::linalg::exp_phi;
    use simulate::masses::at_middle;
    use simulate::trajectory::quintic;
    let (start, end) = ([[0.0, 1.0], [0.0, -1.0]], [[0.0, 1.0], [0.0, 1.0]]);
    let x: Vec<Vec<f64>> = (0..2).map(|i| (0..2).map(|k| 0.5 * (start[i][k] + end[i][k])).collect()).collect();
    let mean = vec![x[1].clone()];
    assert_eq!(mean, [[0.0, 0.0]]);
    // From rest under a forcing of 1: phi1(X) (0, 1), (1/2, 1).
    let [_, phi, ..] = exp_phi(&x);
    let s1 = [phi[0][1], phi[1][1]];
    assert!((s1[0] - 0.5).abs() < 1e-15 && (s1[1] - 1.0).abs() < 1e-15, "{s1:?}");
    let (a0, a1) = (1.0, end[1][0] * s1[0] + end[1][1] * s1[1] + 1.0);
    let kept = [quintic([0.0, 0.0, a0], [s1[0], s1[1], a1], s1[0], 1.0)];
    let [(given, own)] = at_middle(&kept, &mean, &[1.0], 1.0)[..] else { panic!("one coordinate") };
    assert!((given - 1.0).abs() < 1e-12 && (own - 0.75).abs() < 1e-12, "the equation's 1 at the middle, the band kept's 0.75: {given} {own}");
    assert!(((own - given).abs() - 0.25).abs() < 1e-12, "off by a quarter");
    let ruled = [quintic([0.0, 0.0, 1.0], [0.5, 1.0, 1.0], 0.5, 1.0)];
    let [(given, own)] = at_middle(&ruled, &mean, &[1.0], 1.0)[..] else { panic!("one coordinate") };
    assert_eq!(own - given, 0.0, "the other quintic, with no defect at all");
}
