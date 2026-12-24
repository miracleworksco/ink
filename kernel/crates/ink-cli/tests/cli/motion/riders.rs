//! Parts riding one rigid carrier keep, over a motion, the contact allowances they have at rest: each is shown
//! once in the carrier's frame (`ink::lang::motion::carried`, src/cli/fastener.rs). Everything short of riding
//! is asked over the whole motion and allowed nothing by one pose.

use super::*;
use crate::commands::fasteners::{TAPPED, parts};

/// A tapped plate, its screw and the nut behind it: three overlapping pairs, two of them a fastener's contact.
const JOINT: &str = "(assembly joint (instance plate plate) (instance screw m4.part) (instance nut nut.part (at (rot-x 180) (move 0 0 -10))))\n";

/// A model of `rest` over one second, the test screw (`m4`) and nut (`nut`) importable.
fn model(s: &Scratch, name: &str, rest: &str) -> String {
    let head = parts(s);
    s.model(name, &format!("{head}(t-span 0 1s)\n(def u (/ t 1s))\n{rest}"))
}

fn either<'a>(d: &'a Value, a: &str, b: &str) -> &'a Value {
    rows(d).iter().find(|p| p["pair"] == json!([a, b]) || p["pair"] == json!([b, a])).unwrap_or_else(|| panic!("no pair {a}~{b}:\n{}", pretty(d)))
}

/// The pairs an automatic allowance holds, by name.
fn allowed(d: &Value) -> Vec<String> {
    let mut out: Vec<String> = rows(d).iter().filter(|p| p["auto_fastener_contact"] == true).map(|p| p["pair"].to_string()).collect();
    out.sort();
    out
}

fn span(m: &str) -> Value {
    ink(["interfere", m, "--t-span", "0:1", "--accuracy", "0.05"])
}

const CARRIERS: [(&str, &str); 4] = [
    ("slide", "(assembly root (instance c joint (at (rot-x 90) (move 30 -4 7)) (slide x (* 40 u))))\n"),
    ("turn", "(assembly root (instance c joint (at (move 30 -4 7)) (turn z (* 80deg u))))\n"),
    ("nested", "(assembly arm (instance j joint (at (move 0 25 3)) (turn z (* 50deg u))))\n(assembly root (instance c arm (at (rot-y 20)) (slide x (* 40 u))))\n"),
    ("twice", "(assembly root (instance c joint (at (move 0 0 0)) (slide x (* 40 u))) (instance d joint (at (move 0 60 0)) (turn z (* 80deg u))))\n"),
];

#[test]
fn rigid_riders_keep_their_allowances_over_the_span_with_one_proof_each() {
    let s = Scratch::new("riders-keep");
    for (name, carrier) in CARRIERS {
        let m = model(&s, &format!("{name}.ink"), &format!("{TAPPED}{JOINT}{carrier}"));
        let rest = ink(["interfere", &m, "--t", "0", "--accuracy", "0.05"]);
        let over = span(&m);
        assert!(
            !allowed(&rest).is_empty() && allowed(&rest) == allowed(&over),
            "{name}: {} at rest, {} over the span\n{}",
            allowed(&rest).len(),
            allowed(&over).len(),
            pretty(&over)
        );
        assert_eq!(over["auto_fastener_contact_pairs"], rest["auto_fastener_contact_pairs"], "{name}");
        assert!(over["all_pairs_proven_clear"] == true && over["overlapping_pairs"] == 0 && over["undecided_pairs"] == 0, "{name}: {}", pretty(&over));
        let mut proofs = std::collections::BTreeSet::new();
        for p in rows(&over).iter().filter(|p| p["auto_fastener_contact"] == true) {
            // Shown once where nothing moves: no stepping through the span, and one certificate to the pair.
            assert!(p["status"] == "holds" && !has(p, "motion") && p["accuracy"].as_f64().is_some_and(|a| a <= 0.05), "{name}: {}", pretty(p));
            assert!(proofs.insert(p["rigid_carrier_proof"].as_str().unwrap_or_else(|| panic!("{name}: {}", pretty(p))).to_string()), "{name}: {}", pretty(&over));
            // What it allows is still the overlap of the bare solids, as found in the world.
            assert!(
                p["allowed_overlap"]["witness"].as_array().is_some_and(|w| w.len() == 3) && p["allowed_overlap"]["depth"].as_f64().is_some_and(|d| d > 0.0),
                "{name}: {}",
                pretty(p)
            );
        }
        // At rest nothing rides: the allowance there is the one it always was.
        assert!(rows(&rest).iter().all(|p| !has(p, "rigid_carrier_proof")), "{name}: {}", pretty(&rest));
    }
}

