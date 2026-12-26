use super::super::{claims_at_moment, doc, every_claim_at, model, near, reacting};
use super::{COUPLED_SCREW, effort_at, rack_train};
use ink_lang::claims::Status;

fn loaded_planet(sun_e: &str, ring_e: &str, planet: f64, carrier: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
        (body sun (shape (gear 20)) (attr density 1e-7g/mm3))
        (body planet (shape (gear 20)) (attr density 1e-7g/mm3))
        (body ring (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 1e-7g/mm3))
        (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 1e-7g/mm3))
        (assembly (pg (a 0))
          (instance s sun (at) (turn z a) (effort-limits -5000N*mm 5000N*mm))
          (instance r ring (at))
          (instance k arm (at) (turn z (/ a 4)))
          (instance p planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 (* 0.75 a))))
          (relate s p (gear-mesh 20 20 2 20 0 {sun_e}))
          (relate p r (gear-mesh 20 -60 2 20 0 {ring_e})))
        (assembly root (instance g (pg (* 360 (/ t 1s)))))
        (load spin root/g/p (torque 0 0 {planet}N*mm))
        (load drag root/g/k (torque 0 0 {carrier}N*mm))"#
    )
}

#[test]
fn a_rated_meshs_friction_loading_an_unrated_mesh_leaves_its_effort_unknown() {
    let src = loaded_planet("0.5", "", 1000.0, -2000.0);
    let m = model(&src);
    let ring = m.coupling_index("root/g/p", "root/g/r").expect("the ring's mesh");
    let lines = m.couplings()[ring].1.clone();
    let lossless = model(&loaded_planet("", "", 1000.0, -2000.0)).at(0.25);
    assert!(lossless.tensions[lines.clone()].iter().all(|t| *t == 0.0), "the ring's teeth unloaded, lossless: {:?}", lossless.tensions);
    let at = m.at(0.25);
    assert!(at.tensions[lines].iter().any(|t| *t > 10.0), "the sun's friction loads the ring's teeth: {:?}", at.tensions);
    assert!(m.unknown_losses(0, &at).contains(&"root/g/p~root/g/r (gear-mesh)"), "{:?}", m.unknown_losses(0, &at));
    let (status, why, _) = effort_at(&src, 0.25);
    assert!(status == Status::Unknown && why.contains("root/g/p~root/g/r (gear-mesh)") && why.contains("gives no efficiency"), "{status:?}: {why}");
    let (status, why, _) = effort_at(&loaded_planet("0.5", "0.5", 1000.0, -2000.0), 0.25);
    assert_ne!(status, Status::Unknown, "{why}");
}

fn belt_then_mesh(gear_e: &str, belt_e: &str, out: f64, trim: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
        (body rotor (shape (cylinder-z 4 30)) (attr density 1e-7g/mm3))
        (body disc (shape (cylinder-z 20 6)) (attr density 1e-7g/mm3))
        (body pinion (shape (gear 20)) (attr density 1e-7g/mm3))
        (assembly motor (instance rotor rotor) (instance pulley disc (at (move 0 0 40))))
        (assembly mid (instance p disc (at (move 0 0 40))) (instance g pinion (at (move 0 0 20))))
        (assembly (train (a 0))
          (instance d motor (at) (turn z a) (effort-limits -600N*mm 600N*mm))
          (instance i mid (at (move 100 0 0)) (turn z a))
          (instance o pinion (at (move 140 0 20)) (turn z (mesh-turn 20 20 0 a)))
          (relate d/pulley i/p (belt-drive 20 20 100N {belt_e}))
          (relate i/g o (gear-mesh 20 20 2 20 0 {gear_e})))
        (assembly root (instance tr (train (* 360 (/ t 1s)))))
        (load drag root/tr/o (torque 0 0 {out}N*mm))
        (load trim root/tr/i (torque 0 0 {trim}N*mm))"#
    )
}

#[test]
fn a_meshs_friction_through_an_unrated_belt_upstream_leaves_its_effort_unknown() {
    let src = belt_then_mesh("0.5", "", 500.0, 500.0);
    let m = model(&src);
    let belt = m.coupling_index("root/tr/d/pulley", "root/tr/i/p").expect("the belt");
    let at = m.at(0.25);
    let lines = m.couplings()[belt].1.clone();
    near((at.tensions[lines.start] - at.tensions[lines.start + 1]).abs() * 20.0, 500.0, 1e-6, "the belt's moment with the mesh's friction");
    let (status, why, _) = effort_at(&src, 0.25);
    assert!(status == Status::Unknown && why.contains("root/tr/d/pulley~root/tr/i/p (belt-drive)") && why.contains("gives no efficiency"), "{status:?}: {why}");
    let (status, why, value) = effort_at(&belt_then_mesh("0.5", "0.5", 500.0, 500.0), 0.25);
    assert!(status == Status::Fails && (value + 400.0).abs() < 1e-6, "{status:?} {value}: {why}");
}

