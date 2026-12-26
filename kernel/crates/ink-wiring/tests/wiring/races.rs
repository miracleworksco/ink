//! Faults that show in one state or one order of many: contacts that race, coils that cannot pull in, ways back that nobody drew.
use crate::build::*;
use crate::safety::{dc, load, mains, switch, wires};
use ink_claims::Verdict;
use ink_wiring::*;

/// A 24 V relay of 0.1 A with a make contact, `1 2`, and two break contacts, `3 4` and `5 6`.
fn relay(b: &mut Bench, name: &str) {
    b.port(name, "coil", "a b");
    b.takes(&format!("{name}/coil/a b"), Some(Volts::of(24.0)), Some(0.1)).either_way = true;
    b.port(name, "c", "1 2 3 4 5 6");
    let coil = b.pins(&format!("{name}/coil/a b"));
    for (from, to, when) in [("1", "2", powered(&coil)), ("3", "4", Condition::Unpowered(coil.clone())), ("5", "6", Condition::Unpowered(coil.clone()))] {
        b.join(&format!("{name}/c/{from}"), &format!("{name}/c/{to}"), How::Copper, vec![when]);
    }
}

fn stop() -> Vec<(String, String)> {
    state("s", "off")
}

/// K1 through K2's break contact, K2 through K3's, K3 through K1's make contact: which comes in first decides where they rest. A
/// contact of K2 lies across the stop, and one between mains and the chassis.
#[test]
fn a_race_that_bypasses_the_stop() {
    let mut b = mains(16.0);
    dc(&mut b, "psu", 24.0, 5.0, 6.0);
    switch(&mut b, "s");
    load(&mut b, "m", 24.0, 1.0, false);
    b.port("m", "pe", "");
    b.earth("m/pe", false);
    ["k1", "k2", "k3"].iter().for_each(|k| relay(&mut b, k));
    let red = mm2(1.5, 200.0);
    wires(
        &mut b,
        red.clone(),
        &[
            ("1", "psu/out/+", "k2/c/3"),
            ("2", "k2/c/4", "k1/coil/a"),
            ("3", "psu/out/+", "k3/c/3"),
            ("4", "k3/c/4", "k2/coil/a"),
            ("5", "psu/out/+", "k1/c/1"),
            ("6", "k1/c/2", "k3/coil/a"),
            ("7", "k1/coil/b", "psu/out/-"),
            ("8", "k2/coil/b", "psu/out/-"),
            ("9", "k3/coil/b", "psu/out/-"),
            ("m1", "psu/out/+", "s/1"),
            ("m2", "s/2", "m/in/+"),
            ("m3", "m/in/-", "psu/out/-"),
            ("pe", "m/pe", "wall/plug/pe"),
        ],
    );
    is(&unpowered(&b.w, "m", &stop()), NO_FAULT, "no live side");
    is(&earthed(&b.w, "m"), NO_FAULT, "by wire pe");
    // K2 has two break contacts, and the first is in use.
    wires(&mut b, red.clone(), &[("by1", "s/1", "k2/c/5"), ("by2", "k2/c/6", "s/2")]);
    is(&unpowered(&b.w, "m", &stop()), Verdict::No, "m/in/+ stands on psu/out/+");
    b.cut("by1");
    b.cut("by2");
    wires(&mut b, red, &[("l", "wall/plug/l", "k2/c/5"), ("chassis", "k2/c/6", "m/pe")]);
    is(&earthed(&b.w, "m"), Verdict::No, "wall/plug/l is live");
    b.check().no("power", "wall/plug/(l n)", "its live side is on the earth");
}

/// The stop puts 24 V on a relay that parts the motor from 230 V: through 100 kohm it never comes in.
#[test]
fn a_relay_that_cannot_pull_in() {
    let stops = |ohms: f64| {
        let mut b = mains(16.0);
        dc(&mut b, "psu", 24.0, 5.0, 6.0);
        b.port("s", "", "1 2");
        b.states("s", &["on", "off"]);
        b.join("s/1", "s/2", How::Copper, vec![Condition::State { part: "s".into(), state: "off".into() }]);
        relay(&mut b, "k");
        load(&mut b, "m", 230.0, 1.0, true);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(ohms), vec![]);
        wires(
            &mut b,
            mm2(1.5, 200.0),
            &[
                ("1", "psu/out/+", "s/1"),
                ("2", "s/2", "r/a"),
                ("3", "r/b", "k/coil/a"),
                ("4", "k/coil/b", "psu/out/-"),
                ("l1", "wall/plug/l", "k/c/3"),
                ("l2", "k/c/4", "m/in/+"),
                ("n", "wall/plug/n", "m/in/-"),
            ],
        );
        (unpowered(&b.w, "m", &stop()), b.check())
    };
    is(&stops(1.0).0, NO_FAULT, "");
    let (stop, said) = stops(100e3);
    is(&stop, Verdict::No, "still has power, 230 V");
    said.no("power", "k/coil/(a b)", "100000 ohm in its way leave it 0.057 V");
}