#[test]
fn strict_proof_and_interference_agree_for_frame_attachments() {
    let s = Scratch::new("riders-frame");
    let check = |src: &str, pass: bool| {
        let m = model(&s, "frame.ink", src);
        let mut overlap = Value::Null;
        for args in [["interfere", &m, "--t-span", "0:1", "--require-proven"], ["check", &m, "--stage", "proof", "--require-proven"]] {
            let run = s.ink(args).run();
            let d = run.json();
            let clearance = if args[0] == "check" { &d["checks"]["clearance"] } else { &d };
            assert_eq!(d["verdict"], if pass { "passed" } else { "failed" }, "{src} {d}");
            assert_eq!(run.code, Some(if pass { 0 } else { 3 }));
            assert_eq!(clearance["auto_fastener_contact_pairs"], u8::from(pass), "{d}");
            assert_eq!(clearance["overlapping_pairs"], u8::from(!pass), "{d}");
            if pass && args[0] == "interfere" {
                let pair = &rows(&d)[0];
                assert!(has(pair, "rigid_carrier_proof"), "{pair}");
                overlap = pair["allowed_overlap"].clone();
            }
        }
        overlap
    };
    for drive in ["(turn z (* 90 u))", "(slide y (* 12 u))"] {
        let plate = |bottom: i32| format!("(body plate (shape (subtract (move (box 12 12 14) 8 0 -7) (move (extrude-z (circle-2d 1.65) {bottom} 1) 8 0 0))))");
        let follow = |bottom, extra: &str| format!("{} (assembly root (instance p plate (at) {drive}) (instance screw m4.part (frame-of p (move 8 0 0)) {extra}))", plate(bottom));
        check(&format!("{} (assembly joint (instance p plate) (instance screw m4.part (at (move 8 0 0)))) (assembly root (instance j joint (at) {drive}))", plate(-15)), true);
        let overlap = check(&follow(-15, ""), true);
        // The allowed witness still lies in both bare solids at its reported time in world coordinates.
        let t = num(&overlap["t"]);
        let w = nums(&overlap["witness"]);
        let a = t * std::f64::consts::FRAC_PI_2;
        let (x, y) = if drive.starts_with("(turn") { (8. * a.cos(), 8. * a.sin()) } else { (8., 12. * t) };
        assert!((1.65..2.).contains(&(w[0] - x).hypot(w[1] - y)) && (-12.0..0.).contains(&w[2]), "{overlap}");
        check(&follow(-11, ""), false);
        check(&follow(-15, "(slide x (* u (- 1 u) (- u 0.5)))"), false);
        for dx in [0., 0.25] {
            check(
                &format!(
                    "(assembly root (instance screw m4.part (at (move 40 0 0)) {drive})
                               (instance nut nut.part (at (rot-x 180) (move {dx} 0 -8) (frame-of screw))))"
                ),
                dx == 0.,
            );
        }
    }
}

