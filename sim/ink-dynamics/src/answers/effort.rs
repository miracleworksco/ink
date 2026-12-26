use super::{BAR, asserts_at, claim_value, claims, claims_at, claims_at_moment, every_claim_at, load_error, model, near, rotor, witness, words};
use crate::Model;
use ink_lang::claims::Status;

fn peak(m: &Model, a: usize, span: (f64, f64)) -> f64 {
    let s = m.steps(span);
    let middles = s.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])));
    [span.0, span.1].into_iter().chain(middles).map(|t| m.at(t).effort[a].abs()).fold(0.0, f64::max)
}

fn block_cart(span: &str, defs: &str, motion: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 {span})
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (cart (x 0)) (instance b block (at) (slide x x) (effort-limits -100N 100N)))
        {defs}
        (assembly root (instance c (cart {motion})))"#
    )
}

fn motor_rotor(body: &str, limit: &str, angle: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        {body}
        (assembly (motor (angle 0)) (instance r rotor (at (rot-x 90)) (turn z angle) (effort-limits -{limit}N*mm {limit}N*mm)))
        (assembly root (instance m (motor {angle})))"#
    )
}

fn dc_arm(span: &str, limits: &str, defs: &str, drive: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 {span})
        (body arm (shape (move (box 110 130 60) 0 -60 30)) (attr mass 1200g))
        (assembly (rig (a 0)) (instance w arm (at) (turn z a) {limits}))
        {defs}
        (assembly root (instance r (rig {drive})))"#
    )
}

const DC_LIMITS: &str = "(effort-limits (dc-torque-min 2.5N*m 77rpm 1 1 (+ 0deg/s (diff a t))) (dc-torque-max 2.5N*m 77rpm 1 1 (+ 0deg/s (diff a t))))";

fn pendulum_bar(extra_defs: &str, len: &str, mass_attr: &str, limit: &str, extra_asm: &str, angle: &str, extra_root: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        {extra_defs}
        (body bar (shape (move (box 20 {len} 10) 0 (/ {len} 2) 0)) {mass_attr})
        (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits -{limit}N*mm {limit}N*mm)) {extra_asm})
        (assembly root (instance p (pendulum {angle})) {extra_root})"#
    )
}

#[test]
fn steps_follow_a_turning_body() {
    let src = format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s) {BAR}
        (assembly (spin (angle 0)) (instance bar bar (at) (turn z angle) (effort-limits -200N*mm 200N*mm)))
        (assembly root (instance s (spin (+ 135 (* 5760 (/ t 1s))))))"#
    );
    let mut m = model(&src);
    m.set_mass("root/s/bar", 162.0, [150.0, 0.0, 0.0], [[0.0; 3]; 3]);
    let true_peak = 162.0 * 9.81e-3 * 150.0;
    let p = peak(&m, 0, (0.0, 1.0));
    assert!(p <= true_peak * (1.0 + 1e-12) && p >= 0.99 * true_peak, "peak {p} of {true_peak}");
    let c = claims(&src);
    assert_eq!(c[0].1, Status::Fails, "{c:?}");
}

#[test]
fn the_span_ends_are_measured() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body block (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (cart (x 0)) (instance b block (at) (slide x x) (effort-limits -5.9N 5.9N)))
        (assembly root (instance c (cart (* 1000 (/ t 1s) (/ t 1s) (/ t 1s)))))"#;
    let mut m = model(src);
    m.set_mass("root/c/b", 1000.0, [0.0; 3], [[0.0; 3]; 3]);
    assert!((peak(&m, 0, (0.0, 1.0)) - 6.0).abs() < 1e-9);
    assert_eq!(claims(src)[0].1, Status::Fails);
}

#[test]
fn a_limits_own_jumps_are_steps() {
    for half in ["0.0001", "1e-10", "1e-12"] {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body cart (shape (box 100 100 100)) (attr mass 10kg))
            (assembly (belt (s 0)) (instance c cart (at) (slide x s) (effort-limits -50N (* 1N (select (- (abs (- (/ t 1s) 0.123456)) {half}) 5 50)))))
            (assembly root (instance b (belt (* 500 (/ t 1s) (/ t 1s)))))"#
        );
        let a = &asserts_at(&src, &[])[0];
        let t = a.check.motion.as_ref().and_then(|m| m.motion.t).unwrap_or(f64::NAN);
        assert!(a.check.status == Status::Fails && (t - 0.123456).abs() <= 1e-4, "dip of {half} either way: {:?} at {t}", a.check.status);
    }
}

#[test]
fn a_crossed_or_undefined_limit_refuses_only_actuators_sharing_its_coordinate() {
    let m = model(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body block (shape (box 10 10 10)) (attr density 1g/cm3))
        (assembly (drives (x 0) (y 0))
          (instance a block (at) (slide x x) (effort-limits -50N 50N))
          (instance b block (at (move 0 20 0)) (slide x x) (effort-limits -50N 50N))
          (instance c block (at (move 0 40 0)) (slide x y) (effort-limits -50N 50N)))
        (assembly root (instance d (drives (/ t 1s) (* 2 (/ t 1s)))))"#,
    );
    let actuator = |path: &str| m.actuators.iter().position(|a| a.path == path).unwrap();
    let (a, b, c) = (actuator("root/d/a"), actuator("root/d/b"), actuator("root/d/c"));
    let mut at = m.at_once(0.5);
    assert!([a, b, c].into_iter().all(|k| m.refusal(k, &at).is_none()));
    for lo in [60.0, f64::NAN] {
        at.lo[b] = lo;
        let why = m.refusal(b, &at).unwrap();
        assert!(why.contains("root/d/b"), "{why}");
        assert_eq!(m.refusal(a, &at), Some(why));
        assert!(m.refusal(c, &at).is_none());
    }
}

#[test]
fn rounding_splits_no_step() {
    let src = format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s) {BAR}
        (assembly (spin (angle 0)) (instance bar bar (at (rot-x 90) (rot-y 17)) (turn z angle) (effort-limits -1N*mm 1N*mm)))
        (assembly root (instance s (spin (* 360 (/ t 1s)))))"#
    );
    let s = model(&src).steps((0.0, 1.0));
    assert!(s.ends.len() < 100 && s.loose.is_empty(), "{} steps, {} loose", s.ends.len() - 1, s.loose.len());
    assert_eq!(claims(&src)[0].1, Status::Holds);
}