/// On stop the heater goes from A's + to B's return, and a resistor joins the two +: 24 V round through both supplies.
#[test]
fn a_way_back_through_two_supplies() {
    let mut b = Bench::default();
    dc(&mut b, "a", 24.0, 5.0, 6.0);
    dc(&mut b, "b", 48.0, 5.0, 6.0);
    load(&mut b, "m", 24.0, 1.0, false);
    b.w.loads[0].either_way = true;
    b.port("s", "", "0 1 2");
    b.states("s", &["on", "off"]);
    for (pin, at) in [("1", "on"), ("2", "off")] {
        b.join("s/0", &format!("s/{pin}"), How::Copper, vec![Condition::State { part: "s".into(), state: at.into() }]);
    }
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(1.0), vec![]);
    wires(
        &mut b,
        awg(16, 200.0),
        &[("1", "a/out/+", "s/1"), ("2", "b/out/-", "s/2"), ("3", "s/0", "m/in/+"), ("4", "a/out/-", "m/in/-"), ("5", "a/out/+", "r/a"), ("6", "b/out/+", "r/b")],
    );
    is(&unpowered(&b.w, "m", &stop()), Verdict::No, "still has 23.04 V across it, fed back");
    b.w.sources[1].volts = Some(Volts(47., 49.));
    is(&unpowered(&b.w, "m", &stop()), NOT_SAID, "backfeed");
    for (source, volts) in b.w.sources.iter_mut().zip([24., 48.]) {
        source.volts = None;
        source.nominal = Some(Nominal { volts, why: "nameplate only".into(), example: None });
    }
    is(&unpowered(&b.w, "m", &stop()), NOT_SAID, "backfeed");
}

#[test]
fn a_bond_by_a_spare_pin() {
    let mut b = mains(16.0);
    b.port("m", "pe", "");
    b.earth("m/pe", false);
    b.port("m", "spare", "1");
    b.wire("w", "m/spare/1", "wall/plug/pe", &mm2(2.5, 500.0));
    is(&earthed(&b.w, "m"), Verdict::No, "no wire joins it");
    b.wire("thin", "m/pe", "wall/plug/pe", &Core { ohm_per_m: Some(1000.0), ..mm2(2.5, 1000.0) });
    is(&earthed(&b.w, "m"), Verdict::No, "");
    b.cut("thin");
    b.wire("pe", "m/pe", "wall/plug/pe", &mm2(2.5, 500.0));
    is(&earthed(&b.w, "m"), NO_FAULT, "its ohms are to be measured");
}

/// A contact whose state nobody declared joins the returns of a small load and a big one, or bypasses a lamp's resistor.
#[test]
fn what_an_undeclared_contact_does() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 10.0, 14.5);
    load(&mut b, "small", 24.0, 0.5, false);
    load(&mut b, "big", 24.0, 5.0, false);
    b.port("t", "", "1 2");
    b.join("t/1", "t/2", How::Copper, vec![Condition::State { part: "t".into(), state: "in".into() }]);
    let good = |ohms: f64, amps: f64| Core { ohm_per_m: Some(ohms), amps: Some((amps, 30.0)), ..awg(22, 1000.0) };
    wires(&mut b, good(0.001, 15.0), &[("+1", "psu/out/+", "small/in/+"), ("+2", "psu/out/+", "big/in/+"), ("t1", "small/in/-", "t/1"), ("t2", "big/in/-", "t/2")]);
    wires(&mut b, good(0.01, 1.0), &[("thin", "small/in/-", "psu/out/-")]);
    wires(&mut b, good(0.1, 15.0), &[("thick", "big/in/-", "psu/out/-")]);
    let f = b.check().no("current", "thin", "so it is after: t in").clone();
    assert!((f.value.unwrap() - 4.89).abs() < 0.06, "{}", show(&f));

    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 1.0, 1.0);
    load(&mut b, "lamp", 3.0, 0.02, false);
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(1100.0), vec![]);
    b.join("r/a", "r/b", How::Copper, vec![Condition::State { part: "r".into(), state: "in".into() }]);
    wires(&mut b, awg(22, 200.0), &[("1", "psu/out/+", "r/a"), ("2", "r/b", "lamp/in/+"), ("3", "lamp/in/-", "psu/out/-")]);
    b.check().no("power", "lamp/in/(+ -)", "gives 24 V, and it takes 3 V");
}