const HOIST: &str = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
        (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
        (body disc (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
        (body drum (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
        (body cart (shape (subtract (box 20 20 6) (move (cylinder-z 3 10) 4 0 0))) (attr density 7.85g/cm3))
        (assembly motor (instance rotor rotor) (instance pulley disc (at (move 0 0 40))))
        (assembly shaft (instance pulley disc (at (move 0 0 40))) (instance drum drum))
        (assembly (hoist (a 0))
          (instance m motor (at) (turn z a) (effort-limits -1000N*mm 1000N*mm))
          (instance s shaft (at (move 100 0 0)) (turn z a))
          (instance up cart (at (move 110 -100 0)) (slide y (* 10 (/ (* a pi) 180))))
          (instance down cart (at (move 90 -100 0)) (slide y (* -10 (/ (* a pi) 180))))
          (relate m/pulley s/pulley (belt-drive 20 20 100N))
          (relate s/drum up (cord 10 1))
          (relate s/drum down (cord -10 1)))
        (assembly root (instance h (hoist (* 36 (/ t 1s)))))"#;

#[test]
fn an_unrated_belt_its_measures_may_load_leaves_its_effort_unknown() {
    let src = HOIST;
    let m = model(src);
    let at = m.at(0.25);
    let belt = m.coupling_index("root/h/m/pulley", "root/h/s/pulley").expect("the belt");
    let lines = m.couplings()[belt].1.clone();
    assert_eq!(at.tensions[lines.start], at.tensions[lines.start + 1], "the spans read alike: {:?}", at.tensions);
    assert!(at.mass_t[lines].iter().all(|t| *t > 1e-4), "the carts' measures move them: {:?}", at.mass_t);
    let (status, why, _) = effort_at(src, 0.25);
    assert!(status == Status::Unknown && why.contains("gives no efficiency"), "{status:?}: {why}");
    let (status, why, _) = effort_at(&src.replace("(belt-drive 20 20 100N)", "(belt-drive 20 20 100N 0.9)"), 0.25);
    assert_eq!(status, Status::Holds, "{why}");
}

#[test]
fn an_unrated_belt_is_not_idle_by_its_rounding() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
        (body disc (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
        (assembly motor (instance rotor rotor) (instance pulley disc (at (move 0 0 40))))
        (assembly (drive (a 0))
          (instance m motor (at) (turn z a) (effort-limits -1000N*mm 1000N*mm))
          (instance s disc (at (move 100 0 40)) (turn z a))
          (relate m/pulley s (belt-drive 20 20 100N)))
        (assembly root (instance d (drive (* 360 (/ t 1s)))))"#;
    let m = model(src);
    for t in [0.0, 0.0032258, 0.01, 0.25, 0.5] {
        let at = m.at(t);
        assert!(!at.lossless.is_empty(), "{t}: read idle at {:?}", at.tensions);
        let (status, why, _) = effort_at(src, t);
        assert!(status == Status::Unknown && why.contains("gives no efficiency"), "{t}: {status:?}: {why}");
        let (status, why, _) = effort_at(&src.replace("100N)))", "100N 0.9)))"), t);
        assert_eq!(status, Status::Holds, "{t}: {why}");
    }
}

#[test]
fn an_unrated_mesh_reached_through_another_stage_by_a_rounding_is_not_idle() {
    for loads in [&[1e18, 50.0, -1e18][..], &[100.0, -100.0]] {
        let src = rack_train("", "0.5", loads);
        let m = model(&src);
        let at = m.at(0.25);
        assert!(!at.lossless.is_empty(), "{loads:?}: read idle at {:?}", at.tensions);
        let ours = |src: &str| claims_at_moment(src, 0.25).into_iter().filter(|c| c.0.starts_with("effort-limits") || c.0 == "tooth" || c.0 == "rx").collect::<Vec<_>>();
        let c = ours(&src);
        assert_eq!(c.len(), 3, "{c:?}");
        for c in c {
            assert!(c.1 == Status::Unknown && c.2.contains("gives no efficiency"), "{loads:?}: {c:?}");
        }
        for c in ours(&rack_train("0.5", "0.5", loads)) {
            assert!(!c.2.contains("efficiency"), "{loads:?}: {c:?}");
        }
    }
}

fn unseparated_rack(arm_density: &str, limit: &str, e: &str, tail: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 7.85g/cm3))
        (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -100 100) (- -4 y))) (attr density 7.85g/cm3))
        (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density {arm_density}))
        (assembly (train (a 0))
          (instance m pinion (at (move 0 10 0)) (turn z a) (effort-limits -{limit}N*mm {limit}N*mm))
          (instance r rack (at) (slide x (* (/ (* pi 20) 360) a)))
          (instance free arm (at (move 0 100 0) (rot-z a)))
          (relate m r (rack-mesh 20 1 20 0 {e})))
        (assembly root (instance tr (train (* 90 (/ t 1s)))))
        {tail}"#
    )
}

