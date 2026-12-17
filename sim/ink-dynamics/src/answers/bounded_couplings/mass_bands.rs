use super::super::bounded::even;
use super::super::{claims_at_moment, model};
use super::{ROUTED_LUMP, any_source_pushes, claim, counter, overdetermined_holder};
use crate::model::enters;
use ink_lang::claims::Status;

#[test]
fn a_moments_mass_band_holds_what_a_balances_masses_move_the_friction_by() {
    let mut m = model(&counter("0.5 0.4"));
    let base = m.at_once(0.0);
    assert!(base.mass[0] > 0.02, "expected lump's measure to move friction band: {}", base.mass[0]);
    for j in 0..m.mass_source_count() {
        for by in [1.0, -1.0] {
            m.move_source(j, by);
            let e = m.at_once(0.0).effort[0];
            m.move_source(j, -by);
            assert!((e - base.effort[0]).abs() <= base.mass[0], "source {j} at {by}: {e} against {} +- {}", base.effort[0], base.mass[0]);
        }
    }
    let at_limit = |limit: f64| counter("0.5 0.4").replace("-1e9N*mm 1e9N*mm", &format!("-{limit:.12}N*mm {limit:.12}N*mm"));
    let e0 = base.effort[0].abs();
    let b0 = base.mass[0];
    assert_eq!(claim(&at_limit(e0 + 0.5 * b0), "effort-limits:root/d/m").0, Status::Unknown, "just above effort inside mass band");
    assert_eq!(claim(&at_limit(e0 - 0.5 * b0), "effort-limits:root/d/m").0, Status::Unknown, "just below effort inside mass band");
    assert_eq!(claim(&at_limit(e0 - 2.0 * b0), "effort-limits:root/d/m").0, Status::Fails, "below effort past mass band");
}

fn screw_lump(motion: &str, tail: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body block (shape (box 40 40 20)) (attr density 2.7g/cm3))
(body lump (shape (box 30 30 30)) (attr density 20g/cm3))
(assembly (nut (a 0))
  (instance b block)
  (instance l lump (at (move 0 0 40)) (slide z (* -8 (/ a 360)))))
(assembly (lift (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance c (nut a) (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
  (relate rotor c/b (lead-screw 8 0.4 -0.5)))
(assembly root (instance l (lift {motion})))
{tail}"#
    )
}

fn sweep_moment_mass(name: &str, src: &str, times: &[f64], draws: usize) {
    let mut m = model(src);
    let ns = m.mass_source_count();
    let mut seed = 0x517c_c1b7_2722_0a95u64;
    let mut next_f64 = || -> f64 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    };
    for &t in times {
        let base = m.at_once(t);
        assert!(base.coupling.is_none(), "t {t}: {:?}", base.coupling);
        let b = base.mass[0];
        assert!(!b.is_nan() && b >= 0.0, "t {t}: invalid mass band {b}");
        let ulp = 16.0 * f64::EPSILON * base.effort[0].abs();
        let mut up_signs = vec![0.0; ns];
        let mut dn_signs = vec![0.0; ns];
        for j in 0..ns {
            let mut best_up = (0.0f64, 0.0f64);
            let mut best_dn = (0.0f64, 0.0f64);
            for by in [1.0, -1.0] {
                m.move_source(j, by);
                let e = m.at_once(t).effort[0];
                m.move_source(j, -by);
                let d = e - base.effort[0];
                assert!(d.abs() <= b + ulp, "{name} t {t} source {j} at {by}: {e} vs {} +- {b} (diff {d})", base.effort[0]);
                if d > best_up.0 {
                    best_up = (d, by);
                }
                if d < best_dn.0 {
                    best_dn = (d, by);
                }
            }
            up_signs[j] = best_up.1;
            dn_signs[j] = best_dn.1;
        }
        for (label, signs) in [("all-up", &up_signs), ("all-down", &dn_signs)] {
            for (j, &s) in signs.iter().enumerate().filter(|&(_, &s)| s != 0.0) {
                m.move_source(j, s);
            }
            let e = m.at_once(t).effort[0];
            for (j, &s) in signs.iter().enumerate().filter(|&(_, &s)| s != 0.0) {
                m.move_source(j, -s);
            }
            let d = (e - base.effort[0]).abs();
            assert!(d <= b + ulp, "{name} t {t} corner {label}: {e} vs {} +- {b} (diff {d}, over {}, noise {})", base.effort[0], d - b, base.rounding(0));
        }
        for draw in 0..draws {
            let signs: Vec<f64> = (0..ns)
                .map(|_| {
                    let r = next_f64();
                    if draw % 2 == 0 { r.signum() } else { r }
                })
                .collect();
            for (j, &s) in signs.iter().enumerate() {
                m.move_source(j, s);
            }
            let e = m.at_once(t).effort[0];
            for (j, &s) in signs.iter().enumerate() {
                m.move_source(j, -s);
            }
            let d = (e - base.effort[0]).abs();
            assert!(d <= b + ulp, "{name} t {t} draw {draw}: {e} vs {} +- {b} (diff {d})", base.effort[0]);
        }
    }
}