#[test]
fn a_claim_says_what_its_effort_leaves_out() {
    let lift = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 3 10)) (attr density 7.8g/cm3))
        (body (blk (h 0)) (shape (move (box 50 50 50) 100 0 (+ 25 h))) (attr density 7.85g/cm3))
        (assembly (lift (z 0)) (instance r rotor (at) (turn z (* 45 z)) (effort-limits -1N*mm 1N*mm)) (instance b (blk z)))
        (assembly root (instance l (lift (* 50 (/ t 1s) (/ t 1s)))))"#;
    let c = claims(lift);
    assert!(c[0].1 == Status::Unknown && c[0].2.contains("root/l/b"), "{c:?}");
    // Its mass alone is measured (its inertia is not counted): a 50 mm cube of steel.
    let m = model(lift).deforming;
    assert!(matches!(m.as_slice(), [(l, Some(g))] if l == "root/l/b" && (g - 981.25).abs() <= 0.02 * 981.25), "{m:?}");
    let arm = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body link (shape (move (box 200 10 10) 100 0 0)) (attr density 2.7g/cm3) (frame tip (at (move 200 0 0))))
        (assembly (arm (sh 0) (el 0)) (instance a link (at (rot-x 90)) (turn z sh) (effort-limits -2000N*mm 2000N*mm)) (instance b link (frame-of a tip) (turn z el)))
        (assembly root (instance r (arm (* 30 (/ t 1s)) (* 90 (/ t 1s)))))"#;
    let c = claims(arm);
    assert!(c[0].1 == Status::Unknown && c[0].2.contains("r.el"), "{c:?}");
}

#[test]
fn a_carried_belt_counts_its_material_moving() {
    let mut m = model(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (def r 10) (def c 100)
        (def P (path-loop (vec (path-arc (vec 0 0 0) (vec 0 0 1) r (vec 0 -1 0) pi) (path-line (vec 0 r 0) (vec (neg c) r 0))
                               (path-arc (vec (neg c) 0 0) (vec 0 0 1) r (vec 0 1 0) pi) (path-line (vec (neg c) (neg r) 0) (vec 0 (neg r) 0)))
                          (vec 0 0 1)))
        (body hub (shape (cylinder-z r 6)) (attr density 1g/cm3))
        (body (band (a 0)) (shape (path-sweep (max (- (abs x) 0.5) (- (abs y) 3)) P)) (attr density 1g/cm3)
          (attr carried (carried (max (- (abs y) 0.5) (- (abs z) 3)) P (path-length P) (* r (/ (* pi a) 180)))))
        (assembly (drive (a 0)) (instance p hub (at) (turn z a) (effort-limits -100N*mm 100N*mm)) (instance b (band a)))
        (assembly root (instance d (drive (* 360 (/ t 1s) (/ t 1s)))))"#,
    );
    m.set_mass("root/d/p", 0.0, [0.0; 3], [[0.0; 3]; 3]);
    assert!(m.deforming.is_empty() && m.carried.iter().map(|(l, _)| l.as_str()).eq(["root/d/b"]), "{:?} {:?}", m.deforming, m.carried);
    let (lam, _, len) = m.strip("root/d/b");
    let (r, alpha) = (10.0, 720.0f64.to_radians());
    let want = 1e-6 * lam * len * r * r * alpha;
    let got = m.at(0.5).effort[0];
    assert!((got - want).abs() < 1e-9 * want, "{got} against {want}");
}

#[test]
fn a_constant_a_shape_reads_is_a_size() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body (bar (l 300)) (shape (move (box 20 l 10) 0 (/ l 2) 0)) (attr density 2.7g/cm3))
        (assembly (pendulum (angle 0) (l 300)) (instance bar (bar l) (at (rot-x -90)) (turn z (* angle (/ l 300))) (effort-limits -50N*mm 50N*mm)))
        (assembly root (instance p (pendulum (* 60 (sin (* 180deg/s t))) 300)))"#;
    let m = model(src);
    assert!(m.deforming.is_empty() && m.coords.iter().map(|c| c.name.as_str()).eq(["p.angle"]), "{:?}", m.deforming);
    assert_eq!(claims(src)[0].1, Status::Fails);
}

#[test]
fn an_effort_over_a_toleranced_param_is_unknown() {
    let c = claims(&pendulum_bar("(param L 300 (tol -30 30))", "L", "(attr density 2.7g/cm3)", "130", "", "(* 60 (sin (* 180deg/s t)))", ""));
    assert!(c[0].1 == Status::Unknown && words(&c[0].2).contains(&"L"), "{c:?}");
}

#[test]
fn a_body_only_t_moves_needs_no_mass() {
    let m = model(&pendulum_bar(
        "(body planet (shape (cylinder-z 10 5)))",
        "300",
        "(attr density 2.7g/cm3)",
        "1000",
        "",
        "(* 60 (sin (* 180deg/s t)))",
        "(instance planet planet (at (move 50 0 0) (rot-z (* 72 (/ t 1s)))))",
    ));
    assert_eq!(m.driven_by_nothing, ["root/planet"]);
}

#[test]
fn a_round_rotor_needs_no_steps_for_its_spin() {
    let src = motor_rotor("(body rotor (shape (cylinder-z 10 30)) (attr density 7.8g/cm3))", "100", "(* 36000 (/ t 1s))");
    let s = model(&src).steps((0.0, 2.0));
    assert!(s.ends.len() < 100 && s.loose.is_empty(), "{} steps, {} loose", s.ends.len() - 1, s.loose.len());
    let c = claims(&src);
    assert!(c[0].1 == Status::Holds && c[0].3.contains("(0 halvings") && c[0].3.contains("at every moment of the span"), "{c:?}");
}

