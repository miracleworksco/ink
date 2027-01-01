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

const HELD_LIFT: &str = r#"(import "std") (gravity 0 0 -10m/s2) (t-span 0 1s)
        (body rotor (shape (cylinder-z 12 30)) (attr mass 100g))
        (body shaft (shape (cylinder-z 4 200)) (attr mass 200g))
        (body bed (shape (box 200 200 100)) (attr mass 30kg))
        (assembly (lift (a 0))
          (instance m rotor (at) (turn z a) (effort-limits -10N*mm 10N*mm))
          (instance s shaft (at (move 0 0 120) (frame-of m)))
          (instance n bed (at (move 0 0 80)) (slide z (* 8 (/ a 360))))
          (relate s n (lead-screw 8 0.4 -0.5)))
        (assembly root (instance l (lift 90)))"#;

/// The 300 N nut load would require 382 N mm without friction. With EB = -0.5,
/// the thread can hold it by itself. A separate shaft torque still reaches the motor.
#[test]
fn a_self_locking_screw_holds_the_nut_but_keeps_the_thrust_and_shaft_load() {
    let lift = HELD_LIFT;
    let path = "root/l/m";
    let out = effort(lift);
    near(supplied(&out, path), 0.0, 1e-9, "no drive to hold it");
    let motor = &out["actuators"][0];
    near(motor["rms"].as_f64().unwrap(), 0.0, 1e-9, "no RMS torque");
    assert!(motor["assumes"].as_str().unwrap().contains("self-locking"));
    assert_eq!(loaded(&out).0, "unknown", "no operating motion");
    let c = super::claims(lift);
    assert!(c[0].1 == Status::Holds && c[0].3.contains("within its limits at every moment of the span"), "{c:?}");
    // The thread admits -191 to +955 N mm. Outside the chosen balance, only
    // reject a motor when the whole interval misses what the motor can give.
    for (shaft, status) in [(0, Status::Holds), (100, Status::Unknown), (300, Status::Fails), (-400, Status::Unknown), (-1000, Status::Fails)] {
        let src = format!("{lift} (load extra {path} (torque 0 0 {}N*mm))", -shaft);
        let m = super::reacting(&src, &[path, "root/l/n"], false).unwrap();
        let at = m.at(0.5);
        near(at.tensions[0], 300.0, 1e-9, "thread thrust");
        near(at.reactions[0].local().0[2], 303.0, 1e-9, "including the rotor and shaft");
        near(at.reactions[1].local().1[2], 0.0, 1e-9, "guide torque");
        near(at.reactions[0].local().1[2], f64::from(shaft), 1e-9, "shaft torque");
        near(at.effort[0], f64::from(shaft), 1e-9, "motor effort");
        assert_eq!(claim(&src, "effort-limits:root/l/m"), status, "{shaft}");
    }
    // With a separate -400 N mm shaft load, the possible torque runs
    // from about -591 to +555. Its RMS can fall by more than it can rise.
    let opposed = format!("{lift} (load extra {path} (torque 0 0 400N*mm))");
    let a = &effort(&opposed)["actuators"][0];
    let range = &a["rms_bounds"];
    assert_eq!(range[0], 0.0, "{a}");
    near(range[1].as_f64().unwrap(), 400.0 + 600.0 / std::f64::consts::PI, 1e-3, "upper RMS");
    assert!(a["rms_band"].as_f64().unwrap() >= 400.0, "{a}");
    let reversed = lift.replace("(* 8 (/", "(* -8 (/").replace("lead-screw 8", "lead-screw -8");
    near(supplied(&effort(&reversed), path), 0.0, 1e-9, "left-hand lead");
    let opposed = format!("{reversed} (load extra {path} (torque 0 0 300N*mm)) (require cool (value (effort-rms {path}) < 50N*mm))");
    assert_eq!(claim(&opposed, "cool"), Status::Fails);
    // A rounded ratio may pass the general line check. Don't use it to infer an exact hold.
    let mismatch = lift.replace("(* 8 (/", "(* 8.001 (/");
    assert_eq!(claim(&mismatch, "effort-limits:root/l/m"), Status::Unknown);
    assert_eq!(claim(&format!("{mismatch} (require cool (value (effort-rms {path}) < 50N*mm))"), "cool"), Status::Unknown);
}

#[test]
fn opposing_preloads_do_not_make_the_guides_static_torque_zero() {
    let thread = r#"(fn preloaded (lead)
        (lambda (fa fb sa sb)
          (let ((o (get fa "origin")) (u (get fa "z")) (h (/ lead (* 2 pi))))
            (relation preloaded (couple (vec (vec o u h) (vec o (neg u) h)) (held 200N) 0.4 -0.5)))))"#;
    let src = HELD_LIFT.replace("(import \"std\")", &format!("(import \"std\") {thread}")).replace("-10m/s2", "0m/s2").replace("lead-screw 8 0.4 -0.5", "preloaded 8");
    let checks = "
        (require first (value (abs (- (nth (tension root/l/s root/l/n) 0) 200N)) < 0.01N))
        (require second (value (abs (- (nth (tension root/l/s root/l/n) 1) 200N)) < 0.01N))
        (require guide (value (abs (nth (reaction root/l/n) 5)) < 1N*mm))";
    let claims = every_claim_at(&format!("{src} {checks}"), &[]);
    let status = |name: &str| claims.iter().find(|c| c.0 == name).unwrap().1;
    assert_eq!([status("first"), status("second"), status("guide")], [Status::Holds, Status::Holds, Status::Unknown]);
}

