//! The faults that hurt, each beside the same circuit done right.
use crate::build::*;
use ink_claims::Verdict;
use ink_wiring::*;

pub fn mains(amps: f64) -> Bench {
    let mut b = Bench::default();
    b.port("wall", "plug", "l n pe");
    let wall = b.gives("wall/plug/l n", 230.0, amps);
    (wall.ac, wall.trip) = (true, Some(amps));
    b.earth("wall/plug/pe", true);
    b
}

pub fn load(b: &mut Bench, name: &str, volts: f64, amps: f64, ac: bool) {
    b.port(name, "in", "+ -");
    b.takes(&format!("{name}/in/+ -"), Some(Volts::of(volts)), Some(amps)).ac = ac;
}

pub fn dc(b: &mut Bench, name: &str, volts: f64, amps: f64, trip: f64) {
    b.port(name, "out", "+ -");
    b.gives(&format!("{name}/out/+ -"), volts, amps).trip = Some(trip);
}

pub fn wires(b: &mut Bench, make: Core, all: &[(&str, &str, &str)]) {
    all.iter().for_each(|(name, from, to)| b.wire(name, from, to, &make));
}

pub fn fuse(b: &mut Bench, name: &str, hold: f64, volts: f64) {
    b.port(name, "", "a b");
    b.join(&format!("{name}/a"), &format!("{name}/b"), How::Opens { hold: Some(hold.into()), trip: Some((1.45 * hold).into()), volts: Figure::one(volts) }, vec![]);
}

/// A switch with one contact, closed `on`, open `off`.
pub fn switch(b: &mut Bench, name: &str) {
    b.port(name, "", "1 2");
    b.states(name, &["on", "off"]);
    b.join(&format!("{name}/1"), &format!("{name}/2"), How::Copper, vec![Condition::State { part: name.into(), state: "on".into() }]);
}

#[test]
fn live_on_the_chassis() {
    let mut b = mains(16.0);
    fuse(&mut b, "f", 2.0, 250.0);
    load(&mut b, "m", 230.0, 1.0, true);
    b.port("m", "pe", "");
    b.earth("m/pe", false);
    let red = mm2(1.5, 500.0);
    wires(&mut b, red.clone(), &[("live", "wall/plug/l", "f/a"), ("fused", "f/b", "m/in/+"), ("neutral", "wall/plug/n", "m/in/-"), ("bond", "m/pe", "wall/plug/pe")]);
    b.check().fine("power", "m/pe");
    is(&earthed(&b.w, "m"), NO_FAULT, "by wire bond");
    b.wire("fault", "f/b", "m/pe", &red);
    let said = b.check();
    said.no("power", "m/pe", "wall/plug/l is live, and is joined to m/pe by wire live, f/(a b), wire fault");
    said.no("power", "wall/plug/(l n)", "its live side is on the earth");
    is(&earthed(&b.w, "m"), Verdict::No, "is live");
    same_in_any_order(&b.w, &[]);
}

#[test]
fn the_neutral_terminal_is_not_protective_earth() {
    let mut b = mains(16.);
    b.join("wall/plug/n", "wall/plug/pe", How::Copper, vec![]);
    load(&mut b, "m", 230., 1., true);
    b.port("m", "frame", "pe");
    b.earth("m/frame/pe", false);
    wires(&mut b, awg(12, 200.), &[("line", "wall/plug/l", "m/in/+"), ("return", "wall/plug/n", "m/in/-"), ("bond", "m/frame/pe", "wall/plug/pe")]);
    is(&earthed(&b.w, "m"), NO_FAULT, "by wire bond");
    let n = b.pin("wall/plug/n");
    b.core("bond").ends[1] = Some(n);
    is(&earthed(&b.w, "m"), Verdict::No, "through a mains neutral terminal");
    b.check().no("power", "m/frame/pe", "through a mains neutral terminal");
}

#[test]
fn a_return_that_meets_earth_at_one_point() {
    let mut b = mains(16.);
    dc(&mut b, "psu", 24., 2., 3.);
    b.earth("psu/out/-", false);
    b.wire("bond", "psu/out/-", "wall/plug/pe", &awg(16, 200.));
    is(&earthed(&b.w, "psu"), NO_FAULT, "by wire bond");
    load(&mut b, "lamp", 24., 0.1, false);
    wires(&mut b, awg(16, 200.), &[("+", "psu/out/+", "lamp/in/+"), ("-", "psu/out/-", "lamp/in/-")]);
    is(&earthed(&b.w, "psu"), NO_FAULT, "by wire bond");
    b.check().fine("power", "psu/out/-");
    same_in_any_order(&b.w, &[]);
    // Put the bond itself in the lamp circuit.
    let pe = b.pin("wall/plug/pe");
    b.core("-").ends[0] = Some(pe);
    is(&earthed(&b.w, "psu"), Verdict::No, "carries a supply's current");
    b.w.loads[0].amps = None;
    is(&earthed(&b.w, "psu"), NOT_SAID, "whether that path also carries load current");
    b.w.loads[0].amps = Some(0.);
    is(&earthed(&b.w, "psu"), NO_FAULT, "by wire bond");
}

#[test]
fn an_earth_through_a_switch_and_a_return() {
    let mut b = mains(16.0);
    dc(&mut b, "psu", 24.0, 2.0, 3.0);
    load(&mut b, "m", 24.0, 1.0, false);
    b.port("m", "pe", "");
    b.earth("m/pe", false);
    switch(&mut b, "s");
    let red = mm2(1.5, 500.0);
    // The 0 V is on the earth, and the chassis on the 0 V, at the load and through the switch.
    wires(
        &mut b,
        red,
        &[
            ("+", "psu/out/+", "m/in/+"),
            ("-", "psu/out/-", "m/in/-"),
            ("fe", "psu/out/-", "wall/plug/pe"),
            ("pe1", "m/pe", "s/1"),
            ("pe2", "s/2", "wall/plug/pe"),
            ("stray", "m/pe", "m/in/-"),
        ],
    );
    is(&earthed(&b.w, "m"), Verdict::No, "by a wire that carries a supply's current");
    b.cut("stray");
    is(&earthed(&b.w, "m"), Verdict::No, "which can open");
}

#[test]
fn two_supplies_with_one_return() {
    let mut b = Bench::default();
    dc(&mut b, "small", 24.0, 2.0, 2.5);
    dc(&mut b, "big", 24.0, 20.0, 25.0);
    b.port("t", "", "1 2");
    b.join("t/1", "t/2", How::Copper, vec![]);
    for name in ["small", "big"] {
        let load_of = format!("{name}-load");
        load(&mut b, &load_of, 24.0, 1.0, false);
        b.wire(&format!("{name}+"), &format!("{name}/out/+"), &format!("{load_of}/in/+"), &awg(22, 200.0));
        b.wire(&format!("{name}-"), &format!("{load_of}/in/-"), "t/1", &awg(22, 200.0));
        b.wire(&format!("{name}0"), &format!("{name}/out/-"), "t/2", &awg(8, 200.0));
    }
    // Both come back through one 3 A wire, in place of the join.
    b.w.joins.clear();
    b.wire("shared", "t/1", "t/2", &awg(22, 200.0));
    b.check().unless("protected", "shared", "big/out/(+ -) gives 20 A");
    same_in_any_order(&b.w, &[]);
    // Fuses of 1 A in each loop hold it to 2 A together.
    for name in ["small", "big"] {
        let f = format!("{name}-f");
        fuse(&mut b, &f, 1.0, 32.0);
        let (a, z) = (b.pin(&format!("{f}/a")), b.pin(&format!("{name}-load/in/+")));
        let core = b.core(&format!("{name}+"));
        core.ends[1] = Some(a);
        b.w.cores.push(Core { wire: format!("{name}f"), ends: [Some(b.pin(&format!("{f}/b"))), Some(z)], ..awg(22, 100.0) });
    }
    b.check().fine("protected", "shared");
    same_in_any_order(&b.w, &[]);
}

/// A FAZ C6 pole switches 277 V AC but only 48 V DC. A blade fuse's DC figure says nothing of AC.
#[test]
fn a_breaker_must_break_the_supply_it_is_on() {
    let circuit = |v: f64, ac: bool, volts: Figure| {
        let mut b = Bench::default();
        dc(&mut b, "psu", v, 10.0, 12.0);
        b.w.sources[0].ac = ac;
        load(&mut b, "m", v, 1.0, ac);
        b.port("f", "", "a b");
        b.join("f/a", "f/b", How::Opens { hold: Some(6.78.into()), trip: Some(8.7.into()), volts }, vec![]);
        b.wire("feed", "psu/out/+", "f/a", &awg(12, 100.0));
        wires(&mut b, awg(18, 200.0), &[("+", "f/b", "m/in/+"), ("-", "m/in/-", "psu/out/-")]);
        b.check()
    };
    let faz = Figure { ac: Some(277.0), dc: Some(48.0) };
    circuit(230.0, true, faz).fine("protected", "+");
    circuit(48.0, false, faz).fine("protected", "+");
    let high = circuit(60.0, false, faz);
    for wire in ["+", "-"] {
        high.unless("protected", wire, "can break 48 V DC, not 60 V DC");
    }
    circuit(24.0, false, Figure { ac: Some(250.0), dc: None }).open("protected", "+", "the maker states no DC breaking voltage");
    circuit(24.0, true, Figure { ac: None, dc: Some(32.0) }).open("protected", "+", "the maker states no AC breaking voltage");
}

/// The short wire before a fuse needs it to work for every supply on the same pins, even with equal currents.
#[test]
fn a_nearby_fuse_must_break_each_supply() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 5.0, 6.0);
    let other = b.gives("psu/out/+ -", 24.0, 5.0);
    other.trip = Some(6.0);
    other.ac = true;
    load(&mut b, "m", 24.0, 1.0, false);
    b.takes("m/in/+ -", Some(Volts::of(24.0)), Some(1.0)).ac = true;
    b.port("f", "", "a b");
    b.join("f/a", "f/b", How::Opens { hold: Some(2.0.into()), trip: Some(2.9.into()), volts: Figure { ac: None, dc: Some(32.0) } }, vec![]);
    b.wire("feed", "psu/out/+", "f/a", &awg(22, 175.0));
    wires(&mut b, awg(18, 175.0), &[("+", "f/b", "m/in/+"), ("-", "m/in/-", "psu/out/-")]);
    for (ac, volts) in [(true, 24.0), (false, 48.0)] {
        b.w.sources[1].ac = ac;
        b.w.sources[1].volts = Some(Volts::of(volts));
        b.w.loads[1].ac = ac;
        b.w.loads[1].volts = Some(Volts::of(volts));
        let said = b.check();
        if ac {
            said.open("protected", "feed", "the maker states no AC breaking voltage");
        } else {
            said.unless("protected", "feed", "can break 48 V DC");
        }
    }
    b.cut("feed");
    b.port("t", "p", "v x z");
    b.join("t/p/v", "t/p/x", How::Copper, vec![]);
    let pins = b.pins("t/p/x z");
    b.w.limits.push(Limit { pins, amps: 3.0, ..Limit::default() });
    b.wire("in", "psu/out/+", "t/p/v", &awg(18, 70.0));
    b.wire("feed", "t/p/x", "f/a", &awg(22, 175.0));
    let said = b.check();
    let group = said.unless("protected", "t/p/(x z)", "once something shorts");
    assert!(!group.notes.iter().any(|line| line.contains("stops an overload") || line.contains("change:")));
}

/// Fuses in a row let the least through, side by side their sum; one in the return guards the return alone.
#[test]
fn fuses_in_a_row_and_side_by_side() {
    let make = |fuses: &[(&str, &str, &str, f64)]| {
        let mut b = Bench::default();
        dc(&mut b, "psu", 24.0, 40.0, 50.0);
        load(&mut b, "m", 24.0, 1.0, false);
        b.port("x", "", "0 1 2 3");
        for (name, from, to, hold) in fuses {
            fuse(&mut b, name, *hold, 32.0);
            b.wire(&format!("{name}1"), from, &format!("{name}/a"), &awg(8, 100.0));
            b.wire(&format!("{name}2"), &format!("{name}/b"), to, &awg(8, 100.0));
        }
        b.wire("out", "psu/out/+", "x/0", &awg(8, 100.0));
        b.wire("+", "x/2", "m/in/+", &awg(22, 200.0));
        b.wire("-", "m/in/-", "x/3", &awg(22, 200.0));
        b
    };
    let row = make(&[("f", "x/0", "x/1", 10.0), ("g", "x/1", "x/2", 3.0), ("home", "x/3", "psu/out/-", 10.0)]).check();
    row.fine("protected", "+");
    row.fine("protected", "-");
    let beside = make(&[("f", "x/0", "x/2", 2.0), ("g", "x/0", "x/2", 2.0), ("home", "x/3", "psu/out/-", 10.0)]).check();
    beside.unless("protected", "+", "f/(a b) holds 2 A and opens by 2.9 A; g/(a b) holds 2 A");
    let neutral = make(&[("f", "x/0", "x/2", 10.0), ("home", "x/3", "psu/out/-", 3.0)]).check();
    neutral.unless("protected", "+", "f/(a b) holds 10 A");
    neutral.fine("protected", "-");
    // One source of the two on 24 V can reach the wire, and only through a resistor as well as a fuse.
    let mut series = make(&[("f", "x/0", "x/1", 10.0), ("home", "x/3", "psu/out/-", 10.0)]);
    dc(&mut series, "other", 24.0, 40.0, 50.0);
    series.wire("common", "other/out/-", "psu/out/-", &awg(8, 100.0));
    series.join("x/1", "x/2", How::Ohms(4.0), vec![]);
    series.check().unless("protected", "+", "4 ohm, lets no more than 6 A through at 24 V");
}

#[test]
fn a_resistor_across_the_rails_draws() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 3.0, 4.0);
    load(&mut b, "m", 24.0, 1.0, false);
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(10.0), vec![]);
    b.port("t", "", "+ -");
    wires(
        &mut b,
        awg(22, 100.0),
        &[("+", "psu/out/+", "t/+"), ("-", "psu/out/-", "t/-"), ("m+", "t/+", "m/in/+"), ("m-", "t/-", "m/in/-"), ("r+", "t/+", "r/a"), ("r-", "t/-", "r/b")],
    );
    let said = b.check();
    for on in ["+", "-", "psu/out/(+ -)"] {
        let f = said.no("current", on, "3.");
        assert!((f.value.unwrap() - 3.4).abs() < 0.02, "{}", show(f));
    }
    assert!((said.fine("current", "r+").value.unwrap() - 2.4).abs() < 0.02);
    assert!((said.fine("current", "m+").value.unwrap() - 1.0).abs() < 0.02);
    same_in_any_order(&b.w, &[]);
}