#[test]
fn a_rotor_with_a_spin_inertia_is_out_of_balance_by_its_flat_alone() {
    let src = motor_rotor("(body rotor (shape (max (cylinder-z 2.5 46) (- y 2))) (attr density 7.85g/cm3) (attr spin-inertia 5400g*mm2))", "430", "(* 9000 (/ t 1s) (/ t 1s))");
    let m = model(&src);
    let s = m.steps((0.0, 2.0));
    assert!(s.ends.len() < 100 && s.loose.is_empty(), "{} steps, {} loose", s.ends.len() - 1, s.loose.len());
    let j_alpha = 5400.0 * 18000f64.to_radians() * 1e-6;
    // The flat, 2 mm from the axis of a 2.5 mm shaft, takes (2/3) 1.5^3 mm3 mm for each mm of its 46 off the axis.
    let flat = 7.85e-3 * 46.0 * (2.0 / 3.0) * 1.5f64.powi(3) * 9.81e-3;
    for t in [0.3, 1.1, 2.0] {
        let (e, weight) = (m.at(t).effort[0], flat * (9000.0 * t * t).to_radians().sin());
        near((e - j_alpha).abs(), weight.abs(), 1e-3 * flat, &format!("{e} N mm at {t} s"));
    }
    assert_eq!(claims(&src)[0].1, Status::Holds);
}

/// 500 g centred 100 mm from its motor's axis: 490.5 N mm held level, 0.05 w^2 N on its bearing, and m g r / J let go.
#[test]
fn a_lever_with_a_spin_inertia_weighs_where_its_shape_is() {
    let lever = |j: &str, gravity: &str, at: &str, limit: &str, root: &str| {
        format!(
            r#"(import "std") (gravity 0 {gravity} 0) (t-span 0 0.1s)
            (body lever (shape (move (box 200 20 46.3) 100 0 0)) (attr mass 500g) (attr spin-inertia {j}g*mm2))
            (assembly (arm (a 0)) (instance lever lever (at) (turn z a) {limit}))
            (assembly root (instance m (arm {at}))) {root}"#
        )
    };
    let is = |src: &str| claims(src).remove(0).1;
    for j in ["6683333", "9e6"] {
        for (limit, held) in [(100.0, Status::Fails), (490.0, Status::Fails), (491.0, Status::Holds)] {
            let limits = format!("(effort-limits -{limit}N*mm {limit}N*mm)");
            assert_eq!(is(&lever(j, "-9.81m/s2", "(* 1 (/ t 1s))", &limits, "")), held, "{limit} N mm, J {j}");
        }
        let turned = 0.05 * 3600f64.to_radians().powi(2);
        let pull = format!("(require pull (value (abs (nth (reaction root/m/lever) 0)) < {}N))", 0.99 * turned);
        let spun = lever(j, "0", "(* 3600 (/ t 1s))", "(effort-limits -1N*m 1N*m)", &pull).replace("0 0.1s", "0 0.001s");
        claim_value(&spun, "pull", Status::Fails, turned, 1e-3 * turned);
        let fallen = crate::simulation(&super::doc(&lever(j, "-9.81m/s2", "(simulate 0)", "", ""))).unwrap().unwrap().at(0, 1e-3).unwrap()[2];
        near(fallen, -(490.5e6 / j.parse::<f64>().unwrap()).to_degrees(), 0.01, "let go");
    }
    // Its moment about its own centre, which a CAD program gives, is less than its mass alone has 100 mm off the axis.
    let c = claims(&lever("1683333", "0", "(* 600 (/ t 1s) (/ t 1s))", "(effort-limits -1N*m 1N*m)", ""));
    assert!(c[0].1 == Status::Unknown && c[0].2.contains("about its own z axis"), "{c:?}");
}

#[test]
fn an_eccentric_past_its_limits_is_still_resolved() {
    let eccentric = motor_rotor("(body rotor (shape (move (cylinder-z 10 30) 1 0 0)) (attr density 7.8g/cm3))", "0.7", "(* 36000 (/ t 1s))");
    let carried = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body rotor (shape (cylinder-z 10 30)) (attr density 7.8g/cm3) (attr spin-inertia 30000g*mm2))
        (assembly arm (instance r rotor (at (move 1 0 0))))
        (assembly (motor (angle 0)) (instance a arm (at (rot-x 90)) (turn z angle) (effort-limits -0.7N*mm 0.7N*mm)))
        (assembly root (instance m (motor (* 36000 (/ t 1s)))))"#;
    let shaken = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body cart (shape (box 100 60 10)) (attr density 2.7g/cm3) (frame axle (at (move 0 0 5))))
        (body rotor (shape (move (cylinder-z 10 30) 1 0 15)) (attr density 7.8g/cm3))
        (assembly (bench (x 0) (spin 0))
          (instance c cart (at) (slide x x) (effort-limits -20N 20N))
          (instance r rotor (frame-of c axle) (turn z spin) (effort-limits -100N*mm 100N*mm)))
        (assembly root (instance b (bench (* 5 (sin (* 180deg/s t))) (* 9000 (/ t 1s) (/ t 1s)))))"#;
    for (src, followed) in [(eccentric.as_str(), false), (carried, false), (shaken, true)] {
        assert_eq!(model(src).steps((0.0, 2.0)).loose.is_empty(), followed);
        let c = claims(src);
        assert!(c[0].1 != Status::Holds, "{c:?}");
    }
}

