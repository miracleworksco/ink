use super::super::{READ, claims_at_moment, model, near, values_at};
use super::frictions_do_their_loss;
use ink_lang::claims::Status;

fn carriage_idler(cart_lim: &str, rb: &str, eff: &str, v: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body cart (shape (box 60 40 10)) (attr density 1g/cm3))
        (body pul (shape (cylinder-z 10 6)) (attr density 1g/cm3))
        (body clamp (shape (move (box 10 10 6) -205 -10 0)) (attr density 1g/cm3))
        (assembly (axis (s 0))
          (instance clamp clamp (at))
          (instance cart cart (at (move 0 0 -20)) (slide x s) (effort-limits {cart_lim}))
          (instance idler pul (at (move 0 0 20) (frame-of cart)) (turn z (rad->deg (/ s (neg {rb})))))
          (relate clamp idler (belt-span (vec (vec -200 -10 0) (vec s -10 0)) 50N {eff})))
        (assembly root (instance a (axis (* {v} (/ t 1s)))))
        (load drag root/a/idler (torque 0 0 200N*mm))
        (require span (value (nth (tension root/a/clamp root/a/idler) 0) > -1e9N))"#
    )
}

#[test]
fn couplings_resting_at_an_instant_centre_answer() {
    let planet = |motion: &str, sun: &str, planet: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
            (body sun (shape (gear 20)) (attr density 7.85g/cm3))
            (body planet (shape (gear 20)) (attr density 7.85g/cm3))
            (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 2.7g/cm3))
            (assembly (pg (a 0) (c 0))
              (instance s sun (at) {sun})
              (instance k arm (at) (turn z c) (effort-limits -5000N*mm 5000N*mm))
              (instance p planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 {planet})))
              (relate s p (gear-mesh 20 20 2 20 0 0.98)))
            (assembly root (instance g (pg {motion})))
            (load drag root/g/p (torque 0 0 -500N*mm))
            (require tooth (value (max (nth (tension root/g/s root/g/p) 0) (nth (tension root/g/s root/g/p) 1)) > -1e9N))"#
        )
    };
    let tooth = |src: String| claims_at_moment(&src, 0.25).into_iter().find(|x| x.0 == "tooth").unwrap();
    let fn_ = 25.0 / 20f64.to_radians().cos();
    for (motion, sun, turn, passed) in
        [("(* 360 (/ t 1s)) (* 90 (/ t 1s))", "(turn z a) (effort-limits -5000N*mm 5000N*mm)", "(- a c)", 0.98), ("0 (* 90 (/ t 1s))", "", "(neg c)", 1.0)]
    {
        let t = tooth(planet(motion, sun, turn));
        assert!(t.1 == Status::Holds && (t.3 - passed * fn_).abs() < READ * fn_, "{motion}: {t:?}");
    }
    let roll = |rb: &str| claims_at_moment(&carriage_idler("-1e4N 1e4N", rb, "1", "100"), 0.25).into_iter().find(|x| x.0 == "span").unwrap();
    let r = roll("10");
    assert!(r.1 == Status::Holds && (r.3 - 20.0).abs() < READ * 20.0, "{r:?}");
    assert_eq!(roll("10.001").1, Status::Holds, "a radius at a catalog's rounding passes");
    let wrong = roll("-10");
    assert!(wrong.1 == Status::Unknown && wrong.2.contains("separates its parts at -2.000000"), "{wrong:?}");
}

