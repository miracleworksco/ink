//! Loaded motion: whether an actuator is shown to move its load, under gravity, over the written motion. A separate
//! answer from each drive's own effort margin, which every case here keeps.

use super::{every_claim_at, near, view};
use crate::Dynamics;
use ink_lang::Package;
use ink_lang::claims::Status;
use ink_lang::command::{Args, Run};
use serde_json::Value as J;

const GRAVITY: &str = "(gravity 0 0 -9.81m/s2)";

fn checked(src: &str) -> J {
    Dynamics.check(&mut view(src, &[], 0.0)).remove("loaded_motion").unwrap_or_else(|| panic!("check reports no loaded_motion"))
}

fn effort(src: &str) -> J {
    effort_with(src, &[])
}

fn effort_with(src: &str, overrides: &[(String, ink_lang::Given)]) -> J {
    let Run::Model(run) = crate::command::COMMANDS[0].run else { panic!("effort reads a model") };
    run(&mut view(src, overrides, 0.0), &Args::parse(&["effort".to_string()])).unwrap_or_else(|e| panic!("{}", e.message))
}

/// The status and reasons, which are always a list of sentences.
fn loaded(out: &J) -> (&str, Vec<&str>) {
    let l = &out["loaded_motion"];
    let reasons = l["reasons"].as_array().unwrap_or_else(|| panic!("reasons are a list: {l}"));
    (l["status"].as_str().unwrap_or_else(|| panic!("a status: {l}")), reasons.iter().map(|r| r.as_str().unwrap_or_else(|| panic!("a reason is a sentence: {l}"))).collect())
}

fn check_status(src: &str) -> (String, Vec<String>) {
    let out = serde_json::json!({"loaded_motion": checked(src)});
    let (status, reasons) = loaded(&out);
    (status.to_string(), reasons.into_iter().map(str::to_string).collect())
}

/// The actuator's peak effort over the span, or its effort at a moment.
fn supplied(out: &J, path: &str) -> f64 {
    let a = out["actuators"].as_array().unwrap().iter().find(|a| a["path"] == path).unwrap_or_else(|| panic!("no actuator {path}: {out}"));
    a["peak"]["effort"].as_f64().or(a["effort"].as_f64()).unwrap_or_else(|| panic!("{path} has no effort: {a}"))
}

fn claim(src: &str, name: &str) -> Status {
    let c = every_claim_at(src, &[]);
    c.iter().find(|c| c.0 == name).unwrap_or_else(|| panic!("no claim {name}: {c:?}")).1
}

/// Trial 48: `tilt` turns the table and extends the ram, and no joint connects them.
fn tilting_table(gravity: &str) -> String {
    format!(
        r#"(import "std") {gravity} (param tilt 10)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (ram (e 0))
          (instance case block (at))
          (instance rod block (frame-of case) (slide x e) (effort-limits -100N 100N)))
        (assembly root
          (instance table block (at (rot-x tilt)))
          (instance r (ram (* 2 tilt)) (at (rot-x (* 0.5 tilt)) (move 0 500 -500))))"#
    )
}

#[test]
fn a_table_placed_by_its_rams_param_is_never_shown_to_be_moved() {
    for gravity in ["", GRAVITY] {
        let src = tilting_table(gravity);
        assert_eq!(claim(&src, "loaded-motion:root/r/rod:root/table"), Status::Unknown);
        if gravity.is_empty() {
            assert_eq!(claim(&src, "effort-limits:root/r/rod"), Status::Unknown);
        }
        let (status, reasons) = check_status(&src);
        assert_eq!(status, "unchecked", "{gravity}: {reasons:?}");
        assert!(reasons.iter().any(|r| r.contains("zero rate")), "{reasons:?}");
        assert!(reasons.iter().any(|r| r.contains("root/table") && r.contains("root/r/rod")), "{gravity}: {reasons:?}");
        let out = effort(&src);
        let (status, reasons) = loaded(&out);
        assert_eq!(status, "unknown", "{gravity}: {reasons:?}");
        assert!(reasons.iter().any(|r| r.contains("root/table")), "{gravity}: {reasons:?}");
        assert_eq!(reasons.iter().any(|r| r.contains("gravity")), gravity.is_empty(), "{gravity}: {reasons:?}");
    }
    // The rod's own margin is still answered: it carries its own weight along its tilted slide, far inside 100 N.
    let src = tilting_table(GRAVITY);
    assert!(supplied(&effort(&src), "root/r/rod").abs() < 9.81, "the rod's own weight at most");
    assert_eq!(claim(&src, "effort-limits:root/r/rod"), Status::Holds);
}