fn frc_shaft(limit: f64, angle: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
    (body shaft (shape (extrude-z (hexagon-2d 12.7) -75 75)) (attr density 2.7g/cm3)
      (frame hub (at (move 0 0 20))) (frame collar (at (move 0 0 -30))))
    (body hub
      (shape (max (min (extrude-z (circle-2d 25) 0 6) (extrude-z (circle-2d 12) 0 18))
                  (neg (extrude-z (hexagon-2d 12.8) -1 19))
                  (neg (repeat-polar (move (cylinder-z 2.1 20) 19 0 3) 6))
                  (neg (move (cylinder-y 1.6 30) 0 10 12))))
      (attr density 2.7g/cm3) (frame face (at (move 0 0 -3))))
    (body sprocket (shape (max (extrude-z (involute-gear-2d 22 1.5 20 0) -3 3) (neg (extrude-z (hexagon-2d 12.8) -4 4))))
      (attr density 7.85g/cm3))
    (body collar
      (shape (max (min (extrude-z (circle-2d 14) -4 4) (move (box 10 10 8) 0 13 0))
                  (neg (extrude-z (hexagon-2d 12.8) -5 5)) (neg (move (box 1 20 10) 0 14 0))))
      (attr density 2.7g/cm3) (frame screw (at (rot-y 90) (move -6 15 0))))
    (body screw (shape (cylinder-z 2 12)) (attr density 7.85g/cm3))
    (assembly (shooter (angle 0))
      (instance shaft shaft (at (rot-y 90)) (turn z angle) (effort-limits -{limit}N*mm {limit}N*mm))
      (instance hub hub (frame-of shaft hub))
      (instance sprocket sprocket (frame-of hub face))
      (instance collar collar (frame-of shaft collar))
      (instance screw screw (frame-of collar screw)))
    (assembly root (instance s (shooter {angle})))"#
    )
}

const SPIN_UP: &str = "(* 36000 (- (/ t 1s) (* 0.25 (- 1 (exp (* -4 (/ t 1s)))))))";

#[test]
fn a_hub_sprocket_and_collar_riding_a_hex_shaft_decide_at_6000_rpm() {
    let eccentric = motor_rotor("(body rotor (shape (move (cylinder-z 10 30) 1 0 0)) (attr density 7.8g/cm3))", "100", "(* 36000 (/ t 1s))");
    for src in [frc_shaft(400.0, SPIN_UP), frc_shaft(400.0, "(* 36000 (/ t 1s))"), eccentric] {
        let s = model(&src).steps((0.0, 2.0));
        assert!(s.ends.len() < 100 && s.loose.is_empty(), "{} steps, {} loose", s.ends.len() - 1, s.loose.len());
        let c = claims(&src);
        assert!(c[0].1 == Status::Holds, "{c:?}");
    }
    let held = frc_shaft(400.0, "(* 36000 (/ t 1s))");
    assert!(model(&held).steps((0.0, 2.0)).basis.contains("root/s/shaft with root/s/hub, root/s/sprocket, root/s/collar, root/s/screw"));
    let c = claims(&held);
    // Includes the eccentric collar+screw measurement-perturbation departure carried at rest (`+0.0107 N mm`).
    // The sprocket (z=22) is proven an exact 22-fold symmetry with slack 0 (atan2's cut
    // counted in copies through degrees in std.ink's involute-external-2d), so no slack
    // reach is added for it; the band tightens from the earlier 0.2991 to 0.290171, and to 0.289219 with the collar
    // weighed about its ring on the shaft, not its lug beside it.
    assert!(c[0].3.contains("within 0.289219"), "{}", c[0].3);
}

#[test]
fn an_effort_within_its_bound_of_a_limit_is_undecided() {
    let c = claims(&frc_shaft(47.0, &format!("(+ 180 {SPIN_UP})")));
    assert!(c[0].1 == Status::Unknown && c[0].2.contains("undecided"), "{c:?}");
    let c = claims(&frc_shaft(46.7, SPIN_UP));
    assert!(c[0].1 == Status::Fails, "{c:?}");
}

#[test]
fn round_bodies_turning_together_need_no_steps_for_their_spin() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body roller (shape (cylinder-z 20 40)) (attr density 1.2g/cm3))
        (body gear (shape (extrude-z (involute-gear-2d 20 1 20 0) -4 4)) (attr density 2.7g/cm3))
        (body rotor (shape (cylinder-z 4 40)) (attr density 7.85g/cm3) (frame shaft (at (move 0 0 20))))
        (assembly line (instance roller roller (at (move 0 0 30))) (instance gear gear (at (rot-x 180) (move 0 0 -10))))
        (assembly (intake (rollers 0))
          (instance line line (at (rot 0.57735 0.57735 0.57735 120) (move 10 20 30)) (turn z rollers) (effort-limits -100N*mm 100N*mm))
          (instance r rotor (at (move 200 0 0)) (turn z rollers) (effort-limits -100N*mm 100N*mm))
          (instance pinion gear (at (rot-z 90) (move 0 0 5) (frame-of r shaft))))
        (assembly root (instance i (intake (* 9000 (/ t 1s) (/ t 1s)))))"#;
    let s = model(src).steps((0.0, 2.0));
    assert!(s.ends.len() < 100 && s.loose.is_empty(), "{} steps, {} loose", s.ends.len() - 1, s.loose.len());
    assert!(claims(src).iter().all(|c| c.1 == Status::Holds), "{:?}", claims(src));
}

#[test]
fn steps_follow_a_translation_and_its_partial_velocity() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body carriage (shape (box 50 50 10)) (attr density 2.7g/cm3))
        (body follower (shape (box 20 20 20)) (attr density 7.85g/cm3))
        (assembly (track (s 0))
          (instance c carriage (at) (slide x s) (effort-limits -0.5N 0.5N))
          (instance f follower (at (move s 0 (* 5 (cos (* 0.10053096491487338 s)))))))
        (assembly root (instance r (track (* 1000 (/ t 1s)))))"#;
    let mut m = model(src);
    m.set_mass("root/r/c", 0.0, [0.0; 3], [[0.0; 3]; 3]);
    m.set_mass("root/r/f", 62.8, [0.0; 3], [[0.0; 3]; 3]);
    let k = 0.10053096491487338;
    let f = |th: f64| -5.0 * k * th.sin() * 62.8 * (-5.0 * k * k * 1e6 * th.cos() + 9810.0) * 1e-6;
    let exact = (0..100000).map(|i| f(i as f64 * std::f64::consts::TAU / 100000.0).abs()).fold(0.0, f64::max);
    let p = peak(&m, 0, (0.0, 1.0));
    assert!(p <= exact * (1.0 + 1e-9) && p >= 0.99 * exact, "peak {p} of {exact}");
    assert_eq!(claims(src)[0].1, Status::Fails);
}