#[test]
fn an_unrated_mesh_an_unseparated_body_may_load_is_not_idle() {
    let src = |e: &str| unseparated_rack("1g/cm3", "1000", e, "(load drag root/tr/free (torque 0 0 -500N*mm))");
    let (status, why, _) = effort_at(&src("0.5"), 0.25);
    assert_eq!(status, Status::Unknown, "rated: {why}");
    let (status, why, _) = effort_at(&src(""), 0.25);
    assert!(status == Status::Unknown && why.contains("gives no efficiency"), "unrated: {status:?}: {why}");
}

#[test]
fn an_unseparated_load_between_two_large_ones_still_loads_its_mesh() {
    let tail = r#"(load l0 root/tr/m (torque 0 0 1e20N*mm))
        (load drag root/tr/free (torque 0 0 -500N*mm))
        (load l2 root/tr/m (torque 0 0 -1e20N*mm))
        (require tooth (value (max (nth (tension root/tr/m root/tr/r) 0) (nth (tension root/tr/m root/tr/r) 1)) > -1e9N))"#;
    let src = |e: &str| unseparated_rack("0g/cm3", "1e15", e, tail);
    let unrated = src("");
    let at = model(&unrated).at(0.25);
    assert!(!at.lossless.is_empty(), "read idle at {:?}", at.tensions);
    let ours = claims_at_moment(&unrated, 0.25).into_iter().filter(|c| c.0.starts_with("effort-limits") || c.0 == "tooth").collect::<Vec<_>>();
    assert_eq!(ours.len(), 2, "{ours:?}");
    for c in ours {
        assert!(c.1 == Status::Unknown && c.2.contains("gives no efficiency"), "{c:?}");
    }
    let at = model(&src("0.5")).at(0.25);
    assert!(at.loss_bound.iter().all(|b| *b > 0.0), "{:?}", at.loss_bound);
}

#[test]
fn an_unseparated_load_cancelling_to_its_rounding_still_loads_its_mesh() {
    let src = unseparated_rack("0g/cm3", "1e15", "", "(load c root/tr/free (force 0 10N 0) (torque 0 0 -200N*mm) (at (move 20 100 0)))");
    let m = model(&src);
    for t in [0.0, 0.25] {
        let at = m.at(t);
        assert!(!at.lossless.is_empty(), "{t}: read idle, apart {:?}", at.apart);
    }
}

#[test]
fn a_belt_between_wheels_carried_on_two_turning_arms_passes_their_power() {
    let src = |e: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 1g/cm3))
            (body disc (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
            (assembly (pair (a 0))
              (instance c1 arm (at) (turn z a) (effort-limits -5000N*mm 5000N*mm))
              (instance c2 arm (at (move 100 0 0)) (turn z a))
              (instance w1 disc (at (move 40 0 0) (frame-of c1)) (turn z (* 0 a)))
              (instance w2 disc (at (move 40 0 0) (frame-of c2)) (turn z (* 0 a)))
              (relate w1 w2 (belt-drive 10 10 100N {e})))
            (assembly root (instance p (pair (* 90 (/ t 1s)))))
            (load drag root/p/c2 (torque 0 0 -1000N*mm))"#
        )
    };
    for (e, says) in [("", "gives no efficiency"), ("0.5", "no one carrier's frame")] {
        let s = src(e);
        let m = model(&s);
        let at = m.at(0.25);
        assert_eq!(at.lossless, [0], "{e}: {:?}", at.tensions);
        let (status, why, _) = effort_at(&s, 0.25);
        assert!(status == Status::Unknown && why.contains(says), "{e}: {status:?}: {why}");
    }
}