/// A thin wire that nothing guards is let be where what is on it cannot draw too much and a dead short on it is cut in time, and nobody says so
/// here. What it carries as it runs lets nothing be.
#[test]
fn a_wire_that_may_do_without() {
    let of = |amps: Option<f64>, most: Option<f64>| {
        let mut b = Bench::default();
        dc(&mut b, "psu", 24.0, 8.8, 12.0);
        (b.w.sources[0].trip, b.w.sources[0].most) = (None, most);
        load(&mut b, "m", 24.0, 0.2, false);
        b.w.loads[0].amps = amps;
        wires(&mut b, Core { amps: Some((1.0, 30.0)), ..awg(26, 200.0) }, &[("+", "psu/out/+", "m/in/+"), ("-", "psu/out/-", "m/in/-")]);
        b.check()
    };
    for most in [None, Some(12.32)] {
        for amps in [None, Some(0.2)] {
            of(amps, most).unless("protected", "+", "nothing behind it can draw more than it bears, and a dead short on it is broken before it is too hot (IEC 60204-1, 7.2.1");
        }
        of(Some(1.2), most).no("protected", "+", "it carries more than it is good for as it runs");
        // What would settle it is one line, with a number to hold the answer against.
        let asks = "change: say what cuts a dead short on it and in how long (it bears 166 A2s, IEC 60364-4-43, 434.5.2 with k 100), and that nothing on it can draw over 1 A when it fails; or settle it by a fuse at its start that holds 1 A or less";
        let said = of(Some(0.2), most);
        let f = said.of("protected", "+");
        assert!(f.notes.iter().any(|n| n.starts_with(asks)), "{}", show(f));
    }
}

/// Of what may do without, the least margin is told first, whatever it is called; and before what only lacks a number.
#[test]
fn the_least_margin_first() {
    let mut b = Bench::default();
    for (name, gives) in [("a", 1.2), ("b", 9.0), ("c", 3.0)] {
        dc(&mut b, &format!("{name}-psu"), 24.0, gives, gives);
        load(&mut b, &format!("{name}-m"), 24.0, 0.2, false);
        let (plus, minus) = (format!("{name}+"), format!("{name}-"));
        let ends = |sign: &str| (format!("{name}-psu/out/{sign}"), format!("{name}-m/in/{sign}"));
        let ((p0, p1), (m0, m1)) = (ends("+"), ends("-"));
        wires(&mut b, Core { amps: Some((1.0, 30.0)), ..awg(26, 200.0) }, &[(&plus, &p0, &p1), (&minus, &m0, &m1)]);
    }
    let found = findings(&b.w, &[]).0;
    let on: Vec<&str> = found.iter().filter(|f| f.about.what == "protected" && f.held == Some(HANGS)).map(|f| &f.about.on[..1]).collect();
    assert_eq!(on, ["b", "c", "a"], "{:?}", found.iter().map(show).collect::<Vec<_>>());
}

/// A lead is good for what it is made for, whatever the part it came with takes.
#[test]
fn a_lead_thinner_than_its_part() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 3.0, 4.0);
    load(&mut b, "m", 24.0, 2.9, false);
    wires(&mut b, Core { amps: Some((1.0, 30.0)), ..awg(22, 200.0) }, &[("+", "psu/out/+", "m/in/+"), ("-", "psu/out/-", "m/in/-")]);
    let said = b.check();
    said.no("current", "+", "it carries 2.9 A, and is good for 1 A");
    said.no("protected", "+", "a fuse at its start that holds 1 A or less, opens by 1.45 A and can break 24 V");
}

/// A drive that an input disables, and what may drive that input.
fn drive(more: impl Fn(&mut Bench)) -> [ink_claims::Fact; 2] {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 5.0, 6.0);
    dc(&mut b, "aux", 24.0, 5.0, 6.0);
    b.port("t", "", "1 2");
    b.states("t", &["run", "stop"]);
    b.join("t/1", "t/2", How::Copper, vec![Condition::State { part: "t".into(), state: "stop".into() }]);
    load(&mut b, "drv", 24.0, 1.0, false);
    b.port("drv", "ena", "");
    b.port("drv", "out", "+ -");
    b.port("m", "in", "+ -");
    b.takes("m/in/+ -", None, Some(1.0));
    let (ena, input) = (b.pin("drv/ena"), b.pins("drv/in/+ -"));
    let out = b.gives("drv/out/+ -", 24.0, 1.0);
    out.when = vec![powered(&input), Condition::Low(ena)];
    let s = b.signal("drv/ena", Way::In);
    (s.volts, s.undriven) = (Some(Volts::of(24.0)), Some(Level::Low));
    wires(
        &mut b,
        awg(22, 200.0),
        &[("+", "psu/out/+", "drv/in/+"), ("-", "psu/out/-", "drv/in/-"), ("m+", "drv/out/+", "m/in/+"), ("m-", "drv/out/-", "m/in/-"), ("e", "t/2", "drv/ena")],
    );
    more(&mut b);
    same_in_any_order(&b.w, &[("m", state("t", "stop"))]);
    [unpowered(&b.w, "m", &state("t", "stop")), b.check().of("signal", "drv/ena").clone()]
}

#[test]
fn an_input_that_stops_a_drive() {
    let red = || awg(22, 200.0);
    let [stops, reads] = drive(|b| b.wire("s", "psu/out/+", "t/1", &red()));
    is(&stops, NO_FAULT, "");
    is(&reads, NO_FAULT, "");
    // From a supply that shares no return, it settles nothing.
    let [stops, reads] = drive(|b| b.wire("s", "aux/out/+", "t/1", &red()));
    is(&stops, HANGS, "still has power, 24 V");
    is(&stops, HANGS, "found where drv/ena goes low");
    is(&stops, HANGS, "it is none where drv/ena goes high");
    is(&reads, Verdict::No, "they share no return");
    // Another input on the line that pulls it up.
    let [stops, _] = drive(|b| {
        b.wire("s", "psu/out/+", "t/1", &red());
        b.port("drv", "other", "");
        load(b, "plc", 24.0, 0.1, false);
        b.port("plc", "in-1", "");
        let s = b.signal("plc/in-1", Way::In);
        (s.volts, s.pull) = (Some(Volts::of(24.0)), Some(Level::High));
        wires(b, red(), &[("p+", "psu/out/+", "plc/in/+"), ("p-", "psu/out/-", "plc/in/-"), ("pull", "plc/in-1", "drv/ena")]);
    });
    is(&stops, NO_FAULT, "");
    // Another part's out: nobody knows what it does once the stop is pressed.
    let [stops, _] = drive(|b| {
        b.cut("e");
        load(b, "mcu", 24.0, 0.1, false);
        b.port("mcu", "io", "");
        b.signal("mcu/io", Way::Out).volts = Some(Volts::of(24.0));
        wires(b, red(), &[("p+", "psu/out/+", "mcu/in/+"), ("p-", "psu/out/-", "mcu/in/-"), ("io", "mcu/io", "drv/ena")]);
    });
    is(&stops, Verdict::No, "still has power");
}

/// A contact nobody says the state of, between two supplies.
#[test]
fn supplies_that_may_meet() {
    let mut b = Bench::default();
    dc(&mut b, "a", 24.0, 5.0, 6.0);
    dc(&mut b, "b", 48.0, 5.0, 6.0);
    switch(&mut b, "s");
    wires(&mut b, awg(16, 200.0), &[("1", "a/out/+", "s/1"), ("2", "s/2", "b/out/+")]);
    b.check().no("power", "a/out/(+ -)", "two sources meet");
    b.w.parts.clear();
    let said = b.check();
    said.no("power", "a/out/(+ -)", "so it is after: s on");
    said.no("power", "b/out/(+ -)", "two sources meet");
    // In a ring, each on the next.
    b.cut("2");
    wires(&mut b, awg(16, 200.0), &[("3", "a/out/+", "b/out/-"), ("4", "a/out/-", "b/out/+")]);
    b.check().no("power", "b/out/(+ -)", "ring of sources");
}

#[test]
fn volts_an_input_does_not_live_through() {
    let circuit = |volts: f64, stands: f64, drive: Drive, pull: Option<f64>| {
        let mut b = Bench::default();
        dc(&mut b, "psu", 24.0, 5.0, 6.0);
        dc(&mut b, "logic", 3.3, 1.0, 2.0);
        load(&mut b, "q", 24.0, 0.1, false);
        load(&mut b, "u", 3.3, 0.1, false);
        for part in ["q", "u"] {
            b.port(part, "io", "");
        }
        let red = awg(22, 200.0);
        wires(
            &mut b,
            red.clone(),
            &[
                ("0", "psu/out/-", "logic/out/-"),
                ("q+", "psu/out/+", "q/in/+"),
                ("q-", "psu/out/-", "q/in/-"),
                ("u+", "logic/out/+", "u/in/+"),
                ("u-", "logic/out/-", "u/in/-"),
                ("io", "q/io", "u/io"),
            ],
        );
        if let Some(ohms) = pull {
            b.port("r", "", "a b");
            b.join("r/a", "r/b", How::Ohms(ohms), vec![]);
            wires(&mut b, red, &[("r1", "psu/out/+", "r/a"), ("r2", "r/b", "u/io")]);
        }
        let out = b.signal("q/io", Way::Out);
        (out.volts, out.drive) = (Some(Volts::of(volts)), drive);
        let input = b.signal("u/io", Way::In);
        (input.volts, input.stands) = (Some(Volts::of(3.3)), Some(stands));
        b
    };
    let mut b = circuit(3.3, 3.6, Drive::Sinks, Some(1000.));
    b.w.sources[0].volts = None;
    b.w.sources[0].nominal = Some(Nominal { volts: 22.2, why: "example".into(), example: Some(25.2) });
    let said = b.check();
    for pin in ["u/io", "q/io"] {
        is(said.of("signal", pin), NOT_SAID, "psu/out/+");
    }
    b.w.sources[0].nominal = None;
    b.w.sources[0].volts = Some(Volts(1.2, 3.3));
    b.check().unless("signal", "u/io", "1.2 V");
    b.w.sources[0].volts = Some(Volts(3.1, 3.3));
    b.check().fine("signal", "u/io");
    b.w.sources[0].volts = Some(Volts(4., 6.));
    b.join("u/io", "u/in/-", How::Ohms(1000.), vec![]);
    is(b.check().of("signal", "u/io"), NOT_SAID, "divider");
    let line = |v, stands, drive, pull| circuit(v, stands, drive, pull).check();
    line(24.0, 3.6, Drive::Sinks, Some(1000.0)).no("signal", "u/io", "psu/out/+ brings it 24 V, and it stands 3.6 V");
    line(24.0, 30.0, Drive::Sinks, Some(1000.0)).fine("signal", "u/io");
    line(3.61, 3.6, Drive::PushPull, None).no("signal", "u/io", "it stands 3.6 V");
    line(3.3, 3.6, Drive::PushPull, None).fine("signal", "u/io");
}

#[test]
fn what_a_sinking_output_stands() {
    let line = |volts, internal, stands| {
        let mut b = Bench::default();
        dc(&mut b, "psu", volts, 1.0, 2.0);
        for part in ["sensor", "board"] {
            load(&mut b, part, volts, 0.1, false);
            b.port(part, "io", "");
        }
        let red = awg(22, 200.0);
        wires(
            &mut b,
            red.clone(),
            &[
                ("s+", "psu/out/+", "sensor/in/+"),
                ("s-", "psu/out/-", "sensor/in/-"),
                ("b+", "psu/out/+", "board/in/+"),
                ("b-", "psu/out/-", "board/in/-"),
                ("io", "sensor/io", "board/io"),
            ],
        );
        let out = b.signal("sensor/io", Way::Out);
        (out.volts, out.drive, out.stands) = (Some(Volts::of(2.8)), Drive::Sinks, stands);
        let input = b.signal("board/io", Way::In);
        input.volts = Some(Volts::of(volts));
        if internal {
            input.pull = Some(Level::High);
        } else {
            b.port("r", "", "a b");
            b.join("r/a", "r/b", How::Ohms(4700.0), vec![]);
            wires(&mut b, red, &[("r1", "psu/out/+", "r/a"), ("r2", "r/b", "board/io")]);
        }
        b.check()
    };
    for internal in [false, true] {
        line(3.3, internal, Some(3.6)).fine("signal", "sensor/io");
        line(5.0, internal, Some(3.6)).no("signal", "sensor/io", "brings it 5 V, and it stands 3.6 V");
        line(5.0, internal, None).open("signal", "sensor/io", "nothing says that it stands more");
    }
}

/// 115 V 4 A or 230 V 2.2 A: one load, whichever it is fed.
#[test]
fn a_load_of_two_ratings() {
    let at = |volts: f64| {
        let mut b = mains(3.0);
        b.w.sources[0].volts = Some(Volts::of(volts));
        b.w.pins[2].unused = true;
        load(&mut b, "m", 115.0, 4.0, true);
        b.takes("m/in/+ -", Some(Volts::of(230.0)), Some(2.2)).ac = true;
        let m = b.pin("m/in/+");
        b.w.pins[m].limits = vec![
            Contact { duty: None, amps: Some(3.0.into()), volts: Some(250.0), ac: Some(true) },
            Contact { duty: None, amps: Some(1.0.into()), volts: Some(30.0), ac: Some(false) },
        ];
        wires(&mut b, mm2(1.5, 500.0), &[("l", "wall/plug/l", "m/in/+"), ("n", "wall/plug/n", "m/in/-")]);
        same_in_any_order(&b.w, &[]);
        b.check()
    };
    let said = at(230.0);
    said.clean();
    assert_eq!(said.fine("current", "l").value, Some(2.2));
    said.fine("current", "m/in/+");
    assert_eq!(said.0.iter().filter(|f| f.about.to_string() == "power on m/in/(+ -)").count(), 1);
    at(115.0).no("current", "wall/plug/(l n)", "it carries 4 A");
    at(48.0).no("power", "m/in/(+ -)", "it takes 115 V or 230 V");
}

/// A relay's contact is good for one thing at mains and another at dc.
#[test]
fn a_contact_of_two_ratings() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 48.0, 2.0, 2.0);
    load(&mut b, "m", 48.0, 1.0, false);
    let m = b.pin("m/in/+");
    b.w.pins[m].limits = vec![
        Contact { duty: None, amps: Some(3.0.into()), volts: Some(125.0), ac: Some(true) },
        Contact { duty: None, amps: Some(2.0.into()), volts: Some(30.0), ac: Some(false) },
    ];
    wires(&mut b, awg(22, 200.0), &[("+", "psu/out/+", "m/in/+"), ("-", "psu/out/-", "m/in/-")]);
    b.check().no("current", "m/in/+", "48 V dc on a contact good for 125 V ac, 30 V dc");
    b.w.sources[0].volts = Some(Volts(24.0, 32.0));
    let said = b.check();
    said.open("current", "m/in/+", "does not cover the whole range");
    said.no("insulated", "m/in/+", "32 V dc");
    b.w.sources[0].volts = None;
    b.w.sources[0].nominal = Some(Nominal { volts: 24.0, why: "Full voltage could be".into(), example: Some(32.0) });
    b.check().open("current", "m/in/+", "could be 32 V");
    b.w.sources[0].nominal = None;
    b.w.sources[0].volts = None;
    b.check().open("current", "m/in/+", "nobody says what volts");
    b.w.loads[0].amps = Some(3.0);
    b.check().no("current", "m/in/+", "good for 2 A");
    b.w.loads[0].amps = Some(1.0);
    b.w.sources[0].volts = Some(Volts::of(24.0));
    b.check().fine("current", "m/in/+");
}