#[test]
fn a_tolerance_the_effort_does_not_read_leaves_it_decided() {
    let c = claims(&pendulum_bar(
        "(param T 6 (tol -0.1 0.1)) (body plate (shape (move (box 200 200 T) 0 0 -100)) (attr density 2.7g/cm3))",
        "300",
        "(attr density 2.7g/cm3)",
        "130",
        "",
        "(* 60 (sin (* 180deg/s t)))",
        "(instance plate plate)",
    ));
    assert_eq!(c[0].1, Status::Holds, "{c:?}");
}

#[test]
fn a_published_mass_param_follows_its_value() {
    let src = pendulum_bar("(param M 162 (tol -10 10))", "300", "(attr mass (* 1g M))", "245", "", "90", "");
    let c = claims(&src);
    assert!(c[0].1 == Status::Unknown && words(&c[0].2).contains(&"M"), "{c:?}");
    let at = |m: f64| claims_at(&src, &[("M", m)])[0].1;
    assert_eq!((at(162.0), at(172.0)), (Status::Holds, Status::Fails));
}

#[test]
fn a_held_pose_a_shape_follows_leaves_that_body_out() {
    let src = pendulum_bar(
        "(body (boot (angle 0)) (shape (rotate-z (move (box 10 30 10) 0 15 0) angle)) (attr density 1g/cm3))",
        "300",
        "(attr density 2.7g/cm3)",
        "1000",
        "(instance boot (boot angle) (at (rot-x -90)))",
        "30",
        "",
    );
    assert!(model(&src).actuators[0].leaves_out[0].starts_with("root/p/boot"));
    let c = claims(&src);
    assert!(c[0].1 == Status::Unknown && c[0].2.contains("root/p/boot"), "{c:?}");
}

#[test]
fn an_effort_past_a_steppers_curve_says_so() {
    let src = r#"(import "std") (import "../tests/fixtures/dynamics/stepper.ink" as m) (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body load (shape (box 100 100 100)) (attr density 5g/cm3))
        (assembly (hoist (z 0)) (instance l load (at (move 200 0 1500)) (slide z z)) (instance motor (m.drive (rad->deg (/ z 6)))))
        (assembly root (instance h (hoist (* -1000 (/ t 1s)))))"#;
    let m = model(src);
    let at = m.at(0.5);
    assert!((at.effort[0] - 294.3).abs() < 0.5 && at.unpowered.iter().all(Option::is_none), "{:?} {:?}", at.effort, at.unpowered);
    let why = m.refusal(0, &at).unwrap();
    assert!(why.contains("root/h/motor/rotor") && why.contains("1591.5 rpm") && why.contains("curve ends at 1200.0 rpm"), "{why}");
    let c = every_claim_at(src, &[]);
    let claim = c.iter().find(|x| x.0 == "effort-limits:root/h/motor/rotor").unwrap_or_else(|| panic!("{c:?}"));
    assert!(claim.1 == Status::Unknown && claim.2.contains("curve ends at 1200.0 rpm"), "{claim:?}");
}

#[test]
fn an_rms_effort_is_a_value_over_the_span() {
    let v = |e: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
            (body block (shape (box 100 100 100)) (attr mass 1kg))
            (assembly (cart (x 0)) (instance b block (at) (slide x x) (effort-limits -1e3N 1e3N)))
            (assembly root (instance c (cart (* 100 (- (/ t 1s) (/ (sin (* 360deg/s t)) (* 2 pi)))))))
            (require cool (value (effort-rms root/c/b) < {e}N))"#
        )
    };
    let want = 1e-3 * 2.0 * std::f64::consts::PI * 100.0 / 2f64.sqrt();
    let m = model(&v("1"));
    let (rms, band) = m.rms(0, (0.0, 1.0)).unwrap();
    near(rms, want, 3e-3 * want, "m 2 pi H / sqrt 2");
    assert!(band > 0.0 && band < 1e-8 * want, "{band}");
    assert_eq!(every_claim_at(&v(&format!("{}", want * 1.01)), &[]).iter().find(|c| c.0 == "cool").unwrap().1, Status::Holds);
    assert_eq!(every_claim_at(&v(&format!("{}", want * 0.99)), &[]).iter().find(|c| c.0 == "cool").unwrap().1, Status::Fails);
    let why = load_error(&v("1").replace("root/c/b) <", "root/c) <"));
    assert!(why.contains("root/c is no actuator") && why.contains("root/c/b"), "it names the actuator there is: {why}");
}

#[test]
fn a_clamped_stroke_has_no_impulses() {
    let m = model(&block_cart(
        "2.5s",
        "(def s (- (/ t 1s) 0.25)) (def ta (/ 1 3)) (def c1 (clamp s 0 ta)) (def c2 (clamp (- s ta) 0 ta)) (def c3 (clamp (- (- s ta) ta) 0 ta))",
        "(* 450 (+ (* 0.5 (square c1)) (* ta c2) (* ta c3) (* -0.5 (square c3))))",
    ));
    let span = (0.0, 2.5);
    let steps = m.steps(span);
    assert!(steps.unchecked.is_empty() && steps.loose.is_empty(), "{:?} unchecked, {:?} loose", steps.unchecked, steps.loose);
    near(m.rms(0, span).unwrap().0, 0.45 * (2.0f64 / 3.0 / 2.5).sqrt(), 1e-3, "RMS force in N");
}

#[test]
fn a_continuous_speed_switch_has_no_impulse() {
    for (capped, moving_for) in [("(min s 0)", 0.375f64), ("(select s s 0)", 0.375), ("(* s (floor (+ 1 s)))", 0.625)] {
        let m = model(&block_cart("1s", "(def s (- (/ t 1s) 0.375))", &format!("(* 100 (square {capped}))")));
        let span = (0.0, 1.0);
        let unchecked = m.steps(span).unchecked;
        assert!(unchecked.is_empty(), "{capped}: {unchecked:?}");
        near(m.rms(0, span).unwrap().0, 0.2 * moving_for.sqrt(), 1e-3, "RMS force in N");
    }
}

