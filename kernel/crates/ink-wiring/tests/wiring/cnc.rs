//! A router: mains through a breaker and a contactor that an emergency stop lets go, an inverter and its spindle,
//! a controller with its steppers, and a home switch.
use crate::build::*;
use ink_claims::Verdict;
use ink_wiring::*;

/// 5 A by NFPA 79.
fn control() -> Core {
    awg(20, 300.0)
}

pub fn cnc() -> Bench {
    let mut b = Bench::default();
    let mains = mm2(2.5, 400.0);
    b.port("wall", "plug", "l n pe");
    b.gives("wall/plug/l n", 230.0, 16.0).ac = true;
    b.earth("wall/plug/pe", true);
    b.port("earth", "", "");
    b.port("qf1", "c", "1 2");
    b.join("qf1/c/1", "qf1/c/2", How::Opens { hold: Some(16.0.into()), trip: Some(23.2.into()), volts: Figure::one(277.0) }, vec![]);
    b.port("k1", "main", "1 2 3 4 5 6");
    b.limit("k1/main", 25.0);
    b.port("k1", "aux", "13 14");
    b.port("k1", "coil", "a1 a2");
    b.takes("k1/coil/a1 a2", Some(Volts::of(24.0)), None);
    let coil = b.pins("k1/coil/a1 a2");
    for (x, y) in [("main/1", "main/2"), ("main/3", "main/4"), ("main/5", "main/6"), ("aux/13", "aux/14")] {
        b.join(&format!("k1/{x}"), &format!("k1/{y}"), How::Copper, vec![powered(&coil)]);
    }
    for (psu, volts, amps, takes, trip) in [("psu36", 36.0, 9.7, 3.4, Some(13.6)), ("psu24", 24.0, 2.5, 0.8, None)] {
        b.port(psu, "ac", "l n");
        b.port(psu, "dc", "v+ v-");
        b.takes(&format!("{psu}/ac/l n"), Some(Volts(180.0, 264.0)), Some(takes)).ac = true;
        let ac = b.pins(&format!("{psu}/ac/l n"));
        let gives = b.gives(&format!("{psu}/dc/v+ v-"), volts, amps);
        (gives.when, gives.trip) = (vec![powered(&ac)], trip);
    }
    b.port("vfd", "in", "r s t");
    let t = b.pin("vfd/in/t");
    b.w.pins[t].unused = true;
    b.port("vfd", "out", "u v w e");
    b.takes("vfd/in/r s", Some(Volts(170.0, 250.0)), Some(12.2)).ac = true;
    let input = b.pins("vfd/in/r s");
    let out = b.gives("vfd/out/u v w", 220.0, 7.0);
    (out.ac, out.when) = (true, vec![powered(&input)]);
    b.earth("vfd/out/e", false);
    b.set("vfd", 6.5, None);
    b.port("duet", "power", "vin gnd");
    b.takes("duet/power/vin gnd", Some(Volts(11.0, 48.0)), None);
    let power = b.pins("duet/power/vin gnd");
    b.port("duet", "driver-1", "a+ a- b+ b-");
    for coil in ["a+ a-", "b+ b-"] {
        b.gives(&format!("duet/driver-1/{coil}"), 36.0, 4.4).when = vec![powered(&power)];
    }
    b.set("duet/driver-1", 2.8, None);
    b.port("duet", "io-2", "gnd in");
    b.join("duet/io-2/gnd", "duet/power/gnd", How::Copper, vec![]);
    let gnd = b.pin("duet/io-2/gnd");
    b.w.pins[gnd].unused = true;
    let home = b.signal("duet/io-2/in", Way::In);
    (home.volts, home.pull, home.stands) = (Some(Volts::of(3.3)), Some(Level::High), Some(30.0));
    b.port("estop", "c", "1 2");
    b.states("estop", &["released", "pressed"]);
    b.join("estop/c/1", "estop/c/2", How::Copper, vec![Condition::State { part: "estop".into(), state: "released".into() }]);
    b.port("start", "c", "3 4");
    b.states("start", &["released", "pressed"]);
    b.join("start/c/3", "start/c/4", How::Copper, vec![Condition::State { part: "start".into(), state: "pressed".into() }]);
    b.port("f24", "in", "");
    b.port("f24", "out", "");
    b.join("f24/in", "f24/out", How::Opens { hold: Some(1.0.into()), trip: Some(2.1.into()), volts: Figure::one(250.0) }, vec![]);
    for t in ["t24", "t0", "stop-out", "start-out"] {
        b.port(t, "", "");
    }
    b.port("x-motor", "leads", "a+ a- b+ b-");
    b.takes("x-motor/leads/a+ a-", None, Some(2.8)).either_way = true;
    b.takes("x-motor/leads/b+ b-", None, Some(2.8)).either_way = true;
    b.port("spindle", "plug", "1 2 3 4 shell");
    let spindle = b.takes("spindle/plug/1 2 3", Some(Volts::of(220.0)), Some(5.0));
    (spindle.ac, spindle.known) = (true, false);
    b.port("x-home", "lead", "brown blue black");
    b.takes("x-home/lead/brown blue", Some(Volts(6.0, 36.0)), Some(0.01));
    b.signal("x-home/lead/black", Way::Out).drive = Drive::Sinks;
    b.port("gantry", "bond", "");
    b.port("x-carriage", "bond", "");
    b.port("braid-clamp", "", "");

    let red = awg(18, 500.0);
    for (name, from, to) in [
        ("line", "wall/plug/l", "qf1/c/1"),
        ("live", "qf1/c/2", "k1/main/1"),
        ("live-36", "k1/main/1", "k1/main/5"),
        ("live-24", "k1/main/1", "psu24/ac/l"),
        ("neutral", "wall/plug/n", "k1/main/3"),
        ("n-24", "wall/plug/n", "psu24/ac/n"),
        ("l-vfd", "k1/main/2", "vfd/in/r"),
        ("n-vfd", "k1/main/4", "vfd/in/s"),
        ("l-36", "k1/main/6", "psu36/ac/l"),
        ("n-36", "k1/main/4", "psu36/ac/n"),
        ("pe", "wall/plug/pe", "earth"),
        ("pe-vfd", "earth", "vfd/out/e"),
        ("bond-1", "earth", "gantry/bond"),
        ("bond-2", "gantry/bond", "x-carriage/bond"),
    ] {
        b.wire(name, from, to, &mains);
    }
    b.wire("v36+", "psu36/dc/v+", "duet/power/vin", &awg(14, 500.0));
    b.wire("v36-", "psu36/dc/v-", "duet/power/gnd", &awg(14, 500.0));
    b.wire("v24", "psu24/dc/v+", "t24", &red);
    b.wire("v0", "psu24/dc/v-", "t0", &red);
    b.wire("common", "t0", "duet/power/gnd", &red);
    let panel = mm2(0.5, 1600.0);
    b.wire("panel:1", "t24", "estop/c/1", &panel);
    b.wire("panel:2", "stop-out", "estop/c/2", &panel);
    b.wire("panel:3", "start-out", "start/c/4", &panel);
    b.wire("panel:7", "open", "open", &panel);
    for (name, from, to) in [
        ("stop-start", "estop/c/2", "start/c/3"),
        ("k1-hold", "stop-out", "k1/aux/13"),
        ("k1-seal", "k1/aux/14", "k1/coil/a1"),
        ("k1-start", "start-out", "k1/coil/a1"),
        ("k1-return", "k1/coil/a2", "t0"),
    ] {
        b.wire(name, from, to, &control());
    }
    let cf31 = mm2(1.5, 3700.0);
    for (core, from) in [("1", "u"), ("2", "v"), ("3", "w"), ("4", "e")] {
        b.wire(&format!("spindle:{core}"), &format!("vfd/out/{from}"), &format!("spindle/plug/{core}"), &cf31);
    }
    b.wire("spindle:shield", "braid-clamp", "spindle/plug/shell", &cf31);
    let cf9 = mm2(0.5, 2600.0);
    for (core, pin) in [("1", "a+"), ("2", "a-"), ("3", "b+"), ("4", "b-")] {
        b.wire(&format!("x-motor:{core}"), &format!("duet/driver-1/{pin}"), &format!("x-motor/leads/{pin}"), &cf9);
    }
    let ini = mm2(0.25, 2200.0);
    b.wire("f24", "t24", "f24/in", &red);
    b.wire("x-home:1", "f24/out", "x-home/lead/brown", &ini);
    b.wire("x-home:2", "t0", "x-home/lead/blue", &ini);
    b.wire("x-home:3", "duet/io-2/in", "x-home/lead/black", &ini);
    // The chain the three of them share.
    let cores = (0..b.w.cores.len()).filter(|&i| ["spindle", "x-motor", "x-home"].contains(&&*b.w.cores[i].wire)).collect();
    b.w.bundles.push(Bundle { cores, length_mm: Some(1500.0) });
    b
}