#[test]
fn a_planets_loss_is_charged_in_its_carriers_frame() {
    let src = |sun: &str, motion: &str, planet: &str, drag: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
            (body sun (shape (gear 20)) (attr density 1e-6g/mm3))
            (body planet (shape (gear 20)) (attr density 1e-6g/mm3))
            (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 1e-6g/mm3))
            (assembly (pg (a 0) (c 0))
              (instance s sun (at) {sun})
              (instance k arm (at) (turn z c) (effort-limits -5000N*mm 5000N*mm))
              (instance p planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 {planet})))
              (relate s p (gear-mesh 20 20 2 20 0 0.98)))
            (assembly root (instance g (pg {motion} (* 90 (/ t 1s)))))
            (load drag root/g/p (torque 0 0 {drag}N*mm))
            (require arm (value (nth (reaction root/g/k (at)) 5) > -1e9N*mm))
            (require sun (value (nth (reaction root/g/s (at)) 5) > -1e9N*mm))"#
        )
    };
    let turning = "(turn z a) (effort-limits -5000N*mm 5000N*mm)";
    let (more, less): (f64, f64) = (1000.0 + 500.0 * (1.0 / 0.98 - 1.0), 1000.0 - 500.0 * 0.02);
    for (sun, motion, planet, drag, arm) in [
        ("", "0", "(neg c)", -500.0, more),
        ("", "0", "(neg c)", 500.0, -less),
        (turning, "(* 360 (/ t 1s))", "(- a c)", -500.0, less),
        (turning, "(* 360 (/ t 1s))", "(- a c)", 500.0, -more),
    ] {
        let src = src(sun, motion, planet, drag);
        let of = values_at(&src, 0.25);
        let c = claims_at_moment(&src, 0.25);
        let e = c.iter().find(|x| x.0 == "effort-limits:root/g/k").unwrap();
        assert_eq!(e.1, Status::Holds, "{motion} {drag}: {e:?}");
        near(5000.0 - e.3, arm.abs(), READ * arm.abs(), "the carrier's effort, the mesh's loss in the carrier's frame among it");
        near(of("arm"), arm, 1e-6, "the carrier's reaction about its axis: its effort");
        near(of("sun"), -arm - drag, 1e-6, "the sun's: what the carrier and the drag leave");
        if !sun.is_empty() {
            let s = c.iter().find(|x| x.0 == "effort-limits:root/g/s").unwrap();
            near(5000.0 - s.3, (arm + drag).abs(), 1e-6, "the sun's effort, its reaction");
        }
        frictions_do_their_loss(&src, 0.25);
    }
}

/// By hand (Willis): pushing 2000 / 0.95 / 100 = 21.053 N with 20 N in the span; back, 19 N each.
#[test]
fn a_pulley_on_a_carriage_loses_in_its_frame() {
    let src = |v: &str| carriage_idler("-100N 1e6N", "10", "0.95", v);
    for (v, push, span, lost) in [(100.0, 2000.0 / 0.95 / 100.0, 20.0, 2000.0 * (1.0 / 0.95 - 1.0)), (-100.0, 0.95 * 20.0, 0.95 * 20.0, 2000.0 * 0.05)] {
        let c = claims_at_moment(&src(&v.to_string()), 0.25);
        let at = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
        let (t, e) = (at("span"), at("effort-limits:root/a/cart"));
        assert!(t.1 == Status::Holds && e.1 == Status::Holds, "{v}: {c:?}");
        near(t.3, span, READ * span, "the span's tension: what passes to the pulley, or from it");
        let effort = e.3 - 100.0;
        near(effort, push, READ * push.abs(), "the carriage's effort, the loss in its frame among it");
        near(effort * v + 200.0 * (-v / 10.0), lost, READ * (effort * v).abs(), "what is lost, of what passes");
        frictions_do_their_loss(&src(&v.to_string()), 0.25);
    }
}

