//! Six bus servos on two branches of a servo board, each branch behind its fuse.
use crate::build::*;
use ink_wiring::*;

const SERVOS: [&str; 6] = ["yaw", "shoulder", "elbow", "pitch", "roll", "gripper"];

fn lead(b: &mut Bench, wire: &str, gnd: [&str; 2], plus: [&str; 2], sig: [&str; 2], mm: f64) {
    for (core, ends) in [("1", gnd), ("2", plus), ("3", sig)] {
        b.wire(&format!("{wire}:{core}"), ends[0], ends[1], &awg(22, mm));
    }
}

fn hop(b: &mut Bench, wire: &str, from: &str, to: &str, mm: f64) {
    let p = |s: &str, at: &str| format!("{s}/{at}");
    lead(b, wire, [&p(from, "b/gnd"), &p(to, "a/gnd")], [&p(from, "b/vcc"), &p(to, "a/vcc")], [&p(from, "b/sig"), &p(to, "a/sig")], mm);
}

pub fn arm() -> Bench {
    let mut b = Bench::default();
    b.port("wall", "plug", "l n pe");
    // What the building's breaker is, nobody said.
    let wall = b.gives("wall/plug/l n", 230.0, 0.0);
    (wall.ac, wall.amps) = (true, None);
    b.earth("wall/plug/pe", true);
    b.port("supply", "ac", "l n pe");
    b.port("supply", "dc", "v+ v-");
    b.earth("supply/ac/pe", false);
    let mains = b.pins("supply/ac/l n");
    b.takes("supply/ac/l n", Some(Volts(85.0, 264.0)), Some(1.1)).ac = true;
    b.gives("supply/dc/v+ v-", 7.2, 13.5).when = vec![powered(&mains)];
    b.port("board", "h1", "gnd v");
    for h in ["h3", "h5"] {
        b.port("board", h, "data v gnd");
        b.limit(&format!("board/{h}"), 3.0);
        b.join("board/h1/v", &format!("board/{h}/v"), How::Copper, vec![]);
        b.join("board/h1/gnd", &format!("board/{h}/gnd"), How::Copper, vec![]);
    }
    b.join("board/h3/data", "board/h5/data", How::Copper, vec![]);
    let both = vec![b.pin("board/h3/v"), b.pin("board/h5/v")];
    b.w.limits.push(Limit { pins: both, amps: 6.0, ..Limit::default() });
    let bus = |s: &mut Signal| (s.volts, s.name) = (Some(Volts::of(5.0)), Some("SERVO-BUS".into()));
    bus(b.signal("board/h3/data", Way::Both));
    // What its own chips take, 7.2 V among it: which pin its data returns by.
    b.takes("board/h1/v gnd", Some(Volts(5.0, 12.6)), Some(0.0));
    for (fuse, hold, trip) in [("f1", 5.0, 6.75), ("f2", 3.0, 4.05), ("f3", 3.0, 4.05)] {
        b.port(fuse, "a", "");
        b.port(fuse, "b", "");
        b.join(&format!("{fuse}/a"), &format!("{fuse}/b"), How::Opens { hold: Some(hold.into()), trip: Some(trip.into()), volts: Figure::one(32.0) }, vec![]);
    }
    for s in SERVOS {
        for port in ["a", "b"] {
            b.port(s, port, "gnd vcc sig");
            b.limit(&format!("{s}/{port}"), 3.0);
        }
        for pin in ["gnd", "vcc", "sig"] {
            b.join(&format!("{s}/a/{pin}"), &format!("{s}/b/{pin}"), How::Copper, vec![]);
        }
        b.takes(&format!("{s}/a/vcc gnd"), Some(Volts(6.0, 7.4)), Some(0.65)).peak = Some(2.5);
        bus(b.signal(&format!("{s}/a/sig"), Way::Both));
        b.set(s, 0.65, Some(1.0));
    }
    for (core, pin) in [("1", "l"), ("2", "n"), ("3", "pe")] {
        b.wire(&format!("mains:{core}"), &format!("wall/plug/{pin}"), &format!("supply/ac/{pin}"), &mm2(0.75, 1500.0));
    }
    b.wire("p1", "supply/dc/v+", "f1/a", &awg(18, 150.0));
    b.wire("p2", "f1/b", "board/h1/v", &awg(18, 600.0));
    b.wire("p3", "supply/dc/v-", "board/h1/gnd", &awg(18, 750.0));
    b.wire("b1-fuse", "board/h3/v", "f3/a", &awg(22, 60.0));
    lead(&mut b, "b1", ["board/h3/gnd", "yaw/a/gnd"], ["f3/b", "yaw/a/vcc"], ["board/h3/data", "yaw/a/sig"], 150.0);
    hop(&mut b, "b2", "yaw", "shoulder", 200.0);
    b.wire("b3-fuse", "board/h5/v", "f2/a", &awg(22, 60.0));
    lead(&mut b, "b3", ["board/h5/gnd", "elbow/a/gnd"], ["f2/b", "elbow/a/vcc"], ["board/h5/data", "elbow/a/sig"], 550.0);
    hop(&mut b, "b4", "elbow", "pitch", 200.0);
    hop(&mut b, "b5", "pitch", "roll", 150.0);
    hop(&mut b, "b6", "roll", "gripper", 200.0);
    // The clips they share: b1 and b3 at the base, b2 and b3 across the yaw axis.
    for wires in [["b1", "b3"], ["b2", "b3"]] {
        let cores = (0..b.w.cores.len()).filter(|&i| wires.contains(&&*b.w.cores[i].wire)).collect();
        b.w.bundles.push(Bundle { cores, length_mm: Some(200.0) });
    }
    b
}

