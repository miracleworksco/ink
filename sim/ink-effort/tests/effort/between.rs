//! What lies between the moments read: a speed is bounded there by intervals, and an effort or load beside a
//! step the run does not follow says nothing of it.

use crate::REGISTRY;
use ink_claims::*;
use ink_effort::Effort;
use ink_lang::view::ModelView;
use std::path::Path;

const ARM: &str = "root/j/arm";

/// tests/data/`file`, its design, its ratings' tables, and its plug, kept as long as the test runs.
fn rated(file: &str) -> (Design, &'static dyn Tool, Effort<'static>) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file);
    let mut view = ModelView::load_in(&REGISTRY, &file, &[], 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    let (design, tables) = ink_ratings::design(&mut view).unwrap();
    let effort = Effort::new(Box::leak(Box::new(std::cell::RefCell::new(view))), "root").unwrap();
    (design, Box::leak(Box::new(tables)), effort)
}

/// Rating `name` on the arm over every moment, as `within-ratings` asks it.
fn over_moments(design: &Design, tables: &'static dyn Tool, effort: &Effort<'static>, name: &str) -> Fact {
    over_moments_of(ARM, design, tables, effort, name)
}

fn over_moments_of(part: &str, design: &Design, tables: &'static dyn Tool, effort: &Effort<'static>, name: &str) -> Fact {
    let tools: &[&dyn Tool] = &[tables, effort];
    let moments = |m: usize| effort.at(m).map(|tool| Box::new(tool) as Box<dyn Tool + '_>);
    over(design, &about(name, part), "t", tools, 1, &moments).0
}

/// The speed facts of every moment the plug offers.
fn speeds(effort: &Effort<'static>, design: &Design) -> Vec<Fact> {
    (0..).map_while(|m| effort.at(m)).map(|tool| Claims::new(design, &[&tool]).answer(&about("speed", ARM))).collect()
}

/// tests/data/flick.ink: a 90 degree flick in 10 ms, 13,500 deg/s at its peak, between two of the 66 moments
/// the written motion is read at, each 0 deg/s. Read at them alone the 1,000 deg/s rating said yes; the
/// speed's band reaches what its drive's rate can be between them, so it is not settled. The flick read
/// through an actuator (flick-actuator.ink, its speed off the same written motion) is no different.
#[test]
fn a_speed_between_the_moments_read_is_bounded() {
    let peak = 1.5 * 90.0 / 0.01;
    for file in ["flick.ink", "flick-actuator.ink"] {
        let (design, tables, effort) = rated(file);
        let rating = over_moments(&design, tables, &effort, "motor-speed");
        assert_eq!(rating.held, Some(Verdict::NotSettled(Unsettled::Straddles)), "{file}: {rating:?}");
        let read = speeds(&effort, &design);
        assert_eq!((read.len(), effort.runs()), (66, 0), "{file}");
        assert!(read.iter().all(|f| f.value == Some(0.0)), "{file}: every moment read misses the flick");
        // The band reaches the flick's peak, and less than a thousandth past it.
        let top = read.iter().filter_map(|f| f.band).map(|b| b.1).fold(0.0, f64::max);
        assert!(top >= peak && top <= peak * (1.0 + 1e-3), "{file}: {top}");
        let around = read.iter().find(|f| f.band.is_some_and(|b| b.1 >= peak)).unwrap();
        assert_eq!(around.band.map(|b| b.0), Some(0.0), "{file}: a bound's rounding below 0 is no speed: {around:?}");
        assert!(around.notes.iter().any(|n| n.contains("what the rate of its drive can be at any moment between them")), "{around:?}");
        // Away from the flick the arm is at rest: the only bands are of the two moments either side of it,
        // t = 0.984375 and 1.015625.
        let banded: Vec<usize> = (0..read.len()).filter(|&m| read[m].band.is_some()).collect();
        assert_eq!(banded, [32, 33], "{file}");
    }
}

/// tests/data/flick.ink with the flick a step in position, as `(select ...)` writes one: a speed without
/// bound, which no rate read at moments shows. Not settled, where it said yes at 0 deg/s.
#[test]
fn a_drive_that_jumps_has_no_speed_band() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let flick = include_str!("../data/flick.ink");
    let jump = flick.replace("(* 90deg (* (s t) (s t) (- 3 (* 2 (s t)))))", "(select (- t 1.008s) 0deg 90deg)");
    assert_ne!(jump, flick);
    std::fs::write(dir.join("flick.json"), include_str!("../data/flick.json")).unwrap();
    std::fs::write(dir.join("teleport.ink"), jump).unwrap();
    let (design, tables, effort) = rated(dir.join("teleport.ink").to_str().unwrap());
    let rating = over_moments(&design, tables, &effort, "motor-speed");
    assert_eq!(rating.held, Some(Verdict::NotSettled(Unsettled::Undecided)), "{rating:?}");
    let read = speeds(&effort, &design);
    let jumps = read.iter().filter(|f| f.open()).collect::<Vec<_>>();
    assert!(!jumps.is_empty() && jumps.len() <= 2 && jumps[0].notes[0].starts_with("its drive may jump between t "), "{jumps:?}");
    assert!(read.iter().filter(|f| !f.open()).all(|f| f.value == Some(0.0) && f.band.is_none()));
}

