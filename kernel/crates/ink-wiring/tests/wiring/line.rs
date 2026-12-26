//! Loads in line: what gets its power through another load.
use crate::build::*;
use ink_wiring::*;

fn supply(volts: f64) -> Bench {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", volts, 5.0).trip = Some(6.0);
    b
}

fn lamp(b: &mut Bench, name: &str, volts: f64, amps: Option<f64>) {
    b.port(name, "in", "+ -");
    b.takes(&format!("{name}/in/+ -"), Some(Volts::of(volts)), amps);
    b.limit(&format!("{name}/in"), 20.0);
}

fn wires(b: &mut Bench, all: &[(&str, &str)]) {
    all.iter().enumerate().for_each(|(i, (from, to))| b.wire(&format!("w{i}"), from, to, &awg(20, 200.0)));
}

const TWO: [(&str, &str); 3] = [("psu/out/+", "a/in/+"), ("a/in/-", "b/in/+"), ("b/in/-", "psu/out/-")];
const A: &str = "a/in/(+ -)";
const B: &str = "b/in/(+ -)";

fn two(volts: f64, a: (f64, Option<f64>), b: (f64, Option<f64>)) -> Bench {
    let mut all = supply(volts);
    lamp(&mut all, "a", a.0, a.1);
    lamp(&mut all, "b", b.0, b.1);
    wires(&mut all, &TWO);
    all
}

#[test]
fn two_lamps_of_half_the_volts() {
    let b = two(24.0, (12.0, Some(1.0)), (12.0, Some(1.0)));
    let said = b.check();
    said.clean();
    is(said.of("power", A), NOT_SAID, "about 12 V if");
    for on in ["a/in/+", "b/in/-", "psu/out/(+ -)"] {
        said.fine("current", on);
    }
    let mut b = two(24.0, (12.0, Some(9.0)), (12.0, Some(9.0)));
    b.w.cores.clear();
    for (k, (x, y)) in TWO.iter().enumerate() {
        b.wire(&format!("w{k}"), x, y, &awg(24, 200.0));
    }
    let said = b.check();
    for wire in ["w0", "w1", "w2"] {
        said.unless("current", wire, "9 A");
    }
}

// Two LED strips with 9 V of diodes and 3 and 6 ohms would get 13 and 11 V,
// both in range. The estimate for resistive loads is only a warning.
#[test]
fn a_rated_point_does_not_prove_the_split() {
    let said = two(24.0, (12.0, Some(0.5)), (12.0, Some(1.0))).check();
    said.unless("power", A, "about 16 V");
    said.unless("power", B, "about 8 V");
}

#[test]
fn a_typical_rating_is_named_in_what_is_said_of_their_current() {
    let mut b = two(24.0, (12.0, Some(9.0)), (12.0, Some(9.0)));
    b.w.cores.clear();
    b.wire("w", TWO[0].0, TWO[0].1, &awg(24, 200.0));
    wires(&mut b, &TWO[1..]);
    b.check().unless("current", "w", "9 A");
    b.w.loads[1].typical = Some((String::new(), None));
    b.check().unless("current", "w", "b/in/(+ -)'s typical 9 A");
}

/// Whatever they draw, two that take 24 V each have too little of 24 V together, and two of 12 V too much of 48 V.
#[test]
fn too_little_and_too_much_for_all_of_them() {
    for amps in [None, Some(1.0)] {
        for load in [A, B] {
            two(24.0, (24.0, amps), (24.0, amps)).check().no("power", load, "together take 43.2 V or more: one of them gets too little");
            two(48.0, (12.0, amps), (12.0, amps)).check().no("power", load, "together bear 26.4 V: one of them gets too much");
        }
    }
}

#[test]
fn what_is_missing_is_named() {
    let said = two(24.0, (12.0, Some(1.0)), (12.0, None)).check();
    for load in [A, B] {
        said.open("power", load, "how they share its 24 V is not known: nothing says what b/in/(+ -) draws");
    }
    let mut b = two(24.0, (12.0, Some(1.0)), (12.0, Some(1.0)));
    b.w.sources[0].volts = None;
    b.check().open("power", A, "nothing says what volts psu/out/(+ -) gives");
    let mut b = two(24.0, (12.0, Some(1.0)), (12.0, Some(1.0)));
    b.w.loads[1].peak = Some(3.0);
    is(b.check().of("power", A), NOT_SAID, "different peak and running currents");
    b.w.loads[1].peak = None;
    b.w.loads[1].volts = Some(Volts(9.0, 36.0));
    b.check().open("power", A, "what b/in/(+ -) draws at each voltage is not known");
}