#[test]
fn an_effort_within_its_loads_rounding_of_a_limit_is_undecided() {
    let limits = |loads: &[f64], l: &str| rack_train("0.5", "0.5", loads).replace("(effort-limits -1000N*mm 1000N*mm)", l);
    let claim = |src: &str| claims_at_moment(src, 0.25).into_iter().find(|c| c.0 == "effort-limits:root/tr/m").expect("the motor's claim");
    for l in ["(effort-limits -10N*mm 10N*mm)", "(effort-limits 0N*mm 0N*mm)"] {
        let src = limits(&[1e18, 50.0, -1e18], l);
        let c = claim(&src);
        assert!(c.1 == Status::Unknown && c.2.contains("only within rounding"), "{l}: {c:?}");
        let m = model(&src);
        assert_eq!(m.effort_within(0, &m.read(0.25), 0.0), None, "{l}");
        assert!(m.point_effort(0, 0.25, 0.0).is_err(), "{l}");
        assert_eq!(claim(&limits(&[50.0], l)).1, Status::Fails, "{l}");
    }
    assert_eq!(claim(&limits(&[1e18, 50.0, -1e18], "(effort-limits -1e11N*mm 1e11N*mm)")).1, Status::Holds);
}

#[test]
fn a_balances_rounding_reaches_the_effort_through_the_loss_it_moves() {
    let src = |pair: bool, l: &str| {
        let pair = if pair { "(load a root/tr/o (force 0 1e18N 0)) (load b root/tr/o (force 0 -1e18N 0))" } else { "" };
        format!("{} {pair}", rack_train("0.5", "0.5", &[50.0]).replace("(effort-limits -1000N*mm 1000N*mm)", l))
    };
    let claim = |src: &str| claims_at_moment(src, 0.25).into_iter().find(|c| c.0 == "effort-limits:root/tr/m").expect("the motor's claim");
    let m = model(&src(true, "(effort-limits -60N*mm -20N*mm)"));
    let at = m.at(0.25);
    assert!(
        at.tension_noise.iter().any(|n| *n > 1e9) && m.effort_band(0, &at) > 1e9 && at.rounding(0) < 1e-3,
        "{:?} {} {}",
        at.tension_noise,
        m.effort_band(0, &at),
        at.rounding(0)
    );
    for (l, alone) in [("(effort-limits -60N*mm -20N*mm)", Status::Fails), ("(effort-limits -20N*mm 60N*mm)", Status::Holds)] {
        let c = claim(&src(true, l));
        assert!(c.1 == Status::Unknown && c.2.contains("rounding"), "{l}: {c:?}");
        assert_eq!(claim(&src(false, l)).1, alone, "{l}");
    }
}

#[test]
fn an_rms_effort_carries_its_loads_rounding() {
    let src = |loads: &[f64]| format!("{} (require quiet (value (effort-rms root/tr/m) < 1N*mm))", rack_train("0.5", "0.5", loads));
    let (rms, band) = model(&src(&[1e18, 50.0, -1e18])).rms(0, (0.0, 1.0)).unwrap();
    assert!(rms < 1.0 && band > 1e9, "{rms} {band}");
    let quiet = |src: &str| every_claim_at(src, &[]).into_iter().find(|c| c.0 == "quiet").expect("the claim").1;
    assert_eq!(quiet(&src(&[1e18, 50.0, -1e18])), Status::Unknown);
    assert_eq!(quiet(&src(&[50.0])), Status::Fails);
}

/// A pair of 1e11 N: its rounding, some 2e-5 N mm through the meshes' losses, is hundreds of times the balance's own. At
/// 1e12 N it moves the balance's root at t = 0 past where a mesh's loss turns with the power's direction, which no
/// acceleration then balances to its own rounding: the step is refused, not misread.
#[test]
fn a_balances_rounding_stays_out_of_a_simulations_balance() {
    let src = |pair: bool| {
        let pair = if pair { "(load a root/tr/o (force 0 1e11N 0)) (load b root/tr/o (force 0 -1e11N 0))" } else { "" };
        format!("{} {pair} (command root/tr/m 0)", rack_train("0.5", "0.5", &[-50.0]).replace("(instance tr (train (* 90 (/ t 1s))))", "(instance tr (train (simulate 0 90)))"))
    };
    let (alone, paired) = (model(&src(false)), model(&src(true)));
    for t in [0.1, 0.25, 0.5] {
        let (a, p) = (alone.at(t), paired.at(t));
        assert!(p.unsolved.is_none() && a.unsolved.is_none(), "{t}: {:?} {:?}", a.unsolved, p.unsolved);
        assert!(p.rounding(0) < 1e-6 && p.f[0].abs() <= 16.0 * p.rounding(0), "{t}: {} against {}", p.f[0], p.rounding(0));
        for i in 0..2 {
            near(p.q[0][i], a.q[0][i], 1e-4 * a.q[0][i].abs(), &format!("{t}: the coordinate's {i}"));
        }
    }
}