#[test]
fn a_lid_turned_by_the_drives_time_is_not_coupled_by_moving_at_a_rate() {
    let src = format!(
        r#"(import "std") {GRAVITY} (t-span 0 1s)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (m (a 0))
          (instance c block (at) (slide x a) (effort-limits -100N 100N))
          (instance lid block (at (rot-x (* 2 a)) (move 0 0 50))))
        (assembly root (instance d (m (* 20 (sin (* 180deg/s t))))))"#
    );
    let (status, reasons) = check_status(&src);
    assert_eq!(status, "unchecked", "{reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("root/d/lid") && r.contains("root/d/c")), "{reasons:?}");
    let out = effort(&src);
    let (status, reasons) = loaded(&out);
    assert_eq!(status, "unknown", "{reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("root/d/lid")), "{reasons:?}");
    assert_eq!(claim(&src, "effort-limits:root/d/c"), Status::Holds, "the slide's own margin is kept");
}

/// A 1 kg carriage lifting a 2 kg payload that rides its frame, at a steady 50 mm/s: 3 kg x 9.81 m/s2 = 29.43 N.
fn lift(limit: f64, rate: f64) -> String {
    format!(
        r#"(import "std") {GRAVITY} (t-span 0 1s)
        (body carriage (shape (box 100 100 20)) (attr mass 1000g))
        (body payload (shape (box 80 80 50)) (attr mass 2000g))
        (assembly (lift (s 0))
          (instance c carriage (at) (slide z s) (effort-limits -{limit}N {limit}N))
          (instance p payload (at (move 0 0 40) (frame-of c))))
        (assembly root (instance a (lift (* {rate} (/ t 1s)))))"#
    )
}

#[test]
fn a_payload_riding_the_carriages_frame_is_lifted_or_overloads_it() {
    for (limit, verdict, margin) in [(40.0, "verified", Status::Holds), (20.0, "failed", Status::Fails)] {
        let src = lift(limit, 50.0);
        assert_eq!(check_status(&src).0, "unchecked", "check runs no effort");
        let out = effort(&src);
        let (status, reasons) = loaded(&out);
        assert_eq!(status, verdict, "{limit} N: {reasons:?}");
        near(supplied(&out, "root/a/c").abs(), 3.0 * 9.81, 1e-6, "the carriage and its payload's weight");
        assert_eq!(claim(&src, "effort-limits:root/a/c"), margin, "{limit} N");
    }
}

#[test]
fn a_held_load_has_no_motion_to_verify() {
    let out = effort(&lift(40.0, 0.0));
    let (status, reasons) = loaded(&out);
    assert_eq!(status, "unknown", "{reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("rate")), "{reasons:?}");
    near(supplied(&out, "root/a/c").abs(), 3.0 * 9.81, 1e-6, "the weight it still holds");
}

/// A pinion racking a 0.5 kg rack up against gravity through a modeled mesh: 0.5 kg x 9.81 m/s2 x 10 mm = 49.05 N*mm.
fn rack(limit: f64, mesh: &str) -> String {
    format!(
        r#"(import "std") (gravity -9.81m/s2 0 0) (t-span 0 1s)
        (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 7.85g/cm3))
        (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -100 100) (- -40 y))) (attr mass 500g))
        (assembly (train (a 0))
          (instance m pinion (at (move 0 10 0)) (turn z a) (effort-limits -{limit}N*mm {limit}N*mm))
          (instance r rack (at) (slide x (* (/ (* pi 20) 360) a)))
          {mesh})
        (assembly root (instance tr (train (* 90 (/ t 1s)))))"#
    )
}