/// The two halves of a winding, one after the other on one output of a drive.
#[test]
fn halves_of_a_winding() {
    let mut b = two(24.0, (12.0, Some(1.0)), (12.0, Some(1.0)));
    b.w.sources[0].volts = None;
    b.w.loads.iter_mut().for_each(|l| l.volts = None);
    b.check().open("power", A, "whether it can drive it through all of them is not looked at");
}

#[test]
fn one_the_wrong_way_round() {
    let mut b = supply(24.0);
    lamp(&mut b, "a", 12.0, Some(1.0));
    lamp(&mut b, "b", 12.0, Some(1.0));
    wires(&mut b, &[("psu/out/+", "a/in/+"), ("a/in/-", "b/in/-"), ("b/in/+", "psu/out/-")]);
    let said = b.check();
    said.open("power", A, "about 12 V");
    said.no("power", B, "+ and - are swapped");
    b.w.loads[1].either_way = true;
    b.check().clean();
    b.w.sources[0].ac = true;
    b.check().no("power", A, "it takes dc and psu/out/(+ -) gives ac");
}

/// A lamp across the button that feeds a coil: it glows through the coil while the button is open.
#[test]
fn a_lamp_across_a_switch() {
    let of = |lamp_amps: Option<f64>| {
        let mut b = supply(24.0);
        lamp(&mut b, "a", 24.0, lamp_amps);
        lamp(&mut b, "b", 24.0, Some(0.5));
        b.port("s", "c", "1 2");
        b.limit("s/c", 20.0);
        b.states("s", &["off", "on"]);
        b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
        let across = [("psu/out/+", "s/c/1"), ("s/c/2", "b/in/+"), ("b/in/-", "psu/out/-"), ("s/c/1", "a/in/+"), ("a/in/-", "s/c/2")];
        wires(&mut b, &across);
        b.check()
    };
    let said = of(Some(0.005));
    said.clean();
    is(said.of("power", A), NOT_SAID, "about 23.8 V");
    of(None).open("power", A, "nothing says what a/in/(+ -) draws");
    // One that draws as much as the coil leaves it half.
    of(Some(0.5)).unless("power", A, "about 12 V");
}

/// Two light diodes and a resistor.
#[test]
fn with_a_resistor() {
    let of = |ohms: f64| {
        let mut b = supply(12.0);
        lamp(&mut b, "a", 2.0, Some(0.02));
        lamp(&mut b, "b", 2.0, Some(0.02));
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(ohms), vec![]);
        wires(&mut b, &[("psu/out/+", "r/a"), ("r/b", "a/in/+"), ("a/in/-", "b/in/+"), ("b/in/-", "psu/out/-")]);
        b.check()
    };
    is(of(400.0).of("power", A), NOT_SAID, "about 2 V");
    of(100.0).unless("power", A, "about 4 V");
    of(10000.0).unless("power", A, "about 0.1 V");
}

/// Two side by side, in line with a third; and three on three phases without their middle.
#[test]
fn no_plain_line() {
    let mut b = supply(24.0);
    for (name, amps) in [("a", 0.5), ("b", 1.0), ("c", 0.5)] {
        lamp(&mut b, name, 12.0, Some(amps));
    }
    wires(&mut b, &[&TWO[..], &[("a/in/+", "c/in/+"), ("a/in/-", "c/in/-")]].concat());
    let said = b.check();
    for load in [A, B, "c/in/(+ -)"] {
        said.open("power", load, "about 12 V, if each draws what it states");
    }
    let mut b = Bench::default();
    b.port("net", "out", "l1 l2 l3");
    let net = b.gives("net/out/l1 l2 l3", 400.0, 16.0);
    (net.ac, net.trip) = (true, Some(20.0));
    for (k, name) in ["a", "b", "c"].into_iter().enumerate() {
        lamp(&mut b, name, 230.0, Some(5.0));
        b.wire(&format!("l{k}"), &format!("net/out/l{}", k + 1), &format!("{name}/in/+"), &awg(12, 200.0));
        b.wire(&format!("m{k}"), &format!("{name}/in/-"), "a/in/-", &awg(12, 200.0));
    }
    b.w.cores.retain(|c| c.wire != "m0");
    b.w.loads.iter_mut().for_each(|l| (l.ac, l.either_way) = (true, true));
    b.check().open("power", B, "about 231 V, if each draws what it states");
}