#[test]
fn a_moments_mass_band_holds_across_all_coupling_kinds_and_random_draws() {
    let two_stage_lumps = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body wheel (shape (gear 40)) (attr density 7.85g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(assembly (idle (a 0))
  (instance w wheel)
  (instance p pinion (at (move 0 0 20)))
  (instance l lump (at (move 0 0 -30)) (turn z (neg (mesh-turn 20 40 0 a)))))
(assembly (out (a 0))
  (instance w wheel)
  (instance l lump (at (move 0 0 30)) (turn z (neg (mesh-turn 20 40 90 (mesh-turn 20 40 0 a))))))
(assembly (two (a 0))
  (instance m pinion (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance i (idle a) (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
  (instance o (out a) (at (move 60 60 20)) (turn z (mesh-turn 20 40 90 (mesh-turn 20 40 0 a))))
  (relate m i/w (gear-mesh 20 40 2 20 0 0.7))
  (relate i/p o/w (gear-mesh 20 40 2 20 0 0.8)))
(assembly root (instance g (two (* 120 (sin (* 540deg/s t))))))
(load drag root/g/o/w (torque 0 0 (* 1N*mm (* 200 (sin (* 700deg/s t))))))"#;
    sweep_moment_mass("two_stage_lumps", two_stage_lumps, &[0.0, 0.2, 0.45, 0.7], 24);

    let planetary = |e: f64| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body sun (shape (gear 20)) (attr density 7.85g/cm3))
(body planet (shape (gear 20)) (attr density 7.85g/cm3))
(body ring (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 7.85g/cm3))
(body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 2.7g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(assembly (carrier (a 0))
  (instance arm arm)
  (instance l lump (at (move 0 0 -40)) (turn z (/ (neg a) 4))))
(assembly (pg (a 0))
  (instance s sun (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance r ring (at))
  (instance k (carrier a) (at) (turn z (/ a 4)))
  (instance p planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 (* 0.75 a))))
  (relate s p (gear-mesh 20 20 2 20 0 {e}))
  (relate p r (gear-mesh 20 -60 2 20 0 {e})))
(assembly root (instance g (pg (* 360 (/ t 1s)))))
(load drag root/g/k/arm (torque 0 0 -400N*mm))"#
        )
    };
    sweep_moment_mass("planetary(0.85)", &planetary(0.85), &[0.0, 0.25, 0.6], 24);
    sweep_moment_mass("planetary(0.25)", &planetary(0.25), &[0.1], 24);
    let cancel = -4.0 * model(&planetary(1.0).replace("-400N*mm", "0N*mm")).at_once(0.1).sites[0].held;
    let reversing = model(&planetary(0.25).replace("-400N*mm", &format!("{cancel:.12}N*mm"))).at_once(0.1);
    assert!(reversing.mass[0].is_infinite(), "expected an infinite band where the frictions' loop is not bounded: {}", reversing.mass[0]);

    sweep_moment_mass("routed_lump", ROUTED_LUMP, &[0.0, 0.05, 0.15], 24);

    let pulley_block_lump = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.2s)
(def R (/ 40 pi))
(body cart (shape (box 60 30 10)) (attr density 1.27g/cm3))
(body disc (shape (cylinder-z 12 10)) (attr density 2.7g/cm3))
(body lump (shape (move (box 25 25 25) 50 0 0)) (attr density 20g/cm3))
(body clamp (shape (box 10 10 10)) (attr density 2.7g/cm3))
(assembly (idler (s 200))
  (instance w disc)
  (instance l lump (at (move 0 0 30)) (turn z (rad->deg (/ s R)))))
(assembly (block (s 200))
  (instance cart cart (at (move 0 (* -2 R) -20)) (slide x s))
  (instance rotor disc (at) (turn z (rad->deg (/ (* 2 s) R))) (effort-limits -1e9N*mm 1e9N*mm))
  (instance end disc (at (move 600 0 0)) (turn z (rad->deg (/ (* 2 s) R))))
  (instance il (idler s) (at (move -10 0 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) R))))
  (instance ir disc (at (move 10 0 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) R))))
  (instance lc clamp (at (move -100 (* -3 R) 0)))
  (instance rc clamp (at (move 700 (* -3 R) 0)))
  (relate rotor end (belt-span (vec (vec 0 R 0) (vec 600 R 0)) 50N 0.8))
  (relate end ir (belt-span (vec (vec 600 (neg R) 0) (vec (+ s 10) (neg R) 0)) 50N 0.8))
  (relate ir rc (belt-span (vec (vec (+ s 10) (* -3 R) 0) (vec 700 (* -3 R) 0)) 50N 0.8))
  (relate lc il/w (belt-span (vec (vec -100 (* -3 R) 0) (vec (- s 10) (* -3 R) 0)) 50N 0.8))
  (relate il/w rotor (belt-span (vec (vec (- s 10) (neg R) 0) (vec 0 (neg R) 0)) 50N 0.8)))