fn stopped(b: &Bench) -> [ink_claims::Fact; 2] {
    ["x-motor", "spindle"].map(|p| unpowered(&b.w, p, &state("estop", "pressed")))
}

#[test]
fn the_list_as_it_stands() {
    let b = cnc();
    let said = b.check();
    said.clean();
    for on in [
        "x-motor/leads/(a+ a-)",
        "x-motor/leads/(b+ b-)",
        "psu36/ac/(l n)",
        "psu24/ac/(l n)",
        "vfd/in/(r s)",
        "duet/power/(vin gnd)",
        "k1/coil/(a1 a2)",
        "x-home/lead/(brown blue)",
        "vfd/out/e",
    ] {
        said.fine("power", on);
    }
    said.open("power", "spindle/plug/(1 2 3)", "nobody says which of its pins is which");
    assert!(said.fine("signal", "duet/io-2/in").left_out[0].contains("whether it is the right line"));
    // 6.5 A of the inverter as it is set and 3.4 A of the supply.
    let pole = said.fine("current", "k1/main/3");
    assert!((pole.value.unwrap() - 9.9).abs() < 1e-9 && pole.notes.iter().any(|n| n.contains("(set vfd 6.5A)")), "{}", show(pole));
    said.open("current", "v36+", "nothing says what duet/power/(vin gnd) draws");
    said.open("current", "k1-return", "nothing says what k1/coil/(a1 a2) draws");
    for on in ["l-vfd", "n-vfd", "v36+", "v36-", "x-motor/1", "k1/main/3"] {
        said.fine("protected", on);
    }
    for f in stopped(&b) {
        is(&f, NO_FAULT, "has power as the machine runs, and with estop pressed no live side of a supply was found on it");
    }
    is(&earthed(&b.w, "x-carriage"), NO_FAULT, "bond-2, wire bond-1, wire pe");
}

