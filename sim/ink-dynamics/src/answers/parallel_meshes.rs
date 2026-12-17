//! Planets in parallel between a sun and a ring: how their meshes share the torque rests on their stiffness, which no model
//! gives, but at an efficiency of 1 the power the sun puts in is what reaches the carrier, so the motor's effort is found.
use super::model;
use crate::Model;

/// A 4:1 planetary, the ring fixed (`ring` its joint), two planets on the carrier: the sun at 360 deg/s, a 400 N mm drag on
/// the carrier. `beside` adds an independent shaft-coupled pair, which keeps the mechanism from being refused as a whole.
fn planetary(eff: &str, ring: &str, beside: bool) -> String {
    let pair = if beside {
        r#"(assembly (plain (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance drum rotor (at (move 0 0 50)) (turn z a))
  (relate rotor drum (shaft-coupling)))
(assembly root (instance g (pg (* 360 (/ t 1s)))) (instance p (plain (* 500 (/ t 1s) (/ t 1s))) (at (move 300 0 0))))"#
    } else {
        "(assembly root (instance g (pg (* 360 (/ t 1s)))))"
    };
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body sun (shape (gear 20)) (attr density 7.85g/cm3))
(body planet (shape (gear 20)) (attr density 7.85g/cm3))
(body ring (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 7.85g/cm3))
(body arm (shape (move (box 100 8 4) 0 0 -10)) (attr density 2.7g/cm3))
(body rotor (shape (move (box 24 24 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(assembly (pg (a 0))
  (instance s sun (at) (turn z a) (effort-limits -5000N*mm 5000N*mm))
  (instance r ring (at) {ring})
  (instance k arm (at) (turn z (/ a 4)))
  (instance p0 planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 (* 0.75 a))))
  (instance p1 planet (at (move 40 0 0) (rot-z 180) (frame-of k)) (turn z (- (mesh-turn 20 20 180 (* 0.75 a)) 180)))
  (for i (range 2)
    (relate s p$i (gear-mesh 20 20 2 20 0 {eff}))
    (relate p$i r (gear-mesh 20 -60 2 20 0 {eff}))))
{pair}
(load drag root/g/k (torque 0 0 -400N*mm))"#
    )
}

fn actuator(m: &Model, path: &str) -> usize {
    m.actuators.iter().position(|a| a.path == path).unwrap_or_else(|| panic!("{path}"))
}

/// The sun's effort and both refusals of it, and the shaft pair's refusals where it is there.
fn sun(src: &str) -> (Model, crate::Moment, usize) {
    let m = model(src);
    let now = m.at_once(0.25);
    let s = actuator(&m, "root/g/s");
    if src.contains("(plain") {
        let p = actuator(&m, "root/p/rotor");
        assert_eq!((m.refusal(p, &now), m.refusal_lossless(p, &now)), (None, None), "the independent pair is settled");
    }
    (m, now, s)
}

#[test]
fn lossless_planets_in_parallel_give_the_suns_effort_and_not_their_share() {
    for beside in [false, true] {
        let (m, now, s) = sun(&planetary("1", "", beside));
        assert_eq!(now.coupling.is_some(), !beside, "refused as a whole only alone: {:?}", now.coupling);
        assert_eq!((m.refusal(s, &now), m.refusal_lossless(s, &now)), (None, None), "beside {beside}");
        assert!((now.effort[s].abs() - 100.0).abs() < 1e-6, "the 400 N mm drag over the 4:1 ratio, beside {beside}: {}", now.effort[s]);
        let mesh = m.coupling_index("root/g/s", "root/g/p0").expect("a sun mesh");
        let why = m.tension_refusal(&now, mesh).expect("how the planets share is not found");
        assert!(why.contains("undetermined"), "{why}");
        let planet = m.reactions.iter().position(|r| r.path == "root/g/p0").expect("the planet's joint");
        assert!(m.reaction_refusal(planet, &now).is_some(), "the planet's reaction rests on its share, beside {beside}");
    }
}

#[test]
fn lossy_or_unbalanced_planets_in_parallel_leave_the_suns_effort_refused() {
    for beside in [false, true] {
        for (eff, ring) in [("0.9", ""), ("", ""), ("1", "(turn z 0)")] {
            let (m, now, s) = sun(&planetary(eff, ring, beside));
            for why in [m.refusal(s, &now), m.refusal_lossless(s, &now)] {
                let why = why.unwrap_or_else(|| panic!("{eff:?} {ring:?} beside {beside}: the sun's effort is not found"));
                if !ring.is_empty() {
                    assert!(why.contains("not met"), "{why}");
                }
            }
        }
    }
}

/// Three cords in parallel from a drum to a cart pushed up past its weight: they would have to push, and no tightening of
/// them all helps, so the drum's effort is refused, however they would share it.
#[test]
fn cords_in_parallel_asked_to_push_leave_the_drums_effort_refused() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body drum (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body cart (shape (box 20 20 6)) (attr density 7.85g/cm3))
(assembly (hoist (a 0))
  (instance d drum (at) (turn z a) (effort-limits -1000N*mm 1000N*mm))
  (instance c cart (at (move 10 -100 0)) (slide y (* 10 (/ (* a pi) 180))))
  (for i (range 3) (relate d c (cord 10 1))))
(assembly root (instance h (hoist (* 36 (/ t 1s)))))
(load lift root/h/c (force 0 50N 0))"#;
    let m = model(src);
    let now = m.at_once(0.25);
    let d = actuator(&m, "root/h/d");
    let why = now.coupling.as_deref().unwrap_or_default();
    assert!(why.contains("undetermined"), "refused for how they share, not for an earlier check: {why}");
    assert!(m.refusal(d, &now).is_some() && m.refusal_lossless(d, &now).is_some(), "{why}");
}