(assembly root (instance b (block (+ 100 (* 3000 (/ t 1s) (/ t 1s))))))
(load drag root/b/cart (force -20N 0 0))"#;
    sweep_moment_mass("pulley_block_lump", pulley_block_lump, &[0.0, 0.05, 0.15], 24);

    let screw = screw_lump("(* 120 (sin (* 540deg/s t)))", "(load push root/l/c/b (force 0 0 (* 1N (* 10 (sin (* 700deg/s t))))))");
    sweep_moment_mass("screw_lump", &screw, &[0.0, 0.15, 0.3, 0.55], 24);
}

#[test]
fn a_moments_mass_band_holds_across_power_flow_reversal() {
    let base_held = model(&counter("0.5 0.4")).at_once(0.0).sites[1].held;
    for offset in [-0.01, -0.001, 0.0, 0.001, 0.01] {
        let cancel = base_held + offset;
        let src = format!("{}\n(load bal root/d/s/pulley (torque 0 0 {cancel:.12}N*mm))", counter("0.5 0.4"));
        sweep_moment_mass("counter_reversal", &src, &[0.0], 32);
    }
    let mut m = model(&format!("{}\n(load bal root/d/s/pulley (torque 0 0 {:.12}N*mm))", counter("0.5 0.4"), base_held - 0.005));
    let before = m.at_once(0.0);
    let flipped = (0..m.mass_source_count()).any(|j| {
        [1.0, -1.0].into_iter().any(|by| {
            m.move_source(j, by);
            let after = m.at_once(0.0);
            m.move_source(j, -by);
            enters(before.sites[0].total, before.sites[0].rate) != enters(after.sites[0].total, after.sites[0].rate)
        })
    });
    assert!(flipped, "expected mass perturbation to flip power-flow direction across 0");

    let base_screw = screw_lump("(* 360 (/ t 1s))", "");
    let base_thrust = model(&base_screw).at_once(0.0).sites[1].held;
    for offset in [-1e-4, 0.0, 1e-4] {
        let src = format!("{base_screw}\n(load bal root/l/c/b (force 0 0 {:.12}N))", base_thrust + offset);
        sweep_moment_mass("screw_reversal", &src, &[0.0], 32);
    }
}