/// A screw seated on a plate that is seated on a sliding block rides the block, though it rests on it only
/// through the plate: its thread in the block's tap is allowed over the whole slide as it is at rest. One
/// that only starts in the tap, or whose plate has a drive of its own, is still asked over the motion.
#[test]
fn a_screw_resting_on_the_carrier_through_other_parts_rides_it() {
    let s = Scratch::new("riders-chain");
    let parts = "(body block (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.65) -10 1))))\n\
        (body thin (shape (subtract (move (box 20 20 5) 0 0 -2.5) (extrude-z (circle-2d 2.25) -6 1))))\n\
        (body plate (shape (subtract (move (box 20 20 4) 0 0 2) (extrude-z (circle-2d 2.25) -1 5)))\n  (frame bottom (at (rot-x 180))) (frame top (at (move 0 0 4))))\n\
        (body spacer (shape (subtract (extrude-z (circle-2d 4) 0 1) (extrude-z (circle-2d 2.25) -1 2)))\n  (frame bottom (at (rot-x 180))) (frame top (at (move 0 0 1))))\n";
    let run = |name: &str, rest: &str| {
        let m = model(&s, name, &format!("{parts}(assembly root {rest})\n"));
        let run = s.ink(["interfere", &m, "--t-span", "0:1", "--require-proven"]).run();
        (run.json(), run.code)
    };
    let rides = |name: &str, rest: &str, with: &str| {
        let (d, code) = run(name, rest);
        let p = either(&d, with, "root/screw");
        assert!(d["verdict"] == "passed" && code == Some(0) && d["overlapping_pairs"] == 0 && d["auto_fastener_contact_pairs"] == 1, "{name}: {}", pretty(&d));
        assert!(p["status"] == "holds" && p["auto_fastener_contact"] == true && has(p, "rigid_carrier_proof") && !has(p, "motion"), "{name}: {}", pretty(p));
    };
    let fails = |name: &str, rest: &str, clashes: u8| {
        let (d, code) = run(name, rest);
        let p = either(&d, "root/block", "root/screw");
        assert!(d["verdict"] == "failed" && code == Some(3) && d["overlapping_pairs"] == clashes && d["auto_fastener_contact_pairs"] == 0, "{name}: {}", pretty(&d));
        assert!(p["status"] == "fails" && !has(p, "auto_fastener_contact") && !has(p, "rigid_carrier_proof"), "{name}: {}", pretty(p));
    };
    let block = "(instance block block (at (move 0 3 0)) (slide x (* 40 u))) (instance plate plate (frame-of block) bottom)";
    rides("two.ink", &format!("{block} (instance screw m4.part (frame-of plate top) seat)"), "root/block");
    rides("three.ink", &format!("{block} (instance spacer spacer (frame-of plate top) bottom) (instance screw m4.part (frame-of spacer top) seat)"), "root/block");
    // A screw through the plate and a nut under the block reach the block by different parts, and ride it together.
    let thin = "(instance block thin (at (move 0 3 0)) (slide x (* 40 u))) (instance plate plate (frame-of block) bottom)";
    rides("fork.ink", &format!("{thin} (instance screw m4.part (frame-of plate top) seat) (instance nut nut.part (frame-of block (rot-x 180) (move 0 0 -5)))"), "root/nut");
    // Placed in the world where the tap starts: the block and its plate slide away through it.
    fails("world.ink", &format!("{block} (instance screw m4.part (at (move 0 3 4)))"), 2);
    // On a plate that creeps across the block: the screw rides the plate, and no longer keeps its place in the tap.
    let creeps = "(instance block block (at (move 0 3 0)) (slide x (* 40 u))) (instance plate plate (frame-of block) bottom (slide y (* 0.2 u)))";
    fails("creeps.ink", &format!("{creeps} (instance screw m4.part (frame-of plate top) seat)"), 1);
}

#[test]
fn a_screw_and_its_plate_each_on_the_same_slide_ride_it_and_on_two_do_not() {
    let s = Scratch::new("riders-separate");
    for (k, (plate, screw, rides)) in [
        ("(at (move (* 40 u) 0 0))", "(at (move (* 40 u) 0 0))", true),
        ("(at) (slide x (* 40 u))", "(at) (slide x (* 40 u))", true),
        ("(at) (slide x (* 40 u))", "(at) (slide x (* 40.001 u))", false),
        ("(at) (slide x (* 40 u))", "(at (rot-z 1e-3)) (slide x (* 40 u))", false),
    ]
    .into_iter()
    .enumerate()
    {
        let m = model(&s, &format!("separate-{k}.ink"), &format!("{TAPPED}(assembly root (instance plate plate {plate}) (instance screw m4.part {screw}))\n"));
        assert_eq!(ink(["interfere", &m, "--t", "0"])["auto_fastener_contact_pairs"], 1);
        let over = span(&m);
        let p = either(&over, "root/plate", "root/screw");
        assert_eq!((has(p, "auto_fastener_contact"), has(p, "rigid_carrier_proof")), (rides, rides), "{}", pretty(&over));
        assert_eq!((p["status"] == "holds", &over["all_pairs_proven_clear"]), (rides, &rides.into()), "{}", pretty(&over));
    }
}