/// By hand (Willis): the tooth carries 20 N, friction 20 (1 / 0.98 - 1) = 0.408 N; driven, 19.6 N.
#[test]
fn a_pinion_on_a_carriage_beside_a_moving_rack_loses_in_its_frame() {
    let src = |vs: f64, vq: f64, drag: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body cart (shape (box 60 40 10)) (attr density 1e-6g/mm3))
            (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 1e-6g/mm3))
            (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -60 60) (- -4 y))) (attr density 1e-6g/mm3))
            (assembly (pair (s 0) (q 0))
              (instance k cart (at (move 0 10 20)) (slide x s) (effort-limits -100N 1e6N))
              (instance p pinion (at (move 0 0 -20) (frame-of k)) (turn z (rad->deg (/ (- q s) 10))))
              (instance r rack (at) (slide x q) (effort-limits -100N 1e6N))
              (relate p r (rack-mesh 20 1 20 0 0.98)))
            (assembly root (instance g (pair (* {vs} (/ t 1s)) (* {vq} (/ t 1s)))))
            (load drag root/g/p (torque 0 0 {drag}N*mm))
            (require tooth (value (max (nth (tension root/g/p root/g/r) 0) (nth (tension root/g/p root/g/r) 1)) > -1e9N))"#
        )
    };
    let cos = 20f64.to_radians().cos();
    for (vs, vq) in [(100.0, 40.0), (0.0, 70.0)] {
        for drag in [200.0f64, -200.0] {
            let gives = drag * (vq - vs) / 10.0;
            let (tooth, push) = if gives < 0.0 { (20.0, 20.0 / 0.98) } else { (0.98 * 20.0, 0.98 * 20.0) };
            let carriage = push * drag.signum();
            let c = claims_at_moment(&src(vs, vq, drag), 0.25);
            let at = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
            assert!(c.iter().all(|x| x.1 == Status::Holds), "{vs} {vq} {drag}: {c:?}");
            near(at("tooth").3, tooth / cos, 1e-6, "the tooth force: what passes to the pinion, or from it");
            near(at("effort-limits:root/g/k").3 - 100.0, carriage, 1e-6, "the carriage's effort");
            near(at("effort-limits:root/g/r").3 - 100.0, -carriage, 1e-6, "the rack's, the mesh's friction between them");
            let lost = carriage * vs - carriage * vq + gives;
            near(lost, if gives < 0.0 { -gives * (1.0 / 0.98 - 1.0) } else { gives * 0.02 }, 1e-4, "what is lost, of what enters the mesh");
            frictions_do_their_loss(&src(vs, vq, drag), 0.25);
        }
    }
}

#[test]
fn a_bevel_on_a_turning_arm_loses_in_its_frame() {
    for (drag, arm) in [(-200.0, 600.0 / 0.98), (200.0, -0.98 * 600.0)] {
        let src = bevel_on_arm(drag, 0.0);
        let e = claims_at_moment(&src, 0.0).into_iter().find(|x| x.0 == "effort-limits:root/g/k").unwrap();
        assert_eq!(e.1, Status::Holds, "{drag}: {e:?}");
        near(e.3 - 1000.0, arm, 1e-4, "the arm's effort, the mesh's loss in its frame among it");
        frictions_do_their_loss(&src, 0.0);
    }
}

fn bevel_on_arm(drag: f64, d: f64) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn bevel (n d) (max (straight-bevel-gear n 1.5 20 0 (rad->deg d) 25.576 35.576) (- (len3 x y z) 40)))
        (body pinion (shape (bevel 15 (atan2 15 45))) (attr density 1e-6g/mm3))
        (body wheel (shape (bevel 45 (atan2 45 15))) (attr density 7.85g/cm3))
        (body arm (shape (move (box 4 8 60) 0 0 20)) (attr density 1e-6g/mm3))
        (assembly (diff (c 0))
          (instance w wheel (at (rot-y 90)))
          (instance k arm (at (rot-y 90)) (turn z c) (effort-limits -1000N*mm 1e6N*mm))
          (instance p pinion (at (rot-y -90) (frame-of k)) (turn z (* 3 (+ 1 {d}) c)))
          (relate p w (bevel-mesh 15 45 1.5 10 20 0 0.98)))
        (assembly root (instance g (diff (* 90 (/ t 1s)))))
        (load drag root/g/p (torque 0 0 {drag}N*mm))"#
    )
}

