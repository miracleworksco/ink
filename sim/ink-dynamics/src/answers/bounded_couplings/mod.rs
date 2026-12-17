mod mass_bands;
mod stepped;

use super::bounded::{dense_peak, even, every_moment_inside};
use super::{asserts_at, model};
use ink_lang::claims::Status;

pub(super) fn gears(eff: &str, motion: &str, load: &str, limit: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body wheel (shape (gear 40)) (attr density 7.85g/cm3))
(body arm (shape (move (box 80 10 6) 40 0 10)) (attr density 2.7g/cm3))
(assembly out (instance w wheel) (instance arm arm))
(assembly (pair (a 0))
  (instance m pinion (at) (turn z a) (effort-limits -{limit:.12}N*mm {limit:.12}N*mm))
  (instance o out (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
  (relate m o/w (gear-mesh 20 40 2 20 0 {eff})))
(assembly root (instance g (pair {motion})))
(load drag root/g/o (torque 0 0 (* 1N*mm {load})))"#
    )
}

fn train(e1: &str, e2: &str, motion: &str, load: &str, limit: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body wheel (shape (gear 40)) (attr density 7.85g/cm3))
(body arm (shape (move (box 80 10 6) 40 0 10)) (attr density 2.7g/cm3))
(assembly idle (instance w wheel) (instance p pinion (at (move 0 0 20))))
(assembly out (instance w wheel) (instance arm arm (at (move 0 0 10))))
(assembly (two (a 0))
  (instance m pinion (at) (turn z a) (effort-limits -{limit:.12}N*mm {limit:.12}N*mm))
  (instance i idle (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
  (instance o out (at (move 60 60 20)) (turn z (mesh-turn 20 40 90 (mesh-turn 20 40 0 a))))
  (relate m i/w (gear-mesh 20 40 2 20 0 {e1}))
  (relate i/p o/w (gear-mesh 20 40 2 20 0 {e2})))
(assembly root (instance g (two {motion})))
(load drag root/g/o (torque 0 0 (* 1N*mm {load})))"#
    )
}

fn belt(t0: &str, eff: &str, motion: &str, load: &str, limit: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body small (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body big (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body arm (shape (move (box 80 10 6) 40 0 10)) (attr density 2.7g/cm3))
(assembly motor (instance rotor rotor) (instance pulley small (at (move 0 0 40))))
(assembly spindle (instance pulley big (at (move 0 0 40))) (instance arm arm (at (move 0 0 50))))
(assembly (drive (a 0))
  (instance m motor (at) (turn z a) (effort-limits -{limit:.12}N*mm {limit:.12}N*mm))
  (instance s spindle (at (move 100 0 0)) (turn z (* 0.5 a)))
  (relate m/pulley s/pulley (belt-drive 10 20 {t0} {eff})))
(assembly root (instance d (drive {motion})))
(load drag root/d/s (torque 0 0 (* 1N*mm {load})))"#
    )
}

fn screw(eff: &str, motion: &str, push: &str, limit: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body block (shape (box 40 40 20)) (attr density 2.7g/cm3))
(assembly (lift (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -{limit:.12}N*mm {limit:.12}N*mm))
  (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
  (relate rotor c (lead-screw 8 {eff})))
(assembly root (instance l (lift {motion})))
(load push root/l/c (force 0 0 (* 1N {push})))"#
    )
}

pub(super) fn counter(eff: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body small (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body big (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body lump (shape (move (cylinder-z 17 30) 60 0 0)) (attr density 20g/cm3))
(assembly motor (instance rotor rotor) (instance pulley small (at (move 0 0 40))))
(assembly (spindle (a 0)) (instance pulley big (at (move 0 0 40))) (instance l lump (at (move 0 0 60)) (turn z (* -0.5 a))))
(assembly (drive (a 0))
  (instance m motor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance s (spindle a) (at (move 100 0 0)) (turn z (* 0.5 a)))
  (relate m/pulley s/pulley (belt-drive 10 20 50N {eff})))
(assembly root (instance d (drive (* 360 (/ t 1s)))))"#
    )
}

