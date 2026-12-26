//! The wire that earths a part, by the two tables there are for it.
use crate::build::*;
use Size::{Awg, Mm2};
use ink_claims::Fact;
use ink_wiring::*;

fn copper(size: Size) -> Core {
    Core { size: Some(size), amps: Some((9000.0, 30.0)), volts: Some(600.0), between_volts: Some(600.0), ..RED }
}

/// Mains by a fuse to a motor whose frame is earthed.
fn machine(line: Size, pe: Size, fuse: f64) -> Bench {
    let mut b = Bench::default();
    b.port("wall", "out", "l n pe");
    b.earth("wall/out/pe", true);
    b.gives("wall/out/l n", 230.0, 1000.0).ac = true;
    b.port("f", "", "a b");
    b.join("f/a", "f/b", How::Opens { hold: Some(fuse.into()), trip: Some((1.45 * fuse).into()), volts: Figure::one(600.0) }, vec![]);
    b.port("m", "in", "l n pe");
    b.earth("m/in/pe", false);
    b.takes("m/in/l n", Some(Volts::of(230.0)), Some(1.0)).ac = true;
    b.wire("l1", "wall/out/l", "f/a", &copper(line));
    b.wire("l", "f/b", "m/in/l", &copper(line));
    b.wire("n", "m/in/n", "wall/out/n", &copper(line));
    b.wire("pe", "wall/out/pe", "m/in/pe", &copper(pe));
    b
}

#[track_caller]
fn unless(b: &Bench, why: &str) -> Fact {
    let said = b.check();
    said.clean();
    let f = said.of("protected", "pe");
    assert!(f.held == Some(HANGS) && f.notes[0].starts_with("a fault, unless ") && f.notes[0].contains(why), "{}", show(f));
    f.clone()
}

const RECKONED: &str = "its size was reckoned (IEC 60364-5-54, 543.1.2)";

#[test]
fn by_both_tables_and_under_any_power_circuit() {
    machine(Awg(14), Awg(14), 15.0).check().fine("protected", "pe");
    let said = machine(Awg(14), Awg(28), 15.0).check();
    let says = "it is too thin: it earths m/in/pe and is 28 AWG. What feeds that is 14 AWG behind 15 A: IEC 60204-1 wants as much copper as those wires (Table 1), and NFPA 79 14 AWG (Table 8.2.2.3)";
    said.no("protected", "pe", says);
    assert_eq!(said.nos().len(), 1, "{:?}", said.nos());
    // The same copper is the same, however its size is said; and a wire as thin as what feeds it is no fault.
    machine(Awg(10), Mm2(2.1), 15.0).check().clean();
    unless(&machine(Awg(10), Awg(14), 15.0), "NFPA 79 and not to IEC 60204-1");
    unless(&machine(Awg(10), Mm2(2.08), 15.0), "NFPA 79 and not to IEC 60204-1");
    machine(Awg(20), Awg(20), 3.0).check().fine("protected", "pe");
}

#[test]
fn thin_by_one_of_them() {
    // NFPA 79 goes by the fuse, IEC by the wires.
    unless(&machine(Awg(10), Awg(16), 10.0), "NFPA 79 and not to IEC 60204-1");
    unless(&machine(Mm2(185.0), Awg(4), 300.0), "NFPA 79 and not to IEC 60204-1");
    unless(&machine(Mm2(120.0), Mm2(60.0), 1000.0), "IEC 60204-1 and not to NFPA 79");
    unless(&machine(Mm2(185.0), Awg(6), 300.0), RECKONED);
    machine(Mm2(35.0), Mm2(16.0), 63.0).check().fine("protected", "pe");
    machine(Mm2(185.0), Mm2(95.0), 300.0).check().fine("protected", "pe");
    // Past the last row the other still has its say.
    unless(&machine(Mm2(800.0), Mm2(240.0), 7000.0), "NFPA 79");
    let said = machine(Mm2(800.0), Mm2(400.0), 7000.0).check();
    assert!(said.fine("protected", "pe").left_out[0].contains("no row"));
    // The earth of many a cable is thinner than its lines.
    let f = unless(&machine(Mm2(2.5), Mm2(1.5), 16.0), RECKONED);
    assert!(!f.notes[0].contains("not to"), "{}", show(&f));
}