#[test]
fn a_rack_is_loaded_through_its_modeled_mesh_and_not_through_a_shared_angle() {
    const MESH: &str = "(relate m r (rack-mesh 20 1 20 0 1))";
    for (limit, verdict, margin) in [(100.0, "verified", Status::Holds), (25.0, "failed", Status::Fails)] {
        let src = rack(limit, MESH);
        let out = effort(&src);
        let (status, reasons) = loaded(&out);
        assert_eq!(status, verdict, "{limit} N*mm: {reasons:?}");
        near(supplied(&out, "root/tr/m").abs(), 49.05, 0.5, "the rack's weight at the pitch radius");
        assert_eq!(claim(&src, "effort-limits:root/tr/m"), margin, "{limit} N*mm");
    }
    // The prescribed coordinate still charges the rack's virtual work to the
    // pinion. Even the right number cannot establish the missing mesh.
    let out = effort(&rack(100.0, ""));
    let (status, reasons) = loaded(&out);
    assert_eq!(status, "unknown", "{reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("root/tr/r")), "{reasons:?}");
    near(supplied(&out, "root/tr/m").abs(), 49.05, 0.5, "the same ideal torque through a shared coordinate");
    assert_eq!(claim(&rack(100.0, ""), "loaded-motion:root/tr/m:root/tr/r"), Status::Unknown);
}

#[test]
fn a_moving_lift_needs_weight_mass_and_a_rating() {
    let src = lift(40.0, 50.0);
    for (case, why) in [
        (src.replace(GRAVITY, ""), "gravity"),
        (src.replace(GRAVITY, "(gravity 0 0 0)"), "Gravity is zero"),
        (src.replace("(attr mass 2000g)", ""), "root/a/p"),
        (src.replace("(effort-limits -40N 40N)", "(actuator)"), "effort-limits"),
    ] {
        let out = effort(&case);
        let (status, reasons) = loaded(&out);
        assert_eq!(status, "unknown", "{why}: {out}");
        assert!(reasons.iter().any(|r| r.contains(why)), "{why}: {reasons:?}");
    }
}

#[test]
fn a_lift_that_starts_at_rest_has_to_accelerate_the_payload() {
    let src = lift(31.0, 500.0).replace("(* 500 (/ t 1s))", "(* 500 (square (/ t 1s)))");
    let out = effort(&src);
    near(supplied(&out, "root/a/c"), 3.0 * (9.81 + 1.0), 1e-6, "weight plus inertia");
    assert_eq!(loaded(&out).0, "failed", "{out}");
}

#[test]
fn stacked_multi_axis_slides_verify_without_alias_false_positives() {
    let cnc = |z_limit: f64| {
        format!(
            r#"(import "std") {GRAVITY} (t-span 0 1s)
            (body stage (shape (box 100 100 20)) (attr density 2.7g/cm3))
            (body head (shape (box 40 40 40)) (attr density 7.85g/cm3))
            (assembly (cnc (ya 0) (xa 0) (za 0))
              (instance gantry stage (at) (slide y ya) (effort-limits -50N 50N))
              (instance xcar stage (at (frame-of gantry) (move 0 0 25)) (slide x xa) (effort-limits -50N 50N))
              (instance zcar head (at (frame-of xcar) (move 0 0 35)) (slide z za) (effort-limits -{z_limit}N {z_limit}N))
              (instance tool head (at (move 0 0 45) (frame-of zcar))))
            (assembly root (instance m (cnc (* 40 (/ t 1s)) (* 30 (/ t 1s)) (* 20 (/ t 1s)))))"#
        )
    };
    let ok = effort(&cnc(20.0));
    let (status, reasons) = loaded(&ok);
    assert_eq!(status, "verified", "3-axis stacked slides must verify cleanly: {reasons:?}");

    let over = effort(&cnc(5.0));
    let (status, reasons) = loaded(&over);
    assert_eq!(status, "failed", "overloaded z-axis on 3-axis stack must fail: {reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("root/m/zcar")), "{reasons:?}");
}

#[test]
fn ranged_parameter_must_be_pinned_for_loaded_motion_check() {
    // At nominal pay-g = 500 g, total mass is 1.5 kg -> 14.715 N (within 16 N).
    // At upper tol pay-g = 700 g, total mass is 1.7 kg -> 16.677 N (exceeds 16 N!).
    let tol_src = format!(
        r#"(import "std") {GRAVITY} (t-span 0 1s)
        (param pay-g 500 (tol -100 200))
        (body carriage (shape (box 100 100 20)) (attr mass 1000g))
        (body payload (shape (box 80 80 50)) (attr mass (* pay-g 1g)))
        (assembly (lift (s 0))
          (instance c carriage (at) (slide z s) (effort-limits -16N 16N))
          (instance p payload (at (move 0 0 40) (frame-of c))))
        (assembly root (instance a (lift (* 50 (/ t 1s)))))"#
    );
    let unpinned = effort(&tol_src);
    let (status, reasons) = loaded(&unpinned);
    assert_eq!(status, "unknown", "unpinned tol param must never falsely verify: {reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("pay-g") && r.contains("Pin ranged parameters")), "{reasons:?}");

    let safe = effort_with(&tol_src, &[("pay-g".into(), 500.0.into())]);
    assert_eq!(loaded(&safe).0, "verified", "pinned safe value should verify: {safe}");

    let overloaded = effort_with(&tol_src, &[("pay-g".into(), 700.0.into())]);
    assert_eq!(loaded(&overloaded).0, "failed", "pinned overloaded corner should fail: {overloaded}");

    // Named (ranged lo hi) must also refuse until pinned.
    let ranged_src = format!(
        r#"(import "std") {GRAVITY} (t-span 0 1s)
        (def scale (ranged 0.5 1.5))
        (body carriage (shape (box 100 100 20)) (attr mass 1000g))
        (assembly (lift (s 0))
          (instance c carriage (at) (slide z s) (effort-limits -20N 20N)))
        (assembly root (instance a (lift (* (* 50 scale) (/ t 1s)))))"#
    );
    let unpinned_r = effort(&ranged_src);
    let (status, reasons) = loaded(&unpinned_r);
    assert_eq!(status, "unknown", "unpinned (ranged ...) must not falsely verify: {reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("scale")), "{reasons:?}");

    let pinned_r = effort_with(&ranged_src, &[("scale".into(), 1.0.into())]);
    assert_eq!(loaded(&pinned_r).0, "verified", "pinned (ranged ...) should verify: {pinned_r}");
}

#[test]
fn finite_actuator_limits_verify_and_fail_loaded_motion() {
    let catalog_like = |limit: f64| lift(limit, 50.0).replace(&format!("(effort-limits -{limit}N {limit}N)"), &format!("(actuator -{limit}N {limit}N)"));

    let ok_src = catalog_like(40.0);
    let (chk_status, chk_reasons) = check_status(&ok_src);
    assert_eq!(chk_status, "unchecked");
    assert!(!chk_reasons.iter().any(|r| r.contains("declare finite limits")), "finite (actuator LO HI) should not warn as unrated: {chk_reasons:?}");
    let ok_out = effort(&ok_src);
    let (status, reasons) = loaded(&ok_out);
    assert_eq!(status, "verified", "finite (actuator LO HI) within limits must verify: {reasons:?}");
    assert_eq!(ok_out["loaded_motion"]["actuators"][0]["finite_limits"], true);
    assert_eq!(ok_out["loaded_motion"]["actuators"][0]["effort_limits_claimed"], false);

    let fail_out = effort(&catalog_like(20.0));
    let (status, reasons) = loaded(&fail_out);
    assert_eq!(status, "failed", "overloaded finite (actuator LO HI) must fail, not unknown: {reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("root/a/c")), "{reasons:?}");
}

#[test]
fn stiff_spring_and_antagonistic_drive_edge_cases() {
    // 1. Steep spring + (springs): prescribed-motion loaded_motion must stay "unknown" (never falsely verify
    //    spring-driven dynamics as prescribed motion), while still solving peak effort.
    let spring_src = format!(
        r#"(import "std") {GRAVITY} (t-span 0 0.2s) (springs)
        (body arm (shape (move (box 120 20 10) 60 0 0)) (attr density 7.85g/cm3))
        (assembly (swing (a 0))
          (instance link arm (at) (turn y a) (stiffness 50000N*mm) (effort-limits -5000N*mm 5000N*mm)))
        (assembly root (instance j (swing (* 30 (sin (* 360deg/s t))))))"#
    );
    let out = effort(&spring_src);
    let (status, reasons) = loaded(&out);
    assert_eq!(status, "unknown", "spring-driven motion must not falsely certify as prescribed-motion verified: {reasons:?}");
    assert!(reasons.iter().any(|r| r.contains("spring-driven")), "{reasons:?}");
    assert!(supplied(&out, "root/j/link").is_finite());

    // 2. Two actuators on one coordinate with nothing declared joining them: each lifts what is on its own joint.
    let dual_src = |left: &str, more: &str| {
        format!(
            r#"(import "std") {GRAVITY} (t-span 0 1s)
        (body carriage (shape (box 100 100 20)) (attr mass 1000g))
        (body payload (shape (box 80 80 50)) (attr mass 2000g))
        (body mote (shape (box 1 1 1)) (attr mass 0.001g))
        (assembly (dual-lift (s 0)) {more}
          (instance left {left} (effort-limits -20N 20N)))
        (assembly root (instance a (dual-lift (* 50 (/ t 1s)))))"#
        )
    };
    let dual = effort(&dual_src("carriage (at (move -60 0 0)) (slide z s)", "(instance right payload (at (move 60 0 0)) (slide z s) (effort-limits -20N 20N))"));
    near(supplied(&dual, "root/a/left").abs(), 9.81, 1e-5, "the carriage's motor lifts the carriage");
    near(supplied(&dual, "root/a/right").abs(), 2.0 * 9.81, 1e-5, "the payload's motor lifts the payload");
    let (dual_status, dual_reasons) = loaded(&dual);
    assert_eq!(dual_status, "verified", "{dual_reasons:?}");

    // 3. A plate between them that no joint declared carries: which of them does is not known, and no effort is given.
    let plate = "(instance c carriage (at) (slide z s)) (instance p payload (at) (slide z s)) (instance right mote (at (move 60 0 0)) (slide z s) (effort-limits -20N 20N))";
    let dual = effort(&dual_src("mote (at (move -60 0 0)) (slide z s)", plate));
    for lift in dual["actuators"].as_array().unwrap() {
        assert!(lift["peak"].is_null() && lift["refused"]["why"].as_str().is_some_and(|w| w.contains("nothing declared carries")), "{lift}");
    }
    let (dual_status, dual_reasons) = loaded(&dual);
    assert_eq!(dual_status, "unknown", "uncoupled parallel actuators must not verify without a modeled tie: {dual_reasons:?}");
    assert!(dual_reasons.iter().any(|r| r.contains("moves with") && r.contains("outside its load path")), "{dual_reasons:?}");
}

#[test]
fn asymmetric_and_zero_actuator_ratings_respect_both_limits() {
    for (limits, expected) in [("0N 30N", "verified"), ("30N 40N", "failed"), ("-40N 0N", "failed"), ("0N 0N", "failed")] {
        let src = lift(40., 50.).replace("(effort-limits -40N 40N)", &format!("(actuator {limits})"));
        let out = effort(&src);
        assert_eq!(loaded(&out).0, expected, "{limits} {out}");
    }
}

#[test]
fn ranged_gravity_requires_a_pin() {
    let src = lift(30., 50.).replace(GRAVITY, "(param accel 9 (tol -1 2)) (gravity 0 0 (* accel -1m/s2))");
    let out = effort(&src);
    assert_eq!(loaded(&out).0, "unknown", "{out}");
    assert_eq!(loaded(&effort_with(&src, &[("accel".into(), 9.0.into())])).0, "verified");
    assert_eq!(loaded(&effort_with(&src, &[("accel".into(), 11.0.into())])).0, "failed");
}

#[test]
fn a_single_allowed_value_off_nominal_is_not_the_measured_value() {
    let src = lift(30., 50.).replace("(attr mass 2000g)", "(attr mass (* pay 1g))").replace(GRAVITY, &format!("{GRAVITY} (param pay 2000 (tol 500 500))"));
    let out = effort(&src);
    assert_eq!(loaded(&out).0, "unknown", "{out}");
    assert_eq!(loaded(&effort_with(&src, &[("pay".into(), 2500.0.into())])).0, "failed");
}