#[test]
fn a_coil_split_across_two_outputs() {
    let mut b = cnc();
    let (a, c) = (b.pin("x-motor/leads/b+"), b.pin("x-motor/leads/a-"));
    b.core("x-motor:2").ends[1] = Some(a);
    b.core("x-motor:3").ends[1] = Some(c);
    let said = b.check();
    for coil in ["a+ a-", "b+ b-"] {
        said.no("power", &format!("x-motor/leads/({coil})"), "they are on different ones");
    }
    // The other way round is no fault.
    let mut b = cnc();
    let (a, c) = (b.pin("x-motor/leads/a-"), b.pin("x-motor/leads/a+"));
    b.core("x-motor:1").ends[1] = Some(a);
    b.core("x-motor:2").ends[1] = Some(c);
    let said = b.check();
    is(said.of("power", "x-motor/leads/(a+ a-)"), NO_FAULT, "it turns the other way");
}

#[test]
fn too_thin_for_the_inverter() {
    let mut b = cnc();
    for wire in ["l-vfd", "n-vfd"] {
        (b.core(wire).size, b.core(wire).insulation_c) = (Some(Size::Awg(20)), Some(80.0));
    }
    let said = b.check();
    for wire in ["l-vfd", "n-vfd"] {
        said.no("current", wire, "it carries 6.5 A, and is good for 5 A");
        said.no("protected", wire, "holds 16 A");
    }
}