/// What nobody said may clear it, and never accuses.
#[test]
fn with_a_word_missing() {
    let thin = || machine(Awg(14), Awg(28), 15.0);
    let fuse = |hold: Option<f64>, trip: Option<f64>, volts: Option<f64>| {
        let mut b = thin();
        b.w.joins[0].how = How::Opens { hold: hold.map(Into::into), trip: trip.map(Into::into), volts: Figure { ac: volts, dc: volts } };
        b
    };
    unless(&fuse(None, Some(20.0), Some(600.0)), "opens before that harms, which nobody says");
    fuse(Some(15.0), Some(30.0), None).check().no("protected", "pe", "NFPA 79 14 AWG");
    let mut b = thin();
    b.w.sources[0].volts = None;
    unless(&b, "wall/out/(l n) gives extra-low volts, which nobody says");
    let mut b = thin();
    b.core("n").size = None;
    unless(&b, "n, of which nobody says the size, is as thin");
    let mut b = thin();
    b.core("pe").size = None;
    b.check().open("protected", "pe", "its make does not say how thick it is");
    // A supply nobody says to stand on the building's earth.
    let mut b = thin();
    b.port("g", "out", "l n");
    b.w.sources[0].pins = b.pins("g/out/l n");
    let ends = b.pins("g/out/l n");
    b.core("l1").ends[0] = Some(ends[0]);
    b.core("n").ends[1] = Some(ends[1]);
    unless(&b, "nothing comes back to g/out/(l n) by the earth");
}

#[test]
fn extra_low_volts_need_none() {
    for (volts, ac, told) in [(24.0, true, false), (50.0, true, false), (51.0, true, true), (120.0, false, false), (121.0, false, true)] {
        let mut b = machine(Awg(14), Awg(28), 15.0);
        (b.w.sources[0].volts, b.w.loads[0].volts) = (Some(Volts::of(volts)), Some(Volts::of(volts)));
        (b.w.sources[0].ac, b.w.loads[0].ac) = (ac, ac);
        let said = b.check();
        assert_eq!(said.0.iter().any(|f| f.about.to_string() == "protected on pe"), told, "{volts} V");
    }
}

/// A supply that is set to one of two is judged at each by its own figures.
#[test]
fn a_supply_of_several_ratings() {
    let of = |ratings: &[(f64, f64)], pe: u8| {
        let mut b = machine(Awg(10), Awg(pe), 15.0);
        // No fuse: the supply stops by itself.
        b.w.joins[0].how = How::Copper;
        let (source, load) = (b.w.sources.remove(0), b.w.loads.remove(0));
        for &(volts, amps) in ratings {
            b.w.sources.push(Source { volts: Some(Volts::of(volts)), amps: Some(amps), trip: Some(1.45 * amps), ..source.clone() });
            b.w.loads.push(Load { volts: Some(Volts::of(volts)), ..load.clone() });
        }
        b
    };
    let sizes = |b: &Bench| b.check().of("protected", "pe").value;
    // At 24 V there is no need, at 230 V it is behind 10 A: no 20 A at 230 V.
    let two = of(&[(24.0, 20.0), (230.0, 10.0)], 16);
    assert_eq!(sizes(&two), sizes(&of(&[(230.0, 10.0)], 16)));
    unless(&two, "behind 10 A");
    unless(&of(&[(115.0, 20.0), (230.0, 10.0)], 16), RECKONED);
    of(&[(115.0, 20.0), (230.0, 10.0)], 28).check().no("protected", "pe", "it is too thin");
    unless(&of(&[(24.0, 20.0), (230.0, 10.0)], 28), "wall/out/(l n) is set to another of what it gives");
}

/// Two feeds of one part: the one that asks for the most is told, whatever they are called.
#[test]
fn two_feeds() {
    let of = |thin: &str, thick: &str| {
        let mut b = machine(Awg(16), Awg(16), 10.0);
        b.port("other", "out", "l n pe");
        b.earth("other/out/pe", true);
        let bare = b.pin("other/out/pe");
        b.w.pins[bare].unused = true;
        let s = b.gives("other/out/l n", 230.0, 10.0);
        (s.ac, s.trip) = (true, Some(14.5));
        b.port("m", "in2", "l n");
        b.takes("m/in2/l n", Some(Volts::of(230.0)), Some(1.0)).ac = true;
        for (core, size) in [("l", 10), ("n", 10)] {
            b.wire(&format!("x{core}"), &format!("other/out/{core}"), &format!("m/in2/{core}"), &copper(Awg(size)));
        }
        for p in &mut b.w.pins {
            p.name = p.name.replace("wall", thin).replace("other", thick);
            p.port = p.port.replace("wall", thin).replace("other", thick);
            p.part = p.part.replace("wall", thin).replace("other", thick);
        }
        b
    };
    let (a, b) = (unless(&of("a", "b"), "10 AWG behind 10 A"), unless(&of("b", "a"), "10 AWG behind 10 A"));
    assert_eq!((a.value, a.notes), (b.value, b.notes));
}