#[test]
fn a_clamped_cycloid_needs_no_impulse_at_a_full_turn() {
    let cart = |turn| model(&block_cart("2s", &format!("(def cycle {turn}) (def u (min (/ t 1s) 1))"), "(* 100 (- u (/ (sin (* cycle u)) cycle)))"));
    let span = (0.0, 2.0);
    let exact = cart("(deg->rad (real 360))");
    let unchecked = exact.steps(span).unchecked;
    assert!(unchecked.is_empty(), "{unchecked:?}");
    near(exact.rms(0, span).unwrap().0, 0.1 * std::f64::consts::PI, 1e-3, "RMS force in N");
    let rounded = cart("(* 2 pi)");
    assert!(rounded.steps(span).unchecked.iter().any(|&(a, b)| a <= 1.0 && 1.0 <= b));
}

#[test]
fn steps_halved_to_no_float_at_a_clamped_start_are_their_ends() {
    let m = model(&dc_arm("2s", DC_LIMITS, "(def u (clamp (/ t 2s) 0 1)) (def ease (* u u u (+ 10 (* u (- (* 6 u) 15)))))", "(* 45deg (- (* 2 ease) 1))"));
    let steps = m.steps((0.0, 2.0));
    assert!(steps.unchecked.is_empty(), "{:?} unchecked", steps.unchecked);
}

#[test]
fn a_jump_isolated_to_no_float_against_a_dc_line_is_unchecked() {
    for (drive, limits) in [
        ("(* 45deg (max (- (/ t 1s) 0.5) 0))", DC_LIMITS),
        ("(* 1deg (select (- (/ t 1s) 0.5) 0 100))", "(effort-limits (select (- (/ t 1s) 0.5) -2N*m -3N*m) (select (- (/ t 1s) 0.5) 2N*m 3N*m))"),
    ] {
        let src = dc_arm("1s", limits, "", drive);
        let m = model(&src);
        let steps = m.steps((0.0, 1.0));
        assert!(steps.unchecked.iter().any(|&(a, b)| a <= 0.5 && 0.5 <= b), "{drive}: {:?} unchecked", steps.unchecked);
        assert!(m.rms(0, (0.0, 1.0)).is_err(), "{drive}");
        let cs = claims(&src);
        assert!(cs.iter().any(|c| c.0.starts_with("effort-limits") && c.1 == Status::Unknown), "{drive}: {cs:?}");
        assert!(!cs.iter().any(|c| c.0.starts_with("effort-limits") && c.1 == Status::Holds), "{drive}: {cs:?}");
    }
}

#[test]
fn an_rms_over_an_impulse_is_refused() {
    for x in ["(select s 0 10)", "(max s 0)", "(* 1e-9 (max s 0))", "(floor (+ 1 s))", "(select s 0 (select (neg s) 0 10))"] {
        let m = model(&block_cart("1s", "(def s (- (/ t 1s) 0.375))", x));
        let span = (0.0, 1.0);
        assert!(m.steps(span).unchecked.iter().any(|&(a, b)| a <= 0.375 && 0.375 <= b), "{x}");
        let why = m.rms(0, span).err().unwrap();
        assert!(why.contains("an impulse"), "{x}: {why}");
    }
}

#[test]
fn a_turning_arms_peak_on_a_step_boundary_is_measured() {
    let src = r#"(import "std")
        (gravity 0 0 -9.81m/s2)
        (t-span 0 1s)
        (body bar (shape (move (box 20 300 10) 0 150 0)) (attr mass 162g))
        (assembly (link (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits -237N*mm 237N*mm)))
        (assembly root (instance arm (link (* 180 (/ t 1s)))))"#;
    let m = model(src);
    assert!(m.steps((0.0, 1.0)).ends.iter().any(|&t| (t - 0.5).abs() < 1e-12));
    near(m.at(0.5).effort[0], 238.383, 1e-6, "m g r");
    claim_value(src, "effort-limits:root/arm/bar", Status::Fails, -1.383, 1e-5);
}

#[test]
fn a_rating_dip_on_a_step_boundary_is_measured() {
    let src = r#"(import "std")
        (gravity 0 0 0)
        (t-span 0 1s)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (slide-axis (q 0))
          (instance c block (at) (slide x q)
            (effort-limits -2N (* 1N (min 2 (* 0.0016 (square (- (diff q t) 250))))))))
        (assembly root (instance a (slide-axis (* 500 (/ t 1s) (/ t 1s)))))"#;
    let a = asserts_at(src, &[]).remove(0).check;
    let t = a.motion.unwrap().motion.t.unwrap();
    let x = witness(&a.evidence);
    assert!(a.status == Status::Fails && x < 0.0 && (x - (0.0016 * (1000.0 * t - 250.0).powi(2) - 1.0)).abs() < 1e-6, "{x} at {t}");
    let m = model(src);
    let minimum = m.steps((0.0, 1.0)).ends.windows(2).map(|w| m.at(ink_core::eval::span_mid((w[0], w[1]))).margin(0)).fold(f64::INFINITY, f64::min);
    near(minimum, -1.0, 1e-6, "margin at the bottom of the rating dip");
    let narrow = src.replace("0.0016", "1000000").replace("t) 250", "t) 251.23");
    let a = asserts_at(&narrow, &[]).remove(0).check;
    let t = a.motion.as_ref().and_then(|m| m.motion.t).unwrap_or(f64::NAN);
    assert!(a.status == Status::Fails && (t - 0.25123).abs() < 1e-5, "{:?} at {t}", a.status);
    let point = &claims_at_moment(&narrow, 0.25123)[0];
    assert!(point.1 == Status::Fails && (point.3 + 1.0).abs() < 1e-6, "{point:?}");
}

/// By hand: I alpha = (pi r^2 h rho) r^2 / 2 alpha = 12.8039 N mm; measured 0.03% high it reads 12.8077.
#[test]
fn an_effort_within_its_masses_accuracy_of_its_limit_is_not_decided() {
    for (limit, want) in [("12.806", Status::Unknown), ("12.5", Status::Fails), ("13.5", Status::Holds)] {
        let r = asserts_at(&rotor(limit, ""), &[]).into_iter().find(|x| x.name == "effort-limits:root/j/r").unwrap();
        assert_eq!(r.check.status, want, "{limit}: {:?}", r.check.evidence);
    }
}