/// A negative base raised to t is zero between integers, but -90 at t = 1.
/// Its symbolic rate reads zero even at the jump.
#[test]
fn a_zero_rate_does_not_certify_a_negative_base_power() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("power");
    std::fs::create_dir_all(&dir).unwrap();
    let flick = include_str!("../data/flick.ink");
    let drive = flick.replace("(* 90deg (* (s t) (s t) (- 3 (* 2 (s t)))))", "(pow -90 (/ t 1s))");
    assert_ne!(drive, flick);
    std::fs::write(dir.join("flick.json"), include_str!("../data/flick.json")).unwrap();
    std::fs::write(dir.join("power.ink"), drive).unwrap();
    let (design, tables, effort) = rated(dir.join("power.ink").to_str().unwrap());
    let rating = over_moments(&design, tables, &effort, "motor-speed");
    assert_eq!(rating.held, Some(Verdict::NotSettled(Unsettled::Undecided)), "{rating:?}");
}

/// tests/data/jump.ink: the arm's speed steps at t = 1 and 1.5 s, an unbounded torque the run's steps there
/// cannot follow (unchecked), as effort-limits says. Its 105.9 N mm at the moments read once made a yes
/// of a 150 N mm peak rating; now the peak's band has no top. A rating under the peak read stays a no; each
/// moment's torque beside the steps not followed is open; its speeds, bounded by intervals over each step,
/// still answer.
#[test]
fn an_effort_beside_a_step_the_run_does_not_follow_is_not_settled() {
    let (design, tables, effort) = rated("jump.ink");
    let tools: &[&dyn Tool] = &[tables, &effort];
    let mut claims = Claims::new(&design, tools);
    let peak = claims.answer(&about("motor-peak", ARM));
    assert_eq!(peak.held, Some(Verdict::NotSettled(Unsettled::Straddles)), "{peak:?}");
    let torque = claims.answer(&about("peak-torque", ARM));
    assert!(torque.value.is_some_and(|v| (v - 105.948).abs() < 0.01) && torque.band.is_some_and(|b| b.1 == f64::INFINITY), "{torque:?}");
    assert!(torque.notes.iter().any(|n| n.starts_with("its band has no top") && n.contains("not settled between the moments read")), "{torque:?}");
    assert_eq!(claims.answer(&about("weak-motor", ARM)).held, Some(Verdict::No));
    let speed = claims.answer(&about("speed-at-peak-torque", ARM));
    assert_eq!((speed.held, speed.value), (Some(Verdict::NotSettled(Unsettled::Undecided)), None), "{speed:?}");

    // At each moment: the torques beside the steps not followed are open, the others read.
    let at = |m: usize, what: &str| Claims::new(&design, &[&effort.at(m).unwrap()]).answer(&about(what, ARM));
    let moments = (0..).map_while(|m| effort.at(m).map(|_| m)).count();
    let open: Vec<usize> = (0..moments).filter(|&m| at(m, "torque").open()).collect();
    assert!(!open.is_empty() && open.len() <= 4 && open.len() < moments, "{open:?} of {moments}");
    let beside = at(open[0], "torque");
    assert_eq!(beside.held, Some(Verdict::NotSettled(Unsettled::Undecided)));
    assert!(beside.notes[0].starts_with("not settled between the moments read"), "{beside:?}");
    assert_eq!(over_moments(&design, tables, &effort, "motor-torque").held, Some(Verdict::NotSettled(Unsettled::Undecided)));
    // 360 deg/s at most: under 400, over 300.
    assert_eq!(over_moments(&design, tables, &effort, "motor-speed").held, Some(Verdict::Yes));
    assert_eq!(over_moments(&design, tables, &effort, "slow-motor").held, Some(Verdict::No));
    // The steps not read are weighed on the moments beside them: the weights fill the span.
    let time: f64 = effort.steps().iter().sum();
    assert!((time - 2.0).abs() < 1e-9, "{time}");
}

/// tests/data/eased-roller.ink: a roller too fast to follow is read round, its shake a band on its own motor's
/// torque and on no other's, and a move eased by exp and ln is followed, and its speed bounded, all over the span.
/// Every rating of both was not settled, for want of what the roller and the ease do between the moments read.
#[test]
fn a_roller_too_fast_to_follow_opens_no_motor() {
    const ROLLER: &str = "root/j/roller";
    const CAM: &str = "root/j/cam";
    let (design, tables, effort) = rated("eased-roller.ink");
    for part in [ARM, ROLLER, CAM] {
        for name in ["motor-torque", "motor-speed"] {
            let rating = over_moments_of(part, &design, tables, &effort, name);
            assert_eq!(rating.held, Some(Verdict::Yes), "{name} of {part}: {rating:?}");
        }
    }
    // By hand: 73.51 g of roller, 0.2 mm off its axis, is 0.1442 N mm at most either way.
    let shake = std::f64::consts::PI * 100.0 * 30.0 * 7.8e-6 * 9.81 * 0.2;
    let moments = (0..).map_while(|m| effort.at(m)).count();
    let torque = |m: usize, part: &str| Claims::new(&design, &[&effort.at(m).unwrap()]).answer(&about("torque", part));
    let width = |f: &Fact| f.band.map_or(0.0, |b| b.1 - b.0);
    for m in 0..moments {
        let (arm, roller) = (torque(m, ARM), torque(m, ROLLER));
        assert!((2.0 * shake..2.4 * shake).contains(&width(&roller)), "{shake}: {roller:?}");
        // The arm's weight alone asks 106 N mm of its motor: its band is between its own steps.
        assert!(width(&arm) < 0.1 * 106.0, "{arm:?}");
    }
}