/// A board's 5 V pins give, until something feeds them.
#[test]
fn one_or_the_other() {
    let mut b = Bench::default();
    b.port("board", "5v", "+ -");
    b.gives("board/5v/+ -", 5.0, 1.0);
    b.takes("board/5v/+ -", Some(Volts::of(5.0)), Some(0.5));
    load(&mut b, "led", 5.0, 0.1, false);
    wires(&mut b, awg(22, 200.0), &[("+", "board/5v/+", "led/in/+"), ("-", "board/5v/-", "led/in/-")]);
    let said = b.check();
    said.fine("power", "led/in/(+ -)");
    assert_eq!(said.fine("current", "+").value, Some(0.1));
    dc(&mut b, "usb", 5.0, 2.0, 3.0);
    wires(&mut b, awg(22, 200.0), &[("u+", "usb/out/+", "board/5v/+"), ("u-", "usb/out/-", "board/5v/-")]);
    let said = b.check();
    said.fine("power", "usb/out/(+ -)");
    said.fine("power", "board/5v/(+ -)");
    assert!((said.fine("current", "u+").value.unwrap() - 0.6).abs() < 1e-9);
    same_in_any_order(&b.w, &[]);

    // A board that makes 3.3 V of either of its two ways in, and may be given them there: fed by one, it draws nothing at what it gives.
    for way in ["a", "b"] {
        for swapped in [false, true] {
            let mut b = Bench::default();
            dc(&mut b, "psu", 5.0, 2.0, 3.0);
            for port in ["a", "b", "r"] {
                b.port("board", port, "+ -");
            }
            for port in if swapped { ["b", "a"] } else { ["a", "b"] } {
                b.takes(&format!("board/{port}/+ -"), Some(Volts::of(5.0)), Some(0.1));
                let on = b.pins(&format!("board/{port}/+ -"));
                b.gives("board/r/+ -", 3.3, 0.3).when = vec![powered(&on)];
            }
            b.takes("board/r/+ -", Some(Volts::of(3.3)), Some(0.1));
            load(&mut b, "eye", 3.3, 0.25, false);
            wires(&mut b, awg(24, 100.0), &[("5", "psu/out/+", &format!("board/{way}/+")), ("0", "psu/out/-", &format!("board/{way}/-"))]);
            wires(&mut b, awg(24, 100.0), &[("+", "board/r/+", "eye/in/+"), ("-", "board/r/-", "eye/in/-")]);
            let said = b.check();
            assert_eq!(said.fine("current", "board/r/(+ -)").value, Some(0.25), "by {way}, swapped {swapped}");
            same_in_any_order(&b.w, &[]);
        }
    }
}

/// What states no volts, on a battery or a drive and the two wires changed over: only what is said to go either way does.
#[test]
fn no_volts_and_the_wires_changed_over() {
    let pack = |names: [&str; 2], [to, back]: [&str; 2], more: &dyn Fn(&mut Bench)| {
        let mut b = Bench::default();
        dc(&mut b, "pack", 22.2, 60.0, 80.0);
        b.port("esc", "in", &names.join(" "));
        b.takes(&format!("esc/in/{}", names.join(" ")), None, Some(1.0));
        more(&mut b);
        wires(&mut b, awg(14, 200.0), &[("p", "pack/out/+", &format!("esc/in/{to}")), ("n", "pack/out/-", &format!("esc/in/{back}"))]);
        same_in_any_order(&b.w, &[]);
        // The circuit view says each pin beside what it is on, in whatever order its rating has them.
        let on = [(format!("esc/in/{to}"), "pack/out/+"), (format!("esc/in/{back}"), "pack/out/-")];
        for fed in circuit(&b.w).iter().filter(|f| f.load[0].starts_with("esc/in")) {
            for ((pin, from), way) in fed.load.iter().zip(&fed.source).zip(&fed.ways) {
                assert!(on.iter().any(|o| (&o.0, o.1) == (pin, from)), "{pin} is said to be on {from}");
                assert!(matches!(&way[0].what, What::Wire { wire, .. } if wire == if from.ends_with('+') { "p" } else { "n" }), "{pin} by {way:?}");
            }
        }
        b.check()
    };
    let one = |ends: [&str; 2], names: [&str; 2], more: &dyn Fn(&mut Bench)| pack(names, ends, more).of("power", &format!("esc/in/({})", names.join(" "))).clone();
    let turned = |names: [&str; 2], more: &dyn Fn(&mut Bench)| one([names[1], names[0]], names, more);
    let fed = |names: [&str; 2], more: &dyn Fn(&mut Bench)| {
        is(&one(names, names, more), NO_FAULT, "driven by");
        turned(names, more)
    };
    let as_is = |_: &mut Bench| ();
    for names in [["bat+", "bat-"], ["+", "-"], ["V+", "GND"], ["V+1", "GND-1"]] {
        is(&fed(names, &as_is), Verdict::No, "+ and - are swapped");
        is(&fed(names, &|b| b.w.loads[0].either_way = true), NO_FAULT, "it turns the other way");
        // A source that gives no volts, and a motor of two windings, may be made for it.
        is(&fed(names, &|b| b.w.sources[0].volts = None), HANGS, "unless it may be fed either way round");
        let two = |b: &mut Bench| {
            b.port("esc", "b", "+ -");
            b.takes("esc/b/+ -", None, Some(1.0));
        };
        is(&fed(names, &two), HANGS, "unless it may be fed either way round");
    }
    // Of two ratings on the same pins one may be turned, or stands the other way: which it runs at nothing says. The two lines changed over give
    // the same answer, word for word, whichever takes more.
    for volts in [None, Some(22.2)] {
        for (one, other) in [(1.0, 2.0), (2.0, 1.0), (1.0, 1.0)] {
            for backwards in [false, true] {
                let said = [false, true].map(|over| {
                    let both = |b: &mut Bench| {
                        let mut pins = b.pins("esc/in/+ -");
                        (b.w.loads[0].amps, b.w.loads[0].volts) = (Some(one), volts.map(Volts::of));
                        if backwards {
                            pins.reverse();
                        }
                        b.w.loads.push(Load { pins, volts: volts.map(Volts::of), amps: Some(other), either_way: !backwards, ..Load::default() });
                        if over {
                            b.w.loads.reverse();
                        }
                    };
                    let mut b = pack(["+", "-"], ["-", "+"], &both);
                    b.0.retain(|f| f.about.what == "power" && f.about.on.starts_with("esc/in"));
                    assert_eq!(b.0.len(), 1, "{:?}", b.0);
                    b.0.remove(0)
                });
                let words = |f: &ink_claims::Fact| [f.notes.concat().contains("nothing says which it runs at"), f.notes.concat().contains(&format!("{} A", one))];
                assert!(said.iter().all(|f| f.held == Some(HANGS) && words(f) == [true, true]), "{said:?}");
                assert_eq!(said[0].notes, said[1].notes);
            }
        }
    }
    // At volts that none of them takes, that is the fault, however it stands.
    for over in [false, true] {
        let of = |b: &mut Bench| {
            (b.w.loads[0].volts, b.w.loads[0].either_way) = (Some(Volts::of(4.0)), true);
            b.takes("esc/in/+ -", Some(Volts::of(8.0)), Some(2.0));
            if over {
                b.w.loads.reverse();
            }
        };
        for ends in [["+", "-"], ["-", "+"]] {
            is(&one(ends, ["+", "-"], &of), Verdict::No, "gives 22.2 V, and it takes");
        }
    }
    // Two ratings that name the pins in another order: the one that suits is judged by its own + and -, whichever is said first.
    for (ends, right) in [(["b", "a"], true), (["a", "b"], false)] {
        for over in [false, true] {
            let of = |b: &mut Bench| {
                let mut pins = b.pins("esc/in/a b");
                b.w.loads[0].volts = Some(Volts::of(48.0));
                pins.reverse();
                b.w.loads.push(Load { pins, volts: Some(Volts::of(22.2)), amps: Some(2.0), ..Load::default() });
                if over {
                    b.w.loads.reverse();
                }
            };
            let said = pack(["a", "b"], ends, &of);
            let f = said.0.iter().find(|f| f.about.what == "power" && f.about.on.starts_with("esc/in")).unwrap();
            is(f, if right { NO_FAULT } else { Verdict::No }, if right { "" } else { "+ and - are swapped: esc/in/b is on pack/out/-, esc/in/a is on pack/out/+" });
        }
    }
    // Nobody says which of 1 and 2 is +.
    is(&fed(["1", "2"], &as_is), HANGS, "unless it may be fed either way round");
}

#[test]
fn a_plus_and_a_minus_on_ac() {
    let mut b = Bench::default();
    b.port("wall", "out", "l n");
    b.gives("wall/out/l n", 230.0, 16.0).ac = true;
    b.port("esc", "in", "+ -");
    b.takes("esc/in/+ -", None, Some(1.0));
    wires(&mut b, awg(14, 200.0), &[("l", "wall/out/l", "esc/in/+"), ("n", "wall/out/n", "esc/in/-")]);
    b.check().no("power", "esc/in/(+ -)", "it has a + and a -");
    // Said to take ac, its names are but names, either way round.
    b.w.loads[0].ac = true;
    for ends in [["l", "n"], ["n", "l"]] {
        for (core, end) in ["l", "n"].iter().zip(ends) {
            let p = b.pin(&format!("wall/out/{end}"));
            b.core(core).ends[0] = Some(p);
        }
        is(b.check().of("power", "esc/in/(+ -)"), NO_FAULT, "driven by");
    }
}

#[test]
fn three_phases_moved_on_by_one() {
    let turned = |to: [&str; 3]| {
        let mut b = Bench::default();
        b.port("vfd", "out", "u v w");
        b.gives("vfd/out/u v w", 220.0, 7.0).ac = true;
        b.port("m", "in", "u v w");
        b.takes("m/in/u v w", Some(Volts::of(220.0)), Some(5.0)).ac = true;
        for (from, to) in ["u", "v", "w"].iter().zip(to) {
            b.wire(from, &format!("vfd/out/{from}"), &format!("m/in/{to}"), &awg(14, 200.0));
        }
        let f = b.check().fine("power", "m/in/(u v w)").clone();
        f.notes.iter().any(|n| n.contains("turns the other way"))
    };
    assert!(!turned(["u", "v", "w"]) && !turned(["v", "w", "u"]) && !turned(["w", "u", "v"]));
    assert!(turned(["v", "u", "w"]) && turned(["w", "v", "u"]));
}

/// Dead of the wrong volts is no proof that a stop works.
#[test]
fn a_stop_for_what_never_ran() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 5.0, 6.0);
    load(&mut b, "m", 230.0, 1.0, false);
    switch(&mut b, "s");
    wires(&mut b, awg(16, 200.0), &[("1", "psu/out/+", "s/1"), ("2", "s/2", "m/in/+"), ("3", "psu/out/-", "m/in/-")]);
    is(&unpowered(&b.w, "m", &state("s", "off")), NO_FAULT, "has not the power it runs by in any state tried");
    b.w.loads[0].volts = Some(Volts::of(24.0));
    is(&unpowered(&b.w, "m", &state("s", "off")), NO_FAULT, "no live side of a supply was found on it");
    // The return broken in place of the +.
    let (plus, minus) = (b.pin("m/in/+"), b.pin("m/in/-"));
    b.core("2").ends[1] = Some(minus);
    b.core("3").ends[1] = Some(plus);
    let (plus, minus) = (b.pin("psu/out/+"), b.pin("psu/out/-"));
    b.core("1").ends[0] = Some(minus);
    b.core("3").ends[0] = Some(plus);
    is(&unpowered(&b.w, "m", &state("s", "off")), Verdict::No, "interrupted, still live");
}

#[test]
fn ohms_without_a_size() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 5.0, 6.0);
    load(&mut b, "m", 24.0, 1.0, false);
    wires(&mut b, Core { size: None, ohm_per_m: Some(0.5), amps: Some((6.0, 30.0)), ..awg(22, 1000.0) }, &[("+", "psu/out/+", "m/in/+"), ("-", "psu/out/-", "m/in/-")]);
    let f = b.check().fine("power", "m/in/(+ -)").clone();
    assert!((f.value.unwrap() - 23.0).abs() < 0.3, "{}", show(&f));
}

/// Every machine that lacks one fact this one says, and which.
pub fn with_less(w: &Wiring) -> Vec<(String, Wiring)> {
    let mut all = vec![];
    let mut less = |what: String, take: &dyn Fn(&mut Wiring)| {
        let mut l = w.clone();
        take(&mut l);
        if l != *w {
            all.push((what, l));
        }
    };
    for i in 0..w.pins.len() {
        less(format!("limits of {}", w.pins[i].name), &|w| w.pins[i].limits.clear());
    }
    for i in 0..w.parts.len() {
        less(format!("states of {}", w.parts[i].path), &|w| w.parts[i].states.clear());
    }
    for i in 0..w.cores.len() {
        let name = format!("{}:{}", w.cores[i].wire, w.cores[i].core);
        less(format!("size of {name}"), &|w| w.cores[i].size = None);
        less(format!("insulation of {name}"), &|w| w.cores[i].insulation_c = None);
        less(format!("length of {name}"), &|w| w.cores[i].length_mm = None);
    }
    for i in 0..w.joins.len() {
        if let How::Opens { hold, trip, volts } = w.joins[i].how.clone() {
            let name = &w.pins[w.joins[i].a].name;
            less(format!("hold of {name}"), &|w| w.joins[i].how = How::Opens { hold: None, trip: trip.clone(), volts });
            less(format!("trip of {name}"), &|w| w.joins[i].how = How::Opens { hold: hold.clone(), trip: None, volts });
            less(format!("volts of {name}"), &|w| w.joins[i].how = How::Opens { hold: hold.clone(), trip: trip.clone(), volts: Figure::default() });
        }
    }
    for i in 0..w.sources.len() {
        let name = &w.pins[w.sources[i].pins[0]].name;
        less(format!("volts of {name}"), &|w| w.sources[i].volts = None);
        less(format!("amps of {name}"), &|w| w.sources[i].amps = None);
        less(format!("trip of {name}"), &|w| w.sources[i].trip = None);
        less(format!("when of {name}"), &|w| w.sources[i].when.clear());
    }
    for i in 0..w.loads.len() {
        let name = &w.pins[w.loads[i].pins[0]].name;
        // (Without its volts it would be a load of another kind, driven by current.)
        less(format!("amps of {name}"), &|w| w.loads[i].amps = None);
        less(format!("peak of {name}"), &|w| w.loads[i].peak = None);
        less(format!("pinout of {name}"), &|w| w.loads[i].known = false);
    }
    for i in 0..w.signals.len() {
        let name = &w.pins[w.signals[i].pin].name;
        less(format!("volts of {name}"), &|w| w.signals[i].volts = None);
        less(format!("pull of {name}"), &|w| w.signals[i].pull = None);
        less(format!("undriven of {name}"), &|w| w.signals[i].undriven = None);
        less(format!("stands of {name}"), &|w| w.signals[i].stands = None);
    }
    for i in 0..w.cores.len() {
        let name = format!("{}:{}", w.cores[i].wire, w.cores[i].core);
        less(format!("volts of {name}"), &|w| w.cores[i].volts = None);
        less(format!("volts between {name}"), &|w| w.cores[i].between_volts = None);
    }
    for i in 0..w.sources.len() {
        less(format!("most of {}", w.pins[w.sources[i].pins[0]].name), &|w| w.sources[i].most = None);
    }
    all
}