#[test]
fn a_ratio_off_by_a_catalogs_rounding_passes_and_a_wrong_one_is_refused() {
    let fixed = |d: f64| {
        bevel_on_arm(-200.0, d)
            .replace("(instance w wheel (at (rot-y 90)))", "(instance w wheel (at (rot-y 90)) (turn z (neg c)) (effort-limits -1000N*mm 1e6N*mm))")
            .replace("(instance k arm (at (rot-y 90)) (turn z c) (effort-limits -1000N*mm 1e6N*mm))", "")
            .replace("(at (rot-y -90) (frame-of k))", "(at)")
    };
    let screw = |d: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
            (body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr density 7.85g/cm3))
            (body block (shape (box 40 40 20)) (attr density 2.7g/cm3))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -2000N*mm 2000N*mm))
              (instance screw screw (frame-of rotor))
              (instance c block (at (move 0 0 100)) (slide z (* 8 (+ 1 {d}) (/ a 360))))
              (relate screw c (lead-screw 8 0.4 0.3)))
            (assembly root (instance l (lift (* 360 (/ t 1s)))))
            (load weight root/l/c (force 0 0 -200N))"#
        )
    };
    let pairs: [(&str, &dyn Fn(f64) -> String); 3] = [("on an arm", &|d| bevel_on_arm(-200.0, d)), ("fixed", &fixed), ("screw", &screw)];
    for (what, src) in pairs {
        for (d, passes) in [(0.0, true), (1e-8, true), (1e-6, true), (1e-4, true), (1e-3, true), (5e-3, false), (1e-2, false)] {
            let c = claims_at_moment(&src(d), 0.0);
            let e = c.iter().find(|x| x.0.starts_with("effort-limits:")).unwrap_or_else(|| panic!("{what}: {c:?}"));
            if passes {
                assert_eq!(e.1, Status::Holds, "{what} off by {d}: {e:?}")
            } else {
                assert!(e.1 == Status::Unknown && e.2.contains("separates its parts"), "{what} off by {d}: {e:?}")
            }
        }
    }
}

#[test]
fn a_pinion_on_a_carriage_on_a_moving_parent_loses_in_the_parents_frame() {
    let src = |parent: &str, rate: &str, drag: f64| {
        let (unit, along) = if parent.starts_with("(slide") { ("N", 1) } else { ("N*mm", 5) };
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body plate (shape (box 200 200 4)) (attr density 1e-7g/mm3))
            (body cart (shape (box 60 40 10)) (attr density 1e-7g/mm3))
            (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 1e-7g/mm3))
            (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -60 60) (- -4 y))) (attr density 1e-7g/mm3))
            (assembly (pair (u 0) (s 0))
              (instance j plate (at (move 0 0 -40)) {parent} (effort-limits -1000{unit} 1e6{unit}))
              (instance k cart (at (move 0 10 60) (frame-of j)) (slide x s) (effort-limits -1000N 1e6N))
              (instance p pinion (at (move 0 0 -20) (frame-of k)) (turn z (rad->deg (/ (neg s) 10))))
              (instance r rack (at (move 0 0 40) (frame-of j)))
              (relate p r (rack-mesh 20 1 20 0 0.98)))
            (assembly root (instance g (pair (* {rate} (/ t 1s)) (* 100 (/ t 1s)))))
            (load drag root/g/p (torque 0 0 {drag}N*mm))
            (require carriage (value (nth (reaction root/g/k) 0) > -1e9N))
            (require parent (value (nth (reaction root/g/j) {along}) > -1e9{unit}))"#
        )
    };
    for (parent, rate, turns) in [("(slide y u)", "40", 0.0), ("(turn z u)", "90", 90f64.to_radians())] {
        for drag in [200.0f64, -200.0] {
            let carriage = if drag > 0.0 { 20.0 / 0.98 } else { -0.98 * 20.0 };
            let held = if turns != 0.0 { -drag } else { 0.0 };
            let src = src(parent, rate, drag);
            let c = claims_at_moment(&src, 0.0);
            let at = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
            assert!(c.iter().filter(|x| x.0.starts_with("effort-limits:")).all(|x| x.1 == Status::Holds), "{parent} {drag}: {c:?}");
            let (ek, ej) = (at("effort-limits:root/g/k").3 - 1000.0, at("effort-limits:root/g/j").3 - 1000.0);
            near(ek, carriage, 1e-6, "the carriage's effort");
            near(ej, held, 1e-6, "the parent's");
            let of = values_at(&src, 0.0);
            near(of("carriage"), ek, 1e-6, "the carriage's reaction along its slide: its effort");
            near(of("parent"), ej, 1e-6, "the parent's along its motion: its effort");
            let lost = ek * 100.0 + ej * turns + drag * (turns - 10.0);
            near(lost, if drag > 0.0 { 2000.0 * (1.0 / 0.98 - 1.0) } else { 2000.0 * 0.02 }, 1e-4, "what is lost, of what enters the mesh");
            frictions_do_their_loss(&src, 0.0);
        }
    }
    let apart = src("(slide z u)", "40", 200.0).replace("(instance r rack (at (move 0 0 40) (frame-of j)))", "(instance r rack (at))");
    let c = claims_at_moment(&apart, 0.0);
    let e = c.iter().find(|x| x.0 == "effort-limits:root/g/k").unwrap();
    assert!(e.1 == Status::Unknown && e.2.contains("no one carrier's frame") && e.2.contains("on two its partner does not ride"), "{e:?}");
}