#[test]
fn a_trains_gains_near_a_stage_turning_back_are_exact() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body pinion (shape (cylinder-z 20 10)) (attr density 7.85g/cm3))
(body wheel (shape (cylinder-z 40 10)) (attr density 7.85g/cm3))
(body pul (shape (cylinder-z 12 6)) (attr density 2.7g/cm3))
(body pul2 (shape (cylinder-z 30 6)) (attr density 2.7g/cm3))
(body arm (shape (move (box 80 10 6) 40 0 10)) (attr density 2.7g/cm3))
(assembly idle (instance w wheel) (instance p pinion (at (move 0 0 20))) (instance arm arm (at (move 0 0 -20))))
(assembly mid (instance w wheel (at (move 0 0 20))) (instance q pul (at (move 0 0 40))))
(assembly out (instance q pul2 (at (move 0 0 40))) (instance arm arm (at (move 0 0 50))))
(assembly (three (a 0))
  (instance m pinion (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance i idle (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
  (instance j mid (at (move 60 60 0)) (turn z (mesh-turn 20 40 90 (mesh-turn 20 40 0 a))))
  (instance o out (at (move 60 160 0)) (turn z (* 0.4 (mesh-turn 20 40 90 (mesh-turn 20 40 0 a)))))
  (relate m i/w (gear-mesh 20 40 2 20 0 0.85))
  (relate i/p j/w (gear-mesh 20 40 2 20 0 0.98))
  (relate j/q o/q (belt-drive 12 30 100N 0.98)))
(assembly root (instance g (three (* 7000 (sin (* 900deg/s t)))) (at (rot-x 35) (rot-z 10))))
(load d2 root/g/j (torque 0 0 (* 1N*mm (* 50000 (cos (* 200deg/s t))))))
(load d3 root/g/o (torque 0 0 (* 1N*mm (+ 100 (* 800 (max 0 (- 1 (* 100 (abs (- (/ t 1s) 0.437))))))))))"#;
    let m = model(src);
    for w in [1e-9, 1e-6, 1e-3] {
        let s = (0.5328590322907949, 0.5328590322907949 + w);
        let (b, _) = m.effort_bound(0, s).unwrap();
        for t in even(s, 64).into_iter().map(|x| x.0).chain([s.1]) {
            let e = m.at_once(t).effort[0];
            assert!(b.contains(e), "t {t} in {s:?}: {e} outside {b:?}");
        }
    }
}

#[test]
fn a_one_way_line_without_a_tightening_mode_is_not_bounded() {
    let hoist = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body drum (shape (cylinder-z 10 10)) (attr density 7.85g/cm3))
(body block (shape (box 20 20 20)) (attr density 7.85g/cm3))
(assembly (hoist (a 0))
  (instance d drum (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance b block (at (move 10 -50 0)) (slide y (* 10 (/ (* a pi) 180))))
  (relate d b (lambda (fa fb sa sb) (relation hoist (couple (vec (vec (vec 10 -50 0) (vec 0 1 0))) 0 0.9)))))
(assembly root (instance h (hoist (* 1153.46326825 (sin (* 400deg/s t))))))
(load kick root/h/d (torque 0 0 (* 200N*mm (sin (* 130deg/s (+ t 0.3s))))))"#;
    let m = model(hoist);
    assert!(m.at_once(0.0).coupling.is_none(), "taut at t = 0");
    let pushed = m.at_once(0.225).coupling.expect("pushes at the crest");
    assert!(pushed.contains("to push"), "{pushed}");
    let why = m.bounded(0).err().expect("one-way line must not be bounded over a step");
    assert!(why.contains("one-way line") && why.contains("tightening mode"), "{why}");
    let (_status, basis) = claim(hoist, "effort-limits:root/h/d");
    assert!(!basis.contains("within its limits at every moment of the span"), "{basis}");
    assert!(basis.contains("this effort is not bounded between its moments"), "{basis}");

    let span = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body drum (shape (cylinder-z 10 10)) (attr density 7.85g/cm3))
(body block (shape (box 20 20 20)) (attr density 7.85g/cm3))
(assembly (hoist (a 0))
  (instance d drum (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance b block (at (move 10 -50 0)) (slide y (* 10 (/ (* a pi) 180))))
  (relate d b (belt-span (vec (vec 10 0 0) (vec 10 -50 0)) 0N 0.9)))
(assembly root (instance h (hoist (* 30 (sin (* 180deg/s t))))))"#;
    let why = model(span).bounded(0).err().expect("standalone belt-span must not be bounded over a step");
    assert!(why.contains("one-way line") && why.contains("tightening mode"), "{why}");
}

#[test]
fn overdetermined_passive_balances_are_not_bounded() {
    let src = overdetermined_holder("0.9", "", "", "");
    let m = model(&src);
    assert!(m.at_once(0.0).coupling.is_none(), "balanced at t = 0");
    // The unmet balance is the holder's, a joint the belt acts on: the belt's train answers for it, not the whole mechanism.
    let now = m.at_once(0.25);
    let unmet = now.coupling_refusals.first().cloned().flatten().expect("unmet axial balance at t = 0.25");
    assert!(unmet.contains("not met") && now.coupling.is_none(), "{unmet} {:?}", now.coupling);
    let effort = m.refusal(0, &now).expect("the motor's effort rests on the unmet balance");
    assert!(effort.contains("not met"), "{effort}");
    let why = m.bounded(0).err().expect("overdetermined balances must not be bounded over a step");
    assert!(why.contains("overdetermined"), "{why}");
    let (status, basis) = claim(&src, "effort-limits:root/d/m");
    assert_eq!(status, Status::Unknown, "{basis}");
    assert!(!basis.contains("within its limits at every moment of the span"), "{basis}");
}

#[test]
fn a_moments_mass_band_holds_a_high_pretensions_rounding() {
    let tight = model(&counter("0.5 0.4")).at_once(0.0).mass[0];
    assert!((tight - 0.15634275444828624).abs() < 1e-9, "50 N: {tight}");
    for (p, limit, falsely) in [("1e13N", 160.349, Status::Holds), ("1e14N", 160.36, Status::Fails)] {
        let src = counter("0.5 0.4").replace("50N", p);
        let mut m = model(&src);
        for t in [0.0, 0.25, 0.5, 0.75] {
            let base = m.at_once(t);
            assert!(base.mass[0].is_finite() && base.mass[0] > tight, "{p} t {t}: {}", base.mass[0]);
            for j in 0..m.mass_source_count() {
                for by in [1.0, -1.0, 0.5, -0.5, 0.1] {
                    m.move_source(j, by);
                    let e = m.at_once(t).effort[0];
                    m.move_source(j, -by);
                    assert!((e - base.effort[0]).abs() <= base.mass[0], "{p} t {t} source {j} at {by}: {e} against {} +- {}", base.effort[0], base.mass[0]);
                }
            }
        }
        let rated = src.replace("-1e9N*mm 1e9N*mm", &format!("-{limit}N*mm {limit}N*mm"));
        let (status, _) = claim(&rated, "effort-limits:root/d/m");
        assert!(status != falsely, "{p} rated {limit}: {status:?}");
        assert_eq!(status, Status::Unknown, "{p} rated {limit}");
    }
}

#[test]
fn a_routed_belts_band_holds_at_a_high_pretension_back_driven() {
    let src = |p: &str, pull: &str| ROUTED_LUMP.replace("50N", p).replace("-20N", pull);
    let back = src("1e13N", "400N");
    let mut m = model(&back);
    let base = m.at_once(0.02);
    let (e, b) = (base.effort[0].abs(), base.mass[0]);
    assert!(b.is_finite() && b > 0.0 && b < 2.0, "{b}");
    for j in 0..m.mass_source_count() {
        for by in [1.0, -1.0, 0.5, -0.5] {
            m.move_source(j, by);
            let moved = m.at_once(0.02).effort[0].abs();
            m.move_source(j, -by);
            assert!((moved - e).abs() <= b, "source {j} at {by}: {moved} against {e} +- {b}");
        }
    }
    let rated = |limit: f64| {
        let src = back.replace("-1e9N*mm 1e9N*mm", &format!("-{limit:.12}N*mm {limit:.12}N*mm"));
        claims_at_moment(&src, 0.02).into_iter().find(|x| x.0 == "effort-limits:root/a/rotor").expect("the rotor's claim").1
    };
    assert!((3561.59182 - e).abs() < b, "{e} +- {b}");
    for (limit, status) in
        [(3561.59182, Status::Unknown), (e - 0.5 * b, Status::Unknown), (e + 0.5 * b, Status::Unknown), (e - 2.0 * b, Status::Fails), (e + 2.0 * b, Status::Holds)]
    {
        assert_eq!(rated(limit), status, "rated {limit} against {e} +- {b}");
    }
    for p in ["50N", "1e6N", "1e10N", "1e13N", "1e14N", "1e15N"] {
        for t0 in [p.to_string(), format!("(held {p})")] {
            for pull in ["-20N", "400N"] {
                sweep_moment_mass(&format!("routed_lump {t0} {pull}"), &src(&t0, pull), &[0.0, 0.02, 0.05, 0.15], 8);
            }
        }
    }
    for p in ["50N", "1e10N", "1e13N"] {
        for pull in ["-20N", "400N"] {
            let off = src(p, pull)
                .replace("(vec 600 R 0)", "(vec 600 (+ R 0.01) 0)")
                .replace("(slide x s))", "(slide x s) (effort-limits -1e9N 1e9N))")
                .replace(" (effort-limits -1e9N*mm 1e9N*mm))", ")")
                .replace(
                    "  (relate rotor idler/w",
                    "  (instance sp disc (at (move 0 200 0)) (turn z (rad->deg (/ s R))))\n  (relate rotor sp (belt-drive R R 50N 0.9))\n  (relate rotor idler/w",
                )
                + "\n(load spl root/a/sp (torque 0 0 300N*mm))";
            sweep_moment_mass(&format!("off-tangent {p} {pull}"), &off, &[0.0, 0.02, 0.05, 0.15], 8);
        }
    }
}

#[test]
fn two_stages_worst_is_at_least_its_exact_compound() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body wheel (shape (gear 40)) (attr density 7.85g/cm3))
(assembly idle (instance w wheel) (instance p pinion (at (move 0 0 20))))
(assembly (two (a 0))
  (instance m pinion (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance i idle (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
  (instance o wheel (at (move 60 60 20)) (turn z (mesh-turn 20 40 90 (mesh-turn 20 40 0 a))))
  (relate m i/w (gear-mesh 20 40 2 20 0 0.7))
  (relate i/p o (gear-mesh 20 40 2 20 0 0.95)))
(assembly root (instance g (two (* 120 (sin (* 540deg/s t))))))
(load drag root/g/o (torque 0 0 200N*mm))"#;
    let worst = model(src).at_once(0.1).worst[0];
    assert!(worst >= 0.5037593984962409, "{worst}");
}

#[test]
fn a_span_the_masses_may_push_leaves_its_effort_unbounded() {
    let src = r#"(import "std") (gravity 0 9.81m/s2 0) (t-span 0 1s)
(body drum (shape (cylinder-z 10 10)) (attr density 7.85g/cm3))
(body block (shape (cylinder-z 11.3 20)) (attr density 7.85g/cm3))
(assembly (hoist (a 0))
  (instance d drum (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance b block (at (move -10 50 0)) (slide y (* -10 (/ (* a pi) 180))))
  (relate d b (belt-span (vec (vec -10 0 0) (vec -10 50 0)) 0N 0.9)))
(assembly root (instance h (hoist (* 30 (sin (* 180deg/s t))))))
(require rx (value (nth (reaction root/h/d) 1) < 1e9N))"#;
    let t = 0.02;
    let trim = 1e-5 - model(src).at_once(t).tensions[0];
    let src = format!("{src}\n(load tune root/h/b (force 0 {trim:.17e}N 0))");
    let mut m = model(&src);
    let base = m.at_once(t);
    assert!(base.coupling.is_none() && (base.tensions[0] - 1e-5).abs() < 1e-9, "{:?} {:?}", base.coupling, base.tensions);
    assert!(any_source_pushes(&mut m, t), "a measure within its bounds pushes the span");
    assert_eq!(base.mass[0], f64::INFINITY);
    let claims = claims_at_moment(&src, t);
    for name in ["effort-limits:root/h/d", "rx"] {
        let claim = claims.iter().find(|x| x.0 == name).expect("the drum's claims");
        assert_eq!(claim.1, Status::Unknown, "{claim:?}");
    }
}