fn one_way_hoist(instances: &str, tail: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body drum (shape (cylinder-z 10 10)) (attr density 7.85g/cm3))
(body block (shape (box 20 20 20)) (attr density 7.85g/cm3))
(assembly (hoist (a 0))
  (instance d drum (at) (turn z a) (effort-limits -1e12N*mm 1e12N*mm))
  (instance b block (at (move 10 -50 0)) (slide y (* 10 (/ (* a pi) 180))))
  (relate d b (belt-span (vec (vec 10 0 0) (vec 10 -50 0)) 0N 0.9)))
(assembly root {instances})
{tail}"#
    )
}

#[test]
fn a_span_is_checked_against_the_assembled_drum() {
    let src = one_way_hoist("(instance h (hoist (* 30 (/ t 1s))))", "")
        .replace("(assembly (hoist", "(assembly pair (instance l drum (at (move 0 0 -5))) (instance r drum (at (move 0 0 5))))\n(assembly (hoist")
        .replace("(instance d drum", "(instance d pair");
    // The two copies span -10..0 and 0..10 mm. Only the second reaches the line at 8 mm.
    let check = |z| {
        let at = src.replace("(vec 10 0 0) (vec 10 -50 0)", &format!("(vec 10 0 {z}) (vec 10 -50 {z})"));
        reacting(&at, &[], false)
    };
    check(8).unwrap();
    let err = check(12).err().expect("the line clears both halves");
    assert!(err.message.contains("meets root/h/d 12.000") && err.message.contains("beside the wheel"), "{}", err.message);
}

#[test]
fn a_balances_rounding_reaching_a_one_way_line_past_0_is_a_push() {
    let src = |loads: &[f64]| {
        let loads: String = loads.iter().enumerate().map(|(i, x)| format!("(load l{i} root/h/b (force 0 {x}N 0))\n")).collect();
        one_way_hoist("(instance h (hoist (* 30 (/ t 1s))))", &loads)
    };
    let claim = |src: &str| claims_at_moment(src, 0.5).into_iter().find(|c| c.0 == "effort-limits:root/h/d").expect("the drum's claim");
    let pushes = claim(&src(&[49.0]));
    assert!(pushes.1 == Status::Unknown && pushes.2.contains("to push"), "{pushes:?}");
    let c = claim(&src(&[-1e18, 50.0, 1e18, -1.0]));
    assert!(c.1 == Status::Unknown && c.2.contains("one-way line"), "{c:?}");
    assert_eq!(claim(&src(&[-49.0])).1, Status::Holds);
}

#[test]
fn a_line_that_may_push_leaves_another_trains_drives_alone() {
    let src = one_way_hoist(
        "(instance h (hoist (* 30 (/ t 1s)))) (instance g (hoist (* 30 (/ t 1s))))",
        "(load l0 root/h/b (force 0 -1e18N 0)) (load l1 root/h/b (force 0 50N 0))\n(load l2 root/h/b (force 0 1e18N 0)) (load l3 root/h/b (force 0 -1N 0))\n(load pull root/g/b (force 0 -49N 0))",
    );
    let c = claims_at_moment(&src, 0.5);
    let claim = |path: &str| c.iter().find(|c| c.0 == format!("effort-limits:{path}")).expect("its claim");
    let (h, g) = (claim("root/h/d"), claim("root/g/d"));
    assert!(h.1 == Status::Unknown && h.2.contains("one-way line"), "{h:?}");
    assert!(g.1 == Status::Holds && (g.3 - (1e12 - 544.444444)).abs() < 1e-2, "{g:?}");
    let m = model(&src);
    let at = m.at(0.5);
    let a = m.actuators.iter().position(|x| x.path.ends_with("g/d")).expect("the second drum");
    let band = m.effort_band(a, &at);
    assert!((at.effort[a].abs() - 544.444444).abs() < 1e-5, "{}", at.effort[a]);
    assert!(band.is_finite() && band < 1e-3, "{band}");
    let pushes = m.actuators.iter().position(|x| x.path.ends_with("h/d")).expect("the first drum");
    assert!(m.effort_band(pushes, &at).is_infinite());
}

#[test]
fn an_unbounded_rounding_along_one_coordinate_leaves_another_drives_alone() {
    let src = r#"(import "std") (gravity 0 0 0)
        (body block (shape (box 100 100 100)) (attr mass 1kg))
        (assembly (pair (x 0) (a 0))
          (instance s block (at) (slide x x) (effort-limits -100N 100N))
          (instance w block (at (move 100 0 0)) (turn z a) (effort-limits -100N*mm 100N*mm)))
        (assembly root (instance p (pair 0 0)))
        (load big root/p/s (force 1e308N 0 0)) (load back root/p/s (force -1e308N 0 0))
        (load turn root/p/w (torque 0 0 50N*mm))"#;
    let m = model(src);
    let at = m.at(0.0);
    assert!(at.unpowered.iter().all(Option::is_none), "{:?}", at.unpowered);
    assert_eq!(m.effort_band(0, &at), f64::INFINITY);
    let w = m.point_effort(1, 0.0, 0.0).expect("the turn's effort decided");
    assert!(w.holds && w.effort == -50.0 && w.band < 1e-6, "{w:?}");
}