#[test]
fn an_effort_claims_accuracy_eases_its_limits_by_no_more_than_its_band_allows() {
    let src = |e: f64, pair: bool| {
        let pair = if pair { "(load p root/c/b (force 1e8N 0 0)) (load n root/c/b (force -1e8N 0 0))" } else { "" };
        format!(
            r#"(import "std") (gravity 0 0 0)
            (body block (shape (box 100 100 100)) (attr mass 1kg))
            (assembly (cart (x 0)) (instance b block (at) (slide x x) (effort-limits -10N 10N (accuracy 0.6N))))
            (assembly root (instance c (cart 0)))
            (load e root/c/b (force {e}N 0 0)) {pair}"#
        )
    };
    let status = |e: f64, pair: bool| claims_at_moment(&src(e, pair), 0.0).into_iter().find(|c| c.0 == "effort-limits:root/c/b").expect("its claim");
    let m = model(&src(10.5, true));
    let band = m.effort_band(0, &m.at(0.0));
    assert!((0.19..0.21).contains(&band), "{band}");
    let mut seen = Vec::new();
    for e in [9.9, 10.0, 10.2, 10.3, 10.4, 10.5, 10.7, 10.8, 10.9, 11.0] {
        let c = status(e, true);
        let want = if e <= 10.6 - band - 1e-9 {
            Status::Holds
        } else if e > 10.6 + band + 1e-9 {
            Status::Fails
        } else {
            Status::Unknown
        };
        assert_eq!(c.1, want, "{e}: {c:?}");
        if c.1 == Status::Unknown {
            assert!(c.2.contains("eased by its accuracy") && c.2.contains("only within rounding"), "{e}: {c:?}");
        }
        seen.push(c.1);
    }
    assert!(seen.contains(&Status::Unknown) && seen.windows(2).all(|w| !(w[0] != Status::Holds && w[1] == Status::Holds)), "{seen:?}");
    assert_eq!(status(10.5, false).1, Status::Holds);
    assert_eq!(status(10.7, false).1, Status::Fails);
}

#[test]
fn a_measured_effort_eased_by_its_accuracy_carries_its_band() {
    let t = 0.05;
    let base = rotor("12", "");
    let m = model(&base);
    let read = m.point_effort(0, t, 0.0).expect("past its limit");
    let over = read.effort.abs() - 12.0;
    assert!(read.measured && !read.holds && read.band > 0.0 && over > 2.0 * read.band, "{read:?}");
    let src = |tol: f64| base.replace("12N*mm)", &format!("12N*mm (accuracy {tol}N*mm))"));
    let claim = |tol: f64| claims_at_moment(&src(tol), t).into_iter().find(|c| c.0 == "effort-limits:root/j/r").expect("its claim").1;
    assert_eq!(claim(0.5 * (over - read.band)), Status::Fails);
    assert_eq!(claim(over), Status::Unknown);
    assert_eq!(claim(over + 2.0 * read.band), Status::Holds);
}

#[test]
fn an_eased_rating_the_effort_never_meets_needs_no_halving() {
    let src = |limits: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1.1s)
        (body rotor (shape (cylinder-z 4 30)) (attr mass 10g))
        (body block (shape (box 40 40 20)) (attr mass 100g))
        (assembly (lift (a 0))
          (instance rotor rotor (at) (turn z a) (effort-limits {limits}))
          (instance c block (at (move 0 0 100)) (slide z (* 8 (/ a 360))))
          (relate rotor c (lead-screw 8 (+ 0.4 (* 1e-12 (/ t 1s))) 0.3)))
        (assembly root (instance l (lift (* 360 (/ t 1s)))))
        (load w root/l/c (force 0 0 -10N))"#
        )
    };
    let e = model(&src("-1e6N*mm 1e6N*mm")).at(0.5).effort[0];
    assert!(e > 1.0, "{e}");
    let rating = |under: f64| format!("(* 1N*mm (+ {:.9} (* 0.75 (sin (* 1340509.0909deg/s t))))) 1e6N*mm", e - under);
    let (eased, literal) = (src(&format!("{} (accuracy 2N*mm)", rating(0.5))), src(&rating(2.5)));
    let steps = |s: &str| model(s).steps_eased((0.0, 1.1), 0, 2.0).ends.len() - 1;
    let (n, want) = (steps(&eased), steps(&literal));
    assert!(n <= want + 4, "{n} steps, against {want} for the literal rating");
    let nominal = model(&eased).steps((0.0, 1.1)).ends.len() - 1;
    assert!(nominal > 64 * want, "the efforts' steps eased by a claim's accuracy: {nominal}");
    for s in [&eased, &literal] {
        let c = claims(s);
        assert!(c[0].1 == Status::Holds && c[0].3.contains("not bounded between its moments ("), "{c:?}");
    }
    assert_ne!(claims(&src(&rating(0.5)))[0].1, Status::Holds);
}