/// A fact left out may leave a claim open. It is never read as a fault.
#[test]
fn less_said_is_no_fault() {
    let asked = |w: &Wiring| -> std::collections::BTreeMap<String, Option<Verdict>> {
        let mut facts = check(w);
        if w.parts.iter().any(|p| p.path == "estop") {
            facts.extend(["x-motor", "spindle", "vfd"].map(|p| unpowered(w, p, &state("estop", "pressed"))));
        }
        facts.iter().map(|f| (f.about.to_string(), f.held)).collect()
    };
    let mut wrong = vec![];
    for w in [crate::arm::arm().w, crate::cnc::cnc().w] {
        let said = asked(&w);
        let new = |(what, less): &(String, Wiring)| -> Vec<String> {
            let faults = asked(less).into_iter().filter(|(on, held)| *held == Some(Verdict::No) && said.get(on).is_some_and(|had| *had != Some(Verdict::No)));
            faults.map(|(on, _)| format!("without the {what}: {on}")).collect()
        };
        let all = with_less(&w);
        std::thread::scope(|s| {
            let parts: Vec<_> = all.chunks(all.len().div_ceil(16)).map(|part| s.spawn(|| part.iter().flat_map(new).collect::<Vec<_>>())).collect();
            parts.into_iter().for_each(|p| wrong.extend(p.join().unwrap()));
        });
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn nothing_at_all() {
    assert!(check(&Wiring::default()).is_empty());
}

/// A controller board that takes its power by a pin or by its socket, and gives 3.3 V with either: the one that is bare is no fault. With both
/// bare it is, and so is a sensor on its 3.3 V.
#[test]
fn a_board_fed_by_a_pin_or_by_its_socket() {
    let said = |feeds: &[&str]| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 5.0, 3.0);
        b.port("mcu", "pins", "vsys gnd 3v3");
        b.port("mcu", "usb", "vbus gnd");
        b.join("mcu/pins/gnd", "mcu/usb/gnd", How::Copper, vec![]);
        for feed in ["mcu/pins/vsys gnd", "mcu/usb/vbus gnd"] {
            b.takes(feed, Some(Volts::of(5.0)), Some(0.2));
            let by = b.pins(feed);
            let out = b.gives("mcu/pins/3v3 gnd", 3.3, 0.3);
            (out.when, out.trip) = (vec![powered(&by)], Some(0.5));
        }
        b.port("sensor", "in", "+ -");
        b.takes("sensor/in/+ -", Some(Volts::of(3.3)), Some(0.01));
        let core = awg(24, 100.0);
        b.wire("s+", "mcu/pins/3v3", "sensor/in/+", &core);
        b.wire("s-", "mcu/pins/gnd", "sensor/in/-", &core);
        for port in feeds {
            let hot = if *port == "usb" { "vbus" } else { "vsys" };
            b.wire(&format!("{port}+"), "psu/out/+", &format!("mcu/{port}/{hot}"), &core);
            b.wire(&format!("{port}-"), "psu/out/-", &format!("mcu/{port}/gnd"), &core);
        }
        b.check()
    };
    for feeds in [&["pins"][..], &["usb"], &["pins", "usb"]] {
        let said = said(feeds);
        assert!(said.nos().is_empty(), "{feeds:?} {:?}", said.nos());
        said.fine("power", "sensor/in/(+ -)");
    }
    let none = said(&[]);
    none.no("power", "mcu/usb/(vbus gnd)", "nothing is on mcu/usb/vbus");
    none.no("power", "mcu/pins/(vsys gnd)", "nothing is on mcu/pins/vsys");
}

/// The same board, that also takes 3.3 V at the pins it gives it at: one way in of the three does, whichever it is, and none does not.
#[test]
fn a_board_fed_by_what_it_would_make() {
    let said = |feed: Option<(&str, f64)>, turned: bool| {
        let mut b = Bench::default();
        b.port("mcu", "pins", "5v gnd 3v3");
        b.port("mcu", "usb", "vbus gnd");
        b.join("mcu/pins/gnd", "mcu/usb/gnd", How::Copper, vec![]);
        for way in ["mcu/pins/5v gnd", "mcu/usb/vbus gnd"] {
            b.takes(way, Some(Volts::of(5.0)), Some(0.2));
            let by = b.pins(way);
            b.gives("mcu/pins/3v3 gnd", 3.3, 0.3).when = vec![powered(&by)];
        }
        b.takes("mcu/pins/3v3 gnd", Some(Volts::of(3.3)), Some(0.2));
        if let Some((at, volts)) = feed {
            b.port("psu", "out", "+ -");
            b.gives("psu/out/+ -", volts, 3.0);
            let [hot, back] = if turned { ["-", "+"] } else { ["+", "-"] };
            b.wire("hot", &format!("psu/out/{hot}"), &format!("mcu/{at}"), &awg(24, 100.0));
            b.wire("back", &format!("psu/out/{back}"), "mcu/pins/gnd", &awg(24, 100.0));
            same_in_any_order(&b.w, &[]);
        }
        b.check()
    };
    for way in [("pins/5v", 5.0), ("usb/vbus", 5.0), ("pins/3v3", 3.3)] {
        assert!(said(Some(way), false).nos().is_empty(), "{way:?} {:?}", said(Some(way), false).nos());
        assert!(!said(Some(way), true).nos().is_empty(), "{way:?} the wrong way round");
        assert!(!said(Some((way.0, 12.0)), false).nos().is_empty(), "{way:?} at 12 V");
    }
    said(None, false).no("unwired", "mcu/pins", "nothing is on mcu/pins/3v3, mcu/pins/5v");
    said(Some(("pins/3v3", 5.0)), false).no("power", "mcu/pins/(3v3 gnd)", "gives 5 V, and it takes 3.3 V");
    // A sensor on an isolated output supplies nothing. Both pins of the input are still bare.
    let mut b = Bench::default();
    b.port("board", "in", "+ -");
    b.port("board", "out", "+ -");
    b.takes("board/in/+ -", Some(Volts::of(5.0)), Some(0.1));
    b.takes("board/out/+ -", Some(Volts::of(3.3)), Some(0.1));
    let input = b.pins("board/in/+ -");
    b.gives("board/out/+ -", 3.3, 0.3).when = vec![powered(&input)];
    load(&mut b, "sensor", 3.3, 0.1, false);
    wires(&mut b, awg(24, 100.0), &[("+", "board/out/+", "sensor/in/+"), ("-", "board/out/-", "sensor/in/-")]);
    b.check().no("unwired", "board/in", "nothing is on board/in/+, board/in/-");
    // Made of both its inputs and not of either, it stands for none of them.
    let mut b = Bench::default();
    b.port("drive", "in", "24v 5v gnd 3v3");
    for (way, volts) in [("drive/in/24v gnd", 24.0), ("drive/in/5v gnd", 5.0), ("drive/in/3v3 gnd", 3.3)] {
        b.takes(way, Some(Volts::of(volts)), Some(0.1));
    }
    let (motor, logic) = (b.pins("drive/in/24v gnd"), b.pins("drive/in/5v gnd"));
    b.gives("drive/in/3v3 gnd", 3.3, 0.3).when = vec![powered(&motor), powered(&logic)];
    dc(&mut b, "psu", 3.3, 1.0, 2.0);
    wires(&mut b, awg(24, 100.0), &[("+", "psu/out/+", "drive/in/3v3"), ("-", "psu/out/-", "drive/in/gnd")]);
    b.check().no("unwired", "drive/in", "nothing is on drive/in/24v, drive/in/5v");
}

/// Ways in of which one may be fed at a time, whatever the part makes of them: each supply by its volts and the way it is on.
#[test]
fn one_way_in_at_a_time() {
    const AT_ONCE: &str = "one of them at a time";
    let ways = [("mcu/pins/5v gnd", 5.0), ("mcu/usb/vbus gnd", 5.0), ("mcu/pins/3v3 gnd", 3.3)];
    let board = |alone: bool, makes: bool, more: &dyn Fn(&mut Bench), fed: &[(f64, &[&str])]| {
        let mut b = Bench::default();
        b.port("mcu", "pins", "5v gnd 3v3");
        b.port("mcu", "usb", "vbus gnd");
        b.join("mcu/pins/gnd", "mcu/usb/gnd", How::Copper, vec![]);
        for (way, volts) in ways {
            b.takes(way, Some(Volts::of(volts)), Some(0.2)).alone = alone;
            if makes && volts == 5.0 {
                let by = b.pins(way);
                b.gives("mcu/pins/3v3 gnd", 3.3, 0.3).when = vec![powered(&by)];
            }
        }
        more(&mut b);
        for (k, (volts, to)) in fed.iter().enumerate() {
            let psu = format!("psu{k}");
            dc(&mut b, &psu, *volts, 3.0, 4.0);
            b.wire(&format!("{psu}-"), &format!("{psu}/out/-"), "mcu/pins/gnd", &awg(20, 100.0));
            to.iter().for_each(|to| b.wire(&format!("{psu} {to}"), &format!("{psu}/out/+"), &format!("mcu/{to}"), &awg(20, 100.0)));
        }
        same_in_any_order(&b.w, &[]);
        b.check()
    };
    let as_is = |_: &mut Bench| ();
    let name = |way: usize| format!("mcu/{}", ["pins/(5v gnd)", "usb/(vbus gnd)", "pins/(3v3 gnd)"][way]);
    let pin = ["pins/5v", "usb/vbus", "pins/3v3"];
    for makes in [false, true] {
        assert!(!board(true, makes, &as_is, &[]).nos().is_empty(), "none is fed");
        for way in 0..3 {
            let said = board(true, makes, &as_is, &[(ways[way].1, &[pin[way]])]);
            assert!(said.nos().is_empty(), "{} {:?}", pin[way], said.nos());
        }
        for [a, b] in [[0, 1], [1, 2], [0, 2]] {
            let fed: [(f64, &[&str]); 2] = [(ways[a].1, &[pin[a]]), (ways[b].1, &[pin[b]])];
            let said = board(true, makes, &as_is, &fed);
            for way in [a, b] {
                assert!(said.no("power", &name(way), AT_ONCE).notes.iter().any(|n| n == "change: take one of the two off"));
            }
        }
    }
    let both: [(f64, &[&str]); 2] = [(5.0, &["pins/5v"]), (5.0, &["usb/vbus"])];
    assert!(board(false, true, &as_is, &both).nos().is_empty());
    // Of one supply they are two ways all the same, and three are three.
    board(true, false, &as_is, &[(5.0, &["pins/5v", "usb/vbus"])]).no("power", &name(0), "psu0/out/(+ -) feeds it while psu0/out/(+ -) feeds mcu/usb/(vbus gnd), and it takes one");
    let said = board(true, false, &as_is, &[(5.0, &["pins/5v", "usb/vbus"]), (3.3, &["pins/3v3"])]);
    said.no("power", &name(0), "feeds it while psu1/out/(+ -) feeds mcu/pins/(3v3 gnd) and psu0/out/(+ -) feeds mcu/usb/(vbus gnd)");
    // Two sockets on one copper are one way.
    let one = |b: &mut Bench| b.join("mcu/pins/5v", "mcu/usb/vbus", How::Copper, vec![]);
    assert!(board(true, false, &one, &[(5.0, &["pins/5v"])]).nos().is_empty());

    // What is wrong with one by itself is told first, with its own change, and it is the one to go: 5 V on the 3.3 V pin beside 5 V where they belong.
    for makes in [false, true] {
        let said = board(true, makes, &as_is, &[(5.0, &["pins/5v"]), (5.0, &["pins/3v3"])]);
        let bad = said.no("power", &name(2), "psu1/out/(+ -) gives 5 V, and it takes 3.3 V");
        assert!(bad.notes[1].starts_with("change: a source of at most 3.6"), "{}", show(bad));
        assert!(bad.notes.iter().any(|n| n.contains(AT_ONCE) && n.ends_with("this is the one to take off")), "{}", show(bad));
        let good = said.no("power", &name(0), AT_ONCE);
        assert!(good.notes.iter().any(|n| n == "change: take psu1/out/(+ -) off mcu/pins/(3v3 gnd): that is wrong there by itself"), "{}", show(good));
        // Both wrong: neither may stay.
        let said = board(true, makes, &as_is, &[(12.0, &["pins/5v"]), (5.0, &["pins/3v3"])]);
        for (way, own) in [(0, "gives 12 V, and it takes 5 V"), (2, "gives 5 V, and it takes 3.3 V")] {
            let f = said.no("power", &name(way), own);
            assert!(f.notes.iter().any(|n| n.ends_with(AT_ONCE)) && !show(f).contains("the one to take off"), "{}", show(f));
        }
    }
    // Two are too many whichever of their pins is which, and that nobody says that is not lost.
    let unknown = |b: &mut Bench| b.w.loads.iter_mut().filter(|l| l.volts == Some(Volts::of(5.0))).for_each(|l| l.known = false);
    let said = board(true, true, &unknown, &both);
    for way in [0, 1] {
        let f = said.no("power", &name(way), AT_ONCE);
        assert!(f.notes.iter().any(|n| n.contains("nobody says which of its pins is which")), "{}", show(f));
    }
}

/// A shared rail is a way in only if something can supply it.
#[test]
fn boards_on_one_rail_need_power() {
    for boards in [&["a", "b"][..], &["a", "b", "c"]] {
        let mut b = Bench::default();
        for name in boards {
            b.port(name, "in", "+ -");
            b.port(name, "rail", "+ -");
            let input = format!("{name}/in/+ -");
            let rail = format!("{name}/rail/+ -");
            b.takes(&input, Some(Volts::of(5.0)), Some(0.1));
            b.takes(&rail, Some(Volts::of(3.3)), Some(0.1));
            let pins = b.pins(&input);
            b.gives(&rail, 3.3, 0.3).when = vec![powered(&pins)];
        }
        let links = [("a", "b"), ("b", "c"), ("c", "a")];
        for &(a, c) in &links[..if boards.len() == 2 { 1 } else { 3 }] {
            for pin in ["+", "-"] {
                b.wire(&format!("{a}{c}{pin}"), &format!("{a}/rail/{pin}"), &format!("{c}/rail/{pin}"), &awg(24, 100.0));
            }
        }
        let bare = b.check();
        for name in boards {
            bare.no("unwired", &format!("{name}/in"), "nothing is on");
        }
        dc(&mut b, "psu", 5.0, 1.0, 2.0);
        wires(&mut b, awg(24, 100.0), &[("5", "psu/out/+", "a/in/+"), ("0", "psu/out/-", "a/in/-")]);
        let fed = b.check();
        assert!(fed.nos().is_empty(), "{:?}", fed.nos());
    }
}