/// What only leads to another load's pin is no way to a source.
#[test]
fn a_return_that_is_missing() {
    let mut b = supply(24.0);
    lamp(&mut b, "a", 24.0, Some(1.0));
    lamp(&mut b, "b", 24.0, Some(1.0));
    wires(&mut b, &[("psu/out/+", "a/in/+"), ("psu/out/+", "b/in/+"), ("a/in/-", "b/in/-")]);
    for load in [A, B] {
        b.check().no("power", load, "reaches no source, only");
    }
}

/// The fuse and the wires have what goes through both.
#[test]
fn a_fuse_too_small_for_it() {
    let mut b = supply(24.0);
    lamp(&mut b, "a", 12.0, Some(3.0));
    lamp(&mut b, "b", 12.0, Some(3.0));
    b.port("f", "", "a b");
    b.limit("f", 20.0);
    b.join("f/a", "f/b", How::Opens { hold: Some(1.0.into()), trip: Some(2.0.into()), volts: Figure::one(60.0) }, vec![]);
    wires(&mut b, &[("psu/out/+", "f/a"), ("f/b", "a/in/+"), ("a/in/-", "b/in/+"), ("b/in/-", "psu/out/-")]);
    b.check().unless("current", "f/(a b)", "3 A");
    b.w.loads[0].load = Some(LoadKind::Resistive);
    b.check().unless("current", "f/(a b)", "3 A");
}

#[test]
fn only_a_wholly_resistive_line_settles_the_split() {
    let mut b = two(24., (12., Some(0.5)), (12., Some(1.)));
    b.w.loads[0].load = Some(LoadKind::Resistive);
    b.check().unless("power", A, "about 16 V");
    b.check().fine("current", "psu/out/(+ -)");
    b.w.loads[1].load = Some(LoadKind::Resistive);
    let said = b.check();
    said.no("power", A, "24 ohms get 16 V");
    said.no("power", B, "12 ohms get 8 V");
    b.w.loads[0].amps = Some(0.8);
    b.check().unless("power", A, "13.33 V");
    b.check().unless("power", B, "10.67 V");
    b.w.loads[0].amps = Some(1.);
    let said = b.check();
    said.fine("power", A);
    said.fine("power", B);
    b.w.sources[0].volts = Some(Volts(24., 30.));
    b.check().open("power", A, "12 to 15 V");
    b.w.sources[0].volts = Some(Volts::of(27.));
    b.check().no("power", A, "one of them gets too much");
    b.w.sources[0].volts = Some(Volts::of(48.));
    b.w.sources[0].amps = Some(1.5);
    b.check().no("current", "psu/out/(+ -)", "2 A");
}

#[test]
fn a_series_resistor_takes_its_share() {
    let mut b = supply(30.);
    for name in ["a", "b"] {
        lamp(&mut b, name, 12., Some(1.));
        b.w.loads.last_mut().unwrap().load = Some(LoadKind::Resistive);
    }
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(6.), vec![]);
    wires(&mut b, &[("psu/out/+", "r/a"), ("r/b", "a/in/+"), ("a/in/-", "b/in/+"), ("b/in/-", "psu/out/-")]);
    is(b.check().of("power", A), NO_FAULT, "30 ohms and carry 1 A");
}

#[test]
fn switching_a_pair_of_heaters_needs_the_resistive_rating() {
    let mut b = supply(24.);
    for name in ["a", "b"] {
        lamp(&mut b, name, 12., Some(1.));
        b.w.loads.last_mut().unwrap().load = Some(LoadKind::Resistive);
    }
    b.port("relay", "c", "a b");
    b.states("relay", &["on", "off"]);
    b.join("relay/c/a", "relay/c/b", How::Copper, vec![Condition::State { part: "relay".into(), state: "on".into() }]);
    wires(&mut b, &[("psu/out/+", "relay/c/a"), ("relay/c/b", "a/in/+"), ("a/in/-", "b/in/+"), ("b/in/-", "psu/out/-")]);
    for p in b.pins("relay/c/a b") {
        b.w.pins[p].limits = vec![Contact { duty: Some((LoadKind::Coil, false)), amps: Some(2.0.into()), volts: Some(24.), ac: Some(false) }];
    }
    b.check().open("current", "relay/c/a", "switch for a resistive");
    for p in b.pins("relay/c/a b") {
        b.w.pins[p].limits[0].duty = Some((LoadKind::Resistive, false));
    }
    b.check().fine("current", "relay/c/a");
    for load in &mut b.w.loads {
        load.load = Some(LoadKind::Coil);
    }
    for p in b.pins("relay/c/a b") {
        b.w.pins[p].limits[0].amps = Some(0.5.into());
    }
    b.check().unless("current", "relay/c/a", "no more than 0.5 A");
}