#[test]
fn a_reaction_carries_what_a_balances_rounding_moves_the_frictions_by() {
    let src = |pair: bool, rx: &str, tooth: &str| {
        let pair = if pair { "(load a root/tr/o (force 0 1e18N 0)) (load b root/tr/o (force 0 -1e18N 0))" } else { "" };
        let rated = rack_train("0.5", "0.5", &[50.0])
            .replace("(value (nth rm 0) > -1e9N)", &format!("(value (nth rm 0) {rx})"))
            .replace("(nth (tension root/tr/m root/tr/r) 1)) > -1e9N)", &format!("(nth (tension root/tr/m root/tr/r) 1)) {tooth})"));
        format!("{rated} {pair}")
    };
    let of = |src: &str| claims_at_moment(src, 0.25).into_iter().filter(|c| c.0 == "rx" || c.0 == "tooth").map(|c| (c.0, c.1)).collect::<Vec<_>>();
    let alone = |rx: &str, tooth: &str| of(&src(false, rx, tooth));
    assert_eq!(alone("> -2N", "< 2N"), [("tooth".to_string(), Status::Fails), ("rx".to_string(), Status::Fails)]);
    // Both of the rack's meshes carry what passes to it, 50 / 10 x 0.5 N along it: 2.66 N on the line of action.
    assert_eq!(alone("> -3N", "< 3N"), [("tooth".to_string(), Status::Holds), ("rx".to_string(), Status::Holds)]);
    for c in claims_at_moment(&src(true, "> -2N", "< 2N"), 0.25).into_iter().filter(|c| c.0 == "rx" || c.0 == "tooth") {
        assert!(c.1 == Status::Unknown && c.2.contains("band either way"), "{c:?}");
    }
}