/// A contactor whose holding contact goes to 0 V in place of its coil: with start pressed it comes in, shorts the 24 V, loses them and falls
/// out, without end. The rest before that is one, and says nothing of it: the short is a fault, though it lasts for half of each round.
#[test]
fn a_short_that_comes_and_goes() {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
    b.states("start", &["released", "pressed"]);
    b.port("start", "c", "3 4");
    b.join("start/c/3", "start/c/4", How::Copper, vec![Condition::State { part: "start".into(), state: "pressed".into() }]);
    b.port("k", "coil", "a1 a2");
    b.takes("k/coil/a1 a2", Some(Volts::of(24.0)), Some(0.3)).either_way = true;
    b.port("k", "aux", "13 14");
    let coil = b.pins("k/coil/a1 a2");
    b.join("k/aux/13", "k/aux/14", How::Copper, vec![powered(&coil)]);
    let core = awg(16, 200.0);
    for (name, from, to) in [
        ("feed", "psu/out/+", "start/c/3"),
        ("on", "start/c/4", "k/coil/a1"),
        ("back", "k/coil/a2", "psu/out/-"),
        ("hold", "psu/out/+", "k/aux/13"),
        ("wrong", "k/aux/14", "psu/out/-"),
    ] {
        b.wire(name, from, to, &core);
    }
    let said = b.check();
    let f = said.of("rest", "k/coil/(a1 a2)");
    assert!(f.held == Some(HANGS) && f.notes[0].contains("with start pressed the machine never comes to rest: k/coil/(a1 a2) comes in, k/coil/(a1 a2) falls out"), "{}", show(f));
    said.no("power", "psu/out/(+ -)", "+ and psu/out/- of one source are joined: a short");
    // Where it belongs there is a rest with start pressed, and one after.
    let coil = b.pin("k/coil/a1");
    b.core("wrong").ends[1] = Some(coil);
    b.check().clean();
}

/// Start fed past the stop, by a contact that opens once the contactor is in: with stop alone pressed it is off, and with both it comes in and
/// falls out, and what it feeds has power half of the time.
#[test]
fn a_stop_that_start_goes_past() {
    let stops = |past: bool| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
        for (name, states, closed) in [("stop", ["released", "pressed"], "released"), ("start", ["released", "pressed"], "pressed")] {
            b.states(name, &states);
            b.port(name, "c", "1 2");
            b.join(&format!("{name}/c/1"), &format!("{name}/c/2"), How::Copper, vec![Condition::State { part: name.into(), state: closed.into() }]);
        }
        b.port("k", "coil", "a1 a2");
        b.takes("k/coil/a1 a2", Some(Volts::of(24.0)), Some(0.3)).either_way = true;
        b.port("k", "c", "1 2 13 14 21 22");
        let coil = b.pins("k/coil/a1 a2");
        b.join("k/c/21", "k/c/22", How::Copper, vec![Condition::Unpowered(coil.clone())]);
        b.join("k/c/1", "k/c/2", How::Copper, vec![powered(&coil)]);
        b.join("k/c/13", "k/c/14", How::Copper, vec![powered(&coil)]);
        b.port("saw", "in", "+ -");
        b.takes("saw/in/+ -", Some(Volts::of(24.0)), Some(1.0));
        let core = awg(16, 200.0);
        for (name, from, to) in [
            ("a", "psu/out/+", "stop/c/1"),
            ("b", if past { "k/c/22" } else { "stop/c/2" }, "start/c/1"),
            ("lamp", "psu/out/+", "k/c/21"),
            ("c", "start/c/2", "k/coil/a1"),
            ("d", "stop/c/2", "k/c/13"),
            ("e", "k/c/14", "k/coil/a1"),
            ("f", "k/coil/a2", "psu/out/-"),
            ("g", "psu/out/+", "k/c/1"),
            ("h", "k/c/2", "saw/in/+"),
            ("i", "saw/in/-", "psu/out/-"),
        ] {
            b.wire(name, from, to, &core);
        }
        unpowered(&b.w, "saw", &state("stop", "pressed"))
    };
    is(&stops(false), NO_FAULT, "no live side of a supply was found on it");
    let past = stops(true);
    is(&past, Verdict::No, "with stop pressed, saw/in/(+ -) still has power, 24 V");
    assert!(past.notes.iter().any(|n| n.contains("start pressed") && n.contains("stop pressed")), "{}", show(&past));
}

/// A sensor whose connector has nothing on it, and a machine whose start button is on 0 V: neither is under "no fault found".
#[test]
fn what_has_no_wire_and_what_never_runs() {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
    b.port("board", "power", "+ -");
    b.takes("board/power/+ -", Some(Volts::of(24.0)), Some(0.1));
    for k in 0..2 {
        b.port("board", &format!("in{k}"), "s g");
        b.signal(&format!("board/in{k}/s"), Way::In);
        b.join(&format!("board/in{k}/g"), "board/power/-", How::Copper, vec![]);
    }
    b.states("start", &["released", "pressed"]);
    b.port("start", "c", "1 2");
    b.join("start/c/1", "start/c/2", How::Copper, vec![Condition::State { part: "start".into(), state: "pressed".into() }]);
    b.port("k", "coil", "a1 a2");
    b.takes("k/coil/a1 a2", Some(Volts::of(24.0)), Some(0.3)).either_way = true;
    b.port("k", "c", "13 14");
    let coil = b.pins("k/coil/a1 a2");
    b.join("k/c/13", "k/c/14", How::Copper, vec![powered(&coil)]);
    let core = awg(16, 200.0);
    for (name, from, to) in [
        ("+", "psu/out/+", "board/power/+"),
        ("-", "psu/out/-", "board/power/-"),
        ("a", "psu/out/-", "start/c/1"),
        ("b", "start/c/2", "k/coil/a1"),
        ("c", "k/coil/a2", "psu/out/-"),
        ("d", "psu/out/+", "k/c/13"),
        ("e", "k/c/14", "k/coil/a1"),
    ] {
        b.wire(name, from, to, &core);
    }
    let said = b.check();
    let f = said.of("power", "k/coil/(a1 a2)");
    assert!(f.held == Some(HANGS) && f.notes[0].contains("it is wired to a source, and has no power in any state tried"), "{}", show(f));
    said.open("unwired", "board", "not one wire is on board/in0, board/in1, and nothing says whether that is meant");
    // One with a wire on it is told by its pins, and one that may stay bare not at all.
    b.port("probe", "", "x");
    b.wire("s", "board/in0/s", "probe/x", &core);
    let at = b.pin("board/in1/s");
    b.w.pins[at].unused = true;
    assert!(b.check().0.iter().all(|f| f.about.on != "board"));
    // A spare pin that may stay bare says nothing of the input beside it.
    b.port("board", "in2", "s spare");
    b.signal("board/in2/s", Way::In);
    let at = b.pin("board/in2/spare");
    b.w.pins[at].unused = true;
    b.check().open("unwired", "board", "not one wire is on board/in2, and nothing says whether that is meant");
}

/// A stop that is wired right, and whose other contact sets many lamps' relays going at once: more orders than are looked through. A search
/// that was cut off proves nothing by where it stopped, and says that it was, whatever the first relay is called.
#[test]
fn a_search_that_is_cut_off_proves_nothing() {
    for master in ["aa", "zz"] {
        for relays in [2, 12] {
            let mut b = Bench::default();
            b.port("psu", "out", "+ -");
            b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
            b.states("stop", &["released", "pressed"]);
            b.port("stop", "c", "in run lamps");
            for (to, when) in [("run", "released"), ("lamps", "pressed")] {
                b.join("stop/c/in", &format!("stop/c/{to}"), How::Copper, vec![Condition::State { part: "stop".into(), state: when.into() }]);
            }
            b.port("saw", "in", "+ -");
            b.takes("saw/in/+ -", Some(Volts::of(24.0)), Some(0.5));
            let core = awg(16, 200.0);
            b.wire("feed", "psu/out/+", "stop/c/in", &core);
            b.wire("zero", "saw/in/-", "psu/out/-", &core);
            for i in 0..=relays {
                let k = if i == 0 { master.to_string() } else { format!("m{i:02}") };
                b.port(&k, "coil", "a1 a2");
                b.takes(&format!("{k}/coil/a1 a2"), Some(Volts::of(24.0)), Some(0.05)).either_way = true;
                b.port(&k, "aux", "1 2");
                let coil = b.pins(&format!("{k}/coil/a1 a2"));
                b.join(&format!("{k}/aux/1"), &format!("{k}/aux/2"), How::Copper, vec![powered(&coil)]);
                b.wire(&format!("on{i}"), if i == 0 { "stop/c/run" } else { "stop/c/lamps" }, &format!("{k}/coil/a1"), &core);
                b.wire(&format!("back{i}"), &format!("{k}/coil/a2"), "psu/out/-", &core);
            }
            b.wire("hot", "psu/out/+", &format!("{master}/aux/1"), &core);
            b.wire("saw", &format!("{master}/aux/2"), "saw/in/+", &core);
            let said = unpowered(&b.w, "saw", &state("stop", "pressed"));
            let (held, says) = if relays > 9 { (SO_FAR, "too many things move at once") } else { (NO_FAULT, "no live side of a supply was found on it") };
            is(&said, held, says);
        }
    }
}

/// Started and stopped by hand, and moved by another button past the stop. With one down at a time the stop does; with the stop held and the
/// other pressed the saw runs, and to come there no three are down at once.
#[test]
fn a_button_past_the_stop() {
    let of = |past: bool| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
        for (name, closed) in [("stop", "released"), ("start", "pressed"), ("jog", "pressed")] {
            b.states(name, &["released", "pressed"]);
            b.port(name, "c", "1 2");
            b.join(&format!("{name}/c/1"), &format!("{name}/c/2"), How::Copper, vec![Condition::State { part: name.into(), state: closed.into() }]);
        }
        b.port("saw", "in", "+ -");
        b.takes("saw/in/+ -", Some(Volts::of(24.0)), Some(0.5));
        // A bell that never rests, on the same supply: whoever is at the buttons does not wait for it.
        b.port("bell", "coil", "+ -");
        b.takes("bell/coil/+ -", Some(Volts::of(24.0)), Some(0.1));
        b.port("bell", "c", "1 2");
        let coil = b.pins("bell/coil/+ -");
        b.join("bell/c/1", "bell/c/2", How::Copper, vec![Condition::Unpowered(coil)]);
        for (k, (from, to)) in [
            ("psu/out/+", "stop/c/1"),
            ("stop/c/2", "start/c/1"),
            ("start/c/2", "saw/in/+"),
            (if past { "psu/out/+" } else { "stop/c/2" }, "jog/c/1"),
            ("jog/c/2", "saw/in/+"),
            ("saw/in/-", "psu/out/-"),
            ("psu/out/+", "bell/c/1"),
            ("bell/c/2", "bell/coil/+"),
            ("bell/coil/-", "psu/out/-"),
        ]
        .into_iter()
        .enumerate()
        {
            b.wire(&format!("w{k}"), from, to, &awg(16, 200.0));
        }
        unpowered(&b.w, "saw", &state("stop", "pressed"))
    };
    is(&of(false), NO_FAULT, "no live side of a supply was found on it");
    is(&of(true), Verdict::No, "still has power, 24 V");
}

/// A saw that runs with both hands on it: no state tried has them both down, and that is said. What to look at is on its way, not the
/// first contacts of the machine.
#[test]
fn two_hands_on_it() {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
    for name in ["a-spare", "left", "right"] {
        b.states(name, &["released", "pressed"]);
        b.port(name, "c", "1 2");
        b.join(&format!("{name}/c/1"), &format!("{name}/c/2"), How::Copper, vec![Condition::State { part: name.into(), state: "pressed".into() }]);
    }
    b.port("saw", "in", "+ -");
    b.takes("saw/in/+ -", Some(Volts::of(24.0)), Some(0.5));
    for (k, (from, to)) in [("psu/out/+", "left/c/1"), ("left/c/2", "right/c/1"), ("right/c/2", "saw/in/+"), ("saw/in/-", "psu/out/-")].into_iter().enumerate() {
        b.wire(&format!("w{k}"), from, to, &awg(16, 200.0));
    }
    let said = b.check();
    let f = said.of("power", "saw/in/(+ -)");
    is(f, HANGS, "a fault, unless it is fed in a state not tried, as with two switches out of the state they run in at once");
    let notes = f.notes.join("\n");
    assert!(notes.contains("left pressed") && notes.contains("right pressed") && !notes.contains("a-spare"), "{notes}");
}

/// A relay that buzzes while an input is high, which nobody says: the answer says that it is while that is.
#[test]
fn a_round_that_hangs_on_what_nobody_said() {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
    b.port("k", "coil", "+ -");
    b.takes("k/coil/+ -", Some(Volts::of(24.0)), Some(0.1));
    b.port("k", "c", "1 2 3");
    b.port("k", "en", "");
    b.signal("k/en", Way::In);
    let (coil, en) = (b.pins("k/coil/+ -"), b.pin("k/en"));
    b.join("k/c/1", "k/c/2", How::Copper, vec![Condition::Unpowered(coil)]);
    b.join("k/c/2", "k/c/3", How::Copper, vec![Condition::High(en)]);
    for (k, (from, to)) in [("psu/out/+", "k/c/1"), ("k/c/3", "k/coil/+"), ("k/coil/-", "psu/out/-")].into_iter().enumerate() {
        b.wire(&format!("w{k}"), from, to, &awg(16, 200.0));
    }
    let said = b.check();
    let f = said.of("rest", "k/coil/(+ -)");
    assert!(f.held == Some(HANGS) && f.notes.iter().any(|n| n.contains("so it is where k/en goes high, which nobody said")), "{}", show(f));
}

/// A load at the end of a long thin wire, with a short way beside it by one throw or the other of a relay: in every state it has all its volts.
/// With many relays that move at once nobody looks at a state, and with both throws open, which is none, it would have too few.
#[test]
fn too_few_volts_where_the_search_was_cut_off() {
    for relays in [1, 12] {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 10.0).trip = Some(12.0);
        b.port("m", "in", "+ -");
        b.takes("m/in/+ -", Some(Volts::of(24.0)), Some(3.0));
        b.wire("long", "psu/out/+", "m/in/+", &awg(16, 68000.0));
        b.wire("back", "m/in/-", "psu/out/-", &awg(16, 200.0));
        for i in 0..relays {
            let k = format!("k{i:02}");
            b.port(&k, "coil", "a1 a2");
            b.takes(&format!("{k}/coil/a1 a2"), Some(Volts::of(24.0)), Some(0.05)).either_way = true;
            b.wire(&format!("on{i}"), "psu/out/+", &format!("{k}/coil/a1"), &awg(16, 200.0));
            b.wire(&format!("off{i}"), &format!("{k}/coil/a2"), "psu/out/-", &awg(16, 200.0));
            b.port(&k, "c", "in no nc");
            let coil = b.pins(&format!("{k}/coil/a1 a2"));
            b.join(&format!("{k}/c/in"), &format!("{k}/c/no"), How::Copper, vec![powered(&coil)]);
            b.join(&format!("{k}/c/in"), &format!("{k}/c/nc"), How::Copper, vec![Condition::Unpowered(coil)]);
        }
        for (name, from, to) in [("in", "psu/out/+", "k00/c/in"), ("no", "k00/c/no", "m/in/+"), ("nc", "k00/c/nc", "m/in/+")] {
            b.wire(name, from, to, &awg(16, 200.0));
        }
        let said = b.check();
        is(said.of("power", "m/in/(+ -)"), if relays > 9 { SO_FAR } else { NO_FAULT }, "");
        assert!(said.0.iter().any(|f| f.about.on == "states" && f.notes[0].contains("not every state was looked at")) == (relays > 9));
    }
}

