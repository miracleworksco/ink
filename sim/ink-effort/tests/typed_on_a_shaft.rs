//! A speed or load typed by hand on a bearing that sits on a turning shaft's axis, with no
//! `(supports ...)` saying it holds that shaft: the shade lifter's bearings said 50 rpm on a 12 rpm shaft
//! and the answer took it silently. Now what is typed carries a note naming the shaft, its speed and the
//! line to write. A bearing off every shaft says nothing.

use ink_claims::*;
use ink_effort::Effort;
use ink_lang::view::ModelView;
use std::path::Path;

static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&ink_dynamics::Dynamics]);

/// A shaft turning at 72 deg/s (12 rpm) with bearings ba and bb on its axis and bc 60 mm off it, none of
/// them named by a `(supports ...)`, written as `name`.ink.
fn effort(name: &str) -> Effort<'static> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let record_file = format!("deep-groove-{name}.json");
    let collar_file = format!("collar-{name}.json");
    let record = r#"{"load-ratings": {"direction": "radial", "thrust": "double-direction", "C-N": 3300, "C0-N": 1370, "life-exponent": 3}}"#;
    std::fs::write(dir.join(&record_file), record).unwrap();
    std::fs::write(dir.join(&collar_file), r#"{"max-speed": 500}"#).unwrap();
    let src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body bearing (shape (subtract (cylinder-z 11 7) (cylinder-z 4 8))) (attr mass 12g) (attr spec (read-json "{record_file}")) (frame load (at)))
        (body collar (shape (subtract (cylinder-z 10 5) (cylinder-z 4 6))) (attr mass 8g) (attr ratings (read-json "{collar_file}")))
        (body shaft (shape (move (cylinder-z 4 100) 0 0 40)) (attr mass 40g))
        (assembly (holder (a 0deg))
          (instance ba bearing (at))
          (instance bb bearing (at (move 0 0 80)))
          (instance collar collar (at (move 0 0 40)))
          (instance bc bearing (at (move 60 0 0)))
          (instance shaft shaft (at) (turn z a)))
        (assembly root (instance h (holder (* 72deg/s t))))"#
    );
    let file = dir.join(format!("{name}.ink"));
    std::fs::write(&file, src).unwrap();
    let view = ModelView::load_in(&REGISTRY, &file, &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    Effort::new(Box::leak(Box::new(std::cell::RefCell::new(view))), "root").unwrap()
}

/// `what` on `on` as typed (`value` `unit`), answered beside the first moment of the shaft's motion.
fn typed(effort: &Effort<'static>, what: &str, on: &str, value: f64, unit: &str) -> Fact {
    let design = Design { facts: vec![Fact::stated(about(what, on), value, unit, "typed")], rules: vec![] };
    let moment = effort.at(0).unwrap();
    let tools: &[&dyn Tool] = &[&moment];
    Claims::new(&design, tools).answer(&about(what, on))
}

fn but(fact: &Fact) -> Option<&String> {
    fact.notes.iter().find(|n| n.starts_with(STATED_BUT))
}

#[test]
fn a_speed_typed_on_a_turning_shafts_bearing_is_said_beside_the_shafts() {
    let effort = effort("typed-speed");
    // 50 rpm typed, past the shaft's 12: it stands, saying the shaft's speed and the line to write.
    let fast = typed(&effort, "speed", "root/h/ba", 300.0, "deg/s");
    assert_eq!((fast.held, fast.value), (None, Some(300.0)), "{fast:?}");
    let note = but(&fast).unwrap_or_else(|| panic!("no note on what is typed: {fast:?}"));
    assert!(note.contains("root/h/ba sits on the axis of root/h/shaft, which turns at 72 deg/s (12 rpm) at t = 0"), "{note}");
    assert!(note.contains("write (supports root/h/shaft root/h/ba root/h/bb)"), "{note}");
    // 5 rpm typed, short of the shaft's 12: it stands too (another joint on that axis may be the one it
    // turns with), and the note puts the shaft's speed beside it.
    let slow = typed(&effort, "speed", "root/h/ba", 30.0, "deg/s");
    assert_eq!((slow.held, slow.value), (None, Some(30.0)), "{slow:?}");
    assert!(but(&slow).is_some_and(|n| n.contains("which turns at 72 deg/s (12 rpm)")), "{slow:?}");
}

#[test]
fn a_load_typed_on_a_turning_shafts_bearing_says_the_model_does_not_check_it() {
    let effort = effort("typed-load");
    let load = typed(&effort, "radial-load", "root/h/ba", 10.0, "N");
    assert_eq!((load.held, load.value), (None, Some(10.0)), "{load:?}");
    let note = but(&load).unwrap_or_else(|| panic!("no note on what is typed: {load:?}"));
    assert!(note.contains("root/h/ba sits on the axis of root/h/shaft, which turns") && note.contains("the model does not check this load"), "{note}");
    assert!(note.contains("write (supports root/h/shaft root/h/ba root/h/bb)"), "{note}");
}

#[test]
fn what_is_typed_on_a_bearing_off_every_shaft_stands_quietly() {
    let effort = effort("typed-off-shaft");
    for (what, value, unit) in [("speed", 300.0, "deg/s"), ("radial-load", 10.0, "N")] {
        let fact = typed(&effort, what, "root/h/bc", value, unit);
        assert_eq!((fact.held, fact.value), (None, Some(value)), "{fact:?}");
        assert!(fact.notes.is_empty(), "{fact:?}");
    }
    // A coaxial part with only hand-typed ratings (no load-ratings) gets no invalid (supports ...) suggestion.
    let collar = typed(&effort, "speed", "root/h/collar", 300.0, "deg/s");
    assert_eq!((collar.held, collar.value), (None, Some(300.0)), "{collar:?}");
    assert!(but(&collar).is_none(), "non-support part should not get a (supports ...) suggestion: {collar:?}");

    // Nested target (`root/h`) still resolves support load frames and suggests `(supports ...)`.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let view = ModelView::load_in(&REGISTRY, &dir.join("typed-off-shaft.ink"), &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    let nested = Effort::new(Box::leak(Box::new(std::cell::RefCell::new(view))), "root/h").unwrap();
    let nested_speed = typed(&nested, "speed", "root/h/ba", 300.0, "deg/s");
    assert!(but(&nested_speed).is_some_and(|n| n.contains("write (supports root/h/shaft root/h/ba root/h/bb)")), "{nested_speed:?}");
}