#[test]
fn a_coupling_whose_ends_move_apart_in_no_carriers_frame_is_refused() {
    let src = |fixed: &str, turn: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body cart (shape (box 60 40 10)) (attr density 1g/cm3))
            (body pul (shape (cylinder-z 10 6)) (attr density 1g/cm3))
            (assembly (axis (s 0) (a 0))
              {fixed}
              (instance cart cart (at (move 0 0 -20)) (slide x s) (effort-limits -1e4N 1e4N))
              (instance idler pul (at (move 0 0 20) (frame-of cart)) (turn z {turn}))
              (relate m idler (belt-span (vec (vec -200 -10 0) (vec s -10 0)) 50N 0.95)))
            (assembly root (instance g (axis (* 100 (/ t 1s)) (* 360 (/ t 1s)))))
            (load drag root/g/idler (torque 0 0 200N*mm))
            (require span (value (nth (tension root/g/m root/g/idler) 0) > -1e9N))"#
        )
    };
    let motor = "(instance m pul (at (move -200 0 0)) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))";
    let carts = "(instance n cart (at (move -200 0 -20)) (slide x (/ s 2)) (effort-limits -1e4N 1e4N)) (instance m pul (at (move 0 0 20) (frame-of n)) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))";
    for (fixed, turn) in [(motor, "(rad->deg (+ (/ s -10) (* (/ pi 180) a)))"), (carts, "(rad->deg (+ (/ s -20) (* (/ pi 180) a)))")] {
        let c = claims_at_moment(&src(fixed, turn), 0.25);
        let t = c.iter().find(|x| x.0 == "span").unwrap();
        assert!(t.1 == Status::Unknown && t.2.contains("no one carrier's frame"), "{fixed}: {t:?}");
    }
}