/// A selector that joins two inputs, one of them high, and a way across a supply that wants one high and the other low: once they are joined
/// they are one line, and it is never both. By themselves they may be.
#[test]
fn a_contact_that_joins_two_inputs() {
    for joins in [true, false] {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
        b.port("ctl", "out", "+ -");
        b.gives("ctl/out/+ -", 24.0, 5.0).trip = Some(6.5);
        b.states("s", &["apart", "bridge"]);
        b.port("k", "", "a b x y");
        for part in ["plc", "k"] {
            b.port(part, "in", "+ -");
            b.takes(&format!("{part}/in/+ -"), Some(Volts::of(24.0)), Some(0.1));
            b.wire(&format!("{part}+"), "ctl/out/+", &format!("{part}/in/+"), &awg(18, 100.0));
            b.wire(&format!("{part}-"), &format!("{part}/in/-"), "ctl/out/-", &awg(18, 100.0));
        }
        for p in ["k/a", "k/b"] {
            let s = b.signal(p, Way::In);
            (s.volts, s.undriven) = (Some(Volts::of(5.0)), Some(Level::Low));
        }
        b.port("plc", "q", "");
        b.signal("plc/q", Way::Out).volts = Some(Volts::of(5.0));
        b.wire("q", "plc/q", "k/a", &awg(20, 200.0));
        let bridge = Condition::State { part: "s".into(), state: "bridge".into() };
        let (one, other) = (b.pin("k/a"), b.pin("k/b"));
        if joins {
            b.join("k/a", "k/b", How::Copper, vec![bridge.clone()]);
        }
        b.join("k/x", "k/y", How::Copper, vec![bridge, Condition::High(one), Condition::Low(other)]);
        b.wire("p", "psu/out/+", "k/x", &awg(16, 200.0));
        b.wire("n", "k/y", "psu/out/-", &awg(16, 200.0));
        let said = b.check();
        is(said.of("power", "psu/out/(+ -)"), if joins { NO_FAULT } else { Verdict::No }, if joins { "" } else { "a short" });
    }
}

/// A short that one of very many switches makes is found, whatever the switch is called.
#[test]
fn one_switch_of_many() {
    for name in ["aa", "zz"] {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
        for i in 0..300 {
            let s = if i == 0 { name.to_string() } else { format!("s{i:03}") };
            b.states(&s, &["open", "closed"]);
            b.port(&s, "c", "1 2");
            b.join(&format!("{s}/c/1"), &format!("{s}/c/2"), How::Copper, vec![Condition::State { part: s.clone(), state: "closed".into() }]);
            b.wire(&format!("a{i}"), "psu/out/+", &format!("{s}/c/1"), &awg(16, 200.0));
        }
        b.wire("b", &format!("{name}/c/2"), "psu/out/-", &awg(16, 200.0));
        b.check().no("power", "psu/out/(+ -)", "of one source are joined: a short");
    }
}

/// A stop that shorts a supply once it is pressed. Beside it a buzzer that never rests, on a supply of its own, and tied to it by no more than
/// a sleeve, a cable, an earth or a limit: the short is told, whatever is asked besides.
#[test]
fn what_lies_beside_hides_nothing() {
    for by in ["nothing", "sleeve", "cable", "earth", "limit"] {
        let mut b = Bench::default();
        for psu in ["psu", "bell"] {
            b.port(psu, "out", "+ -");
            b.port(psu, "pe", "");
            b.gives(&format!("{psu}/out/+ -"), 24.0, 5.0).trip = Some(6.5);
        }
        b.states("stop", &["released", "pressed"]);
        b.port("stop", "c", "1 2");
        b.join("stop/c/1", "stop/c/2", How::Copper, vec![Condition::State { part: "stop".into(), state: "pressed".into() }]);
        b.port("lamp", "in", "+ -");
        b.takes("lamp/in/+ -", Some(Volts::of(24.0)), Some(0.1));
        b.port("k", "coil", "+ -");
        b.takes("k/coil/+ -", Some(Volts::of(24.0)), Some(0.1));
        b.port("k", "c", "1 2");
        let coil = b.pins("k/coil/+ -");
        b.join("k/c/1", "k/c/2", How::Copper, vec![Condition::Unpowered(coil)]);
        for (name, from, to) in [
            ("a", "psu/out/+", "stop/c/1"),
            ("b", "stop/c/2", "psu/out/-"),
            ("l", "psu/out/+", "lamp/in/+"),
            ("m", "lamp/in/-", "psu/out/-"),
            ("x", "bell/out/+", "k/c/1"),
            ("y", "k/c/2", "k/coil/+"),
            ("z", "k/coil/-", "bell/out/-"),
        ] {
            b.wire(name, from, to, &awg(16, 200.0));
        }
        match by {
            "sleeve" => b.w.bundles.push(Bundle { cores: vec![0, 4], length_mm: Some(150.0) }),
            "cable" => {
                for (core, name) in [("a", "red"), ("x", "blue")] {
                    let core = b.core(core);
                    (core.wire, core.core) = ("cable".into(), name.into());
                }
            }
            "earth" => ["psu/pe", "bell/pe"].iter().for_each(|p| b.earth(p, true)),
            "limit" => {
                let pins = [b.pin("psu/out/+"), b.pin("bell/out/+")];
                b.w.limits.push(Limit { pins: pins.to_vec(), amps: 9.0, ..Limit::default() });
            }
            _ => {}
        }
        let off = |path: &str| Asked::Unpowered { path: path.into(), states: state("stop", "pressed") };
        for asked in [vec![], vec![off("lamp"), off("k")], vec![Asked::Earthed { path: "psu".into() }]] {
            let said = Said(ink_wiring::answers(&b.w, &asked).0);
            said.no("power", "psu/out/(+ -)", "of one source are joined: a short");
            assert!(said.of("rest", "k/coil/(+ -)").held == Some(HANGS), "{by}");
        }
    }
}

/// A jumper that the wiring fixes in its place is in no other on the way to a fault: with it in the other a relay latches, and only then would
/// it do harm back in its own. Free to be moved, it may.
#[test]
fn a_fixed_jumper_is_no_step_on_the_way() {
    let of = |fixed: bool| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
        for (name, states, closed) in [("stop", ["released", "pressed"], "released"), ("start", ["released", "pressed"], "pressed"), ("link", ["normal", "service"], "service")] {
            b.states(name, &states);
            b.port(name, "c", "1 2");
            b.join(&format!("{name}/c/1"), &format!("{name}/c/2"), How::Copper, vec![Condition::State { part: name.into(), state: closed.into() }]);
        }
        for load in ["saw/in", "k/coil"] {
            let (part, port) = load.split_once('/').unwrap();
            b.port(part, port, "+ -");
            b.takes(&format!("{load}/+ -"), Some(Volts::of(24.0)), Some(0.2)).either_way = true;
        }
        b.port("k", "aux", "1 2 3 4");
        let coil = b.pins("k/coil/+ -");
        b.join("k/aux/1", "k/aux/2", How::Copper, vec![powered(&coil)]);
        b.join("k/aux/3", "k/aux/4", How::Copper, vec![powered(&coil)]);
        for (k, (from, to)) in [
            ("psu/out/+", "stop/c/1"),
            ("stop/c/2", "saw/in/+"),
            ("saw/in/-", "psu/out/-"),
            ("psu/out/+", "link/c/1"),
            ("link/c/2", "k/coil/+"),
            ("k/coil/-", "psu/out/-"),
            ("psu/out/+", "k/aux/1"),
            ("k/aux/2", "k/coil/+"),
            ("psu/out/+", "k/aux/3"),
            ("k/aux/4", "start/c/1"),
            ("start/c/2", "saw/in/+"),
        ]
        .into_iter()
        .enumerate()
        {
            b.wire(&format!("w{k:02}"), from, to, &awg(16, 200.0));
        }
        if fixed {
            b.w.states = state("link", "normal");
        }
        unpowered(&b.w, "saw", &state("stop", "pressed"))
    };
    is(&of(true), NO_FAULT, "no live side of a supply was found on it");
    is(&of(false), Verdict::No, "saw/in/(+ -) still has power, 24 V");
}

/// Two buzzers that each cut their own coil, and a contact of each in a row across a supply: whether both are ever in at once hangs on which
/// moves when. And seven, with the short on the last two: what they are called changes nothing.
#[test]
fn a_short_that_a_round_can_miss() {
    for (all, first, last) in [(1, 0, 0), (2, 0, 1), (7, 0, 1), (7, 5, 6)] {
        let mut b = Bench::default();
        for psu in ["ctl", "test"] {
            b.port(psu, "out", "+ -");
            b.gives(&format!("{psu}/out/+ -"), 24.0, 4.0).trip = Some(5.0);
        }
        b.port("x", "", "1 2 3");
        for i in 0..all {
            let k = format!("k{i}");
            b.port(&k, "coil", "+ -");
            b.takes(&format!("{k}/coil/+ -"), Some(Volts::of(24.0)), Some(0.1));
            b.port(&k, "nc", "1 2");
            let coil = b.pins(&format!("{k}/coil/+ -"));
            b.join(&format!("{k}/nc/1"), &format!("{k}/nc/2"), How::Copper, vec![Condition::Unpowered(coil.clone())]);
            b.wire(&format!("a{i}"), "ctl/out/+", &format!("{k}/nc/1"), &awg(16, 100.0));
            b.wire(&format!("b{i}"), &format!("{k}/nc/2"), &format!("{k}/coil/+"), &awg(16, 100.0));
            b.wire(&format!("c{i}"), &format!("{k}/coil/-"), "ctl/out/-", &awg(16, 100.0));
            for (at, from, to) in [(first, "x/1", "x/2"), (last, "x/2", "x/3")] {
                if i == at {
                    b.join(from, to, How::Copper, vec![powered(&coil)]);
                }
            }
        }
        b.wire("p", "test/out/+", "x/1", &awg(16, 100.0));
        b.wire("m", "x/3", "test/out/-", &awg(16, 100.0));
        let said = b.check();
        let f = said.of("power", "test/out/(+ -)");
        let (held, says) = if all == 1 {
            (Verdict::No, "of one source are joined: a short")
        } else {
            (HANGS, "a fault, unless the contacts, which never come to rest, move in an order that misses it")
        };
        is(f, held, says);
    }
}

/// A buzzer on a supply of its own goes round without end, and the machine beside it never rests either. A wire past the stop is a fault still.
#[test]
fn a_stop_beside_a_buzzer() {
    for buzzes in [false, true] {
        let mut b = Bench::default();
        for psu in ["ctl", "bell"] {
            b.port(psu, "out", "+ -");
            b.gives(&format!("{psu}/out/+ -"), 24.0, 4.0).trip = Some(5.0);
        }
        b.states("stop", &["released", "pressed"]);
        b.port("stop", "c", "1 2");
        b.join("stop/c/1", "stop/c/2", How::Copper, vec![Condition::State { part: "stop".into(), state: "released".into() }]);
        b.port("saw", "in", "+ -");
        b.takes("saw/in/+ -", Some(Volts::of(24.0)), Some(0.5));
        b.port("k", "coil", "+ -");
        b.takes("k/coil/+ -", Some(Volts::of(24.0)), Some(0.1));
        b.port("k", "c", "1 2");
        let coil = b.pins("k/coil/+ -");
        b.join("k/c/1", "k/c/2", How::Copper, if buzzes { vec![Condition::Unpowered(coil)] } else { vec![] });
        for (k, (from, to)) in
            [("ctl/out/+", "stop/c/1"), ("stop/c/2", "saw/in/+"), ("saw/in/-", "ctl/out/-"), ("bell/out/+", "k/c/1"), ("k/c/2", "k/coil/+"), ("k/coil/-", "bell/out/-")]
                .into_iter()
                .enumerate()
        {
            b.wire(&format!("w{k}"), from, to, &awg(16, 200.0));
        }
        is(&unpowered(&b.w, "saw", &state("stop", "pressed")), NO_FAULT, "no live side of a supply was found on it");
        b.wire("past", "ctl/out/+", "saw/in/+", &awg(16, 200.0));
        is(&unpowered(&b.w, "saw", &state("stop", "pressed")), Verdict::No, "still has power, 24 V");
    }
}

/// One output on two inputs of a board, and a way that wants one of them high and the other low: a line has one level, so it never is.
#[test]
fn one_line_has_one_level() {
    for (first, second, short) in [("a", "b", false), ("a", "a", false), ("a", "", true)] {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 5.0, 4.0).trip = Some(5.0);
        b.port("other", "out", "+ -");
        b.gives("other/out/+ -", 24.0, 4.0).trip = Some(5.0);
        for part in ["plc", "board"] {
            b.port(part, "in", "+ -");
            b.takes(&format!("{part}/in/+ -"), Some(Volts::of(5.0)), Some(0.1));
            b.wire(&format!("{part}+"), "psu/out/+", &format!("{part}/in/+"), &awg(18, 100.0));
            b.wire(&format!("{part}-"), "psu/out/-", &format!("{part}/in/-"), &awg(18, 100.0));
        }
        b.port("plc", "q", "");
        b.signal("plc/q", Way::Out).volts = Some(Volts::of(5.0));
        b.port("board", "", "a b");
        for pin in ["board/a", "board/b"] {
            b.signal(pin, Way::In).volts = Some(Volts::of(5.0));
        }
        b.wire("line", "plc/q", "board/a", &awg(18, 100.0));
        b.wire("again", "board/a", "board/b", &awg(18, 100.0));
        b.port("board", "c", "1 2");
        let mut when = vec![Condition::High(b.pin(&format!("board/{first}")))];
        when.extend((!second.is_empty()).then(|| Condition::Low(b.pin(&format!("board/{second}")))));
        b.join("board/c/1", "board/c/2", How::Copper, when);
        b.wire("p", "other/out/+", "board/c/1", &awg(18, 100.0));
        b.wire("m", "board/c/2", "other/out/-", &awg(18, 100.0));
        assert_eq!(b.check().nos().iter().any(|on| on == "power on other/out/(+ -)"), short, "{first} {second}");
    }
}

/// A port that its wiring says stays bare on purpose is asked nothing, though its ground is the board's.
#[test]
fn a_port_that_stays_bare_on_purpose() {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 24.0, 5.0).trip = Some(6.5);
    b.port("board", "power", "+ -");
    b.takes("board/power/+ -", Some(Volts::of(24.0)), Some(0.1));
    b.port("board", "bed", "+ -");
    b.takes("board/bed/+ -", Some(Volts::of(24.0)), None);
    b.join("board/bed/-", "board/power/-", How::Copper, vec![]);
    b.wire("p", "psu/out/+", "board/power/+", &awg(16, 200.0));
    b.wire("m", "psu/out/-", "board/power/-", &awg(16, 200.0));
    let said = b.check();
    said.no("unwired", "board/bed", "or say in the wiring what stays bare on purpose, (unused board/bed/+)");
    said.no("power", "board/bed/(+ -)", "nothing is on board/bed/+");
    b.w.pins.iter_mut().filter(|p| p.port == "board/bed").for_each(|p| p.unused = true);
    b.check().clean();
    assert!(b.check().0.iter().all(|f| !f.about.on.starts_with("board/bed")));
}

