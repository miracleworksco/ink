//! Amps that go by volts: a supply that gives less at a low input, and a converter that takes more.
use crate::build::*;
use ink_wiring::*;

/// Mains of so many volts to a supply of 24 V, on which a lamp takes `amps`.
fn supply(mains: Option<f64>, curve: &[(f64, f64)], amps: f64) -> Bench {
    let mut b = Bench::default();
    b.port("wall", "out", "l n");
    let s = b.gives("wall/out/l n", 1.0, 16.0);
    (s.volts, s.ac, s.trip) = (mains.map(Volts::of), true, Some(20.0));
    b.port("psu", "in", "l n");
    b.takes("psu/in/l n", Some(Volts(85.0, 264.0)), Some(1.9)).ac = true;
    b.port("psu", "out", "+ -");
    let input = b.pins("psu/in/l n");
    let s = b.gives("psu/out/+ -", 24.0, 0.0);
    (s.amps, s.curve, s.when, s.most) = (None, curve.to_vec(), vec![powered(&input)], Some(6.0));
    b.port("lamp", "in", "+ -");
    b.takes("lamp/in/+ -", Some(Volts::of(24.0)), Some(amps));
    for (name, from, to) in [("l", "wall/out/l", "psu/in/l"), ("n", "wall/out/n", "psu/in/n"), ("p", "psu/out/+", "lamp/in/+"), ("m", "psu/out/-", "lamp/in/-")] {
        b.wire(name, from, to, &awg(14, 300.0));
    }
    b
}

/// The LRS-100-24: 4.5 A from 115 V, a fifth less at 85 V.
const RAMP: [(f64, f64); 3] = [(85.0, 3.6), (115.0, 4.5), (264.0, 4.5)];
const GIVES: &str = "psu/out/(+ -)";

#[test]
fn a_supply_at_a_low_input() {
    supply(Some(230.0), &RAMP, 4.4).check().fine("current", GIVES);
    supply(Some(115.0), &RAMP, 4.4).check().fine("current", GIVES);
    // A line between its points: 4.05 A at 100 V.
    supply(Some(100.0), &RAMP, 4.0).check().fine("current", GIVES);
    let said = supply(Some(100.0), &RAMP, 4.1).check();
    said.no("current", GIVES, "it carries 4.1 A, and is good for 4.05 A: what it gives with 100 V on psu/in/(l n), and 4.5 A at the best");
    supply(Some(230.0), &RAMP, 4.6).check().no("current", GIVES, "good for 4.5 A");
}

#[test]
fn at_an_input_nobody_says() {
    let of = |amps: f64| supply(None, &RAMP, amps).check();
    of(3.5).fine("current", GIVES);
    // (Too much at any input, but nobody says that it has one that turns it on.)
    for (amps, why) in [(4.6, "good for 4.5 A: what it gives by the volts on psu/in/(l n), which nobody says"), (4.1, "3.6 A at the worst")] {
        let said = of(amps);
        let f = said.of("current", GIVES);
        assert!(f.held == Some(HANGS) && f.notes[0].contains(why), "{}", show(f));
    }
    // One of two mains, and nobody said which.
    let mut b = supply(Some(230.0), &RAMP, 4.1);
    let other = Source { volts: Some(Volts::of(100.0)), ..b.w.sources[0].clone() };
    b.w.sources.push(other);
    assert_eq!(b.check().of("current", GIVES).held, Some(HANGS));
}

/// The HDR-150: at a step the lower side counts.
#[test]
fn a_step() {
    let steps = [(85.0, 4.7), (100.0, 5.3), (120.0, 5.6), (120.0, 6.25), (264.0, 6.25)];
    supply(Some(120.0), &steps, 6.0).check().no("current", GIVES, "good for 5.6 A");
    supply(Some(121.0), &steps, 6.0).check().fine("current", GIVES);
}

/// The DDR-60G: 3 A at 24 V, about 6.2 A at 9 V, and watts over volts between.
fn converter(volts: Option<f64>, limit: f64) -> Said {
    let mut b = Bench::default();
    b.port("bat", "out", "+ -");
    let s = b.gives("bat/out/+ -", 1.0, 20.0);
    (s.volts, s.trip) = (volts.map(Volts::of), Some(25.0));
    b.port("conv", "in", "+ -");
    b.limit("conv/in", limit);
    b.takes("conv/in/+ -", Some(Volts(9.0, 36.0)), None).curve = vec![(9.0, 6.2), (24.0, 3.0), (36.0, 2.1)];
    b.wire("p", "bat/out/+", "conv/in/+", &awg(10, 300.0));
    b.wire("m", "conv/in/-", "bat/out/-", &awg(10, 300.0));
    b.check()
}

#[test]
fn a_converter_at_a_low_input() {
    converter(Some(24.0), 4.5).fine("current", "conv/in/+");
    let rests = "it rests on conv/in/(+ -) taking 6.2 A with 9 V on it";
    let said = converter(Some(9.0), 4.5);
    assert!(said.no("current", "conv/in/+", "it carries 6.2 A, and is good for 4.5 A").notes.iter().any(|n| n == rests));
    // Between two points a straight line would say too much.
    let said = converter(Some(16.0), 4.5);
    let f = said.of("current", "conv/in/+");
    assert!(f.held == Some(HANGS) && f.notes[0].starts_with("a fault, unless it is no more than 4.5 A: as it runs, it carries 3 A to 6.2 A"), "{}", show(f));
    assert!(f.notes.iter().any(|n| n == "conv/in/(+ -) takes 3 A to 6.2 A with 16 V on it"), "{}", show(f));
    converter(Some(16.0), 6.5).fine("current", "conv/in/+");
    converter(Some(16.0), 2.5).no("current", "conv/in/+", "it carries 3 A to 6.2 A");
    // Nobody says the volts: all of its curve may be so.
    converter(None, 2.0).no("current", "conv/in/+", "good for 2 A");
    assert_eq!(converter(None, 4.5).of("current", "conv/in/+").held, Some(HANGS));
    converter(None, 6.5).fine("current", "conv/in/+");
}

#[test]
fn a_setting_caps_both_ends_of_the_supply_curve() {
    for limit in [6.0, 11.0] {
        let mut b = supply(None, &[(85.0, 6.0), (264.0, 12.0)], 2.0);
        b.w.sources[1].most = None;
        b.set("psu/out", limit, None);
        b.core("p").size = Some(Size::Awg(18));
        let said = b.check();
        if limit == 6.0 {
            said.fine("protected", "p");
        } else {
            said.open("protected", "p", "6 to 11 A");
        }
    }
}

#[test]
fn an_overvoltage_does_not_hide_the_peak_inside_the_rated_range() {
    let mut b = Bench::default();
    b.port("bat", "out", "+ -");
    b.gives("bat/out/+ -", 11.1, 25.0).volts = Some(Volts(9.6, 12.6));
    b.port("motor", "in", "+ -");
    b.takes("motor/in/+ -", Some(Volts(4.5, 10.8)), None).curve = vec![(4.5, 0.0), (10.8, 37.0)];
    b.takes("motor/in/+ -", Some(Volts(4.5, 12.0)), Some(5.93)).peak = Some(37.0);
    for p in ["+", "-"] {
        b.wire(p, &format!("bat/out/{p}"), &format!("motor/in/{p}"), &awg(14, 200.0));
    }
    let said = b.check();
    said.no("power", "motor/in/(+ -)", "12.6 V");
    said.no("current", "bat/out/(+ -)", "37 A");
}