pub(super) const ROUTED_LUMP: &str = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.2s)
(def R (/ 40 pi))
(body cart (shape (box 40 30 20)) (attr density 1.27g/cm3))
(body disc (shape (cylinder-z 12 10)) (attr density 2.7g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(assembly (idler (s 300))
  (instance w disc)
  (instance l lump (at (move 0 0 30)) (turn z (neg (rad->deg (/ s R))))))
(assembly (axis (s 300))
  (instance cart cart (at) (slide x s))
  (instance rotor disc (at) (turn z (rad->deg (/ s R))) (effort-limits -1e9N*mm 1e9N*mm))
  (instance idler (idler s) (at (move 600 0 0)) (turn z (rad->deg (/ s R))))
  (relate rotor idler/w (belt-span (vec (vec 0 R 0) (vec 600 R 0)) 50N 0.7))
  (relate idler/w cart (belt-span (vec (vec 600 (neg R) 0) (vec (+ s 5) (neg R) 0)) 50N 0.7))
  (relate cart rotor (belt-span (vec (vec (- s 5) (neg R) 0) (vec 0 (neg R) 0)) 50N 0.7)))
(assembly root (instance a (axis (+ 100 (* 3000 (/ t 1s) (/ t 1s))))))
(load drag root/a/cart (force -20N 0 0))"#;

const MOTIONS: [&str; 4] = ["(* 360 (/ t 1s))", "(* 360 (/ t 1s) (/ t 1s))", "(* 120 (sin (* 540deg/s t)))", "(* 40 (sin (* 1500deg/s t)))"];
const LOADS: [&str; 4] = ["0", "-300", "(* 400 (sin (* 700deg/s t)))", "(+ 100 (* 800 (max 0 (- 1 (* 100 (abs (- (/ t 1s) 0.437)))))))"];
const PAIRS: [(usize, usize); 6] = [(0, 2), (1, 3), (2, 0), (2, 1), (2, 2), (3, 2)];

fn inside(src: &str, crossings: &[f64]) {
    inside_read(src, crossings, (200, 24, 32));
}

/// `inside`, read at `moments` evenly through the span (and each step's own), and in `spans` even spans of
/// `each` moments.
fn inside_read(src: &str, crossings: &[f64], (moments, spans, each): (usize, usize, usize)) {
    let mut m = model(src);
    m.bounded(0).unwrap_or_else(|why| panic!("not bounded: {why}\n{src}"));
    every_moment_inside(&mut m, 0, (0.0, 1.0), moments);
    let mut times: Vec<f64> = crossings.to_vec();
    for s in even((0.0, 1.0), spans) {
        times.extend(even(s, each).into_iter().map(|x| x.0));
    }
    for s in even((0.0, 1.0), spans) {
        let (b, _) = m.effort_bound(0, s).unwrap();
        for &t in times.iter().filter(|&&t| s.0 <= t && t <= s.1) {
            let e = m.at_once(t).effort[0];
            assert!(b.contains(e), "t {t} in {s:?}: {e} outside {b:?}\n{src}");
        }
    }
}

fn crossings() -> Vec<f64> {
    let mut out = Vec::new();
    for k in 1..=3 {
        out.push((90.0 + 180.0 * (k - 1) as f64) / 540.0);
        out.push(180.0 * k as f64 / 700.0);
    }
    out.extend((1..=9).map(|k| (90.0 + 180.0 * (k - 1) as f64) / 1500.0));
    out
}

/// Each setting with each motion and load (`PAIRS`): every pairing, or (the everyday tests) each pairing once, the
/// settings taking them in turn, so every setting and every motion and load is read.
fn pairings<T: Copy>(settings: &[T], every: bool) -> Vec<(T, (usize, usize))> {
    let mut out = Vec::new();
    for (k, &setting) in settings.iter().enumerate() {
        for (i, &pair) in PAIRS.iter().enumerate() {
            if every || i % settings.len() == k {
                out.push((setting, pair));
            }
        }
    }
    out
}

pub(super) fn any_source_pushes(m: &mut crate::Model, t: f64) -> bool {
    (0..m.mass_source_count()).any(|j| {
        [-1.0, 1.0].into_iter().any(|d| {
            m.move_source(j, d);
            let refused = m.at_once(t).coupling.is_some_and(|why| why.contains("to push"));
            m.move_source(j, -d);
            refused
        })
    })
}

pub(super) fn overdetermined_holder(eff: &str, extra_def: &str, extra_inst: &str, extra_load: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body small (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body big (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(assembly motor (instance rotor rotor) (instance pulley small (at (move 0 0 40))))
(assembly spindle (instance pulley big (at (move 0 0 40))))
(assembly (holder (a 0))
  (instance s spindle (at) (turn z (* 0.5 a))))
(assembly (drive (a 0))
  (instance m motor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance h (holder a) (at (move 100 0 0)) (slide z 0))
  (relate m/pulley h/s/pulley (belt-drive 10 20 40N {eff})))
{extra_def}
(assembly root
  (instance d (drive (* 180 (sin (* 360deg/s t)))))
  {extra_inst})
(load axial root/d/h/s (force 0 0 (* 10N (sin (* 360deg/s t)))))
{extra_load}"#
    )
}

pub(super) fn claim(src: &str, name: &str) -> (Status, String) {
    let c = asserts_at(src, &[]).into_iter().find(|x| x.name == name).unwrap_or_else(|| panic!("no claim {name}")).check;
    (c.status, c.motion.and_then(|m| m.basis).unwrap_or_default())
}

fn meshes(every: bool) {
    for (eff, (motion, load)) in pairings(&["0.98", "0.85", "0.7"], every) {
        inside(&gears(eff, MOTIONS[motion], LOADS[load], 1e6), &crossings());
    }
}

#[test]
fn a_meshs_effort_is_inside_its_bounds_driving_and_driven_back() {
    meshes(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_meshs_effort_is_inside_its_bounds_at_every_efficiency_motion_and_load() {
    meshes(true);
}

fn stages(every: bool) {
    for ((e1, e2), (motion, load)) in pairings(&[("0.98", "0.9"), ("0.7", "0.85")], every) {
        inside(&train(e1, e2, MOTIONS[motion], LOADS[load], 1e6), &crossings());
    }
}

#[test]
fn two_stages_efforts_are_inside_their_bounds() {
    stages(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn two_stages_efforts_are_inside_their_bounds_at_every_efficiency_motion_and_load() {
    stages(true);
}

/// Each pretension (tight, slack, held) with the first three motions and loads at one efficiency and the rest at
/// the other: every one, or (everyday) each motion and load once, the pretensions taking them in turn.
fn belts(every: bool) {
    for (k, t0) in ["100N", "2N", "(held 40N)"].into_iter().enumerate() {
        for (i, &(motion, load)) in PAIRS.iter().enumerate() {
            if every || i % 3 == k {
                let eff = if i < 3 { "0.98" } else { "0.85 0.7" };
                inside(&belt(t0, eff, MOTIONS[motion], LOADS[load], 1e6), &crossings());
            }
        }
    }
}

#[test]
fn a_belts_effort_is_inside_its_bounds_tight_slack_or_held() {
    belts(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_belts_effort_is_inside_its_bounds_at_every_pretension_motion_and_load() {
    belts(true);
}

fn screws(every: bool) {
    let pushes = ["0", "-10", "(* 10 (sin (* 700deg/s t)))", "(* 10 (max 0 (- 1 (* 100 (abs (- (/ t 1s) 0.437))))))"];
    // Self-locking, just past it, and free.
    for (eff, (motion, push)) in pairings(&["0.4 0.3", "0.35", "0.9"], every) {
        inside(&screw(eff, MOTIONS[motion], pushes[push], 1e6), &crossings());
    }
}

#[test]
fn a_screws_effort_is_inside_its_bounds_lifting_lowering_and_self_locking() {
    screws(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_screws_effort_is_inside_its_bounds_at_every_efficiency_motion_and_push() {
    screws(true);
}

#[test]
fn a_claim_within_one_percent_of_its_peak_through_couplings_is_proven() {
    let rigs: [(&dyn Fn(f64) -> String, &str); 3] = [
        (&|l| gears("0.85", MOTIONS[2], LOADS[2], l), "effort-limits:root/g/m"),
        (&|l| belt("40N", "0.9 0.8", MOTIONS[2], LOADS[2], l), "effort-limits:root/d/m"),
        (&|l| screw("0.4 0.3", MOTIONS[2], "(* 10 (sin (* 700deg/s t)))", l), "effort-limits:root/l/rotor"),
    ];
    for (src, name) in rigs {
        let peak = dense_peak(&model(&src(1e6)), 0, (0.0, 1.0), 4000);
        let (over, basis) = claim(&src(1.01 * peak), name);
        assert_eq!(over, Status::Holds, "{name} at 1% over its peak {peak}: {basis}");
        assert!(basis.contains("within its limits at every moment of the span"), "{basis}");
        assert_eq!(claim(&src(0.99 * peak), name).0, Status::Fails, "{name} at 1% under its peak {peak}");
    }
}

#[test]
fn a_ripples_crest_through_a_mesh_fails_a_rating_its_moments_clear() {
    let src = |l: f64| gears("0.85", MOTIONS[0], "(+ 1000 (* 0.001 (sin (* 32 180deg/s t))))", l).replace("(gravity 0 -9.81m/s2 0)", "(gravity 0 0 0)");
    let k = model(&src(1e6)).at_once(0.0).effort[0].abs();
    assert!((k - 500.0 / 0.85).abs() < 1e-6, "the drag over the mesh's ratio and efficiency: {k}");
    for (rating, want) in [(1.0000005, Status::Fails), (1.03, Status::Holds), (0.99, Status::Fails)] {
        let (status, basis) = claim(&src(k * rating), "effort-limits:root/g/m");
        assert_eq!(status, want, "{rating}: {basis}");
    }
}

#[test]
fn a_carriers_mesh_and_an_unknown_loss_are_read_at_their_moments() {
    let planet = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
        (body sun (shape (gear 20)) (attr density 7.85g/cm3))
        (body planet (shape (gear 20)) (attr density 7.85g/cm3))
        (body ring (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 7.85g/cm3))
        (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 2.7g/cm3))
        (assembly (pg (a 0))
          (instance s sun (at) (turn z a) (effort-limits -5000N*mm 5000N*mm))
          (instance r ring (at))
          (instance k arm (at) (turn z (/ a 4)))
          (instance p planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 (* 0.75 a))))
          (relate s p (gear-mesh 20 20 2 20 0 0.9))
          (relate p r (gear-mesh 20 -60 2 20 0 0.9)))
        (assembly root (instance g (pg (* 360 (/ t 1s)))))
        (load drag root/g/k (torque 0 0 -400N*mm))"#;
    let why = model(planet).bounded(0).err().expect("a planet's mesh is not bounded");
    assert!(why.contains("lines move") || why.contains("rides a joint another carries"), "{why}");
    let (status, basis) = claim(planet, "effort-limits:root/g/s");
    assert_eq!(status, Status::Holds, "{basis}");
    assert!(basis.contains("this effort is not bounded between its moments"), "{basis}");
    let lossless = gears("", MOTIONS[0], LOADS[1], 1e6);
    let why = model(&lossless).bounded(0).err().expect("no efficiency given");
    assert!(why.contains("gives no efficiency"), "{why}");
}

#[test]
fn a_screws_ripple_is_decided_through_its_thread() {
    let src = |rating: f64| screw("0.4 0.3", "(* 360 (/ t 1s))", "(neg (+ 10 (* 0.00001 (sin (* 32 180deg/s t)))))", rating).replace("(gravity 0 0 -9.81m/s2)", "(gravity 0 0 0)");
    let k = model(&src(1e6)).at_once(0.0).effort[0].abs() / 10.0;
    for (rating, want) in [(10.000005, Status::Fails), (10.3, Status::Holds), (9.9, Status::Fails)] {
        let (status, basis) = claim(&src(k * rating), "effort-limits:root/l/rotor");
        assert_eq!(status, want, "{rating}: {basis}");
        if want == Status::Holds {
            assert!(basis.contains("within its limits at every moment of the span"), "{basis}");
        }
    }
}

fn racks_and_tilted(every: bool) {
    let rack = |eff: &str, motion: &str, load: &str| {
        format!(
            r#"(import "std") (gravity 2m/s2 -9m/s2 3m/s2) (t-span 0 1s)
(body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 7.85g/cm3))
(body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -60 60) (- -4 y))) (attr density 7.85g/cm3))
(body weight (shape (move (box 20 20 20) 0 -20 0)) (attr density 7.85g/cm3))
(assembly slider (instance r rack) (instance w weight))
(assembly (pair (a 0))
  (instance p pinion (at (move 0 10 0)) (turn z a) (effort-limits -1e6N*mm 1e6N*mm))
  (instance r slider (at) (slide x (* (/ (* pi 20) 360) a)))
  (relate p r/r (rack-mesh 20 1 20 0 {eff})))
(assembly root (instance g (pair {motion}) (at (rot-x 30) (rot-y 20))))
(load drag root/g/r (force (* 1N {load}) 0 0))"#
        )
    };
    // Every efficiency, motion and load, or (everyday) each motion once, the efficiencies and loads in turn.
    for (e, eff) in ["0.98", "0.8"].into_iter().enumerate() {
        for (m, motion) in MOTIONS.into_iter().enumerate() {
            for (l, load) in ["0", "(* 40 (sin (* 700deg/s t)))"].into_iter().enumerate() {
                if every || (m % 2 == e && m / 2 == l) {
                    inside(&rack(eff, motion, load), &crossings());
                }
            }
        }
    }
    // Tilted: every motion, or (everyday) the two that turn back.
    for motion in MOTIONS.into_iter().skip(if every { 0 } else { 2 }) {
        let tilted = gears("0.85", motion, LOADS[2], 1e6)
            .replace("(gravity 0 -9.81m/s2 0)", "(gravity 1m/s2 -9m/s2 2m/s2)")
            .replace(&format!("(pair {motion})))"), &format!("(pair {motion}) (at (rot-x 35) (rot-z 10))))"));
        inside(&tilted, &crossings());
    }
}

#[test]
fn a_rack_and_a_tilted_mesh_are_inside_their_bounds() {
    racks_and_tilted(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_rack_and_a_tilted_mesh_are_inside_their_bounds_at_every_efficiency_motion_and_load() {
    racks_and_tilted(true);
}

/// Everyday: the lossier belt, read at a fifth of the moments (each step's own all read still); the slow set
/// both belts at every moment.
#[test]
fn what_a_balances_masses_move_the_friction_by_is_in_the_band() {
    inside_read(&counter("0.5 0.4"), &[], (40, 8, 8));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn what_a_balances_masses_move_the_friction_by_is_in_the_band_of_either_belt_at_every_moment() {
    for eff in ["0.5 0.4", "0.9 0.7"] {
        inside(&counter(eff), &[]);
    }
}