/// Two loads of 1 A between phases meet on one: root three of them, not two, and not one.
#[test]
fn two_loads_on_one_phase() {
    let on = |amps: f64| {
        let mut b = Bench::default();
        b.port("wall", "out", "u v w");
        b.gives("wall/out/u v w", 400.0, 16.0).ac = true;
        for m in ["a", "b"] {
            load(&mut b, m, 400.0, 1.0, true);
        }
        let make = Core { amps: Some((amps, 30.0)), ..awg(14, 200.0) };
        b.port("t", "", "");
        wires(&mut b, make, &[("u", "wall/out/u", "a/in/+"), ("v", "wall/out/v", "t"), ("a-", "t", "a/in/-"), ("b+", "t", "b/in/+"), ("w", "wall/out/w", "b/in/-")]);
        same_in_any_order(&b.w, &[]);
        b.check()
    };
    let f = on(1.2).no("current", "v", "").clone();
    assert!((f.value.unwrap() - 3f64.sqrt()).abs() < 1e-9);
    on(1.8).fine("current", "v");
}

/// A load of two ratings on a supply of two: 4 A or 2.2 A, and nobody said which.
#[test]
fn a_supply_and_a_load_of_two_ratings() {
    let mut b = mains(16.0);
    b.w.pins[2].unused = true;
    b.w.sources[0].volts = Some(Volts::of(115.0));
    b.gives("wall/plug/l n", 230.0, 16.0).ac = true;
    load(&mut b, "m", 115.0, 4.0, true);
    b.takes("m/in/+ -", Some(Volts::of(230.0)), Some(2.2)).ac = true;
    wires(&mut b, Core { amps: Some((3.0, 30.0)), ..mm2(1.5, 500.0) }, &[("l", "wall/plug/l", "m/in/+"), ("n", "wall/plug/n", "m/in/-")]);
    same_in_any_order(&b.w, &[]);
    b.check().fine("current", "l");
}

#[test]
fn outs_that_fight_and_volts_that_kill() {
    let mut b = Bench::default();
    dc(&mut b, "psu", 24.0, 5.0, 6.0);
    for part in ["mcu", "plc"] {
        load(&mut b, part, 24.0, 0.1, false);
        for rail in ["+", "-"] {
            b.wire(&format!("{part}{rail}"), &format!("psu/out/{rail}"), &format!("{part}/in/{rail}"), &awg(22, 200.0));
        }
    }
    b.port("mcu", "io", "1 2");
    b.port("plc", "io", "");
    for pin in ["mcu/io/1", "mcu/io/2"] {
        b.signal(pin, Way::Out).volts = Some(Volts::of(5.0));
    }
    b.signal("plc/io", Way::In).volts = Some(Volts::of(5.0));
    wires(&mut b, awg(24, 200.0), &[("a", "mcu/io/1", "plc/io"), ("b", "mcu/io/2", "plc/io")]);
    let said = b.check();
    said.no("signal", "mcu/io/1", "both drive one line");
    said.no("signal", "plc/io", "mcu/io/1 and mcu/io/2 both drive it at once");
    // One that only pulls down, good for 5.5 V, on a line held up to 24.
    b.cut("b");
    let out = &mut b.w.signals[0];
    (out.drive, out.stands) = (Drive::Sinks, Some(5.5));
    b.w.signals[2].volts = Some(Volts::of(24.0));
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(1000.0), vec![]);
    wires(&mut b, awg(24, 200.0), &[("c", "psu/out/+", "r/a"), ("d", "r/b", "plc/io")]);
    let said = b.check();
    said.no("signal", "mcu/io/1", "psu/out/+ brings it 24 V, and it stands 5.5 V");
    said.fine("signal", "plc/io");
}

#[test]
fn pins_that_are_bare() {
    let mut b = mains(16.0);
    b.port("x", "c", "1 2");
    b.join("x/c/1", "x/c/2", How::Copper, vec![]);
    b.wire("w", "wall/plug/l", "x/c/1", &mm2(1.5, 200.0));
    let said = b.check();
    is(said.of("unwired", "x/c"), NO_FAULT, "nothing is on it but what its part joins it to");
    said.no("unwired", "wall/plug", "nothing is on wall/plug/n, wall/plug/pe");
}

/// Two supplies that share a line through one fuse get no more through it than one does.
#[test]
fn one_fuse_for_two_supplies() {
    let mut b = Bench::default();
    for name in ["a", "b"] {
        dc(&mut b, name, 24.0, 20.0, 25.0);
        b.w.sources.last_mut().unwrap().shared = true;
    }
    crate::safety::fuse(&mut b, "f", 2.0, 32.0);
    load(&mut b, "m", 24.0, 1.0, false);
    wires(&mut b, awg(8, 200.0), &[("a+", "a/out/+", "f/a"), ("b+", "b/out/+", "f/a"), ("a-", "a/out/-", "m/in/-"), ("b-", "b/out/-", "m/in/-")]);
    wires(&mut b, awg(22, 200.0), &[("w", "f/b", "m/in/+")]);
    b.check().fine("protected", "w");
}