/// By hand: the deck's 1000 x 8 / (2 pi) = 1273.24 N mm could pass the screw too, 2364.6 N mm more loss.
#[test]
fn an_effort_whose_loss_leaves_bodies_out_is_decided_past_them() {
    let src = |lim: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
            (body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr density 7.85g/cm3))
            (body block (shape (box 40 40 20)) (attr density 2.7g/cm3))
            (body deck (shape (box 100 100 5)) (attr density 2.7g/cm3))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a) (effort-limits -{lim}N*mm {lim}N*mm))
              (instance screw screw (frame-of rotor))
              (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
              (instance deck deck (at (move 200 0 100)) (slide z (* 8 (/ a 360))))
              (relate screw c (lead-screw 8 0.35)))
            (assembly root (instance l (lift (* 360 (/ t 1s)))))
            (load weight root/l/c (force 0 0 -200N))
            (load payload root/l/deck (force 0 0 -1000N))"#
        )
    };
    let effort = |lim: f64| claims_at_moment(&src(lim), 0.25).into_iter().find(|x| x.0 == "effort-limits:root/l/rotor").unwrap();
    let ideal = |f: f64| f * 8.0 / (2.0 * std::f64::consts::PI);
    let held = effort(5000.0);
    let loss = ideal(1000.0) * (1.0 / 0.35 - 1.0);
    near(held.3, 5000.0 - (ideal(200.0) / 0.35 + ideal(1000.0)) - loss, 1e-3, "the margin, the deck's ideal, less what the deck's loss may add");
    assert_eq!(held.1, Status::Holds);
    let close = effort(4000.0);
    assert!(
        close.1 == Status::Unknown && close.2.contains("root/l/deck") && close.2.contains(&format!("{:.6e}, its couplings' loss", ideal(1000.0) * (1.0 / 0.35 - 1.0))),
        "{close:?}"
    );

    let m = model(&src(5000.0));
    let mut at = (*m.at(0.25)).clone();
    assert_eq!(m.effort_within(0, &at, 0.0), Some(true), "held past its bound");
    at.loss_bound[0] = f64::NAN;
    assert_eq!(m.effort_within(0, &at, 0.0), None);
    let why = m.undecided(0, &at, 0.0);
    assert!(why.contains("no bound (not a number)") && why.contains("undecided"), "{why}");
    let m = model(&src(4000.0));
    let mut at = (*m.at(0.25)).clone();
    let j = at.sites.iter().position(|s| s.weights[0] != 0.0).expect("a site along the rotor's coordinate");
    (at.sites[j].shared, at.sites[j].unfed) = (true, 1.0);
    let why = m.undecided(0, &at, 0.0);
    assert!(why.contains("root/l/deck") && why.contains("routed belt meets another stage"), "{why}");
}

#[test]
fn a_tensions_rounding_is_its_balances_over_its_arm() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
            (body screw (shape (move (cylinder-z 4 200) 0 0 100)) (attr density 7.85g/cm3))
            (body block (shape (box 40 40 20)) (attr density 2.7g/cm3))
            (assembly (lift (a 0))
              (instance rotor rotor (at (move 0 0 -40)) (turn z a))
              (instance screw screw (frame-of rotor))
              (instance c block (at (move 0 0 100)) (slide z (* 2 (/ a 360))) (effort-limits 200N 200N))
              (relate screw c (lead-screw 2 1)))
            (assembly root (instance l (lift (* 360 (/ t 1s)))))
            (load weight root/l/c (force 0 0 -200.0000001N))"#;
    let m = model(src);
    let at = m.at(0.5);
    let [(r, true)] = m.balancing()[..] else { panic!("one turn balance: {:?}", m.balancing()) };
    let (force, moment) = at.reactions[r].rounding();
    let o = &at.reactions[r].frame[9..12];
    let arm = 2.0 / (2.0 * std::f64::consts::PI);
    let want = (moment + (o[0] * o[0] + o[1] * o[1] + o[2] * o[2]).sqrt() * force) / arm;
    assert!(want > 0.0 && at.tension_noise.iter().all(|n| (n / want - 1.0).abs() < 1e-12), "{:?} against {want}", at.tension_noise);
    let k = m.coupling_index("root/l/screw", "root/l/c").expect("the screw's coupling");
    let band = m.tension_shortfall(&at, k).expect("a fixed drive short within rounding");
    let share = band[0] / want;
    assert!(share > 0.0 && band.iter().all(|b| (b / (share * want) - 1.0).abs() < 1e-12), "{band:?} against {want}");
}