#[test]
fn a_late_relative_clash_outside_the_allowance_fails() {
    let s = Scratch::new("riders-late");
    // A bump on the carriage reaches the screw's head in the last tenth of the span. The joint under it still rides.
    let bump = "(body bump (shape (box 4 4 4)))\n\
        (assembly car (instance j joint) (instance bump bump (at (move 0 0 (- 12 (* 8 (clamp (* 10 (- u 0.9)) 0 1)))))))\n\
        (assembly root (instance c car (at (move 30 -4 7)) (slide x (* 40 u))))\n";
    let m = model(&s, "bump.ink", &format!("{TAPPED}{JOINT}{bump}"));
    assert_eq!(ink(["interfere", &m, "--t", "0"])["all_pairs_proven_clear"], true);
    let over = span(&m);
    let p = either(&over, "root/c/j/screw", "root/c/bump");
    assert!(p["status"] == "fails" && num(&p["t"]) > 0.9 && !has(p, "auto_fastener_contact"), "{}", pretty(p));
    assert!(over["overlapping_pairs"] == 1 && over["all_pairs_proven_clear"] == false && over["auto_fastener_contact_pairs"] == 2, "{}", pretty(&over));
    // The screw itself sinks into the plate late: the pair no longer rides, and its rest allowance is not kept.
    let sinks = "(assembly car (instance plate plate) (instance screw m4.part (at (move 0 0 (* -0.5 (clamp (* 10 (- u 0.9)) 0 1))))))\n\
        (assembly root (instance c car (at (move 30 -4 7)) (slide x (* 40 u))))\n";
    let m = model(&s, "sinks.ink", &format!("{TAPPED}{sinks}"));
    assert_eq!(ink(["interfere", &m, "--t", "0"])["auto_fastener_contact_pairs"], 1);
    let over = span(&m);
    let p = either(&over, "root/c/plate", "root/c/screw");
    assert!(p["status"] == "fails" && !has(p, "auto_fastener_contact") && !has(p, "rigid_carrier_proof"), "{}", pretty(&over));
    assert_eq!(over["auto_fastener_contact_pairs"], 0);
}

#[test]
fn a_drive_on_one_part_alone_stops_the_ride() {
    let s = Scratch::new("riders-perturbed");
    for own in ["(slide x (* 1e-7 u))", "(turn z (* 1e-7deg u))"] {
        let car = format!("(assembly car (instance plate plate) (instance screw m4.part (at) {own}))\n(assembly root (instance c car (at (move 30 -4 7)) (slide x (* 40 u))))\n");
        let m = model(&s, "perturbed.ink", &format!("{TAPPED}{car}"));
        let over = span(&m);
        let p = either(&over, "root/c/plate", "root/c/screw");
        // Asked over the whole motion, where the bare solids overlap: no pose's zone is carried along.
        assert!(p["status"] == "fails" && has(p, "motion") && !has(p, "auto_fastener_contact") && !has(p, "rigid_carrier_proof"), "{own}: {}", pretty(&over));
        assert_eq!(over["auto_fastener_contact_pairs"], 0, "{own}");
    }
}

#[test]
fn an_overlap_outside_the_zone_fails_on_a_carrier_as_at_rest() {
    let s = Scratch::new("riders-outside");
    let on = |plate: &str, screw: &str| {
        format!(
            "{plate}(assembly car (instance plate plate) (instance screw m4.part{screw}))\n(assembly root (instance c car (at (rot-x 90) (move 30 -4 7)) (slide x (* 40 u))))\n"
        )
    };
    for (what, rest) in [
        ("undrilled", on("(body plate (shape (move (box 20 20 10) 0 0 -5)))\n", "")),
        ("bottoming", on("(body plate (shape (subtract (move (box 20 20 15) 0 0 -7.5) (extrude-z (circle-2d 1.65) -8 1))))\n", "")),
        ("undersized", on("(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.2) -11 1))))\n", "")),
        ("sunk head", on(TAPPED, " (at (move 0 0 -0.5))")),
    ] {
        let m = model(&s, "outside.ink", &rest);
        let over = span(&m);
        let p = either(&over, "root/c/plate", "root/c/screw");
        assert!(over["overlapping_pairs"] == 1 && p["status"] == "fails" && !has(p, "auto_fastener_contact") && !has(p, "rigid_carrier_proof"), "{what}: {}", pretty(&over));
        assert_eq!(over["auto_fastener_contact_pairs"], 0, "{what}");
    }
}