/// At rest the nut can transmit between −191 and +955 N mm. With a further
/// +300 the motor must supply at least 109, but +100 and −400 allow zero.
#[test]
fn static_friction_leaves_the_motor_rms_and_guide_torque_open() {
    use Status::{Fails, Holds, Unknown};
    let checks = "
        (require cool (value (effort-rms root/l/m) < 50N*mm))
        (require hot (value (effort-rms root/l/m) > 25N*mm))
        (require guide (value (abs (nth (reaction root/l/n) 5)) < 100N*mm))
        (require shaft (value (abs (nth (reaction root/l/m) 5)) < 100N*mm))
        (require thrust (value (abs (nth (reaction root/l/m) 2)) < 304N))
        (require enough (value (abs (nth (reaction root/l/n) 5)) < 956N*mm))";
    for (shaft, changing, cool, hot) in
        [(0, false, Unknown, Unknown), (100, false, Unknown, Unknown), (-400, false, Unknown, Unknown), (300, false, Fails, Holds), (0, true, Unknown, Unknown)]
    {
        let more = if changing { "(load more root/l/n (force 0 0 (* -300N (/ t 1s))))" } else { "" };
        let src = format!("{HELD_LIFT} (load extra root/l/m (torque 0 0 {}N*mm)) {more} {checks}", -shaft);
        let claims = every_claim_at(&src, &[]);
        let status = |name: &str| claims.iter().find(|c| c.0 == name).unwrap().1;
        assert_eq!([status("cool"), status("hot"), status("guide")], [cool, hot, Unknown], "{shaft} {changing}");
        assert_eq!(status("shaft"), Unknown, "{shaft} {changing}");
        assert_eq!(status("thrust"), if changing { Fails } else { Holds });
        assert_eq!(status("enough"), if changing { Unknown } else { Holds });
    }
}

#[test]
fn holding_depends_on_the_modeled_reverse_efficiency() {
    use Status::{Fails, Holds, Unknown};
    for (e, limit) in [("0.4", Unknown), ("0.45", Unknown), ("0.5", Unknown), ("0.45 0.05", Fails), ("0.45 -0.2", Holds), ("0.5 0", Holds)] {
        let src = HELD_LIFT.replace("8 0.4 -0.5)", &format!("8 {e})"));
        let checks = "(require cool (value (effort-rms root/l/m) < 50N*mm))
                      (require guide (value (abs (nth (reaction root/l/n) 5)) < 100N*mm))";
        let claims = super::asserts_at(&format!("{src} {checks}"), &[]);
        for name in ["cool", "guide", "effort-limits:root/l/m"] {
            let check = &claims.iter().find(|c| c.name == name).unwrap().check;
            assert_eq!(check.status, if name.starts_with("effort-limits") { limit } else { Unknown }, "{e} {name}");
            assert_eq!(check.inexact.notes.iter().any(|n| n.contains("supplier")), limit != Fails, "{e} {name}: {:?}", check.inexact.notes);
        }
        let out = effort(&src);
        let motor = &out["actuators"][0];
        let note = motor["assumes"].as_str().unwrap();
        assert_eq!(note.contains("supplier"), limit != Fails);
        assert_eq!(note.contains("estimate"), limit == Unknown);
        let nominal = if limit == Holds { 0.0 } else { 300.0 * 8.0 / std::f64::consts::TAU };
        near(supplied(&out, "root/l/m"), nominal, 1e-9, "motor effort");
        near(motor["rms"].as_f64().unwrap(), nominal, 1e-9, "RMS");
        let range = &motor["loss_open"]["effort"];
        assert_eq!(range[0].as_f64().unwrap() <= 0.0, limit != Fails);
        if limit == Fails {
            near(range[0].as_f64().unwrap(), 0.05 * nominal, 1e-4, "least back-driven torque");
        }
        assert!(range[1].as_f64().unwrap() > 760.0);
        assert_eq!(loaded(&out).0, "unknown");
        assert_eq!(check_status(&src).0, "unchecked");
        // The larger motor can supply W without any help from the thread.
        assert_eq!(claim(&src.replace("10N*mm", "400N*mm"), "effort-limits:root/l/m"), Holds);
    }
}