#[test]
fn a_held_pose_with_carried_belts_keeps_its_coordinates_and_tensions() {
    let corexy = |args: &str| {
        format!(
            r#"(import "std")
            (import "../tests/fixtures/dynamics/corexy.ink" as c)
            (gravity 0 0 -9.81m/s2)
            (assembly root (instance xy (c.corexy {args})))
            (def ra (reaction root/xy/motorA/rotor))
            (def rb (reaction root/xy/motorB/rotor))
            (def pull (* (sqrt 2) 15lbf))
            (require motor-A-shaft (value (abs (- (len2 (nth ra 0) (nth ra 1)) pull)) < 1e-4N))
            (require motor-B-shaft (value (abs (- (len2 (nth rb 0) (nth rb 1)) pull)) < 1e-4N))
            (require span-tension (value (abs (- (nth (tension root/xy/outA root/xy/pulleyA) 0) 15lbf)) < 1e-4N))"#
        )
    };
    let held_src = corexy("40 -30");
    let m = model(&held_src);
    assert_eq!(m.coords.len(), 2, "x and y recognized as coordinates: {:?}", m.coords.iter().map(|c| &c.name).collect::<Vec<_>>());
    assert!(m.coords.iter().all(|c| !c.moves()), "held pose does not move");
    assert!(m.actuators.iter().all(|a| a.leaves_out.is_empty()), "no belt left out: {:?}", m.actuators.iter().map(|a| &a.leaves_out).collect::<Vec<_>>());
    for c in claims_at_moment(&held_src, 0.0) {
        assert_eq!(c.1, Status::Holds, "held CoreXY claim failed: {c:?}");
    }
    let steady_src = corexy("(+ 40 (* 10 (/ t 1s))) (+ -30 (* 5 (/ t 1s)))");
    let (mut h, s) = (model(&held_src), model(&steady_src));
    let (ha, sa) = (h.at(0.0), s.at(0.0));
    assert_eq!(ha.tensions.len(), sa.tensions.len());
    for (a, b) in ha.tensions.iter().zip(&sa.tensions) {
        near(*a, *b, 1e-6, "held vs steady belt tension");
    }
    assert!(h.carried.iter().any(|(l, mass)| l.ends_with("beltA") && *mass > 0.0), "beltA carried: {:?}", h.carried);
    assert!(h.carried.iter().any(|(l, mass)| l.ends_with("beltB") && *mass > 0.0), "beltB carried: {:?}", h.carried);
    let gm_both = ha.gm.clone();
    near(gm_both[0][0], sa.gm[0][0], 1e-6 * sa.gm[0][0], "held vs steady x generalized inertia");
    near(gm_both[1][1], sa.gm[1][1], 1e-6 * sa.gm[1][1], "held vs steady y generalized inertia");
    let belt_a = h.carried.iter().find(|(l, _)| l.ends_with("beltA")).unwrap().0.clone();
    let belt_b = h.carried.iter().find(|(l, _)| l.ends_with("beltB")).unwrap().0.clone();
    let ma = h.strip(&belt_a).0;
    h.set_strip_mass(&belt_a, 0.0);
    let gm_no_a = h.at_once(0.0).gm;
    assert!(gm_no_a[0][0] < gm_both[0][0] && gm_no_a[1][1] < gm_both[1][1], "beltA must contribute to held generalized inertia: {gm_no_a:?} vs {gm_both:?}");
    h.set_strip_mass(&belt_a, ma);
    h.set_strip_mass(&belt_b, 0.0);
    let gm_no_b = h.at_once(0.0).gm;
    assert!(gm_no_b[0][0] < gm_both[0][0] && gm_no_b[1][1] < gm_both[1][1], "beltB must contribute to held generalized inertia: {gm_no_b:?} vs {gm_both:?}");
    let cancelling_src = r#"(import "std") (gravity 0 0 -9.81m/s2)
        (fn route (e)
          (path (vec (path-line (vec e 0 0) (vec 100 0 0))
                     (path-line (vec 100 0 0) (vec 100 100 0))
                     (path-line (vec -100 0 0) (vec e 0 0)))
                (vec 0 0 1)))
        (body (belt (e 0))
          (shape (path-sweep (max (- (abs x) 0.5) (- (abs y) 3)) (route e)))
          (attr carried (carried (max (- (abs y) 0.5) (- (abs z) 3)) (route e) (path-length (route e)) 0))
          (attr density 1.2g/cm3))
        (body block (shape (box 10 10 10)) (attr density 2.7g/cm3))
        (assembly (rig (e 0))
          (instance b (belt e))
          (instance c block (at) (slide x e) (effort-limits -100N 100N)))
        (assembly root (instance r (rig 10)))"#;
    let mc = model(cancelling_src);
    assert_eq!(mc.coords.len(), 1, "fixed-length carried route reading e keeps its coordinate");
    assert!(mc.actuators[0].leaves_out.is_empty(), "{:?}", mc.actuators[0].leaves_out);
    let carried_rig = |preamble: &str, profile: &str, length: &str, arg: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) {preamble}
            (fn seg (e) (path (vec (path-line (vec 0 0 0) (vec (+ 100 e) 0 0))) (vec 0 0 1)))
            (body (belt (e 0))
              (shape (path-sweep (max (- (abs x) 0.5) (- (abs y) 3)) (seg e)))
              (attr carried (carried {profile} (seg e) {length} 0))
              (attr density 1.2g/cm3))
            (body block (shape (box 10 10 10)) (attr density 2.7g/cm3))
            (assembly (rig (e 0))
              (instance b (belt e))
              (instance c block (at) (slide x e) (effort-limits -100N 100N)))
            (assembly root (instance r (rig {arg})))"#
        )
    };
    let negative_case_with = |label: &str, preamble: &str, profile: &str, length: &str, arg: &str| {
        let m = model(&carried_rig(preamble, profile, length, arg));
        assert!(m.coords.is_empty(), "{label}: must stay a size, not a coordinate");
        assert!(m.actuators[0].leaves_out[0].starts_with("root/r/b"), "{label}: {:?}", m.actuators[0].leaves_out);
    };
    let negative_case = |label: &str, profile: &str, length: &str, arg: &str| negative_case_with(label, "", profile, length, arg);
    let fixed_profile = "(max (- (abs y) 0.5) (- (abs z) 3))";
    negative_case("linear length", fixed_profile, "(+ 100 e)", "20");
    negative_case("tiny nonzero slope", fixed_profile, "(+ 100 (* 1e-11 e))", "0");
    negative_case("quadratic stationary point 100 + e^2 at e=0", fixed_profile, "(+ 100 (* e e))", "0");
    negative_case("cubic stationary point 100 + e^3 at e=0", fixed_profile, "(+ 100 (* e e e))", "0");
    negative_case("abs kink 100 + abs(e) at e=0", fixed_profile, "(+ 100 (abs e))", "0");
    negative_case("atan2 branch cut jump 100 + atan2(e, -1) - atan2(-e, 1) at e=0", fixed_profile, "(- (+ 100 (atan2 e -1)) (atan2 (neg e) 1))", "0");
    negative_case("select with flat branch at e=0", fixed_profile, "(select (- e 10) 100 (+ 100 e))", "0");
    negative_case_with("time-dependent slope vanishing at t=0 and t=0.5", "(t-span 0 1s)", fixed_profile, "(+ 100 (* e (/ t 1s) (- (/ t 1s) 0.5)))", "0");
    negative_case_with("ranged-parameter slope 100 + e * p with tol p in [-1, 1]", "(param p 0 (tol -1 1))", fixed_profile, "(+ 100 (* e p))", "0");
    negative_case_with("ranged-parameter slope 100 + e * (p + 1) with (ranged -1 1)", "(def p (ranged -1 1))", fixed_profile, "(+ 100 (* e (+ p 1)))", "0");
    {
        let src = carried_rig("(param p 0)", fixed_profile, "(+ 100 (* e p))", "0");
        let d = doc(&src).reloader().unwrap().with_coordinates("root").unwrap();
        let p_idx = d.param_index("p").unwrap() as u32;
        let ctx = d.pose(&[], 0.0).unwrap().each(&d, &[]).0;
        let mut view = ink_lang::view::ModelView::new(d, ctx.with_band(p_idx, (-1.0, 1.0)));
        let m = crate::Model::compile(&mut view, "root", [0.0, 0.0, -9.81], &[], false).unwrap();
        assert!(m.coords.is_empty(), "ctx.p_spans ranged-parameter slope 100 + e * p must stay a size");
        assert!(m.actuators[0].leaves_out[0].starts_with("root/r/b"), "{:?}", m.actuators[0].leaves_out);
    }
    {
        let src = carried_rig("(t-span 0 1s)", fixed_profile, "(+ 100 (* e (max 0 (- (/ t 1s) 1.5))))", "0");
        let d = doc(&src).reloader().unwrap().with_coordinates("root").unwrap();
        let mut view = d.pose(&[], 2.0).unwrap().view(d);
        let m = crate::Model::compile(&mut view, "root", [0.0, 0.0, -9.81], &[], false).unwrap();
        assert!(m.coords.is_empty(), "t = 2s outside (t-span 0 1s) with nonzero slope must stay a size");
        assert!(m.actuators[0].leaves_out[0].starts_with("root/r/b"), "{:?}", m.actuators[0].leaves_out);
    }
    negative_case("profile reading e", "(max (- (abs y) (+ 0.5 (* 0.01 e))) (- (abs z) 3))", "100", "0");
    negative_case("transitive solve feeding length", fixed_profile, "(let ((s1 (estimate-when 0 (- e -10) \"s1\"))) (+ 100 (estimate-when 0 (+ s1 1) \"s2\")))", "0");
    negative_case(
        "transitive solve feeding profile",
        "(let ((s1 (estimate-when 0 (- e -10) \"s1\"))) (max (- (abs y) (+ 0.5 (estimate-when 0 (+ s1 1) \"s2\"))) (- (abs z) 3)))",
        "100",
        "0",
    );
}