#[test]
fn the_list_as_it_stands() {
    let said = arm().check();
    said.clean();
    for s in SERVOS {
        let f = said.fine("power", &format!("{s}/a/(vcc gnd)"));
        assert!(f.value.is_some_and(|v| v > 6.0 && v < 7.2), "{}", show(f));
        said.fine("signal", &format!("{s}/a/sig"));
    }
    // By hand: 1.3 A running and 1.65 A at one peak on the first branch, 2.6 and 2.95 A on the second, 4.25 of 6 A on the board.
    for (on, amps) in [("b1/2", 1.65), ("b1/1", 1.65), ("b3/2", 2.95), ("board/h5/v", 2.95), ("board/h5/gnd", 2.95), ("board/(h3/v h5/v)", 4.25), ("f1/(a b)", 4.25)] {
        let f = said.fine("current", on);
        assert!((f.value.unwrap() - amps).abs() < 1e-9, "{}", show(f));
    }
    said.fine("protected", "p2");
    said.fine("protected", "p3");
    said.fine("protected", "b1/2");
    said.fine("protected", "b1/1");
    // The two short leads before the branch fuses hang on the 5 A one.
    is(said.of("protected", "b1-fuse"), NO_FAULT, "mm before the fuse");
    is(said.of("protected", "board/h3/v"), NO_FAULT, "mm before the fuse");
}

#[test]
fn the_first_lead_paired_by_number() {
    let mut b = arm();
    let (data, gnd) = (b.pin("board/h3/data"), b.pin("board/h3/gnd"));
    b.core("b1:1").ends[0] = Some(data);
    b.core("b1:3").ends[0] = Some(gnd);
    let said = b.check();
    for s in ["yaw", "shoulder"] {
        said.no("power", &format!("{s}/a/(vcc gnd)"), &format!("{s}/a/gnd reaches no source"));
        said.no("signal", &format!("{s}/a/sig"), "it stands on 0 V");
    }
    for s in ["elbow", "pitch", "roll", "gripper"] {
        said.fine("power", &format!("{s}/a/(vcc gnd)"));
    }
}

#[test]
fn all_six_on_one_chain() {
    let mut b = arm();
    b.cut("b3-fuse");
    b.cut("b3");
    hop(&mut b, "b3", "shoulder", "elbow", 200.0);
    let said = b.check();
    for on in ["board/h3/v", "yaw/a/vcc", "yaw/a/gnd", "b1/2"] {
        let f = said.no("current", on, "3.9 A running, 4.25 A with one load at its peak");
        assert_eq!(f.terms, [("limit".into(), 3.0)]);
    }
    said.no("current", "f3/(a b)", "what it holds");
    assert!(!said.nos().iter().any(|f| f.starts_with("power")), "{:?}", said.nos());
}

#[test]
fn a_supply_turned_up_too_far() {
    let mut b = arm();
    b.w.sources[1].volts = Some(Volts::of(7.5));
    let said = b.check();
    for s in SERVOS {
        said.no("power", &format!("{s}/a/(vcc gnd)"), "gives 7.5 V, and it takes 6 to 7.4 V");
    }
}

/// A board of which only the copper is known: nothing says what its data stands against.
#[test]
fn a_board_that_says_no_return() {
    let mut b = arm();
    let v = b.pin("board/h1/v");
    b.w.loads.retain(|l| l.pins[0] != v);
    b.check().open("signal", "yaw/a/sig", "nothing says which pin of board its signal returns by");
}

/// Without `(set ...)` a servo draws what it stalls at.
#[test]
fn servos_free_to_stall() {
    let mut b = arm();
    b.w.sets.clear();
    b.check().unless("current", "b3/2", "4.45 A with one load at its peak");
    b.check().no("current", "board/h5/v", "4.45 A with one load at its peak");
    b.w.loads[4].amps = Some(2.5); // elbow held at stall
    b.check().no("current", "b3/2", "4.45 A running");
}

#[test]
fn a_fuse_too_big_for_its_wire() {
    let mut b = arm();
    b.w.joins
        .iter_mut()
        .filter(|j| matches!(&j.how, How::Opens { hold: Some(hold), .. } if *hold == 3.0.into()))
        .for_each(|j| j.how = How::Opens { hold: Some(10.0.into()), trip: Some(13.5.into()), volts: Figure::one(32.0) });
    let said = b.check();
    for on in ["b1/2", "b1/1", "b3/2", "board/h5/v", "gripper/a/gnd", "b1-fuse"] {
        said.unless("protected", on, "that holds 3 A or less");
    }
    said.fine("protected", "p2");
    // One whose curve nobody gave settles nothing.
    b.w.joins.iter_mut().filter(|j| matches!(j.how, How::Opens { .. })).for_each(|j| j.how = How::Opens { hold: Some(3.0.into()), trip: None, volts: Figure::one(32.0) });
    b.check().open("protected", "b1/2", "opens by nobody says what");
}

#[test]
fn a_supply_that_nothing_guards() {
    let mut b = arm();
    b.w.joins.iter_mut().filter(|j| matches!(j.how, How::Opens { .. })).for_each(|j| j.how = How::Copper);
    b.w.sources[0].amps = Some(16.0);
    let said = b.check();
    // 13.5 A can go for ever through a wire good for 7; what stops the supply nobody said, and it does not matter.
    said.unless("protected", "p1", "supply/dc/(v+ v-) gives 13.5 A");
    said.unless("protected", "p3", "a fuse in the live side of what returns by it");
    // The mains cord carries less than the socket gives.
    said.unless("protected", "mains/1", "gives 16 A");
}

#[test]
fn said_in_any_order() {
    same_in_any_order(&arm().w, &[]);
}