#[test]
fn beside_another_way() {
    let mut b = machine(Mm2(2.5), Mm2(0.5), 16.0);
    b.check().no("protected", "pe", "it is too thin");
    let part = |b: &Bench| assert!(b.check().fine("protected", "pe").left_out[0].starts_with("whether the ways that earth it"));
    let mut two = Bench { w: b.w.clone() };
    two.wire("pe2", "m/in/pe", "wall/out/pe", &copper(Mm2(0.5)));
    part(&two);
    b.join("wall/out/pe", "m/in/pe", How::Copper, vec![]);
    part(&b);
}

/// The strap from a door to a motor's earth earths nothing that the motor's supply feeds; the wire that both go by does.
#[test]
fn a_strap_and_a_shared_wire() {
    let mut b = machine(Awg(14), Awg(28), 15.0);
    b.port("bar", "", "a b");
    b.join("bar/a", "bar/b", How::Copper, vec![]);
    let (a, bar) = (b.pin("bar/a"), b.pin("bar/b"));
    b.core("pe").ends[1] = Some(a);
    b.wire("on", "bar/b", "m/in/pe", &copper(Awg(14)));
    b.port("door", "pe", "");
    b.earth("door/pe", false);
    b.wire("strap", "door/pe", "bar/b", &copper(Awg(28)));
    let said = b.check();
    said.no("protected", "pe", "it earths m/in/pe");
    assert_eq!(said.nos().len(), 1, "{:?}", said.nos());
    said.fine("protected", "on");
    assert!(!said.0.iter().any(|f| f.about.to_string() == "protected on strap"));
    // The same with a load's own metal as the way on.
    b.w.pins[bar].part = "elsewhere".into();
    b.check().no("protected", "pe", "it earths m/in/pe");
    same_in_any_order(&b.w, &[]);
}

/// Whatever one fact less is said of it, no earth wire is a fault for certain that was none.
#[test]
fn less_said_is_no_fault() {
    let sizes = [Awg(10), Awg(14), Awg(18), Awg(20), Awg(28), Mm2(0.5), Mm2(35.0)];
    for (line, pe) in sizes.into_iter().flat_map(|line| sizes.map(|pe| (line, pe))) {
        let b = machine(line, pe, 15.0);
        let had = b.check().nos();
        for (what, less) in crate::safety::with_less(&b.w) {
            let new: Vec<String> = Bench { w: less }.check().nos().into_iter().filter(|f| f == "protected on pe" && !had.contains(f)).collect();
            assert!(new.is_empty(), "{line:?} {pe:?} without the {what}");
        }
    }
}

#[test]
fn mains_bond_belongs_at_the_source() {
    let mut b = machine(Awg(12), Awg(12), 10.);
    b.join("wall/out/n", "wall/out/pe", How::Copper, vec![]);
    assert!(!b.check().0.iter().any(|f| f.about.what == "neutral"));
    b.wire("strap", "m/in/n", "m/in/pe", &RED);
    b.check().no("neutral", "wall/out/n", "through wire strap");
    b.w.joins.pop();
    b.check().open("neutral", "wall/out/n", "only neutral bond");
}

#[test]
fn a_cutout_that_nothing_goes_through() {
    let mut b = machine(Awg(12), Awg(12), 10.);
    b.port("cut", "in", "");
    b.port("cut", "out", "");
    b.states("cut", &["intact", "tripped"]);
    b.join("cut/in", "cut/out", How::Copper, vec![Condition::State { part: "cut".into(), state: "intact".into() }]);
    let said = b.check();
    let cut = said.open("unwired", "cut", "no wire goes to cut");
    assert!(cut.notes.concat().contains("(unused cut/in cut/out)"));
    for p in &mut b.w.pins {
        p.unused = p.part == "cut";
    }
    assert!(!b.check().0.iter().any(|f| f.about.what == "unwired" && f.about.on == "cut"));
}