/// Red on 0 V and black on + is told once, as no fault; never of black on + with blue on 0 V, of mains, or of a motor's coils.
#[test]
fn colours_the_other_way_round() {
    let of = |plus: &str, minus: &str, ac: bool, coil: bool| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 24.0, 5.0).ac = ac;
        for lamp in ["a", "b"] {
            b.port(lamp, "in", "+ -");
            let load = b.takes(&format!("{lamp}/in/+ -"), (!coil).then(|| Volts::of(24.0)), Some(0.1));
            load.ac = ac;
            for (pin, color) in [("+", plus), ("-", minus)] {
                b.wire(&format!("{lamp}{pin}"), &format!("psu/out/{pin}"), &format!("{lamp}/in/{pin}"), &Core { color: Some(color.into()), ..awg(16, 200.0) });
            }
        }
        b.check()
    };
    let told = |said: &Said| said.0.iter().filter(|f| f.about.what == "colours").count();
    let said = of("black", "red", false, false);
    said.clean();
    said.open("colours", "a-", "no fault, but the colours are the other way round: a- is red and on psu/out/-, a+ is black and on psu/out/+");
    assert_eq!(told(&said), 1);
    for (plus, minus, ac, coil) in
        [("red", "black", false, false), ("black", "blue", false, false), ("blue", "red", false, false), ("black", "red", true, false), ("black", "red", false, true)]
    {
        assert_eq!(told(&of(plus, minus, ac, coil)), 0, "{plus} {minus} {ac} {coil}");
    }
}

/// A servo whose maker says 1.4 A at its peak and nothing of what it runs at: the peak counts as it does beside a running figure, and what it runs
/// at stays asked, never nothing and never the peak.
#[test]
fn a_peak_and_nothing_of_the_rest() {
    const OPEN: &str = "nothing says what servo/in/(+ -) draws as it runs, only that it peaks at 1.4 A";
    let of = |gives: f64, runs: Option<f64>, peak: Option<f64>, more: &dyn Fn(&mut Bench)| {
        let mut b = Bench::default();
        dc(&mut b, "psu", 5.0, gives, 2.0 * gives);
        b.port("servo", "in", "+ -");
        b.takes("servo/in/+ -", Some(Volts(4.5, 6.0)), runs).peak = peak;
        let thin = Core { amps: Some((0.8, 30.0)), ..awg(28, 200.0) };
        wires(&mut b, thin, &[("p", "psu/out/+", "servo/in/+"), ("m", "psu/out/-", "servo/in/-")]);
        more(&mut b);
        same_in_any_order(&b.w, &[]);
        (circuit(&b.w).remove(0).amps, b.check())
    };
    let as_is = |_: &mut Bench| ();
    // Too much for the supply. The wire can only be judged with a duration.
    for runs in [Some(0.3), None] {
        let (amps, said) = of(0.5, runs, Some(1.4), &as_is);
        assert_eq!(amps, (runs, Some(1.4)));
        for on in ["psu/out/(+ -)", "p", "m"] {
            let why = "1.4 A with one load at its peak";
            let f = if on == "psu/out/(+ -)" { said.no("current", on, why) } else { said.unless("current", on, why) };
            assert_eq!((f.value, f.notes.iter().any(|n| n == OPEN)), (Some(1.4), runs.is_none()), "{}", show(f));
        }
    }
    for on in ["p", "m"] {
        of(2., Some(1.4), Some(1.4), &as_is).1.no("current", on, "1.4 A");
    }
    // Where the peak is no fault, it is no yes either.
    let thick = |b: &mut Bench| b.w.cores.iter_mut().for_each(|c| c.amps = Some((5.0, 30.0)));
    let said = of(3.0, None, Some(1.4), &thick).1;
    for on in ["psu/out/(+ -)", "p", "m"] {
        is(said.of("current", on), NOT_SAID, OPEN);
    }
    // Beside another that runs: 0.4 A and 1.4 A.
    let lamp = |b: &mut Bench| {
        thick(b);
        load(b, "lamp", 5.0, 0.4, false);
        wires(b, awg(20, 100.0), &[("lp", "psu/out/+", "lamp/in/+"), ("lm", "psu/out/-", "lamp/in/-")]);
    };
    of(1.7, None, Some(1.4), &lamp).1.no("current", "psu/out/(+ -)", "at least 1.8 A with one load at its peak");
    is(of(3.0, None, Some(1.4), &lamp).1.of("current", "psu/out/(+ -)"), NOT_SAID, &format!("{OPEN} beside 0.4 A of others, at least 1.8 A with one load at its peak"));
    // Contacts and a supply that say nothing are told what somebody said, and of nothing that nobody did.
    let mute = |b: &mut Bench| b.w.sources[0].amps = None;
    let said = of(1.0, None, Some(1.4), &mute).1;
    is(said.of("current", "servo/in"), NOT_SAID, "up to 1.4 A that somebody said go through one");
    is(said.of("current", "psu/out/(+ -)"), NOT_SAID, "nothing says what it gives; at least 1.4 A are taken");
    let said = of(1.0, None, None, &mute).1;
    is(said.of("current", "servo/in"), NOT_SAID, "nothing says what its contacts carry, nor what goes through them. Check the maker’s current rating per contact for servo/in");
    is(said.of("current", "psu/out/(+ -)"), NOT_SAID, "nothing says what it gives, nor what is taken");
    assert!(!said.0.iter().any(|f| show(f).contains(" 0 A")));
    // Behind a resistor it peaks at no more than that lets through: 5 V through 47 ohm.
    let resistor = |b: &mut Bench| {
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(47.0), vec![]);
        let (a, end) = (b.pin("r/a"), b.pin("r/b"));
        let to = b.core("p").ends[1].replace(a);
        b.wire("on", "psu/out/+", "r/a", &awg(24, 10.0));
        b.cut("on");
        let on = Core { ends: [Some(end), to], wire: "on".into(), ..b.core("p").clone() };
        b.w.cores.push(on);
    };
    let (amps, said) = of(0.5, None, Some(1.4), &resistor);
    assert!(amps.0.is_none() && amps.1.unwrap() < 0.11 && said.0.iter().all(|f| f.about.what != "current" || f.held != Some(Verdict::No)), "{amps:?} {:?}", said.nos());
    // Driven by current: what a drive is set to over the peak.
    let driven = |set: Option<f64>| {
        move |b: &mut Bench| {
            thick(b);
            b.w.loads[0].volts = None;
            b.w.sources[0].volts = None;
            set.into_iter().for_each(|amps| b.set("psu/out", amps, None));
        }
    };
    of(3.0, None, Some(1.4), &driven(Some(2.0))).1.no("current", "servo/in/(+ -)", "drives 2 A through it, and it takes 1.4 A");
    assert!(of(3.0, None, Some(1.4), &driven(Some(1.0))).1.nos().is_empty());
    // Set over its typical draw and over its stated peak: the peak is what proves it.
    let set = |peak: f64, typical_peak: bool| {
        move |b: &mut Bench| {
            driven(None)(b);
            b.set("psu/out", 2.0, Some(peak));
            (b.w.loads[0].typical, b.w.loads[0].typical_peak) = (Some((String::new(), None)), typical_peak);
        }
    };
    let on = "servo/in/(+ -)";
    of(9.0, Some(1.0), Some(3.0), &set(4.0, false)).1.no("current", on, "drives 4 A through it, and it takes 3 A");
    of(9.0, Some(1.0), Some(3.0), &set(2.5, false)).1.unless("current", on, "drives 2 A through it, and it takes 1 A");
    of(9.0, Some(1.0), Some(3.0), &set(4.0, true)).1.unless("current", on, "typical current");
}

/// What a motor may take is no fault of a drive that gives less: a drive holds its amps, and the motor makes less torque.
#[test]
fn a_drive_smaller_than_its_motor() {
    let of = |gives: f64, runs: Option<f64>, volts: Option<f64>, phases: bool, set: Option<(f64, Option<f64>)>| {
        let mut b = Bench::default();
        let pins = if phases { "a b c" } else { "a b" };
        b.port("drive", "out", pins);
        b.port("motor", "in", pins);
        let out = b.pins(&format!("drive/out/{pins}"));
        b.w.sources.push(Source { pins: out, amps: Some(gives), ..Source::default() });
        b.takes(&format!("motor/in/{pins}"), volts.map(Volts::of), runs).peak = Some(13.8);
        for pin in pins.split(' ') {
            b.wire(pin, &format!("drive/out/{pin}"), &format!("motor/in/{pin}"), &Core { amps: Some((8.0, 30.0)), ..awg(16, 200.0) });
        }
        set.into_iter().for_each(|(amps, peak)| b.set("drive/out", amps, peak));
        same_in_any_order(&b.w, &[]);
        b.check()
    };
    for (volts, phases) in [(None, true), (Some(24.0), true), (None, false)] {
        let out = if phases { "drive/out/(a b c)" } else { "drive/out/(a b)" };
        // Of the peak alone, whichever of the two is larger, what it is set to is the question.
        for gives in [10.0, 20.0] {
            let said = of(gives, None, volts, phases, None);
            let open = format!("nothing says what {out} is set to: it can give {gives} A, say (set drive/out ...A); motor/in/");
            for on in [out, "a", "b"] {
                is(said.of("current", on), NOT_SAID, &open);
            }
            assert!(of(gives, None, volts, phases, Some((6.0, None))).nos().is_empty());
            of(gives, None, volts, phases, Some((9.0, None))).no("current", "a", "9 A, and is good for 8 A");
        }
        // With its running amps said, those are proven, as far as the drive can give them. The rest to its peak still hangs on the setting.
        let said = of(10.0, Some(2.0), volts, phases, None);
        said.fine("current", out);
        let f = said.of("current", "a");
        is(f, HANGS, "a fault, unless it is no more than 8 A: as it runs, it carries 2 A to 10 A");
        assert!(show(f).contains(&format!("nothing says what {out} is set to: it can give 10 A, say (set drive/out 2A)")), "{}", show(f));
        assert!(of(10.0, Some(2.0), volts, phases, Some((2.0, Some(6.0)))).nos().is_empty());
        let said = of(10.0, Some(12.0), volts, phases, None);
        said.fine("current", out);
        said.no("current", "a", "it carries 10 A, and is good for 8 A");
        of(10.0, Some(2.0), volts, phases, Some((2.0, Some(9.0)))).unless("current", "a", "9 A with one load at its peak. Its continuous rating is 8 A");
        of(10.0, Some(2.0), volts, phases, Some((9.0, Some(9.0)))).no("current", "a", "9 A, and is good for 8 A");
        assert!(of(6.0, Some(2.0), volts, phases, None).nos().is_empty());
    }
}

/// A motor of 0.8 A at its peak on a lead good for 1 A: a fuse for it is one that melts. One that resets opens at twice what it holds.
#[test]
fn a_fuse_that_no_resettable_one_is() {
    let with = |runs: Option<f64>, hold: f64, trip: f64, lead: u8| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 5.0, 5.0).trip = Some(6.5);
        b.port("f", "", "a b");
        b.join("f/a", "f/b", How::Opens { hold: Some(hold.into()), trip: Some(trip.into()), volts: Figure::one(30.0) }, vec![]);
        b.port("servo", "in", "+ -");
        b.takes("servo/in/+ -", Some(Volts(4.5, 6.0)), runs).peak = Some(0.8);
        b.wire("feed", "psu/out/+", "f/a", &awg(16, 100.0));
        b.wire("lead", "f/b", "servo/in/+", &awg(lead, 200.0));
        b.wire("back", "psu/out/-", "servo/in/-", &awg(16, 200.0));
        b.check()
    };
    let of = |hold, trip, lead| with(Some(0.3), hold, trip, lead);
    // The choice depends on what runs continuously.
    let late = of(1.1, 2.2, 26);
    let says = "no resettable fuse does both here: one that holds the 0.8 A that run opens only at about 1.6 A, so take one that melts: a blade fuse opens by 1.35 times what it says, or a thicker wire";
    with(Some(0.8), 1.1, 2.2, 26).unless("protected", "lead", says);
    for runs in [Some(0.3), None] {
        let said = with(runs, 1.1, 2.2, 26);
        let f = said.unless("protected", "lead", "or a wire of 24 AWG");
        assert!(!f.notes.iter().any(|n| n.contains("no resettable fuse")));
    }
    late.unless("protected", "lead", "or a wire of 24 AWG");
    of(0.65, 1.3, 26).unless("current", "f/(a b)", "duration");
    with(Some(0.8), 0.65, 1.3, 26).no("current", "f/(a b)", "A resettable one opens at about twice what it holds, and wants wires after it that are good for 1.11 A");
    of(1.0, 1.35, 26).clean();
    of(1.1, 2.2, 24).clean();
}

#[test]
fn a_typical_draw_can_find_a_possible_overload_but_cannot_prove_one() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 5.0, 1.0, 2.0);
    b.port("panel", "in", "+ -");
    let l = b.takes("panel/in/+ -", Some(Volts::of(5.0)), Some(1.2));
    l.typical = Some(("Maker".into(), Some(5.0)));
    wires(&mut b, awg(18, 100.0), &[("p", "psu/out/+", "panel/in/+"), ("m", "psu/out/-", "panel/in/-")]);
    let source = "psu/out/(+ -)";
    let said = b.check();
    said.unless("current", source, "Maker's typical 1.2 A at 5 V");
    assert!(show(said.fine("current", "p")).contains("typical"));
    b.w.loads[0].peak = Some(1.4);
    b.check().no("current", source, "1.4 A");
    b.w.loads[0].typical_peak = true;
    b.check().unless("current", source, "typical peak");
    b.w.loads[0].typical = None;
    b.check().no("current", source, "1.2 A");

    b.w.sources[0].amps = Some(0.0005);
    b.w.loads[0].amps = Some(0.0006);
    b.w.loads[0].peak = None;
    b.w.loads[0].typical = Some(("Maker".into(), Some(5.0)));
    b.check().unless("current", source, "Maker's typical 0.6 mA at 5 V");
}

/// A thermal limit does not state what voltage may be switched. A disconnected jumper has nothing to switch.
#[test]
fn only_live_contacts_need_a_switching_voltage() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 2.0, 3.0);
    load(&mut b, "lamp", 24.0, 1.0, false);
    switch(&mut b, "relay");
    switch(&mut b, "jumper");
    let p = b.pin("relay/1");
    b.w.pins[p].limits.push(Contact { duty: None, amps: Some(10.0.into()), volts: Some(250.0), ac: None });
    wires(&mut b, awg(18, 100.0), &[("in", "psu/out/+", "relay/1"), ("out", "relay/2", "lamp/in/+"), ("back", "lamp/in/-", "psu/out/-")]);
    let said = b.check();
    said.open("switching-voltage", "relay", "no AC or DC switching voltage");
    assert_eq!(said.0.iter().filter(|f| f.about.what == "switching-voltage").count(), 1);
    let p = b.pin("relay/1");
    b.w.pins[p].limits.push(Contact { duty: None, amps: Some(1.0.into()), volts: Some(24.0), ac: Some(false) });
    assert!(!b.check().0.iter().any(|f| f.about.what == "switching-voltage"));
}