#[test]
fn the_proof_is_bound_to_the_model_drive_span_and_accuracy() {
    let s = Scratch::new("riders-bound");
    let proof = |name: &str, plate: &str, speed: u32, args: &[&str]| {
        let rest = format!("{plate}(assembly car (instance plate plate) (instance screw m4.part))\n(assembly root (instance c car (at (move 30 -4 7)) (slide x (* {speed} u))))\n");
        let m = model(&s, name, &rest);
        let d = ink([&["interfere", &m], args].concat());
        let p = either(&d, "root/c/plate", "root/c/screw");
        assert!(p["status"] == "holds" && p["auto_fastener_contact"] == true, "{name}: {}", pretty(&d));
        p["rigid_carrier_proof"].as_str().unwrap_or_else(|| panic!("{name}: {}", pretty(p))).to_string()
    };
    let wider = "(body plate (shape (subtract (move (box 20 20 10) 0 0 -5) (extrude-z (circle-2d 1.66) -11 1))))\n";
    let base = proof("a.ink", TAPPED, 40, &["--t-span", "0:1", "--accuracy", "0.05"]);
    assert_eq!(base, proof("a.ink", TAPPED, 40, &["--t-span", "0:1", "--accuracy", "0.05"]), "the same question twice");
    for (what, other) in [
        ("accuracy", proof("a.ink", TAPPED, 40, &["--t-span", "0:1", "--accuracy", "0.02"])),
        ("span", proof("a.ink", TAPPED, 40, &["--t-span", "0:0.5", "--accuracy", "0.05"])),
        ("drive", proof("a.ink", TAPPED, 41, &["--t-span", "0:1", "--accuracy", "0.05"])),
        ("geometry", proof("a.ink", wider, 40, &["--t-span", "0:1", "--accuracy", "0.05"])),
    ] {
        assert_ne!(base, other, "{what}");
    }
}

#[test]
fn a_declared_zone_rides_its_carrier_or_is_asked_over_the_motion() {
    let s = Scratch::new("riders-declared");
    let parts = "(body block (shape (box 12 12 2)))\n(body pin (shape (cylinder-z 2 6)))\n";
    let on = |zone: &str, carrier: &str| {
        format!("{parts}(assembly pay (instance a block) (instance b pin) (contact b a {zone}))\n(assembly root (instance p pay (at (move 5 0 0)) {carrier}))\n")
    };
    for carrier in ["(slide x (* 40 u))", "(turn z (* 80deg u))"] {
        // The zone, fixed in the carrier with its parts, is shown there once.
        let d = span(&model(&s, "zone.ink", &on("(cylinder-z 2.1 7)", carrier)));
        let p = either(&d, "root/p/a", "root/p/b");
        assert!(d["all_pairs_proven_clear"] == true && p["status"] == "holds" && has(p, "contact_zones") && !has(p, "motion"), "{carrier}: {}", pretty(&d));
        // A zone too small for the overlap fails as it does at rest.
        let d = span(&model(&s, "zone.ink", &on("(cylinder-z 1.5 7)", carrier)));
        assert!(d["overlapping_pairs"] == 1 && either(&d, "root/p/a", "root/p/b")["status"] == "fails", "{carrier}: {}", pretty(&d));
    }
    // A zone that stays where it was in the world while its parts ride away covers them only at the start.
    let d = span(&model(&s, "zone.ink", &on("(move (cylinder-z 2.1 7) (* -40 u) 0 0)", "(slide x (* 40 u))")));
    let p = either(&d, "root/p/a", "root/p/b");
    assert!(d["overlapping_pairs"] == 1 && p["status"] == "fails" && has(p, "motion") && num(&p["t"]) > 0.0, "{}", pretty(&d));
    // A zone that only withdraws late is no rider either.
    let d = span(&model(&s, "zone.ink", &on("(cylinder-z (- 2.1 (clamp (* 10 (- u 0.9)) 0 1)) 7)", "(slide x (* 40 u))")));
    let p = either(&d, "root/p/a", "root/p/b");
    assert!(p["status"] == "fails" && num(&p["t"]) > 0.9, "{}", pretty(&d));
}