#[test]
fn an_emergency_stop_that_is_bypassed() {
    let mut b = cnc();
    let t24 = b.pin("t24");
    b.core("k1-hold").ends[0] = Some(t24);
    b.check().clean();
    for f in stopped(&b) {
        is(&f, Verdict::No, "k1/coil/(a1 a2) has 24 V");
    }
}

/// A back-feed: a heater from the 24 V to the coil keeps 23.76 V on it, whatever the stop does.
#[test]
fn a_coil_held_in_through_a_heater() {
    let mut b = cnc();
    b.port("heater", "in", "+ -");
    b.takes("heater/in/+ -", Some(Volts::of(24.0)), Some(2.4)).either_way = true;
    b.wire("h1", "t24", "heater/in/+", &control());
    b.wire("h2", "heater/in/-", "k1/coil/a1", &control());
    for part in ["k1", "x-motor", "spindle"] {
        let f = unpowered(&b.w, part, &state("estop", "pressed"));
        assert!(f.open(), "{}", show(&f));
    }
}

/// A pole that welded: no current can flow, and it still hurts.
#[test]
fn interrupted_and_still_live() {
    let mut b = cnc();
    let (a, c) = (b.pin("k1/main/1"), b.pin("k1/main/2"));
    b.w.joins.iter_mut().find(|j| (j.a, j.b) == (a, c)).unwrap().when.clear();
    is(&unpowered(&b.w, "vfd", &state("estop", "pressed")), Verdict::No, "is interrupted, still live: vfd/in/r stands on wall/plug/l");
}

#[test]
fn said_in_any_order() {
    let asked = || state("estop", "pressed");
    same_in_any_order(&cnc().w, &[("x-motor", asked()), ("spindle", asked()), ("vfd", asked())]);
}

/// A stop that opens the drive's enable alone: undriven, it is enabled.
#[test]
fn a_stop_that_takes_an_enable_away() {
    let mut b = cnc();
    b.port("duet", "enable", "ena");
    let ena = b.pin("duet/enable/ena");
    b.w.sources.iter_mut().skip(4).for_each(|s| s.when.push(Condition::Low(ena)));
    assert!(b.w.sources[4].pins[0] == b.pin("duet/driver-1/a+"));
    let enable = b.signal("duet/enable/ena", Way::In);
    (enable.volts, enable.undriven) = (Some(Volts::of(24.0)), Some(Level::Low));
    // The contactor held in whatever is pressed, and the stop on the enable, which disables while it is high.
    let t24 = b.pin("t24");
    b.core("k1-hold").ends[0] = Some(t24);
    is(&unpowered(&b.w, "x-motor", &state("estop", "pressed")), Verdict::No, "x-motor/leads/a+ stands on duet/driver-1/a+");
    b.wire("disable", "t24", "duet/enable/ena", &control());
    is(&unpowered(&b.w, "x-motor", &state("estop", "pressed")), NO_FAULT, "has not the power it runs by in any state tried");
}

#[test]
fn a_supply_without_the_common() {
    let mut b = cnc();
    b.cut("common");
    let said = b.check();
    said.no("signal", "duet/io-2/in", "they share no return");
    assert!(!said.nos().iter().any(|f| f.starts_with("power")), "{:?}", said.nos());
}

#[test]
fn a_switch_of_the_wrong_kind() {
    let mut b = cnc();
    let black = b.pin("x-home/lead/black");
    b.w.signals.iter_mut().find(|s| s.pin == black).unwrap().drive = Drive::Sources;
    b.check().no("signal", "duet/io-2/in", "reads the same whether");
}

#[test]
fn a_bond_left_out() {
    let mut b = cnc();
    b.cut("bond-1");
    is(&earthed(&b.w, "gantry"), Verdict::No, "no wire joins it");
    b.cut("pe-vfd");
    b.check().no("power", "vfd/out/e", "no wire joins it");
}
