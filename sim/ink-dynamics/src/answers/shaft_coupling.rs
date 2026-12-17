//! A shaft coupling: two coaxial joints joined by torque-only lines, so each side's reaction is its own bodies'.
use super::bounded::{dense_peak, every_moment_inside};
use super::{asserts_at, doc, every_claim_at, load_error, model, near, reacting, values_at};
use ink_lang::claims::Status;

const G: f64 = 9.81;
/// The rotor's and the drum's mass (kg), centre along the axis (mm) and moment about it (g mm²).
/// Square prisms in the hand-worked tests: the kernel proves a prism's centre to rounding, where a cylinder's is
/// known only to its measure's bounds (a tenth of a mm along the rotor's axis), so the hand calc holds to 1e-6.
const ROTOR: (f64, f64, f64) = (0.14, 20.0, 10080.0);
const DRUM: (f64, f64, f64) = (1.0, 80.0, 450_000.0);
/// 1000 t² deg: 2000 deg/s² throughout.
const ALPHA: f64 = 2000.0 * std::f64::consts::PI / 180.0;

/// A motor's rotor on its joint and a drum on a joint of its own, on one axis along z, gravity across it (-y). `drum` is the
/// drum's placement and motion, `relate` the relation between them.
fn hoist(drum: &str, relate: &str, claims: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (move (box 24 24 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (box 60 60 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(assembly (hoist (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance drum drum {drum})
  {relate})
(assembly root (instance h (hoist (* 1000 (/ t 1s) (/ t 1s)))))
{claims}"#
    )
}

const SIX: &str = r#"(def m (reaction root/h/rotor (at)))
(def d (reaction root/h/drum (at)))
(require m-fx (value (nth m 0) > -1e9N)) (require m-fy (value (nth m 1) > -1e9N)) (require m-fz (value (nth m 2) > -1e9N))
(require m-mx (value (nth m 3) > -1e9N*mm)) (require m-my (value (nth m 4) > -1e9N*mm)) (require m-mz (value (nth m 5) > -1e9N*mm))
(require d-fx (value (nth d 0) > -1e9N)) (require d-fy (value (nth d 1) > -1e9N)) (require d-fz (value (nth d 2) > -1e9N))
(require d-mx (value (nth d 3) > -1e9N*mm)) (require d-my (value (nth d 4) > -1e9N*mm)) (require d-mz (value (nth d 5) > -1e9N*mm))"#;

const COUPLED: &str = "(relate rotor drum (shaft-coupling))";

fn torque() -> f64 {
    1e-6 * (ROTOR.2 + DRUM.2) * ALPHA
}

/// By hand: each part's joint holds its own weight, m g up (+y), at its centre, so a moment -z m g about x at the world's
/// origin; the motor's joint passes the whole effort, (Jr + Jd) alpha, and the drum's, passive, none along its axis.
#[test]
fn a_shaft_coupling_gives_each_joint_its_own_bodies_load_by_hand() {
    let src = hoist(
        "(at) (turn z a)",
        COUPLED,
        &format!(
            "{SIX}\n(def tq (tension root/h/rotor root/h/drum))
(require drive (value (nth tq 0) > -1e9N*mm)) (require back (value (nth tq 1) > -1e9N*mm))"
        ),
    );
    for t in [0.1, 0.5, 0.9] {
        let of = values_at(&src, t);
        let (mr, zr, _) = ROTOR;
        let (md, zd, jd) = DRUM;
        for (side, m, z) in [("m", mr, zr), ("d", md, zd)] {
            let w = m * G;
            let tol = 1e-6 * (1.0 + w * z);
            near(of(&format!("{side}-fx")), 0.0, tol, &format!("{side}: no force across the weight"));
            near(of(&format!("{side}-fy")), w, tol, &format!("{side}: its own weight, and only its own"));
            near(of(&format!("{side}-fz")), 0.0, tol, &format!("{side}: no thrust"));
            near(of(&format!("{side}-mx")), -z * w, tol, &format!("{side}: its own weight's tilt"));
            near(of(&format!("{side}-my")), 0.0, tol, &format!("{side}: no tilt about y"));
        }
        near(of("m-mz"), torque(), 1e-9 * torque(), "the motor's joint passes the whole effort");
        near(of("d-mz"), 0.0, 1e-9 * torque(), "the drum's passive joint passes none along its axis");
        near(of("drive"), 1e-6 * jd * ALPHA, 1e-9 * torque(), "the coupling passes the drum's need");
        near(of("back"), 0.0, 1e-9 * torque(), "and nothing the other way");
    }
    near(model(&src).at(0.5).effort[0], torque(), 1e-9 * torque(), "the motor's effort: rotor and drum, (Jr + Jd) alpha");
    let m = reacting(&src, &["root/h/rotor", "root/h/drum"], false).unwrap_or_else(|e| panic!("{}", e.message));
    for r in &m.reactions {
        assert!(r.moves_with.is_empty(), "{}: {:?}", r.path, r.moves_with);
    }
}

/// Without the coupling the drum moves with the rotor and is not on it: each reaction is refused (moves_with), as before.
#[test]
fn a_drum_on_its_own_joint_with_no_coupling_is_refused_and_coupled_is_not() {
    let refused = every_claim_at(&hoist("(at) (turn z a)", "", SIX), &[]);
    let m = refused.iter().find(|c| c.0 == "m-fy").expect("the claim");
    assert!(m.1 == Status::Unknown && m.2.contains("moves_with") && m.2.contains("shaft coupling"), "{m:?}");
    let coupled = every_claim_at(&hoist("(at) (turn z a)", COUPLED, SIX), &[]);
    assert!(coupled.iter().filter(|c| !c.0.starts_with("effort-limits")).all(|c| c.1 == Status::Holds), "{coupled:?}");
}

/// A drum turned over (its z down the motor's -z) turns by -a about its own z: the same turning, on the same axis.
#[test]
fn a_drum_turned_over_on_the_same_axis_is_coupled_alike() {
    let src = hoist(
        "(at (rot-x 180)) (turn z (* -1 a))",
        COUPLED,
        &format!(
            "{SIX}\n(def tq (tension root/h/rotor root/h/drum))
(require drive (value (nth tq 0) > -1e9N*mm))"
        ),
    );
    let of = values_at(&src, 0.5);
    let (md, zd, jd) = DRUM;
    near(of("d-fy"), md * G, 1e-6, "the drum's weight");
    near(of("d-mx"), zd * md * G, 1e-6 * zd * md * G, "its tilt, its centre now at -80 mm");
    near(of("d-mz"), 0.0, 1e-9 * torque(), "its passive joint passes none");
    near(of("m-mz"), torque(), 1e-9 * torque(), "the motor's effort");
    near(of("drive"), 1e-6 * jd * ALPHA, 1e-9 * torque(), "the coupling passes the drum's need");
    let wrong = every_claim_at(&hoist("(at (rot-x 180)) (turn z a)", COUPLED, SIX), &[]);
    let d = wrong.iter().find(|c| c.0 == "d-fy").expect("the claim");
    assert!(d.1 == Status::Unknown && d.2.contains("turns its parts apart") && d.2.contains("turn as one"), "{d:?}");
}

#[test]
fn a_shaft_coupling_off_its_axis_or_on_a_slide_is_refused() {
    let cases = [
        ("(at (move 1 0 0)) (turn z a)", "1.000000 mm off it"),
        ("(at (rot-x 1)) (turn z a)", "1.000000 deg from it"),
        ("(at (move 0 0 0)) (slide z (* 8 (/ a 360)))", "a slide"),
        ("(at) (turn z (* 2 a))", "turn as one"),
    ];
    for (drum, why) in cases {
        let c = every_claim_at(&hoist(drum, COUPLED, SIX), &[]);
        let d = c.iter().find(|c| c.0 == "d-fy").expect("the claim");
        assert!(d.1 == Status::Unknown && d.2.contains(why), "{drum}: {d:?}");
        let m = c.iter().find(|c| c.0 == "m-fy").expect("the claim");
        assert!(m.1 == Status::Unknown && m.2.contains(why), "{drum}: {m:?}");
    }
    let fixed = every_claim_at(&hoist("(at)", COUPLED, SIX), &[]);
    let m = fixed.iter().find(|c| c.0 == "m-fy").expect("the claim");
    assert!(m.1 == Status::Unknown && m.2.contains("rides no joint"), "{m:?}");
}

#[test]
fn a_torque_line_takes_no_efficiency_pretension_stiffness_or_line_of_force() {
    let with = |couple: &str| {
        let kind = format!("(fn odd (fa fb sa sb) (let ((o (get fa \"origin\")) (ax (get fa \"z\"))) (relation odd {couple})))");
        load_error(&format!("{kind}\n{}", hoist("(at) (turn z a)", "(relate rotor drum odd)", "")))
    };
    let lines = "(vec (vec \"torque\" o ax) (vec \"torque\" o (neg ax)))";
    let e = with(&format!("(couple {lines} 0 0.98)"));
    assert!(e.contains("passes its torque whole") && e.contains("give no efficiency"), "{e}");
    assert!(with(&format!(r#"(couple {lines} "unknown")"#)).contains("holds no pretension"));
    let e = with(&format!("(couple {lines} 10N)"));
    assert!(e.contains("holds no pretension"), "{e}");
    let e = with(&format!("(couple {lines} 0 (tensile-stiffness 1000N))"));
    assert!(e.contains("torsional stiffness is not modelled"), "{e}");
    let e = with("(couple (vec (vec \"torque\" o ax) (vec o ax 1)) 0)");
    assert!(e.contains("all torque-only lines or none"), "{e}");
    let e = with("(couple (vec (vec \"torque\" o)) 0)");
    assert!(e.contains("(vec \"torque\" P U)"), "{e}");
}

/// motor -> shaft coupling -> pinion shaft on its own joint -> mesh (0.98) -> wheel shaft, a drag on the wheel, at a steady speed:
/// by hand the effort is the drag over the ratio, over the mesh's efficiency driving and times it driven back (AGMA), and the
/// motor's joint carries its rotor's weight alone.
#[test]
fn a_coupling_into_a_lossy_gearbox_by_hand() {
    let src = |drag: f64| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body rotor (shape (move (box 24 24 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body shaft (shape (move (cylinder-z 4 60) 0 0 30)) (attr density 7.85g/cm3))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body wheel (shape (gear 40)) (attr density 7.85g/cm3))
(assembly input (instance s shaft) (instance p pinion (at (move 0 0 40))))
(assembly (box (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance i input (at (move 0 0 50)) (turn z a))
  (instance w wheel (at (move 60 0 90)) (turn z (mesh-turn 20 40 0 a)))
  (relate rotor i (shaft-coupling))
  (relate i/p w (gear-mesh 20 40 2 20 0 0.98)))
(assembly root (instance g (box (* 360 (/ t 1s)))))
(load drag root/g/w (torque 0 0 {drag}N*mm))
(def m (reaction root/g/rotor (at)))
(def ms (vec (reaction root/g/rotor (at)) (reaction root/g/i (at)) (reaction root/g/w (at)) (reaction root (at))))
(require m-fx (value (nth m 0) > -1e9N)) (require m-fy (value (nth m 1) > -1e9N)) (require m-mx (value (nth m 3) > -1e9N*mm))
(require m-mz (value (nth m 5) > -1e9N*mm))
(require i-mz (value (nth (nth ms 1) 5) > -1e9N*mm))
(require fy (value (+ (nth (nth ms 0) 1) (nth (nth ms 1) 1) (nth (nth ms 2) 1)) > -1e9N))
(require fx (value (+ (nth (nth ms 0) 0) (nth (nth ms 1) 0) (nth (nth ms 2) 0)) > -1e9N))
(require root-fy (value (nth (nth ms 3) 1) > -1e9N))
(def tq (tension root/g/rotor root/g/i))
(require through (value (max (nth tq 0) (nth tq 1)) > -1e9N*mm))"#
        )
    };
    // The wheel turns back at half the pinion's speed: a drag +z on it resists, and its effort is drag / 2 over the efficiency.
    for (drag, eff) in [(2000.0, 1.0 / 0.98), (-2000.0, 0.98)] {
        let s = src(drag);
        let of = values_at(&s, 0.3);
        let effort = drag * 0.5 * eff;
        near(of("m-mz"), effort, 1e-6 * effort.abs(), &format!("drag {drag}: the motor's joint passes the effort"));
        near(of("through"), effort.abs(), 1e-6 * effort.abs(), &format!("drag {drag}: the coupling passes it"));
        let (mr, zr, _) = ROTOR;
        let tol = 1e-6 * (1.0 + zr * mr * G);
        near(of("m-fy"), mr * G, tol, "the motor's joint: its rotor's weight alone, none of the mesh's push");
        near(of("m-fx"), 0.0, tol, "no mesh force across it");
        near(of("m-mx"), -zr * mr * G, tol, "its rotor's tilt alone");
        near(model(&s).at(0.3).effort[0], effort, 1e-6 * effort.abs(), &format!("drag {drag}: the effort over the mesh's loss"));
        let weight = of("root-fy");
        assert!(weight > mr * G, "every body's weight: {weight}");
        near(of("fy"), weight, 1e-6 * weight, "the joints together hold every body's weight: the coupling and the mesh move no force out");
        near(of("fx"), 0.0, 1e-6 * weight, "and nothing across it");
    }
}

/// A bounded effort claim through a shaft coupling: each step's bound holds the effort at every moment within it, and a limit
/// 1% past the peak is proven at every moment of the span.
#[test]
fn a_shaft_couplings_effort_is_proven_over_its_steps() {
    let src = |limit: f64| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (move (cylinder-z 5 40) 0 0 20)) (attr density 7.85g/cm3))
(body drum (shape (move (cylinder-z 30 50) 0 0 80)) (attr density 2.7g/cm3))
(assembly (hoist (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -{limit:.12}N*mm {limit:.12}N*mm))
  (instance drum drum (at) (turn z a))
  (relate rotor drum (shaft-coupling)))
(assembly root (instance h (hoist (* 120 (sin (* 540deg/s t))))))
(load drag root/h/drum (torque 0 0 (* 1N*mm (* 400 (sin (* 700deg/s t))))))"#
        )
    };
    let mut m = model(&src(1e6));
    m.bounded(0).unwrap_or_else(|why| panic!("not bounded: {why}"));
    every_moment_inside(&mut m, 0, (0.0, 1.0), 200);
    let peak = dense_peak(&m, 0, (0.0, 1.0), 4000);
    let claim = |limit: f64| asserts_at(&src(limit), &[]).into_iter().find(|x| x.name == "effort-limits:root/h/rotor").expect("the claim").check;
    let over = claim(1.01 * peak);
    let basis = over.motion.and_then(|m| m.basis).unwrap_or_default();
    assert_eq!(over.status, Status::Holds, "1% over its peak {peak}: {basis}");
    assert!(basis.contains("within its limits at every moment of the span"), "{basis}");
    assert_eq!(claim(0.99 * peak).status, Status::Fails, "1% under its peak {peak}");
}

fn stiff_shaft(extra: &str, drum_at: &str, relate: &str) -> String {
    format!(
        r#"(import "std")
(body rotor (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 1000g*mm2))
(body drum (shape (move (cylinder-z 5 10) 0 0 40)) (attr density 1g/cm3) (attr spin-inertia 49000g*mm2))
{extra}
(assembly (m (s 0))
  (instance rotor rotor (at) (turn z 0) (stiffness 20000N*mm))
  (instance drum drum {drum_at} (turn z 0))
  (relate rotor drum {relate}))
(assembly root (instance a (m 0)))"#
    )
}

fn sim_hoist(instances: &str, cmd_target: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (move (cylinder-z 12 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (cylinder-z 30 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(def turned (simulate 0))
(assembly (hoist (a 0))
  {instances}
  (relate rotor drum (shaft-coupling)))
(assembly root (instance h (hoist turned)))
(command {cmd_target} 20)
(require turned-by (value turned > -1e9))"#
    )
}

/// A stiff motor joint (a stepper's holding stiffness K) holding a drum through a rigid shaft coupling rings at sqrt(K / (Jr + Jd)).
#[test]
fn a_shaft_coupling_ties_the_drums_inertia_into_the_motors_mode() {
    let d = doc(&stiff_shaft("", "(at)", "(shaft-coupling)"));
    let modes = crate::model::modes::modes(&d.reloader().unwrap(), "root", 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    let want = (1e6 * 20000.0 / 50000.0f64).sqrt() / (2.0 * std::f64::consts::PI);
    let f: Vec<f64> = modes.modes.iter().map(|x| x.frequency).collect();
    assert!(f.len() == 1 && (f[0] / want - 1.0).abs() < 1e-9, "{f:?} against {want}");
}

/// A motor's constant command accelerates its rotor and the drum it is coupled to: 0.5 (C / (Jr + Jd)) t².
#[test]
fn a_simulated_motor_turns_its_coupled_drum() {
    let src = sim_hoist("(instance rotor rotor (at) (turn z a) (effort-limits -100N*mm 100N*mm)) (instance drum drum (at) (turn z a))", "root/h/rotor");
    let of = values_at(&src, 0.5);
    let alpha = 20.0 / (1e-6 * (ROTOR.2 + DRUM.2));
    near(of("turned-by"), (0.5 * alpha * 0.25).to_degrees(), 1e-6 * (0.5 * alpha * 0.25).to_degrees(), "half alpha t², alpha the command over both inertias");
}

/// Regression checks for shaft-coupling soundness across modes, simulation, tight angular rates, bounded steps, and sub-tolerance offset.
#[test]
fn shaft_coupling_soundness_across_modes_sim_rates_and_bounds() {
    // S1: modes must refuse shafts offset by 1 mm rather than returning a coupled mode.
    let offset_modes = doc(&stiff_shaft("", "(at (move 1 0 0))", "(shaft-coupling)"));
    let err = crate::model::modes::modes(&offset_modes.reloader().unwrap(), "root", 0.0).err().expect("offset shafts must fail modes");
    assert!(err.message.contains("off it"), "{}", err.message);

    // S2: forward simulation must refuse shafts offset by 1 mm.
    let offset_sim = sim_hoist("(instance rotor rotor (at) (turn z a) (effort-limits -100N*mm 100N*mm)) (instance drum drum (at (move 1 0 0)) (turn z a))", "root/h/rotor");
    let sim_claims = every_claim_at(&offset_sim, &[]);
    let sim_c = sim_claims.iter().find(|c| c.0 == "turned-by").expect("turned-by claim");
    assert_eq!(sim_c.1, Status::Unknown, "offset shaft simulation must be refused: {sim_c:?}");
    assert!(sim_c.2.contains("off it"), "{sim_c:?}");

    // S3: 1.001*a (above roundoff, below 1e-3) and a + 180*(t/1s) (explicit time spin) must both be refused.
    for (drum_turn, label) in [("(at) (turn z (* 1.001 a))", "1.001*a"), ("(at) (turn z (+ a (* 180 (/ t 1s))))", "a + 180*t")] {
        let src = hoist(drum_turn, COUPLED, "(def tq (tension root/h/rotor root/h/drum))\n(require drive (value (nth tq 0) > -1e9N*mm))");
        let m = model(&src).at(0.5);
        assert!(m.coupling.is_some(), "{label} must refuse coupling: {:?}", m.coupling);
        let claims = every_claim_at(&src, &[]);
        let c = claims.iter().find(|c| c.0 == "drive").expect("drive claim");
        assert_eq!(c.1, Status::Unknown, "{label} must not settle tension: {c:?}");
    }

    // S4: (1 + 0.1*t/1s)*a matches at t = 0 only; bounded step certification must refuse it.
    let varying = hoist("(at) (turn z (* (+ 1 (* 0.1 (/ t 1s))) a))", COUPLED, "");
    let mv = model(&varying);
    assert!(mv.bounded(0).is_err(), "time-varying angular ratio must not certify bounded steps");

    // S5: a sub-tolerance offset (1e-7 mm) passes off_axis and must not fail (tension ...) for missing efficiency.
    let tiny_off = hoist("(at (move 1e-7 0 0)) (turn z a)", COUPLED, "(def tq (tension root/h/rotor root/h/drum))\n(require drive (value (nth tq 0) > 0N*mm))");
    let claims = every_claim_at(&tiny_off, &[]);
    let c = claims.iter().find(|c| c.0 == "drive").expect("drive claim");
    assert_eq!(c.1, Status::Holds, "1e-7 mm offset within alignment tolerance must hold tension: {c:?}");

    // S2 (placement-driven): coordinate moving an end through (at (rot-z a)) (turn z 0) must still refuse simulation.
    let placed_sim = sim_hoist(
        "(instance drive rotor (at (move 100 0 0)) (turn z a) (effort-limits -100N*mm 100N*mm)) (instance rotor rotor (at (rot-z a)) (turn z 0)) (instance drum drum (at) (turn z 0))",
        "root/h/drive",
    );
    let p_claims = every_claim_at(&placed_sim, &[]);
    let p_c = p_claims.iter().find(|c| c.0 == "turned-by").expect("turned-by claim");
    assert_eq!(p_c.1, Status::Unknown, "placement-driven mismatched shaft must refuse simulation: {p_c:?}");
    assert!(p_c.2.contains("turns its parts apart"), "expected shaft angular mismatch refusal, got: {p_c:?}");

    // S4 (placement spin): (at (rot-z (* 180 t^2))) on drum preserves axis/origin/drive but spins the endpoint; bounded must refuse.
    let spun_base = hoist("(at (rot-z (* 180 (/ t 1s) (/ t 1s)))) (turn z a)", COUPLED, "");
    assert!(model(&spun_base).bounded(0).is_err(), "time-spinning joint base frame must not certify bounded steps");

    // S7: zero torque axis vector U = (vec 0 0 0) must be rejected in modes and couplings (not pass via NaN).
    let zero_u =
        doc(&stiff_shaft("(fn bad-coupling () (lambda (fa fb sa sb) (relation bad (couple (vec (vec \"torque\" (get fa \"origin\") (vec 0 0 0))) 0))))", "(at)", "(bad-coupling)"));
    let err = crate::model::modes::modes(&zero_u.reloader().unwrap(), "root", 0.0).err().expect("zero axis U must fail modes");
    assert!(err.message.contains("zero or non-finite"), "{}", err.message);
}

/// A shaft coupling into a drum on a passive axial slide whose 10 N thrust nothing meets: the shaft has no loss, but its
/// motor's effort rests on a balance of the train that does not hold, and is refused. A coupled pair alongside, on its own
/// joints, stays settled.
#[test]
fn a_shaft_into_an_unmet_passive_balance_refuses_its_motor_and_leaves_another_train_settled() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (move (box 24 24 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (box 60 60 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(assembly (holder (a 0)) (instance drum drum (at) (turn z a)))
(assembly (hoist (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance h (holder a) (at) (slide z 0))
  (relate rotor h/drum (shaft-coupling)))
(assembly (plain (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance drum drum (at) (turn z a))
  (relate rotor drum (shaft-coupling)))
(assembly root
  (instance h (hoist (* 1000 (/ t 1s) (/ t 1s))))
  (instance p (plain (* 500 (/ t 1s) (/ t 1s))) (at (move 300 0 0))))
(load axial root/h/h/drum (force 0 0 (* 10N (sin (* 360deg/s t)))))"#;
    let m = model(src);
    let actuator = |path: &str| m.actuators.iter().position(|a| a.path == path).unwrap_or_else(|| panic!("{path}"));
    let (hoist, plain) = (actuator("root/h/rotor"), actuator("root/p/rotor"));
    let now = m.at_once(0.25);
    assert!(now.coupling.is_none(), "an unmet balance on one train is not the whole mechanism's: {:?}", now.coupling);
    for refusal in [m.refusal(hoist, &now), m.refusal_lossless(hoist, &now)] {
        let why = refusal.expect("the shaft's motor effort rests on the unmet axial balance");
        assert!(why.contains("not met"), "{why}");
    }
    assert_eq!(m.refusal(plain, &now), None, "the independent train is settled");
    assert_eq!(m.refusal_lossless(plain, &now), None, "the independent train is settled");
    near(now.effort[plain], 1e-6 * (ROTOR.2 + DRUM.2) * ALPHA / 2.0, 1e-9 * torque(), "rotor and drum, (Jr + Jd) alpha");
}

/// The missing mass prevents a balance on just one of the two shafts.
#[test]
fn a_missing_drum_mass_refuses_only_its_own_shaft() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body rotor (shape (box 24 24 40)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (box 60 60 50)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(body bare (shape (box 60 60 50)))
(assembly (weighed (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance drum drum (at (move 0 0 80)) (turn z a))
  (relate rotor drum (shaft-coupling)))
(assembly (partial (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance drum bare (at (move 0 0 80)) (turn z a))
  (relate rotor drum (shaft-coupling)))
(assembly root
  (instance h (weighed (* 1000 (/ t 1s) (/ t 1s))))
  (instance p (partial (* 500 (/ t 1s) (/ t 1s))) (at (move 300 0 0))))"#;
    let m = crate::build_kinematic(&doc(src).reloader().unwrap(), "root", [0.0, -G, 0.0], 0.0, &[]).unwrap();
    let actuator = |path: &str| m.actuators.iter().position(|a| a.path == path).unwrap();
    let (weighed, partial) = (actuator("root/h/rotor"), actuator("root/p/rotor"));
    let now = m.at_once(0.25);
    let shaft = m.coupling_index("root/p/rotor", "root/p/drum").unwrap();
    assert!(now.coupling_refusals[shaft].as_ref().unwrap().contains("root/p/drum"));
    assert!(m.refusal(partial, &now).unwrap().contains("no mass"));
    assert_eq!(m.refusal(weighed, &now), None);
    assert_eq!(m.refusal_lossless(weighed, &now), None);
    near(now.effort[weighed], torque(), 1e-9 * torque(), "rotor and drum");
}

/// A train whose lossless solve succeeds but whose friction pass fails must refuse both normal and
/// lossless effort queries consistently (matching its standalone refusal rather than publishing a
/// dirty friction effort), while an independent healthy shaft train alongside stays settled.
#[test]
fn a_friction_only_failure_refuses_lossless_effort_and_leaves_another_train_settled() {
    // A lead-screw whose driven screw sits on a passive (turn z 0) carrier while its nut slides on
    // ground: at unit efficiency (1.0), the carrier's axial torque balances cleanly; at 0.4
    // efficiency, screw friction adds a nonzero torque on the carrier that breaks the passive
    // balance in the loaded pass only.
    let make = |eff: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body rotor (shape (move (box 24 24 40) 0 0 20)) (attr mass 140g) (attr spin-inertia 10080g*mm2))
(body drum (shape (move (box 60 60 50) 0 0 80)) (attr mass 1kg) (attr spin-inertia 450000g*mm2))
(body nut (shape (box 60 60 50)) (attr mass 1kg))
(assembly (carrier (a 0)) (instance screw rotor (at) (turn z a) (effort-limits -1e5N*mm 1e5N*mm)))
(assembly (screw_train (a 0))
  (instance c (carrier a) (at) (turn z 0))
  (instance nut nut (at (move 0 0 80)) (slide z (* 8 (/ a 360))))
  (relate c/screw nut (lead-screw 8 {eff})))
(assembly (plain (a 0))
  (instance rotor rotor (at) (turn z a) (effort-limits -1e4N*mm 1e4N*mm))
  (instance drum drum (at) (turn z a))
  (relate rotor drum (shaft-coupling)))
(assembly root
  (instance s (screw_train (* 360 (/ t 1s))))
  (instance p (plain (* 500 (/ t 1s) (/ t 1s))) (at (move 300 0 0))))
(load push root/s/nut (force 0 0 -100N))
(load react root/s/c/screw (torque 0 0 (* 100N*mm (/ 8 (* 2 pi)))))"#
        )
    };
    let actuator = |m: &crate::Model, path: &str| m.actuators.iter().position(|a| a.path == path).unwrap_or_else(|| panic!("{path}"));
    // Sanity: at unit efficiency (no friction), the lead-screw train balances cleanly.
    let m_unit = model(&make("1"));
    let now_unit = m_unit.at_once(0.25);
    assert_eq!(m_unit.refusal(actuator(&m_unit, "root/s/c/screw"), &now_unit), None, "unit-efficiency screw must balance");

    // With friction (0.4), the friction pass fails: BOTH normal and lossless effort queries on the
    // screw must refuse consistently, while the independent healthy shaft train stays settled.
    let m = model(&make("0.4"));
    let (screw, plain) = (actuator(&m, "root/s/c/screw"), actuator(&m, "root/p/rotor"));
    let now = m.at_once(0.25);
    assert!(now.coupling.is_none(), "partial failure must stay scoped to the failing train: {:?}", now.coupling);
    assert!(m.refusal(screw, &now).is_some(), "normal effort query must refuse the friction-failed screw");
    assert!(m.refusal_lossless(screw, &now).is_some(), "lossless effort query must also refuse the friction-failed screw");
    assert_eq!(m.refusal(plain, &now), None, "independent shaft train must stay settled");
    assert_eq!(m.refusal_lossless(plain, &now), None, "independent shaft train must stay settled");
    near(now.effort[plain], 1e-6 * (ROTOR.2 + DRUM.2) * ALPHA / 2.0, 1e-9 * torque(), "independent shaft torque unchanged");
}