/// With 300 N thrust, the frictionless 382 N mm fits under 400, but W/E = 955
/// does not. A torque-only coupling still lets us bound the guide at 956.
/// A 10 mm pulley with a 10 N tensioner can pull its shaft with
/// 20 + 955/10 N even though the frictionless balance gives just 58.2 N.
/// We leave the guide open too for stages that transmit force.
#[test]
fn a_parked_screws_static_torque_reaches_the_train() {
    use Status::{Holds, Unknown};
    let shaft = HELD_LIFT.replace("(at (move 0 0 120) (frame-of m)))", "(at) (turn z a)) (relate m s (shaft-coupling))");
    let belt = shaft.replace("shaft (at)", "shaft (at (move 100 0 0))").replace("0 0 80", "100 0 80").replace("(shaft-coupling)", "(belt-drive 10 10 (held 10N) 1)");
    let checks = "
        (require rms (value (effort-rms root/l/m) < 400N*mm))
        (require guide (value (abs (nth (reaction root/l/n) 5)) < 400N*mm))
        (require enough (value (abs (nth (reaction root/l/n) 5)) < 956N*mm))
        (require motor (value (abs (nth (reaction root/l/m) 5)) < 400N*mm))
        (require radial (value (abs (nth (reaction root/l/m) 0)) < 65N))
        (require thrust (value (abs (- (nth (tension root/l/s root/l/n) 0) 300N)) < 0.01N))";
    let stage = |cap| format!("(require stage (value (max (nth (tension root/l/m root/l/s) 0) (nth (tension root/l/m root/l/s) 1)) < {cap}))");
    for (src, extra, torque, radial, enough) in [
        (HELD_LIFT.replace("0.4 -0.5", ""), String::new(), Unknown, Holds, Unknown),
        (shaft.replace("0.4 -0.5", ""), stage("400N*mm"), Unknown, Holds, Unknown),
        (shaft.replace("0.4 -0.5", "0.4"), stage("400N*mm"), Unknown, Holds, Holds),
        (belt, stage("60N"), Unknown, Unknown, Unknown),
        (shaft.replace("0.4 -0.5", "1"), stage("400N*mm"), Holds, Holds, Holds),
    ] {
        let claims = every_claim_at(&format!("{src} {checks} {extra}"), &[]);
        let status = |name: &str| claims.iter().find(|c| c.0 == name).unwrap().1;
        assert_eq!([status("rms"), status("guide"), status("motor")], [torque; 3], "{src}");
        assert_eq!([status("radial"), status("thrust")], [radial, Holds], "{src}");
        assert_eq!(status("enough"), enough, "{src}");
        if !extra.is_empty() {
            assert_eq!(status("stage"), torque, "{src}");
        }
    }
    let changing = format!("{shaft} {checks} (load more root/l/n (force 0 0 (* -1N (/ t 1s))))");
    assert_eq!(claim(&changing, "enough"), Unknown);

    // As on a gantry, the first slide carries the second drive. The two motors
    // share coordinates but each guide sees its own thread once (603 and 300 N).
    let stacked = shaft.replace("(instance l (lift 90))", "(instance l (lift 90)) (instance top (lift 45) (frame-of l/n))");
    let src = format!(
        "{stacked}
        (require lower (value (abs (nth (reaction root/l/n) 5)) < 1920N*mm))
        (require upper (value (abs (nth (reaction root/top/n) 5)) < 956N*mm))"
    );
    let claims = every_claim_at(&src, &[]);
    for name in ["lower", "upper"] {
        assert_eq!(claims.iter().find(|c| c.0 == name).unwrap().1, Holds, "{name}");
    }
}

#[test]
fn an_independent_slide_does_not_change_a_parked_screws_load() {
    let src = HELD_LIFT.replace(
        "(assembly root (instance l (lift 90)))",
        "(assembly (x (d 0)) (instance c rotor (at) (slide x d) (effort-limits -100N 100N)))
         (assembly root (instance x (x (* 20 (/ t 1s)))) (instance l (lift 90)))",
    );
    let path = "root/l/m";
    let enough = "(require enough (value (effort-rms root/l/m) < 956N*mm))";
    near(supplied(&effort(&src), path), 0.0, 1e-9, "independent screw");
    assert_eq!(claim(&format!("{src} {enough}"), "enough"), Status::Holds);
    let load = "(load more root/l/n (force 0 0 (* -300N (/ t 1s))))";
    let changing = format!("{src} {load} {enough}");
    assert_eq!(claim(&changing, "effort-limits:root/l/m"), Status::Unknown);
    assert_eq!(claim(&changing, "enough"), Status::Unknown);
    let carried = src.replace("(instance l (lift 90))", "(instance l (lift 90) (frame-of x/c))");
    assert_eq!(claim(&format!("{carried} {enough}"), "enough"), Status::Unknown);
}

#[test]
fn an_invalid_screw_efficiency_never_offers_a_lock() {
    for efficiencies in ["-0.4 -0.5", "0.8 2"] {
        let out = effort(&HELD_LIFT.replace("0.4 -0.5", efficiencies));
        let motor = &out["actuators"][0];
        assert!(motor["refused"]["why"].as_str().unwrap().contains("efficiency"));
        assert!(!motor["assumes"].as_str().is_some_and(|s| s.contains("self-locking")));
        assert!(!motor["loss_open"]["effort"][0].is_number() && !motor["loss_open"]["effort"][1].is_number());
    }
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