#[test]
fn mains_only_neutral_opens() {
    let mut b = machine(Awg(12), Awg(12), 10.);
    let lead = b.check();
    lead.fine("protected", "l1");
    lead.open("short", "l1", "cannot break a short");
    b.w.cores.iter_mut().find(|c| c.wire == "l1").unwrap().guarded = true;
    assert!(b.check().fine("protected", "l1").notes.concat().contains("as the design says"));
    assert!(!b.check().0.iter().any(|f| f.about.what == "short"));
    assert!(!lead.0.iter().any(|f| f.about.what == "short" && f.about.on == "l"));
    b.cut("l1");
    b.cut("l");
    b.cut("n");
    b.wire("live", "wall/out/l", "m/in/l", &RED);
    b.wire("n1", "wall/out/n", "f/a", &RED);
    b.wire("n2", "f/b", "m/in/n", &RED);
    b.check().no("polarity", "m/in/(l n)", "opens neutral alone");
    b.states("f", &["on", "off"]);
    b.w.joins[0].how = How::Copper;
    let on = vec![Condition::State { part: "f".into(), state: "on".into() }];
    b.w.joins[0].when = on.clone();
    b.check().no("polarity", "m/in/(l n)", "switch f opens neutral alone");
    b.states("door", &["closed", "open"]);
    b.w.joins[0].when.push(Condition::State { part: "door".into(), state: "closed".into() });
    b.check().no("polarity", "m/in/(l n)", "opens neutral alone");
    b.cut("live");
    b.port("f", "line", "a b");
    b.wire("l1", "wall/out/l", "f/line/a", &RED);
    b.wire("l2", "f/line/b", "m/in/l", &RED);
    b.join("f/line/a", "f/line/b", How::Copper, on);
    // Only the neutral pole depends on the door.
    b.check().no("polarity", "m/in/(l n)", "opens neutral alone");
    b.w.joins[0].when.pop();
    assert!(!b.check().0.iter().any(|f| f.about.what == "polarity"));
}

#[test]
fn mains_frame_on_neutral_with_a_known_supply_bond() {
    let mut b = machine(Awg(12), Awg(12), 10.);
    b.join("wall/out/n", "wall/out/pe", How::Copper, vec![]);
    b.cut("pe");
    b.wire("wrong", "wall/out/n", "m/in/pe", &RED);
    let said = b.check();
    said.no("power", "m/in/pe", "through a mains neutral terminal");
    assert!(!said.0.iter().any(|f| f.about.what == "neutral"));

    b.port("rod", "", "pe");
    b.earth("rod/pe", true);
    b.wire("bond", "m/in/n", "rod/pe", &RED);
    b.check().open("neutral", "wall/out/n", "only neutral bond");
}

#[test]
fn mains_reversed_at_a_load() {
    let mut b = machine(Awg(12), Awg(12), 10.);
    b.cut("l1");
    b.cut("n");
    b.wire("n", "wall/out/n", "f/a", &RED);
    b.wire("line", "wall/out/l", "m/in/n", &RED);
    b.check().no("polarity", "m/in/(l n)", "opens neutral alone");
    b.w.joins[0].how = How::Copper;
    b.check().open("polarity", "m/in/(l n)", "m/in/n is live");
    b.w.loads[0].either_way = true;
    assert!(!b.check().0.iter().any(|f| f.about.what == "polarity"));
}

#[test]
fn mains_return_outside_the_rcd() {
    let mut b = machine(Awg(12), Awg(12), 10.);
    b.port("f", "return", "a b");
    b.join("f/return/a", "f/return/b", How::Copper, vec![]);
    b.w.rcds.push("f".into());
    b.check().no("rcd", "m/in/(l n)", "outside it");
    b.w.rcds.clear();
    b.wire("in", "wall/out/n", "f/return/a", &RED);
    b.wire("out", "f/return/b", "m/in/n", &RED);
    assert!(!b.check().0.iter().any(|f| f.about.what == "rcd"));
    b.w.rcds.push("f".into());
    b.check().no("rcd", "m/in/(l n)", "outside it");
    b.cut("n");
    assert!(!b.check().0.iter().any(|f| f.about.what == "rcd"));
    b.wire("strap", "m/in/n", "m/in/pe", &RED);
    b.check().no("rcd", "m/in/(l n)", "joins earth");
}