#[test]
fn a_coupled_nuts_share_carries_its_thrusts_band() {
    let src = |pair: &str| {
        format!(
            r#"{COUPLED_SCREW}
        {pair}
        (def s (reaction root/x/c (by root/x/c root/x/n)))
        (require thrust (value (nth (nth s 1) 2) > -1e9N))"#
        )
    };
    let pair = "(load up root/x/block (force 1e15N 0 0)) (load down root/x/block (force -1e15N 0 0))";
    let d = doc(&src(pair));
    let ctx = d.pose(&[], 0.25).unwrap().each(&d, &[]).0;
    let s = d.solves.iter().find(|s| s.owns.len() == 12).expect("the split");
    let p = d.ext[s.ext].form.provider(&d).unwrap();
    let error = p.error(&ctx.params, 0.25).expect("a band");
    let model = reacting(&src(pair), &["root/x/c"], true).unwrap();
    let m = model.at(0.25);
    let (rounding, _) = model.coupled_band("root/x/n", &m, model.span);
    assert!(rounding > 1.0 && error[8] >= rounding, "{error:?}, its thrust's {rounding}");
}

#[test]
fn a_tiny_lines_size_is_in_its_reactions_rounding() {
    let src = rack_train("0.5", "0.5", &[1e-200]);
    let model = reacting(&src, &["root/tr/m"], true).unwrap();
    let at = model.at(0.25);
    let r = model.reactions.iter().position(|r| r.path == "root/tr/m").unwrap();
    let pull = model.coupled_on("root/tr/m", &at).expect("its mesh pulls it").0;
    let pull = pull[0].abs().hypot(pull[1]).hypot(pull[2]);
    assert!(pull > 1e-205 && pull < 1e-195, "{pull}");
    assert!(at.reactions[r].rounding().0 > 0.0, "{:?}", at.reactions[r].rounding());
}