#[test]
fn positive_earth_leaves_the_negative_live() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 5.0, 1.0, 2.0);
    b.port("psu", "pe", "");
    b.earth("psu/pe", true);
    load(&mut b, "lamp", 5.0, 0.1, false);
    switch(&mut b, "s");
    wires(&mut b, awg(24, 100.0), &[("bond", "psu/out/+", "psu/pe"), ("in", "psu/out/-", "s/1"), ("out", "s/2", "lamp/in/-"), ("direct", "psu/out/+", "lamp/in/+")]);
    let off = state("s", "off");
    is(&unpowered(&b.w, "lamp", &off), NO_FAULT, "no live side");
    b.cut("bond");
    // Without a stated earth the check cannot certify isolation.
    is(&unpowered(&b.w, "lamp", &off), Verdict::No, "lamp/in/+ stands on psu/out/+");
    fuse(&mut b, "f", 1.0, 24.0);
    wires(&mut b, awg(24, 100.0), &[("feed", "psu/out/+", "f/a"), ("pe", "f/b", "psu/pe")]);
    is(&unpowered(&b.w, "lamp", &off), Verdict::No, "lamp/in/+ stands on psu/out/+");
    switch(&mut b, "link");
    b.core("feed").ends[1] = Some(b.pin("link/1"));
    b.core("pe").ends[0] = Some(b.pin("link/2"));
    let mut linked = off.clone();
    linked.extend(state("link", "on"));
    is(&unpowered(&b.w, "lamp", &linked), Verdict::No, "lamp/in/+ stands on psu/out/+");
    b.cut("feed");
    b.cut("pe");
    b.wire("bond", "psu/out/+", "psu/pe", &awg(24, 100.0));
    b.core("in").ends[0] = Some(b.pin("psu/out/+"));
    b.core("out").ends[1] = Some(b.pin("lamp/in/+"));
    b.core("direct").ends = [Some(b.pin("psu/out/-")), Some(b.pin("lamp/in/-"))];
    is(&unpowered(&b.w, "lamp", &off), Verdict::No, "lamp/in/- stands on psu/out/-");
    b.cut("bond");
    is(&unpowered(&b.w, "lamp", &off), NO_FAULT, "no live side");
}

#[test]
fn two_negative_rails_with_one_common_positive() {
    let mut b = Bench::default();
    for (src, lamp, volts) in [("a", "x", 5.0), ("b", "y", 12.0)] {
        dc(&mut b, src, volts, 1.0, 2.0);
        load(&mut b, lamp, volts, 0.1, false);
        for pole in ["+", "-"] {
            b.wire(&format!("{src}{pole}"), &format!("{src}/out/{pole}"), &format!("{lamp}/in/{pole}"), &awg(24, 100.0));
        }
    }
    b.wire("common", "a/out/+", "b/out/+", &awg(24, 100.0));
    let said = b.check();
    for pins in ["a/out/(+ -)", "b/out/(+ -)", "x/in/(+ -)", "y/in/(+ -)"] {
        said.fine("power", pins);
    }
    b.cut("common");
    switch(&mut b, "s");
    wires(&mut b, awg(24, 100.0), &[("in", "a/out/+", "s/1"), ("out", "s/2", "b/out/+")]);
    b.check().no("power", "a/out/(+ -)", "two sources meet");
    b.wire("common", "a/out/+", "b/out/+", &awg(24, 100.0));
    load(&mut b, "bridge", 7.0, 0.1, false);
    wires(&mut b, awg(24, 100.0), &[("x5", "a/out/-", "bridge/in/+"), ("x12", "b/out/-", "bridge/in/-")]);
    b.check().fine("power", "a/out/(+ -)");
    b.cut("x5");
    b.cut("x12");
    b.port("bar", "pe", "");
    wires(&mut b, awg(24, 100.0), &[("a:shield", "a/out/-", "bar/pe"), ("b:shield", "b/out/-", "bar/pe")]);
    b.check().no("power", "a/out/(+ -)", "two sources meet");
    b.cut("a");
    b.cut("b");
    b.earth("a/out/-", true);
    b.earth("b/out/-", true);
    b.check().no("power", "a/out/(+ -)", "two sources meet");
    b.w.earths.clear();
    b.wire("parallel", "a/out/-", "b/out/-", &awg(24, 100.0));
    b.check().no("power", "a/out/(+ -)", "two sources meet");
}

#[test]
fn spare_sink_can_be_wired_to_its_own_return() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 5.0, 1.0, 2.0);
    load(&mut b, "chip", 5.0, 0.1, false);
    b.port("chip", "out", "");
    b.signal("chip/out", Way::Out).drive = Drive::Sinks;
    wires(&mut b, awg(24, 100.0), &[("in", "psu/out/+", "chip/in/+"), ("back", "psu/out/-", "chip/in/-"), ("tie", "chip/out", "chip/in/-")]);
    b.check().fine("signal", "chip/out");
    b.w.signals[0].drive = Drive::PushPull;
    b.check().no("signal", "chip/out", "joined to");
    b.w.signals[0].drive = Drive::Sinks;
    b.core("tie").ends[1] = Some(b.pin("chip/in/+"));
    b.check().no("signal", "chip/out", "joined to");
    b.core("tie").ends[1] = Some(b.pin("chip/in/-"));
    b.w.loads[0].either_way = true;
    is(b.check().of("signal", "chip/out"), NOT_SAID, "its own return is uncertain");
    b.w.loads[0].either_way = false;
    b.port("chip", "aux", "+ -");
    b.takes("chip/aux/+ -", Some(Volts::of(12.0)), None);
    is(b.check().of("signal", "chip/out"), NOT_SAID, "its own return is uncertain");
}

/// One load, two ratings valid at 24 V. The maker has not told us which applies.
#[test]
fn overlapping_load_ratings() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24., 2., 5.);
    b.port("m", "in", "+ -");
    b.takes("m/in/+ -", Some(Volts(10., 30.)), Some(1.));
    b.takes("m/in/+ -", Some(Volts(20., 28.)), Some(4.));
    wires(&mut b, Core { amps: Some((2., 30.)), ..awg(20, 200.) }, &[("red", "psu/out/+", "m/in/+"), ("black", "psu/out/-", "m/in/-")]);
    b.limit("m/in", 2.);
    let source = "psu/out/(+ -)";
    same_in_any_order(&b.w, &[]);
    for _ in 0..2 {
        let said = b.check();
        for on in [source, "red", "black", "m/in/+"] {
            assert_eq!(said.unless("current", on, "1 A to 4 A").value, Some(4.));
        }
        b.w.loads.reverse();
    }
    // A pack traverses 19.2–25.2 V. The 4 A alternative applies only above 20 V.
    b.w.sources[0].volts = Some(Volts(19.2, 25.2));
    for low in [10., 20.] {
        b.w.loads[0].volts = Some(Volts(low, 30.));
        same_in_any_order(&b.w, &[]);
        let said = b.check();
        for on in [source, "red", "black", "m/in/+"] {
            said.unless("current", on, "1 A to 4 A");
        }
        if low == 20. {
            said.unless("power", "m/in/(+ -)", "cut-off");
        } else {
            said.fine("power", "m/in/(+ -)");
        }
    }
    b.w.loads[0].volts = Some(Volts(10., 30.));
    b.w.loads[1].volts = Some(Volts(18., 21.));
    b.check().unless("current", source, "1 A to 4 A");
    // An unknown draw at the low end leaves the maximum open, but full charge still requires 4 A.
    b.w.loads[0].amps = Some(4.);
    b.w.loads[1].amps = None;
    same_in_any_order(&b.w, &[]);
    let said = b.check();
    for on in [source, "m/in/+"] {
        said.no("current", on, "at least 4 A");
    }
    for wire in ["red", "black"] {
        said.unless("current", wire, "4 A with one load at its peak");
    }
    assert_eq!(circuit(&b.w).remove(0).amps, (None, None));
    b.w.sources[0].amps = Some(5.);
    b.check().open("current", source, "nothing says");
    b.w.sources[0].amps = Some(2.);
    b.w.loads[0].amps = Some(1.);
    b.w.loads[1].amps = Some(4.);
    b.w.loads[1].volts = Some(Volts(27., 28.));
    same_in_any_order(&b.w, &[]);
    assert_eq!(b.check().fine("current", source).value, Some(1.));
    b.w.loads[1].volts = Some(Volts(20., 28.));
    b.w.sources[0].volts = Some(Volts::of(12.));
    assert_eq!(b.check().fine("current", source).value, Some(1.));
    b.w.sources[0].volts = Some(Volts::of(24.));
    b.w.sources[0].amps = Some(4.);
    assert_eq!(b.check().fine("current", source).value, Some(4.));
    b.set("m/in", 2., None);
    assert_eq!(b.check().fine("current", source).value, Some(2.));
    b.w.sets.clear();
    b.w.loads[0].curve = vec![(20., 1.), (24., 5.)];
    b.check().unless("current", source, "4 A to 5 A");
    b.w.loads[0].curve.clear();
    b.w.loads[0].peak = Some(6.);
    b.check().unless("current", source, "4 A to 6 A");
    b.w.loads[0].amps = Some(5.);
    b.w.sources[0].amps = Some(2.);
    b.check().no("current", source, "4 A to 6 A");
    b.w.loads[0].typical_peak = true;
    b.check().no("current", source, "4 A to 6 A");
    b.w.loads[0].typical_peak = false;
    b.w.loads[1].typical = Some(("maker".into(), None));
    b.check().open("current", source, "nothing says");
    b.w.loads[1].peak = Some(5.);
    b.check().no("current", source, "at least 5 A");
    b.w.loads[1].peak = None;
    b.w.loads[1].typical = None;
    b.w.loads[1].amps = None;
    b.check().open("current", source, "nothing says");
    b.w.loads[0].amps = None;
    b.w.loads[1].peak = Some(4.);
    b.check().no("current", source, "at least 4 A");
    assert_eq!(circuit(&b.w).remove(0).amps, (None, Some(6.)));
    b.w.sources[0].amps = Some(5.);
    let said = b.check();
    let uncertain = said.open("current", source, "nothing says");
    assert_eq!((uncertain.value, uncertain.margin), (Some(6.), Some(-1.)));
}

#[test]
fn overlapping_ratings_on_one_of_two_supplies() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 12., 2., 4.);
    b.gives("psu/out/+ -", 24., 2.);
    b.port("m", "in", "+ -");
    for (v, a) in [(12., 1.), (24., 1.), (24., 4.)] {
        b.takes("m/in/+ -", Some(Volts::of(v)), Some(a));
    }
    wires(&mut b, Core { amps: Some((2., 30.)), ..awg(20, 200.) }, &[("red", "psu/out/+", "m/in/+"), ("black", "psu/out/-", "m/in/-")]);
    same_in_any_order(&b.w, &[]);
    b.check().unless("current", "red", "1 A to 4 A");
    // If only the 24 V option needs less current, keep just its alternatives.
    b.w.loads[0].amps = Some(5.);
    b.w.loads[2].amps = Some(2.);
    assert_eq!(b.check().fine("current", "red").value, Some(2.));
    b.w.sources.truncate(1);
    b.w.sources[0].volts = Some(Volts::of(48.));
    let wrong = b.check();
    wrong.no("power", "m/in/(+ -)", "48 V");
    assert!(!wrong.of("current", "red").notes.concat().contains("several current ratings fit"));
}

#[test]
fn heater_on_a_ranged_supply() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 12., 2.1, 4.);
    b.w.sources[0].volts = Some(Volts(10.8, 13.2));
    load(&mut b, "heater", 12., 2., false);
    b.w.loads[0].load = Some(LoadKind::Resistive);
    b.limit("heater/in", 2.1);
    wires(&mut b, Core { amps: Some((2.1, 30.)), ..awg(14, 300.) }, &[("red", "psu/out/+", "heater/in/+"), ("black", "psu/out/-", "heater/in/-")]);
    let source = "psu/out/(+ -)";
    let said = b.check();
    for on in [source, "red", "black", "heater/in/+"] {
        said.unless("current", on, "1.8 A to 2.2 A");
    }
    b.w.sources[0].volts = Some(Volts::of(12.));
    assert_eq!(b.check().fine("current", source).value, Some(2.));
    b.gives("psu/out/+ -", 13.2, 2.1);
    b.check().unless("current", "red", "2 A to 2.2 A");
    b.w.sources[0].volts = None;
    assert_eq!(b.check().open("current", "red", "2.2 A").held, Some(NOT_SAID));
    b.w.sources.pop();
    b.w.sources[0].volts = Some(Volts::of(13.2));
    b.check().no("current", source, "2.2 A");
    b.w.sources[0].volts = Some(Volts(10.8, 13.2));
    b.w.sources[0].amps = Some(2.2);
    b.check().fine("current", source);
    b.w.loads[0].peak = Some(3.);
    b.check().no("current", source, "3 A");

    // A shared or unmeasured lead cannot erase the heater's own draw.
    b.w.loads[0].peak = None;
    let pin = b.pin("heater/in/+");
    b.w.pins[pin].limits[0].amps = Some(0.5.into());
    b.core("black").length_mm = None;
    b.check().no("current", "heater/in/+", "1.8 A to 2.2 A");
    b.core("black").length_mm = Some(300.);
    load(&mut b, "lamp", 12., 0.1, false);
    wires(&mut b, awg(14, 300.), &[("branch", "heater/in/+", "lamp/in/+"), ("return", "lamp/in/-", "psu/out/-")]);
    b.check().no("current", "heater/in/+", "0.5 A");
    b.check().unless("current", source, "1.9 A to 2.3 A");
}

#[test]
fn heater_fuse_uses_the_upper_draw_and_keeps_the_stated_pulse() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 12., 2.15, 4.);
    b.w.sources[0].volts = Some(Volts(10.8, 13.2));
    load(&mut b, "heater", 12., 2., false);
    b.w.loads[0].load = Some(LoadKind::Resistive);
    fuse(&mut b, "f", 1.5, 32.);
    wires(&mut b, awg(16, 300.), &[("in", "psu/out/+", "f/a"), ("out", "f/b", "heater/in/+"), ("back", "psu/out/-", "heater/in/-")]);
    let name = "f/(a b)";
    b.check().no("current", name, "3.04 A");
    b.w.sources[0].volts = Some(Volts::of(13.2));
    b.check().no("current", name, "3.04 A");
    b.w.sources[0].volts = Some(Volts(10.8, 13.2));
    b.w.joins[0].how = How::Opens { hold: Some(2.1.into()), trip: Some(6.75.into()), volts: Figure::one(32.) };
    b.w.joins[0].opening = Some([10., 0.15, 5.]);
    b.w.loads[0].peak = Some(10.);
    b.w.loads[0].duration = Some(5.);
    b.check().no("current", name, "no later than 5 s");
    b.w.loads[0].duration = Some(0.1);
    b.check().unless("current", name, "continuous");
    b.w.loads[0].duration = Some(5.);
    b.w.joins[0].how = How::Opens { hold: Some(5.0.into()), trip: Some(6.75.into()), volts: Figure::one(32.) };
    b.w.sources[0].volts = Some(Volts::of(13.2));
    b.check().no("current", name, "no later than 5 s");
    b.w.loads[0].typical = Some(("maker".into(), None));
    b.w.loads[0].peak = Some(2.1);
    b.check().unless("current", "psu/out/(+ -)", "typical");
}

#[test]
fn a_heater_with_two_ratings_sees_only_matching_voltages() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 12., 1.1, 4.);
    b.gives("psu/out/+ -", 24., 1.1);
    load(&mut b, "heater", 12., 1., false);
    b.w.loads[0].load = Some(LoadKind::Resistive);
    b.takes("heater/in/+ -", Some(Volts::of(24.)), Some(1.)).load = Some(LoadKind::Resistive);
    wires(&mut b, Core { amps: Some((1.1, 30.)), ..awg(14, 300.) }, &[("red", "psu/out/+", "heater/in/+"), ("black", "psu/out/-", "heater/in/-")]);
    assert_eq!(b.check().fine("current", "red").value, Some(1.));
}