#[test]
fn an_effort_claims_accuracy_eases_no_other_claim() {
    let src = |limits: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1.1s)
            (body block (shape (box 100 100 100)) (attr mass 1kg))
            (assembly (lift (z 0)) (instance b block (at) (slide z z) (effort-limits {limits})))
            (assembly (cart (x 0)) (instance b block (at) (slide x x) (effort-limits -1e3N 1e3N)))
            (assembly root (instance a (lift 0)) (instance c (cart (* 100 (- (/ t 1.1s) (/ (sin (* 327.2727272727deg/s t)) (* 2 pi)))))))
            (require cool (value (effort-rms root/c/b) < 1N))
            (require up (value (nth (reaction root) 2) > 0))"#
        )
    };
    let e = model(&src("-1e3N 1e3N")).at(0.5).effort[0];
    assert!((e - 9.81).abs() < 1e-6, "{e}");
    let rating = format!("(* 1N (+ {:.9} (* 0.75 (sin (* 1340509.0909deg/s t))))) 1e3N", e - 0.5);
    let (eased, nominal) = (src(&format!("{rating} (accuracy 2N)")), src(&rating));
    let span = (0.0, 1.1);
    let (me, mn) = (model(&eased), model(&nominal));
    let (se, sn) = (me.steps(span), mn.steps(span));
    assert!(se.ends == sn.ends && se.loose == sn.loose, "{} steps eased, {} not", se.ends.len() - 1, sn.ends.len() - 1);
    let (re, rn) = (me.rms(1, span).unwrap(), mn.rms(1, span).unwrap());
    assert!(re.0.to_bits() == rn.0.to_bits() && re.1.to_bits() == rn.1.to_bits(), "{re:?} {rn:?}");
    assert!(me.steps_eased(span, 0, 2.0).ends.len() * 64 < se.ends.len(), "a's claim's steps not eased");
    let (ce, cn) = (every_claim_at(&eased, &[]), every_claim_at(&nominal, &[]));
    let others = |c: &[(String, Status, String, String)]| c.iter().filter(|x| !x.0.contains("root/a/")).cloned().collect::<Vec<_>>();
    assert!(others(&ce) == others(&cn) && others(&ce).len() == 3, "{ce:?}\n{cn:?}");
    let a = |c: &[(String, Status, String, String)]| c.iter().find(|x| x.0 == "effort-limits:root/a/b").expect("a's claim").1;
    assert!(a(&ce) == Status::Holds && a(&cn) != Status::Holds, "{ce:?}");
}

/// A refusal counts where the answer rests on it: behind the branch of a drive that is taken, and in a body that moves.
/// One that stands still, and a wire that was not laid, are left out and named.
#[test]
fn a_refusal_stops_only_the_effort_that_rests_on_it() {
    let rig = |drive: &str, more: &str, placed: &str| {
        format!(
            "(import \"std\") (gravity 0 0 -9.81m/s2) (t-span 0 1s) (param u 1) (def no (estimate-when 0 0 \"stop unavailable\"))
            (body car (shape (box 10 10 10)) (attr density 1g/cm3)) (body cover (shape (box (+ 50 no) 5 5)) (attr density 1g/cm3)) {more}
            (assembly (rig (q 0)) (instance car car (at) (slide z q) (effort-limits -1N 1N)) {placed})
            (assembly root (instance r (rig {drive})))"
        )
    };
    let two = "(* 2 (/ t 1s))";
    let asked = |src: &str| super::reacting(src, &[], false).map(|m| (m.read(0.5).effort[0], m.left_out.clone(), m.refused(0, &m.read(0.5)).map(|e| e.why))).map_err(|e| e.message);
    let (plain, none, _) = asked(&rig(two, "", "")).unwrap();
    assert!((plain - 0.00981).abs() < 1e-6 && none.is_empty(), "{plain}");
    // Behind a branch: not taken it is no part of the drive, taken it is.
    assert_eq!(asked(&rig(&format!("(select u (+ 5 no) {two})"), "", "")).unwrap().0, plain);
    assert!(asked(&rig(&format!("(select (- u) (+ 5 no) {two})"), "", "")).map_or_else(|e| e, |r| r.2.unwrap_or_default()).contains("stop unavailable"));
    // A cover that stands still, a wire that moves, and a part that moves.
    let (effort, left, _) = asked(&rig(two, "", "(instance cover cover (at (move 50 0 0)))")).unwrap();
    assert_eq!((effort, &left[..]), (plain, &[("root/r/cover".to_string(), "stop unavailable".to_string())][..]));
    let wire = "(body wire (shape (box (+ 50 no) 1 1)) (attr density 1g/cm3) (attr harness \"wire\"))";
    let (effort, left, _) = asked(&rig(two, wire, "(instance wire wire (at (move 0 0 q)))")).unwrap();
    assert_eq!((effort, left[0].0.as_str()), (plain, "root/r/wire"));
    assert!(asked(&rig(two, "", "(instance cover cover (at (move 0 0 q)))")).unwrap_err().contains("'root/r/cover' is not available: stop unavailable"));
}

/// A cosine from rest to rest, held from the moment it ends: at the span's end, inside it, or not at all, one answer. Held from
/// anywhere else its speed jumps, and there is none.
#[test]
fn a_motion_held_where_it_comes_to_rest_keeps_its_answer() {
    let src = |s: &str, span: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 {span})
            (body cart (shape (box 20 20 10)) (attr mass 20g))
            (assembly (axis (s 0)) (instance cart cart (at) (slide x s) (effort-limits -4N 4N)))
            (assembly root (instance a (axis (* 200 (- 1 (cos (* 45deg/s {s})))))))"#
        )
    };
    let peak = 20.0 * 200.0 * (std::f64::consts::PI / 4.0).powi(2) * 1e-6;
    for (s, span) in [("t", "4s"), ("(clamp t 0 4s)", "4s"), ("(min t 4s)", "4s"), ("(clamp t 0 4s)", "6s")] {
        let steps = model(&src(s, span)).steps((0.0, 4.0));
        assert!(steps.unchecked.is_empty() && steps.loose.is_empty(), "{s} over {span}: {:?} unchecked, {:?} loose", steps.unchecked, steps.loose);
        claim_value(&src(s, span), "effort-limits:root/a/cart", Status::Holds, 4.0 - peak, 1e-6);
    }
    assert!(!model(&src("(min t 3.9s)", "4s")).steps((0.0, 4.0)).unchecked.is_empty());
}

/// A speed that goes as |t - 2|^0.9 there has no jump, and the acceleration no bound: no force is enough, by however little the speed changes in a
/// float's step of time.
#[test]
fn a_speed_with_an_unbounded_rise_is_not_taken_for_a_steady_one() {
    for power in [1.6, 1.9, 1.99] {
        let src = format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 4s) (body cart (shape (box 20 20 10)) (attr mass 20g))
            (assembly (axis (s 0)) (instance cart cart (at) (slide x s) (effort-limits -0.2N 0.2N)))
            (assembly root (instance a (axis (* 100 (pow (abs (/ (- t 2s) 1s)) {power})))))"#
        );
        assert_ne!(claims(&src)[0].1, Status::Holds, "{power}");
        assert!(!model(&src).steps((0.0, 4.0)).unchecked.is_empty(), "{power}");
    }
}
