//! What the two machines do not reach.
use crate::build::*;
use ink_claims::Verdict;
use ink_wiring::*;

/// A 24 V supply, `psu/(+ -)`, with 5 A that it stops at 6.
fn supply(volts: f64) -> Bench {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", volts, 5.0).trip = Some(6.0);
    b
}

fn lamp(b: &mut Bench, name: &str, volts: f64, amps: f64) {
    b.port(name, "in", "+ -");
    b.takes(&format!("{name}/in/+ -"), Some(Volts::of(volts)), Some(amps));
}

#[test]
fn a_source_rates_its_only_wired_terminal_on_each_pole() {
    let mut b = supply(24.0);
    lamp(&mut b, "lamp", 24.0, 6.0);
    b.port("psu", "extra", "");
    b.join("psu/out/+", "psu/extra", How::Copper, vec![]);
    b.wire("feed", "psu/extra", "lamp/in/+", &awg(16, 200.0));
    b.wire("back", "lamp/in/-", "psu/out/-", &awg(16, 200.0));
    let said = b.check();
    said.no("current", "psu/extra", "good for 5 A");
    said.no("current", "psu/out/-", "good for 5 A");
    said.no("current", "psu/out/(+ -)", "good for 5 A");
    b.w.loads[0].amps = Some(2.0);
    b.check().fine("current", "psu/extra");
    b.wire("parallel", "psu/out/+", "lamp/in/+", &awg(16, 200.0));
    let said = b.check();
    said.open("current", "psu/extra", "what its contacts carry");
    said.open("current", "psu/out", "what its contacts carry");
    said.fine("current", "psu/out/-");
}

#[test]
fn two_lamps_sharing_a_phase_draw_the_same_at_the_terminal_as_at_the_source() {
    let mut b = Bench::default();
    b.port("vfd", "main", "U V W");
    b.gives("vfd/main/U V W", 220.0, 11.0).ac = true;
    for (name, back) in [("left", "V"), ("right", "W")] {
        lamp(&mut b, name, 220.0, 6.0);
        let load = b.w.loads.last_mut().unwrap();
        load.ac = true;
        load.either_way = true;
        b.wire(name, "vfd/main/U", &format!("{name}/in/+"), &awg(12, 200.0));
        b.wire(back, &format!("vfd/main/{back}"), &format!("{name}/in/-"), &awg(12, 200.0));
    }
    let said = b.check();
    let phase = said.fine("current", "vfd/main/U");
    assert_eq!(phase.value, said.fine("current", "vfd/main/(U V W)").value);
    assert!((phase.value.unwrap() - 6.0 * 3f64.sqrt()).abs() < 1e-12);
    b.w.sources[0].amps = Some(10.0);
    let said = b.check();
    said.no("current", "vfd/main/U", "10.39 A");
    said.fine("current", "vfd/main/V");
    said.fine("current", "vfd/main/W");
}

#[test]
fn a_lamp_behind_its_resistor() {
    let fed = |ohms: Option<f64>| {
        let mut b = supply(24.0);
        lamp(&mut b, "lamp", 3.0, 0.02);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", ohms.map_or(How::Copper, How::Ohms), vec![]);
        b.wire("w1", "psu/out/+", "r/a", &awg(22, 200.0));
        b.wire("w2", "r/b", "lamp/in/+", &awg(22, 200.0));
        b.wire("w3", "lamp/in/-", "psu/out/-", &awg(22, 200.0));
        b.check()
    };
    fed(Some(1100.0)).fine("power", "lamp/in/(+ -)");
    fed(None).no("power", "lamp/in/(+ -)", "gives 24 V, and it takes 3 V");
    fed(Some(470.0)).no("power", "lamp/in/(+ -)", "A through 470 ohm in its way");
    // What a resistor passes is its protection.
    fed(Some(1100.0)).fine("protected", "w2");
}

#[test]
fn one_heater_behind_a_resistor() {
    let heater = |volts, ohms| {
        let mut b = supply(24.);
        b.port("heater", "in", "+ -");
        b.takes("heater/in/+ -", Some(volts), Some(1.)).load = Some(LoadKind::Resistive);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(ohms), vec![]);
        for (name, from, to) in [("a", "psu/out/+", "r/a"), ("b", "r/b", "heater/in/+"), ("c", "heater/in/-", "psu/out/-")] {
            b.wire(name, from, to, &awg(14, 100.));
        }
        b.check()
    };
    let pin = "heater/in/(+ -)";
    heater(Volts::of(12.), 1.).no("power", pin, "22.15 V");
    heater(Volts::of(24.), 100.).no("power", pin, "4.65 V");
    heater(Volts::of(12.), 100.).unless("power", pin, "2.57 V");
    heater(Volts(11., 13.), 100.).no("power", pin, "2.38 to 2.76 V");
    heater(Volts(11., 13.), 1.).no("power", pin, "11 to 13 V");
    heater(Volts(11., 13.), 12.).fine("power", pin);
    heater(Volts::of(12.), 12.).fine("power", pin);
}

/// A camera on a USB cable. Idle, it gets all that the port gives, whatever the cable loses under load.
#[test]
fn a_port_too_high_behind_its_cable() {
    let fed = |port: Volts, ohms: f64| {
        let mut b = supply(5.);
        b.w.sources[0].volts = Some(port);
        lamp(&mut b, "cam", 5., 0.7);
        b.w.loads[0].volts = Some(Volts(4.75, 5.25));
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(ohms), vec![]);
        for (name, from, to) in [("a", "psu/out/+", "r/a"), ("b", "r/b", "cam/in/+"), ("c", "cam/in/-", "psu/out/-")] {
            b.wire(name, from, to, &awg(20, 10.));
        }
        b
    };
    let (pin, high) = ("cam/in/(+ -)", Volts(5.3, 5.5));
    fed(high, 0.3).check().no("power", pin, "still 5.29 V at its own full draw");
    fed(high, 0.5).check().unless("power", pin, "up to 5.5 V");
    // Enough to hold the current of a lamp. A camera draws what it likes: more ohms are no way out of the fault.
    fed(high, 0.75).check().unless("power", pin, "unless current drives it, as it does an LED, or it always draws enough");
    // A lamp is not told to take a source that its resistor leaves nothing of.
    let mut led = fed(Volts::of(24.), 657.);
    (led.w.loads[0].volts, led.w.loads[0].amps) = (Some(Volts(1.8, 2.4)), Some(0.02));
    // At 1.8 V the midpoint choice of 1095 ohm would allow 20.27 mA, above the 20 mA rating.
    assert!(led.check().no("power", pin, "10.86 V").notes[1].contains("an LED, a resistor of 1110 ohm or more. Otherwise use"));
    led.w.loads[0].amps = Some(0.017);
    assert!(led.check().of("power", pin).notes[1].contains("1305.883 ohm"));
    fed(Volts(4.75, 5.5), 0.5).check().unless("power", pin, "may also get less than 4.75 V");
    fed(Volts(5.15, 5.25), 0.5).check().fine("power", pin);
    fed(Volts(4.75, 5.), 0.5).check().open("power", pin, "may get less than 4.75 V");
    // A coil on the same volts always draws.
    let mut coil = fed(high, 0.5);
    coil.w.loads[0].load = Some(LoadKind::Coil);
    coil.check().fine("power", pin);
    // Another load behind the same resistance can hold the volts down where the camera alone cannot. What it typically draws says nothing of the
    // camera's own.
    let shared = |ohms, amps| {
        let mut b = fed(high, ohms);
        b.w.loads[0].amps = Some(amps);
        lamp(&mut b, "too", 5., 0.5);
        b.w.loads[1].volts = Some(Volts(3., 6.));
        b.w.loads[1].typical = Some(("Acme".into(), None));
        b.wire("d", "r/b", "too/in/+", &awg(20, 10.));
        b.wire("e", "too/in/-", "psu/out/-", &awg(20, 10.));
        b
    };
    shared(0.345, 0.7).check().unless("power", pin, "unless the loads that share its resistance together always draw enough");
    shared(0.36, 0.3).check().no("power", pin, "5.39 V at its own full draw");
    // No advice leads from one fault into the other.
    fed(high, 20.).check().no("power", pin, "and give it a source of at most 5.25 V");
    let mut board = fed(Volts::of(6.), 0.3);
    board.w.loads[0].volts = Some(Volts::of(5.));
    board.check().no("power", pin, "Otherwise use a source of at most 5.5 V");
    board.w.joins[0].how = How::Ohms(1.45);
    board.check().fine("power", pin);
    assert!(board.check().of("power", pin).notes[0].contains("up to 6 V while it draws little"));
}

/// What a minus rail's load draws comes back through the common against the plus rail's, and lifts it: V = 12 + r (minus - plus).
#[test]
fn two_rails_on_one_return() {
    let wide = Volts(8., 16.);
    // Of the ohms in the common, or of 3 m of thin wire there (0.40 ohm cold, 0.49 warm).
    let rails = |given: f64, ohms: Option<f64>, plus: (Volts, f64), minus: (Volts, f64)| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ 0 -");
        b.gives("psu/out/+ 0", given, 5.);
        b.gives("psu/out/0 -", given, 5.);
        b.port("g", "", "a b");
        b.join("g/a", "g/b", ohms.map_or(How::Copper, How::Ohms), vec![]);
        for (name, (volts, amps)) in [("p", plus), ("n", minus)] {
            b.port(name, "in", "+ -");
            b.takes(&format!("{name}/in/+ -"), Some(volts), Some(amps));
        }
        for (name, from, to) in [("a", "psu/out/+", "p/in/+"), ("b", "p/in/-", "g/a"), ("d", "g/a", "n/in/+"), ("e", "n/in/-", "psu/out/-")] {
            b.wire(name, from, to, &awg(16, 10.));
        }
        b.wire("c", "g/b", "psu/out/0", &if ohms.is_some() { awg(16, 10.) } else { awg(26, 3000.) });
        b
    };
    let (p, n, tight) = ("p/in/(+ -)", "n/in/(+ -)", Volts(11., 12.4));
    // Whichever of the two draws little.
    let light = rails(12., Some(0.5), (tight, 0.05), (wide, 2.));
    light.check().unless("power", p, "up to 13 V reach it while it draws little because the shared return carries the 2 A of n/in/(+ -)");
    light.check().fine("power", n);
    same_in_any_order(&light.w, &[]);
    // Of many on the other rail it names the two that add the most.
    let mut many = light.w.clone();
    for (amps, name) in [(0.1, "x"), (0.7, "y"), (0.2, "z")] {
        let from = many.pins.len();
        many.pins.extend(["+", "-"].map(|p| PinAt { name: format!("{name}/in/{p}"), port: format!("{name}/in"), part: name.into(), ..PinAt::default() }));
        many.loads.push(Load { pins: vec![from, from + 1], volts: Some(wide), amps: Some(amps), ..Load::default() });
        for (k, on) in ["g/a", "psu/out/-"].into_iter().enumerate() {
            many.cores.push(Core { wire: format!("{name}{k}"), ends: [Some(from + k), Some(light.pin(on))], ..awg(16, 10.) });
        }
    }
    let many = Bench { w: many };
    many.check().unless("power", p, "up to 13.5 V reach it while it draws little because the shared return carries the 2 A of n/in/(+ -), the 0.7 A of y/in/(+ -) and less from 2 more in the opposite direction");
    same_in_any_order(&many.w, &[]);
    rails(12., Some(0.5), (wide, 2.), (tight, 0.05)).check().unless("power", n, "up to 13 V");
    rails(12., Some(0.5), (Volts(11., 13.1), 0.05), (wide, 2.)).check().fine("power", p);
    // At 2 A the 10 mm common wire adds another 0.326 mV beyond the resistor's 1 V.
    light.check().unless("power", p, "").notes[1].find("a source of at most 11.399 V").expect("allow for the common wire");
    rails(11.399, Some(0.5), (tight, 0.05), (wide, 2.)).check().fine("power", p);
    rails(11.4, Some(0.5), (tight, 0.05), (wide, 2.)).check().unless("power", p, "up to 12.4003");
    let high_voltage = rails(120., Some(0.4), (Volts(110., 120.2), 1.), (Volts(100., 140.), 1.)).check();
    let over = high_voltage.unless("power", p, "up to 120.4001");
    assert!(over.notes[0].contains("at most 120.2 V") && over.notes[1].contains("at most 119.799 V"), "{over:?}");
    rails(12., Some(0.), (tight, 0.05), (wide, 2.)).check().fine("power", p);
    // Of the wire alone it is sure where all at full draw leave it too high, not where its own draw holds it down or the other's is typical.
    let wire = |plus, minus| rails(12., None, (tight, plus), (wide, minus));
    wire(0.1, 2.).check().no("power", p, "12.75 V reach it with all at full draw");
    wire(1.8, 2.).check().unless("power", p, "up to 12.99 V");
    let mut typical = wire(0.1, 2.);
    typical.w.loads[1].typical = Some(("Acme".into(), None));
    typical.check().unless("power", p, "based on Acme's typical 2 A");
    // Too little stays a fault: 12 - 0.402 x 4 + 0.495 x 1, its own share cold and the other's warm.
    wire(4., 1.).check().no("power", p, "10.89 V of psu/out/(+ 0)'s 12 V reach it");
    // The rail is too high by itself, and higher still for that.
    let high = rails(12.6, Some(0.5), (tight, 1.), (wide, 1.)).check();
    let lifted = high.unless("power", p, "up to 12.6 V").notes.last().expect("what lifts it");
    assert!(lifted.contains("up to 13.1 V") && lifted.contains("a source of at most 11.899 V"), "{lifted}");
    let advice = &high.of("power", p).notes;
    assert!(!advice.concat().contains("a source of at most 12.4 V"), "{advice:?}");
    rails(11.899, Some(0.5), (tight, 1.), (wide, 1.)).check().fine("power", p);
    rails(11.9, Some(0.5), (tight, 1.), (wide, 1.)).check().unless("power", p, "up to 12.4001");
    // A coil always draws.
    let mut coil = rails(12., Some(0.5), (tight, 1.8), (wide, 2.));
    coil.w.loads[0].load = Some(LoadKind::Coil);
    coil.check().fine("power", p);
}

/// The source it proposes is one the load can run on, at the source's own terminals and not at a tap.
#[test]
fn a_source_for_a_lifted_load() {
    // The plus load behind `own` ohms and, with `beside`, on a tap.
    let rails = |given: f64, common: f64, own: f64, beside: Option<f64>, plus: (Volts, f64), minus: f64| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ 0 -");
        b.gives("psu/out/+ 0", given, 5.);
        b.gives("psu/out/0 -", given, 5.);
        for (name, volts, amps) in [("p", plus.0, plus.1), ("n", Volts(8., 28.), minus)] {
            b.port(name, "in", "+ -");
            b.takes(&format!("{name}/in/+ -"), Some(volts), Some(amps));
        }
        for (name, ohms) in [("g", Some(common)), ("r", Some(own)), ("q", beside)] {
            b.port(name, "", "a b");
            ohms.into_iter().for_each(|ohms| b.join(&format!("{name}/a"), &format!("{name}/b"), How::Ohms(ohms), vec![]));
        }
        for (name, from, to) in [
            ("a", "psu/out/+", "r/a"),
            ("b", "r/b", "p/in/+"),
            ("c", "p/in/-", "g/a"),
            ("d", "g/a", "n/in/+"),
            ("e", "n/in/-", "psu/out/-"),
            ("f", "g/b", "psu/out/0"),
            ("h", "r/b", "q/a"),
            ("i", "q/b", "g/a"),
        ] {
            b.wire(name, from, to, &awg(10, 10.));
        }
        b.check()
    };
    let (p, tight) = ("p/in/(+ -)", Volts(11., 12.4));
    // At 1.8 A it loses 0.9 V: 11.399 V would leave it 10.5 V.
    let change = |said: &Said| said.unless("power", p, "").notes[1].clone();
    assert!(!change(&rails(12., 0.5, 0., None, (tight, 1.8), 2.)).contains("a source of"));
    assert!(change(&rails(12., 0.5, 0., None, (tight, 0.7), 2.)).contains("a source of at most 11.399 V"));
    // Between two resistors of 10 ohm: (24 + 0.5 x 3.5) x 10 / 20.5 = 12.561 V.
    let tap = |given| rails(given, 0.5, 10., Some(10.), (tight, 0.01), 3.5);
    let lifted = tap(24.);
    let says = lifted.unless("power", p, "up to 12.56 V");
    assert!(says.notes[0].contains("psu/out/(+ 0) gives 24 V") && says.notes[1].contains("a source of at most 23.66"), "{says:?}");
    tap(23.66).fine("power", p);
    // A lamp whose resistor suits it is told of no source.
    let lamp = rails(12., 0.02, 520., None, (Volts::of(2.), 0.02), 2.);
    let lamp = lamp.fine("power", p);
    assert!(lamp.notes[1].contains("up to 12.04 V") && !lamp.notes.concat().contains("a source of"), "{lamp:?}");
    // A 2 A return through 1 ohm lifts the same lamp to (14 - 2) / 521 = 23 mA.
    let hot = rails(12., 1., 520., None, (Volts::of(2.), 0.02), 2.);
    let fault = hot.unless("power", p, "shared return");
    let advice = fault.notes.concat();
    let ohms = advice.split_once("a resistor of ").unwrap().1.split_once(" ohm").unwrap().0.parse::<f64>().unwrap();
    assert!(ohms > 600. && ohms < 601. && advice.contains("23.03 mA"), "{fault:?}");
    rails(12., 1., ohms, None, (Volts::of(2.), 0.02), 2.).fine("power", p);
    let too_high = rails(12., 1., 360., None, (Volts::of(2.), 0.02), 2.);
    let advice = too_high.no("power", p, "shared return").notes.concat();
    assert!(advice.contains("a resistor of 600.") && !advice.contains("a resistor of 500 "), "{advice}");
    // Changing the series resistor changes the tap itself. Replacing 270 ohm by 100
    // would raise the peak lamp current from 24 mA to nearly 99 mA.
    for r in [270., 100.] {
        let divided = rails(12., 1., r, Some(100.), (Volts::of(2.), 0.02), 2.);
        let fault = if r == 270. { divided.unless("power", p, "24.28 mA") } else { divided.no("power", p, "shared return") };
        let notes = fault.notes.concat();
        assert!(notes.contains("recalculate the peak load current") && !notes.contains("a resistor of "), "{fault:?}");
    }
}

/// What a converter takes goes by what is on it: it is not at its full draw while that is idle.
#[test]
fn a_converters_own_ground_lead() {
    let mut b = supply(24.);
    b.port("reg", "in", "+ -");
    b.port("reg", "out", "+ -");
    b.takes("reg/in/+ -", Some(Volts(9., 24.2)), Some(2.));
    let on = powered(&b.pins("reg/in/+ -"));
    b.gives("reg/out/+ -", 5.2, 5.).when = vec![on];
    b.join("reg/in/-", "reg/out/-", How::Copper, vec![]);
    lamp(&mut b, "cam", 5., 0.1);
    b.w.loads[1].volts = Some(Volts(4.75, 5.25));
    for (name, from, to, mm) in
        [("a", "psu/out/+", "reg/in/+", 10.), ("b", "reg/in/-", "psu/out/-", 3000.), ("c", "reg/out/+", "cam/in/+", 10.), ("d", "cam/in/-", "psu/out/-", 10.)]
    {
        b.wire(name, from, to, &awg(22, mm));
    }
    b.check().fine("power", "cam/in/(+ -)");
    b.check().fine("power", "reg/in/(+ -)");
}

/// A Pi on a board's 5 V that returns to the supply takes its 3 A out of the board's own lead home, but only while it draws them.
#[test]
fn a_return_carries_more_while_an_opposing_draw_is_idle() {
    let board = |input: f64, motor: f64, bears: f64| {
        let mut b = supply(24.);
        b.w.sources[0].trip = Some(30.);
        for port in ["logic", "motor", "out"] {
            b.port("brd", port, "+ -");
        }
        b.takes("brd/logic/+ -", Some(Volts(15., 28.)), Some(input));
        b.takes("brd/motor/+ -", Some(Volts(12., 60.)), Some(motor));
        let on = powered(&b.pins("brd/logic/+ -"));
        b.gives("brd/out/+ -", 5., 8.).when = vec![on];
        b.join("brd/logic/-", "brd/motor/-", How::Copper, vec![]);
        b.join("brd/logic/-", "brd/out/-", How::Copper, vec![]);
        b.port("pi", "in", "+ -");
        b.takes("pi/in/+ -", Some(Volts(4.75, 5.25)), Some(3.));
        for (name, from, to) in [("a", "psu/out/+", "brd/logic/+"), ("m", "psu/out/+", "brd/motor/+"), ("p", "brd/out/+", "pi/in/+"), ("q", "pi/in/-", "psu/out/-")] {
            b.wire(name, from, to, &awg(10, 10.));
        }
        b.wire("home", "brd/logic/-", "psu/out/-", &Core { amps: Some((bears, 30.)), ..awg(16, 100.) });
        b
    };
    let pi = "pi/in/(+ -)";
    let twelve = board(12., 0., 10.);
    let said = twelve.check();
    let f = said.unless("current", "home", "unless pi/in/(+ -) always draws enough: its current runs against the rest, and while it draws little up to 12 A go through here");
    assert!(f.value == Some(12.) && f.notes[0].contains("it carries 9 A"), "{f:?}");
    same_in_any_order(&twelve.w, &[]);
    board(12., 0., 12.).check().fine("current", "home");
    // Without the Pi's 3 A in the sum it is a fault whatever the Pi does.
    board(14., 0., 10.).check().no("current", "home", "it carries 11 A");
    // A heater on that 5 V draws as long as the board has power.
    let mut heater = board(12., 0., 10.);
    heater.w.loads[2].load = Some(LoadKind::Resistive);
    heater.check().fine("current", "home");
    // The other way round: the motors may stop, but the 5 V for 3 A takes 15 W, 0.625 A of the 24 V, whatever else is idle.
    board(0.8, 1.2, 2.4).check().fine("current", "home");
    let said = board(0.8, 1.2, 2.3).check();
    let f = said.unless("current", "home", "up to 2.38 A");
    assert!((f.value.unwrap() - 2.375).abs() < 1e-9 && !f.notes[0].contains(&format!("unless {pi}")), "{f:?}");
}

/// A board's motor input draws whatever its 5 V does, through the 0 V they share: 5.1 V + 6.5 A x 0.04 ohm.
#[test]
fn a_boards_motor_input_lifts_its_5_v() {
    // The 5 V is made of input `of`. The Pi on it returns to the supply.
    let board = |motor: Option<f64>, of: &str| {
        let mut b = supply(24.);
        b.w.sources[0].trip = Some(15.);
        for port in ["logic", "motor", "out"] {
            b.port("brd", port, "+ -");
        }
        b.takes("brd/logic/+ -", Some(Volts(15., 28.)), Some(0.5));
        b.takes("brd/motor/+ -", Some(Volts(12., 60.)), motor);
        let on = powered(&b.pins(of));
        b.gives("brd/out/+ -", 5.1, 8.).when = vec![on];
        b.join("brd/logic/-", "brd/motor/-", How::Copper, vec![]);
        b.join("brd/logic/-", "brd/out/-", How::Copper, vec![]);
        b.port("pi", "in", "+ -");
        b.takes("pi/in/+ -", Some(Volts(4.75, 5.25)), Some(0.3));
        for (name, from, to) in [("a", "psu/out/+", "brd/logic/+"), ("m", "psu/out/+", "brd/motor/+"), ("p", "brd/out/+", "pi/in/+"), ("q", "pi/in/-", "psu/out/-")] {
            b.wire(name, from, to, &awg(10, 10.));
        }
        // 0.04 ohm at the 80 degC of its insulation.
        b.wire("home", "brd/logic/-", "psu/out/-", &Core { ohm_per_m: Some(0.04 / 1.2358), ..awg(10, 1000.) });
        b
    };
    let (pi, logic) = ("pi/in/(+ -)", "brd/logic/+ -");
    let lifted = board(Some(6.5), logic);
    let said = lifted.check();
    let says = said.unless("power", pi, "up to 5.36 V reach it while it draws little because the shared return carries the 6.5 A of brd/motor/(+ -)");
    // 5.25 - (6.5 + 0.5) x 0.04: the logic input draws through that lead too.
    // The grounds are one inside the board, so a second lead home for the motors only halves it. (Returned to the board: below.)
    assert!(says.notes[1].contains("to the part that gives brd/out/(+ -), or reduce"), "{says:?}");
    assert!(says.notes[1].contains("a source of at most 4.97 V") && says.left_out[0].contains("the draw of brd/logic/(+ -)"), "{says:?}");
    same_in_any_order(&lifted.w, &[]);
    // 4.77 V would do for the Pi with 0.05 V lost on its own way, but not once the motors stop.
    let mut far = board(Some(11.5), logic);
    far.w.loads[2].amps = Some(1.3);
    assert!(!far.check().unless("power", pi, "up to 5.56 V").notes[1].contains("a source of"));
    board(Some(3.), logic).check().fine("power", pi);
    // Nobody says what the motors draw: a question, where what the supply can give would be too much.
    let mut unsaid = board(None, logic);
    unsaid.check().open("power", pi, "nothing says what brd/motor/(+ -) draws");
    // Beside a stated heater they add to what is told. Behind a resistor of 1 kohm nobody need state a draw: 24 mA at the most.
    let beside = |motor, amps, ohms| {
        let mut b = board(motor, logic);
        b.port("r", "", "a b");
        b.port("aux", "in", "+ -");
        b.takes("aux/in/+ -", None, amps);
        b.join("r/a", "r/b", How::Ohms(ohms), vec![]);
        for (name, from, to) in [("x", "psu/out/+", "r/a"), ("y", "r/b", "aux/in/+"), ("z", "aux/in/-", "brd/logic/-")] {
            b.wire(name, from, to, &awg(10, 10.));
        }
        b.check()
    };
    beside(None, Some(6.5), 0.).unless("power", pi, "in the opposite direction, and more may reach it: nothing says what brd/motor/(+ -) draws");
    beside(Some(1.), None, 1000.).fine("power", pi);
    beside(Some(1.), None, 5.).open("power", pi, "nothing says what aux/in/(+ -) draws");
    unsaid.w.sources[0].trip = Some(3.);
    unsaid.w.sources[0].amps = Some(3.);
    unsaid.check().fine("power", pi);
    // Made of the motor input itself, that draw goes with the Pi's own.
    is(board(Some(6.5), "brd/motor/+ -").check().fine("power", pi), NO_FAULT, "whether the draw of brd/motor/(+ -)");
    // Returned to the board, or the motors on only while the logic is off.
    let mut home = board(Some(6.5), logic);
    home.core("q").ends[1] = Some(home.pin("brd/out/-"));
    home.check().fine("power", pi);
    let mut apart = board(Some(6.5), logic);
    apart.port("k", "", "a b");
    let off = Condition::Unpowered(apart.pins(logic));
    apart.join("k/a", "k/b", How::Copper, vec![off]);
    let motor = apart.pin("brd/motor/+");
    apart.core("m").ends[1] = Some(apart.pin("k/a"));
    apart.w.cores.push(Core { wire: "m2".into(), ends: [Some(apart.pin("k/b")), Some(motor)], ..awg(10, 10.) });
    apart.check().fine("power", pi);
}

#[test]
fn a_bleeder_after_a_shunt() {
    let mut b = supply(24.0);
    lamp(&mut b, "lamp", 24.0, 4.0);
    for (name, r) in [("sh", 0.001), ("bleed", 1000.0)] {
        b.port(name, "", "a b");
        b.join(&format!("{name}/a"), &format!("{name}/b"), How::Ohms(r), vec![]);
    }
    let wire = awg(12, 200.0);
    b.wire("in", "psu/out/+", "sh/a", &wire);
    b.wire("lamp", "sh/b", "lamp/in/+", &wire);
    b.wire("back", "lamp/in/-", "psu/out/-", &wire);
    b.wire("tap", "sh/b", "bleed/a", &wire);
    b.wire("return", "bleed/b", "psu/out/-", &wire);
    b.port("aux", "out", "+ -");
    b.gives("aux/out/+ -", 5.0, 1.0);
    b.wire("common", "aux/out/-", "psu/out/-", &wire);
    let said = b.check();
    said.fine("power", "lamp/in/(+ -)");
    assert_eq!(said.fine("current", "lamp").value, Some(4.0));
    let total = said.fine("current", "in").value.unwrap();
    assert!(total > 4.023 && total < 4.025);
    // The setting can exceed a winding rating even if the shunt may limit the draw.
    b.w.loads[0].volts = None;
    b.set("lamp", 5.0, None);
    b.check().unless("current", "lamp/in/(+ -)", "may drive 5 A");
    b.w.sets.clear();
    b.w.loads[0].volts = Some(Volts::of(24.0));
    // The second resistor can take most of the voltage too.
    b.w.joins[0].how = How::Ohms(1000.0);
    b.check().no("power", "lamp/in/(+ -)", "leave it");
    // With a light 12 V load this same divider is right.
    b.w.loads[0].volts = Some(Volts::of(12.0));
    b.w.loads[0].amps = Some(0.0001);
    b.check().fine("power", "lamp/in/(+ -)");
}

#[test]
fn plus_and_minus_swapped_and_shorted() {
    let mut b = supply(24.0);
    lamp(&mut b, "fan", 24.0, 0.2);
    b.wire("w1", "psu/out/+", "fan/in/-", &awg(22, 200.0));
    b.wire("w2", "psu/out/-", "fan/in/+", &awg(22, 200.0));
    let said = b.check();
    let fault = said.no("power", "fan/in/(+ -)", "+ and - are swapped");
    assert!(fault.notes.iter().any(|n| n.starts_with("change: swap the two wires")));
    b.wire("w3", "fan/in/+", "fan/in/-", &awg(22, 20.0));
    b.check().no("power", "psu/out/(+ -)", "a short");
}

#[test]
fn a_cutoff_cannot_fix_reversed_polarity() {
    let mut b = supply(11.1);
    b.w.sources[0].volts = Some(Volts(9.6, 12.6));
    lamp(&mut b, "fan", 12., 0.2);
    b.w.loads[0].volts = Some(Volts(10., 14.));
    b.takes("fan/in/+ -", Some(Volts(22., 28.)), Some(0.1));
    b.wire("p", "psu/out/+", "fan/in/-", &awg(22, 200.0));
    b.wire("m", "psu/out/-", "fan/in/+", &awg(22, 200.0));
    b.check().no("power", "fan/in/(+ -)", "+ and - are swapped");
    b.w.sources[0].pins.reverse();
    b.check().unless("power", "fan/in/(+ -)", "cut-off");
}

#[test]
fn warm_copper_with_one_peak() {
    let mut b = supply(24.);
    b.w.sources[0].amps = Some(10.);
    lamp(&mut b, "pump", 24., 6.);
    b.w.loads[0].peak = Some(9.);
    for pin in ["+", "-"] {
        b.wire(pin, &format!("psu/out/{pin}"), &format!("pump/in/{pin}"), &awg(16, 9000.));
    }
    let on = "pump/in/(+ -)";
    // 18 m at 13.174 mΩ/m give 22.58 V running cold and 21.36 V at 80 °C and 9 A.
    is(b.check().of("power", on), NOT_SAID, "21.36 V");
    b.w.loads[0].typical_peak = true;
    is(b.check().of("power", on), NOT_SAID, "typical peak of 9 A");
    for c in &mut b.w.cores {
        c.length_mm = Some(5000.);
    }
    assert!(show(b.check().fine("power", on)).contains("typical peak of 9 A"));
    b.w.loads[0].typical_peak = false;
    assert!(!show(b.check().fine("power", on)).contains("typical"));
    for c in &mut b.w.cores {
        c.length_mm = Some(7000.);
        c.insulation_c = Some(200.);
    }
    // At 90 °C it would still see 21.88 V. The actual insulation limit is higher.
    is(b.check().of("power", on), NOT_SAID, "one load at its peak");
    b.w.loads[0].peak = None;
    b.check().fine("power", on);
}

#[test]
fn a_peak_on_a_shared_pair_is_counted_once_along_the_path() {
    let mut b = supply(24.);
    b.port("tap", "", "+ -");
    for name in ["a", "b"] {
        lamp(&mut b, name, 24., 1.);
        b.w.loads.last_mut().unwrap().peak = Some(3.);
        for pin in ["+", "-"] {
            b.join(&format!("tap/{pin}"), &format!("{name}/in/{pin}"), How::Copper, vec![]);
        }
    }
    for pin in ["+", "-"] {
        b.wire(pin, &format!("psu/out/{pin}"), &format!("tap/{pin}"), &Core { ohm_per_m: Some(0.2), ..awg(16, 1000.) });
    }
    // 4 A with either peak drop 1.98 V. Two simultaneous peaks would drop 2.97 V.
    b.check().fine("power", "a/in/(+ -)");
    b.w.loads[1].peak = Some(4.);
    // The same peak on both legs drops 2.47 V, though either leg alone would leave enough.
    is(b.check().of("power", "a/in/(+ -)"), NOT_SAID, "21.53 V");
}

#[test]
fn volts_lost_on_a_long_thin_wire() {
    let mut b = supply(24.0);
    lamp(&mut b, "pump", 24.0, 2.5);
    b.wire("w1", "psu/out/+", "pump/in/+", &awg(22, 20000.0));
    b.wire("w2", "psu/out/-", "pump/in/-", &awg(22, 20000.0));
    // By hand: 53 mohm a metre, 40 m, 2.5 A, 5.3 V cold.
    let said = b.check();
    let f = said.no("power", "pump/in/(+ -)", "thicker or shorter wires");
    assert!((f.value.unwrap() - 24.0 + 5.3).abs() < 1.6, "{}", show(f));
    b.w.loads[0].typical = Some(("Maker".into(), None));
    b.check().unless("power", "pump/in/(+ -)", "Maker's typical 2.5 A");
    b.w.loads[0].typical = None;
    // One of the two alone loses too much, whatever the other does; short, it settles nothing.
    b.core("w1").length_mm = None;
    b.check().no("power", "pump/in/(+ -)", "2.65 V are lost");
    b.core("w2").length_mm = Some(200.0);
    b.check().open("power", "pump/in/(+ -)", "the ohms of wire w1 are not known");
}

/// Two supplies on one line, and two in a row.
#[test]
fn two_supplies() {
    let two = |from: &str, to: &str, shared: bool| {
        let mut b = supply(24.0);
        b.port("usb", "out", "+ -");
        b.gives("usb/out/+ -", 5.0, 1.0);
        b.w.sources.iter_mut().for_each(|s| s.shared = shared);
        b.wire("w1", from, to, &awg(22, 200.0));
        b.check()
    };
    two("psu/out/+", "usb/out/+", false).no("power", "psu/out/(+ -)", "two sources meet");
    two("psu/out/+", "usb/out/+", true).fine("power", "psu/out/(+ -)");
    two("psu/out/-", "usb/out/-", false).fine("power", "psu/out/(+ -)");
    two("psu/out/-", "usb/out/+", false).fine("power", "psu/out/(+ -)");
}

#[test]
fn a_thin_wire_with_no_rating_still_dissipates_heat() {
    let mut b = Bench::default();
    b.port("psu", "out", "+ -");
    b.gives("psu/out/+ -", 12., 30.);
    lamp(&mut b, "lamp", 12., 25.);
    b.wire("feed", "psu/out/+", "lamp/in/+", &mm2(0.14, 300.));
    b.wire("back", "psu/out/-", "lamp/in/-", &mm2(6., 300.));
    let said = b.check();
    assert_eq!(said.open("current", "feed", "77 W").held, Some(NOT_SAID));
    b.core("feed").amps = Some((30., 30.));
    assert!(!show(b.check().fine("current", "feed")).contains("heat"));
    b.core("feed").amps = None;
    b.core("feed").ohm_per_m = Some(0.016);
    b.check().open("current", "feed", "10 W");
    b.core("feed").ohm_per_m = Some(0.008);
    b.check().open("current", "feed", "5 W");
    b.w.loads[0].amps = Some(24.);
    assert!(!show(b.check().of("current", "feed")).contains("heat"));
    b.w.loads[0].amps = None;
    b.w.loads[0].peak = Some(30.);
    assert!(!show(b.check().of("current", "feed")).contains("heat"));
}

/// A return that goes two ways divides by their ohms, and is an estimate: nobody knows what the contacts add.
#[test]
fn a_return_side_by_side() {
    let mut b = supply(24.0);
    lamp(&mut b, "bed", 24.0, 4.0);
    b.wire("w1", "psu/out/+", "bed/in/+", &awg(16, 500.0));
    b.wire("w2", "psu/out/-", "bed/in/-", &awg(22, 500.0));
    b.wire("w3", "psu/out/-", "bed/in/-", &awg(22, 1500.0));
    let said = b.check();
    let (near, far) = (said.fine("current", "w2").value.unwrap(), said.fine("current", "w3").value.unwrap());
    assert!((near - 3.0).abs() < 1e-6 && (far - 1.0).abs() < 1e-6, "{near} {far}");
    is(said.of("current", "w2"), NO_FAULT, "divide by the ohms of their wires");
    b.core("w3").length_mm = None;
    b.check().open("current", "w2", "divide between ways side by side");
    b.w.sources[0].amps = Some(30.0);
    b.w.sources[0].trip = Some(36.0);
    b.w.loads[0].amps = Some(12.0);
    let said = b.check();
    for wire in ["w2", "w3"] {
        said.unless("current", wire, "0 A to 12 A");
        said.open("protected", wire, "divides between ways");
    }
}

/// A relay that cuts its own coil buzzes, and that is told, by its name and how it goes.
#[test]
fn a_relay_that_never_rests() {
    let mut b = supply(24.0);
    b.port("k", "coil", "a1 a2");
    b.takes("k/coil/a1 a2", Some(Volts::of(24.0)), Some(0.05));
    b.port("k", "nc", "1 2");
    let coil = b.pin("k/coil/a1");
    let s = b.signal("k/coil/a1", Way::In);
    (s.volts, s.undriven) = (Some(Volts::of(24.0)), Some(Level::Low));
    b.join("k/nc/1", "k/nc/2", How::Copper, vec![Condition::Low(coil)]);
    b.wire("w1", "psu/out/+", "k/nc/1", &awg(22, 200.0));
    b.wire("w2", "k/nc/2", "k/coil/a1", &awg(22, 200.0));
    b.wire("w3", "k/coil/a2", "psu/out/-", &awg(22, 200.0));
    let said = b.check();
    let f = said.of("rest", "k/coil/a1");
    let says = "a fault, unless it is meant: switched on the machine never comes to rest: k/coil/a1 goes high, k/coil/a1 goes low, and round again without end";
    assert!(f.held == Some(HANGS) && f.notes[0] == says, "{}", show(f));
    said.open("power", "k/coil/(a1 a2)", "as it runs: the machine never comes to rest there");
}

/// A contactor of 24 V with a make contact, `1 2`, a break contact, `3 4`, and one that holds it in, `5 6`.
fn contactor(b: &mut Bench, name: &str) {
    b.port(name, "coil", "a1 a2");
    b.takes(&format!("{name}/coil/a1 a2"), Some(Volts::of(24.0)), Some(0.1)).either_way = true;
    b.port(name, "c", "1 2 3 4 5 6");
    let coil = b.pins(&format!("{name}/coil/a1 a2"));
    for (from, to, when) in [("1", "2", powered(&coil)), ("3", "4", Condition::Unpowered(coil.clone())), ("5", "6", powered(&coil))] {
        b.join(&format!("{name}/c/{from}"), &format!("{name}/c/{to}"), How::Copper, vec![when]);
    }
}

#[test]
fn a_make_and_a_break_contact() {
    let mut b = supply(24.0);
    contactor(&mut b, "k");
    b.port("s", "c", "1 2");
    b.states("s", &["on", "off"]);
    b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
    lamp(&mut b, "runs", 24.0, 0.1);
    lamp(&mut b, "stopped", 24.0, 0.1);
    for (name, from, to) in [
        ("1", "psu/out/+", "s/c/1"),
        ("2", "s/c/2", "k/coil/a1"),
        ("3", "k/coil/a2", "psu/out/-"),
        ("4", "psu/out/+", "k/c/1"),
        ("5", "psu/out/+", "k/c/3"),
        ("6", "k/c/2", "runs/in/+"),
        ("7", "k/c/4", "stopped/in/+"),
        ("8", "runs/in/-", "psu/out/-"),
        ("9", "stopped/in/-", "psu/out/-"),
    ] {
        b.wire(name, from, to, &awg(20, 200.0));
    }
    let said = b.check();
    said.fine("power", "runs/in/(+ -)");
    said.fine("power", "stopped/in/(+ -)");
    is(&unpowered(&b.w, "runs", &state("s", "off")), NO_FAULT, "");
    b.w.states = state("s", "off");
    let said = b.check();
    said.fine("power", "stopped/in/(+ -)");
    said.fine("power", "runs/in/(+ -)");
    same_in_any_order(&b.w, &[]);
}

/// Forward and reverse, each contactor's coil through the other's break contact, called for by a switch each, or by a button and
/// held in.
fn interlock(forward: &str, reverse: &str, held: bool) -> Bench {
    let mut b = supply(24.0);
    lamp(&mut b, "m", 24.0, 1.0);
    b.port("stop", "c", "1 2");
    b.states("stop", &["released", "pressed"]);
    b.join("stop/c/1", "stop/c/2", How::Copper, vec![Condition::State { part: "stop".into(), state: "released".into() }]);
    let red = awg(20, 200.0);
    b.wire("feed", "psu/out/+", "stop/c/1", &red);
    b.wire("back", "m/in/-", "psu/out/-", &red);
    for (k, s, at) in [("k1", "s1", forward), ("k2", "s2", reverse)] {
        contactor(&mut b, k);
        b.port(s, "c", "1 2");
        b.states(s, &["on", "off"]);
        b.join(&format!("{s}/c/1"), &format!("{s}/c/2"), How::Copper, vec![Condition::State { part: s.into(), state: "on".into() }]);
        b.w.states.push((s.into(), at.into()));
    }
    for (k, s, other) in [("k1", "s1", "k2"), ("k2", "s2", "k1")] {
        for (name, from, to) in [
            ("a", "stop/c/2", format!("{s}/c/1")),
            ("b", &*format!("{s}/c/2"), format!("{other}/c/3")),
            ("c", &*format!("{other}/c/4"), format!("{k}/coil/a1")),
            ("d", &*format!("{k}/coil/a2"), "psu/out/-".into()),
            ("e", "psu/out/+", format!("{k}/c/1")),
            ("f", &*format!("{k}/c/2"), "m/in/+".into()),
        ] {
            b.wire(&format!("{k}{name}"), from, &to, &red);
        }
        if held {
            b.wire(&format!("{k}g"), &format!("{s}/c/1"), &format!("{k}/c/5"), &red);
            b.wire(&format!("{k}h"), &format!("{s}/c/2"), &format!("{k}/c/6"), &red);
        }
    }
    b
}

#[test]
fn two_contactors_that_lock_each_other_out() {
    let stops = |b: &Bench| {
        same_in_any_order(&b.w, &[("m", state("stop", "pressed"))]);
        unpowered(&b.w, "m", &state("stop", "pressed"))
    };
    for (forward, reverse) in [("on", "off"), ("off", "on")] {
        for held in [false, true] {
            let b = interlock(forward, reverse, held);
            let said = b.check();
            said.fine("power", "m/in/(+ -)");
            let (on, off) = if forward == "on" { ("k1", "k2") } else { ("k2", "k1") };
            said.fine("power", &format!("{on}/coil/(a1 a2)"));
            said.open("power", &format!("{off}/coil/(a1 a2)"), "has no power in any state tried");
            is(&stops(&b), NO_FAULT, "");
        }
    }
    // Both called for: the quicker one wins, and nobody knows which. Held in by themselves with no button down, the same.
    // Either order is tried, and in either the stop does.
    for b in [interlock("on", "on", false), interlock("on", "on", true), interlock("off", "off", true)] {
        b.check().fine("power", "k1/coil/(a1 a2)");
        b.check().fine("power", "k2/coil/(a1 a2)");
        is(&stops(&b), NO_FAULT, "");
    }
    // What a stop takes from the motor, a contactor that may be held in can still give it.
    let mut b = interlock("off", "off", true);
    b.port("other", "c", "1 2");
    b.states("other", &["closed", "open"]);
    b.join("other/c/1", "other/c/2", How::Copper, vec![Condition::State { part: "other".into(), state: "closed".into() }]);
    b.wire("o1", "psu/out/+", "other/c/1", &awg(20, 200.0));
    b.wire("o2", "other/c/2", "m/in/+", &awg(20, 200.0));
    // (Two buttons, which are up as the machine runs: not fixed there by the wiring.)
    b.w.states.clear();
    b.w.parts.iter_mut().filter(|p| p.path == "s1" || p.path == "s2").for_each(|p| p.states.reverse());
    b.check().fine("power", "m/in/(+ -)");
    is(&unpowered(&b.w, "m", &state("other", "open")), Verdict::No, "s1 on, then k1/coil/(a1 a2) comes in, then other open");
}

/// A stop that puts one lamp out and lights another, and a contact whose state nobody declared.
#[test]
fn what_is_off_and_what_may_be_on() {
    let mut b = supply(24.0);
    (b.w.sources[0].amps, b.w.sources[0].trip) = (Some(3.0), Some(4.0));
    b.port("s", "c", "0 1 2");
    b.states("s", &["run", "stop"]);
    for (pin, state, name) in [("1", "run", "green"), ("2", "stop", "red")] {
        b.join("s/c/0", &format!("s/c/{pin}"), How::Copper, vec![Condition::State { part: "s".into(), state: state.into() }]);
        lamp(&mut b, name, 24.0, 2.0);
        b.wire(&format!("{name}+"), &format!("s/c/{pin}"), &format!("{name}/in/+"), &awg(22, 200.0));
        b.wire(&format!("{name}-"), &format!("{name}/in/-"), "psu/out/-", &awg(22, 200.0));
    }
    b.wire("feed", "psu/out/+", "s/c/0", &awg(22, 200.0));
    let said = b.check();
    said.clean();
    said.fine("power", "green/in/(+ -)");
    said.fine("power", "red/in/(+ -)");
    assert_eq!(said.fine("current", "feed").value, Some(2.0));
    is(&unpowered(&b.w, "green", &state("s", "stop")), NO_FAULT, "");
    is(&unpowered(&b.w, "red", &state("s", "stop")), Verdict::No, "still has power");
}

/// A bleeder across a supply guards nothing on its return.
#[test]
fn a_resistor_across_the_supply() {
    let mut b = supply(24.0);
    lamp(&mut b, "bed", 24.0, 2.0);
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(10e3), vec![]);
    b.w.sources[0].trip = Some(20.0);
    for (name, from, to) in [("r1", "psu/out/+", "r/a"), ("r2", "r/b", "psu/out/-"), ("w1", "psu/out/+", "bed/in/+"), ("w2", "psu/out/-", "bed/in/-")] {
        b.wire(name, from, to, &awg(22, 200.0));
    }
    let said = b.check();
    said.fine("power", "bed/in/(+ -)");
    said.unless("protected", "w1", "psu/out/(+ -) gives 5 A and stops by 20 A");
    said.unless("protected", "w2", "psu/out/(+ -) gives 5 A and stops by 20 A");
}

/// One pole of two, one phase of three: still live.
#[test]
fn a_stop_that_opens_one_phase() {
    let mut b = Bench::default();
    b.port("vfd", "out", "u v w");
    b.gives("vfd/out/u v w", 220.0, 7.0).ac = true;
    b.port("m", "in", "u v w");
    b.takes("m/in/u v w", Some(Volts::of(220.0)), Some(5.0)).ac = true;
    b.port("s", "c", "1 2");
    b.states("s", &["on", "off"]);
    b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
    b.wire("u1", "vfd/out/u", "s/c/1", &awg(14, 200.0));
    b.wire("u2", "s/c/2", "m/in/u", &awg(14, 200.0));
    b.wire("v", "vfd/out/v", "m/in/v", &awg(14, 200.0));
    b.wire("w", "vfd/out/w", "m/in/w", &awg(14, 200.0));
    b.check().fine("power", "m/in/(u v w)");
    is(&unpowered(&b.w, "m", &state("s", "off")), Verdict::No, "still has power, 220 V: m/in/v stands on vfd/out/v");
    is(&unpowered(&b.w, "m", &state("s", "of")), NOT_SAID, "has the states on, off, not of");
}

/// A supply that does not say it stops with its mains: whether what it feeds is dead is not known.
#[test]
fn a_source_that_may_go_on() {
    let mut b = supply(24.0);
    b.port("board", "in", "+ -");
    b.takes("board/in/+ -", Some(Volts::of(24.0)), Some(1.0));
    b.port("board", "fan", "+ -");
    b.gives("board/fan/+ -", 24.0, 1.0);
    lamp(&mut b, "fan", 24.0, 0.1);
    b.port("s", "c", "1 2");
    b.states("s", &["on", "off"]);
    b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
    for (name, from, to) in
        [("a", "psu/out/+", "s/c/1"), ("b", "s/c/2", "board/in/+"), ("c", "psu/out/-", "board/in/-"), ("d", "board/fan/+", "fan/in/+"), ("e", "board/fan/-", "fan/in/-")]
    {
        b.wire(name, from, to, &awg(22, 200.0));
    }
    is(&unpowered(&b.w, "fan", &state("s", "off")), HANGS, "found where board/fan/(+ -) goes on giving without what its part takes, say (when (powered ...))");
    let input = b.pins("board/in/+ -");
    b.w.sources[1].when = vec![powered(&input)];
    is(&unpowered(&b.w, "fan", &state("s", "off")), NO_FAULT, "");
}

/// A controller and what it talks to, sharing one supply.
fn talks(out: impl Fn(&mut Signal), listens: impl Fn(&mut Signal)) -> Said {
    let mut b = supply(24.0);
    for part in ["mcu", "drive"] {
        lamp(&mut b, part, 24.0, 0.1);
        b.port(part, "io", "s");
        b.wire(&format!("{part}+"), "psu/out/+", &format!("{part}/in/+"), &awg(22, 200.0));
        b.wire(&format!("{part}-"), "psu/out/-", &format!("{part}/in/-"), &awg(22, 200.0));
    }
    b.wire("line", "mcu/io/s", "drive/io/s", &awg(24, 200.0));
    out(b.signal("mcu/io/s", Way::Out));
    listens(b.signal("drive/io/s", Way::In));
    b.check()
}

#[test]
fn levels_and_names() {
    let at = |volts: f64| move |s: &mut Signal| s.volts = Some(Volts::of(volts));
    let named = |name: &'static str| move |s: &mut Signal| (s.volts, s.name) = (Some(Volts::of(5.0)), Some(name.into()));
    let on = "drive/io/s";
    talks(at(5.0), at(5.0)).fine("signal", on);
    talks(|s| s.volts = Some(Volts(3.0, 4.2)), |s| (s.volts, s.stands) = (Some(Volts::of(3.3)), Some(3.6))).no("signal", on, "4.2 V");
    talks(|s| s.volts = Some(Volts(1.5, 5.0)), at(5.0)).unless("signal", on, "1.5 V");
    talks(at(24.0), at(3.3)).open("signal", on, "nothing says that it stands more");
    talks(at(24.0), |s| (s.volts, s.stands) = (Some(Volts::of(3.3)), Some(30.0))).fine("signal", on);
    talks(at(3.3), at(24.0)).no("signal", on, "too little");
    talks(at(3.3), at(5.0)).open("signal", on, "nothing says that");
    is(talks(named("step"), named("dir")).of("signal", on), NO_FAULT, "whether step of mcu/io/s and dir are one line");
    assert!(talks(named("uart-tx"), named("UART-RX")).fine("signal", on).left_out.is_empty());
    talks(named("step"), |s| (s.volts, s.way) = (Some(Volts::of(5.0)), Way::Out)).no("signal", on, "both drive one line");
}

/// Step on dir and dir on step: the line each calls for is there, and goes elsewhere.
#[test]
fn two_lines_swapped() {
    let mut b = supply(24.0);
    for (part, way) in [("mcu", Way::Out), ("drive", Way::In)] {
        lamp(&mut b, part, 24.0, 0.1);
        b.port(part, "io", "step dir");
        for rail in ["+", "-"] {
            b.wire(&format!("{part}{rail}"), &format!("psu/out/{rail}"), &format!("{part}/in/{rail}"), &awg(22, 200.0));
        }
        for name in ["step", "dir"] {
            let s = b.signal(&format!("{part}/io/{name}"), way);
            (s.volts, s.name) = (Some(Volts::of(5.0)), Some(name.into()));
        }
    }
    b.wire("a", "mcu/io/step", "drive/io/dir", &awg(24, 200.0));
    b.wire("b", "mcu/io/dir", "drive/io/step", &awg(24, 200.0));
    b.check().no("signal", "drive/io/dir", "bring mcu/io/step to drive/io/step");
}

/// Dedicated quadrature inputs keep their channel names even where a knob uses configurable GPIOs.
#[test]
fn swapped_encoder_channels() {
    let mut b = Bench::default();
    for (part, way) in [("encoder", Way::Out), ("drive", Way::In)] {
        b.port(part, "io", "a b");
        for channel in ["a", "b"] {
            b.signal(&format!("{part}/io/{channel}"), way).name = Some(format!("enc0-{channel}"));
        }
    }
    b.wire("a", "encoder/io/a", "drive/io/b", &awg(24, 200.));
    b.wire("b", "encoder/io/b", "drive/io/a", &awg(24, 200.));
    b.check().no("signal", "drive/io/b", "bring encoder/io/a to drive/io/a");
}

/// A resistor beside a contact lets a trickle through a coil while it is open, which tells a broken wire from an open contact. With no
/// contact beside it, it is a coil that never comes in.
#[test]
fn a_line_that_is_watched() {
    let with = |contact: bool| {
        let mut b = supply(24.0);
        contactor(&mut b, "k");
        b.port("s", "", "1 2");
        b.states("s", &["on", "off"]);
        if contact {
            b.join("s/1", "s/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
        }
        b.join("s/1", "s/2", How::Ohms(10e3), vec![]);
        for (name, from, to) in [("1", "psu/out/+", "s/1"), ("2", "s/2", "k/coil/a1"), ("3", "k/coil/a2", "psu/out/-")] {
            b.wire(name, from, to, &awg(20, 200.0));
        }
        b.check()
    };
    with(true).fine("power", "k/coil/(a1 a2)");
    with(false).no("power", "k/coil/(a1 a2)", "10000 ohm in its way leave it");
}

/// One limit switch that two controllers read, and a controller that reads back what it tells: both are right.
#[test]
fn two_that_listen() {
    let mut b = supply(24.0);
    for part in ["one", "two"] {
        lamp(&mut b, part, 24.0, 0.1);
        b.port(part, "io", "in out");
        for rail in ["+", "-"] {
            b.wire(&format!("{part}{rail}"), &format!("psu/out/{rail}"), &format!("{part}/in/{rail}"), &awg(22, 200.0));
        }
        let s = b.signal(&format!("{part}/io/in"), Way::In);
        (s.volts, s.pull) = (Some(Volts::of(24.0)), Some(Level::High));
    }
    b.port("s", "c", "1 2");
    b.states("s", &["open", "closed"]);
    b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "closed".into() }]);
    for (name, from, to) in [("a", "one/io/in", "s/c/1"), ("b", "two/io/in", "s/c/1"), ("c", "s/c/2", "psu/out/-")] {
        b.wire(name, from, to, &awg(24, 200.0));
    }
    let said = b.check();
    said.fine("signal", "one/io/in");
    said.fine("signal", "two/io/in");
    // In place of the switch, an out of the first.
    b.cut("a");
    b.cut("c");
    b.signal("one/io/out", Way::Out).volts = Some(Volts::of(24.0));
    b.wire("d", "one/io/out", "two/io/in", &awg(24, 200.0));
    b.wire("e", "one/io/in", "two/io/in", &awg(24, 200.0));
    let said = b.check();
    said.fine("signal", "one/io/in");
    said.fine("signal", "one/io/out");
    said.fine("signal", "two/io/in");
}

#[test]
fn a_switch_must_leave_the_input_held_when_open() {
    let mut b = supply(5.0);
    lamp(&mut b, "board", 5.0, 0.1);
    b.port("board", "io", "sense");
    b.port("tank", "p", "1 2");
    b.states("tank", &["dry", "wet"]);
    b.join("tank/p/1", "tank/p/2", How::Copper, vec![Condition::State { part: "tank".into(), state: "wet".into() }]);
    for rail in ["+", "-"] {
        b.wire(rail, &format!("psu/out/{rail}"), &format!("board/in/{rail}"), &awg(22, 100.0));
    }
    b.wire("read", "board/io/sense", "tank/p/1", &awg(24, 100.0));
    b.wire("low", "tank/p/2", "psu/out/-", &awg(24, 100.0));
    b.signal("board/io/sense", Way::Both).volts = Some(Volts::of(5.0));
    b.check().open("signal", "board/io/sense", "internal pull");
    b.w.signals[0].way = Way::In;
    b.check().open("signal", "board/io/sense", "internal pull");
    b.w.signals[0].no_pull = true;
    b.check().no("signal", "board/io/sense", "tank dry");
    b.port("pull", "p", "1 2");
    b.join("pull/p/1", "pull/p/2", How::Ohms(10000.0), vec![]);
    b.wire("bias", "board/io/sense", "pull/p/1", &awg(24, 100.0));
    b.wire("high", "pull/p/2", "psu/out/+", &awg(24, 100.0));
    b.check().fine("signal", "board/io/sense");
    b.cut("high");
    b.check().no("signal", "board/io/sense", "tank dry");
    b.w.states.push(("tank".into(), "wet".into()));
    b.check().fine("signal", "board/io/sense");
}

/// A limit switch: a contact to 0 V on a pulled-up in reads, to the supply it does not.
#[test]
fn a_switch_to_either_side() {
    let to = |rail: &str| {
        let mut b = supply(5.0);
        lamp(&mut b, "mcu", 5.0, 0.1);
        b.port("mcu", "io", "s");
        b.port("s", "c", "1 2");
        b.states("s", &["open", "closed"]);
        b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "closed".into() }]);
        b.wire("a", "psu/out/+", "mcu/in/+", &awg(22, 200.0));
        b.wire("b", "psu/out/-", "mcu/in/-", &awg(22, 200.0));
        b.wire("c", "mcu/io/s", "s/c/1", &awg(24, 200.0));
        b.wire("d", rail, "s/c/2", &awg(24, 200.0));
        let s = b.signal("mcu/io/s", Way::In);
        (s.volts, s.pull) = (Some(Volts::of(5.0)), Some(Level::High));
        b.check()
    };
    to("psu/out/-").fine("signal", "mcu/io/s");
    to("mcu/in/-").fine("signal", "mcu/io/s");
    to("psu/out/+").no("signal", "mcu/io/s", "reads the same open or closed");
}

/// Three hundred loads with a second way back each, well past any machine here: only what lies between a load and its
/// source may cost anything.
#[test]
fn a_big_machine() {
    let mut b = supply(24.0);
    b.w.sources[0].amps = Some(500.0);
    for i in 0..300 {
        let part = format!("d{i}");
        lamp(&mut b, &part, 24.0, 0.1);
        for (wire, rail, pin, mm) in [("+", "+", "+", 500.0), ("-", "-", "-", 500.0), ("s", "-", "-", 1000.0)] {
            b.wire(&format!("{part}{wire}"), &format!("psu/out/{rail}"), &format!("{part}/in/{pin}"), &awg(20, mm));
        }
    }
    let said = b.check();
    assert!((said.fine("current", "d299-").value.unwrap() - 0.1 * 2.0 / 3.0).abs() < 1e-9);
    said.fine("power", "d0/in/(+ -)");
}

#[test]
fn a_pin_left_bare() {
    let mut b = supply(24.0);
    lamp(&mut b, "fan", 24.0, 0.2);
    b.port("spare", "in", "+ -");
    b.wire("w1", "psu/out/+", "fan/in/+", &awg(22, 200.0));
    let said = b.check();
    said.no("unwired", "fan/in", "nothing is on fan/in/-");
    said.no("power", "fan/in/(+ -)", "wire the pin that reaches none");
    assert!(!said.0.iter().any(|f| f.about.on.starts_with("spare")));
}

/// Tables against the standards' own printed numbers.
#[test]
fn what_a_wire_is_good_for() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a}, not {b}");
    let amps = |core: Core, ambient: f64, among: Among| rating(&core, Some(ambient), among).unwrap().amps;
    let together = |conductors: usize| Among { conductors, ..Among::ALONE };
    // NFPA 79 12.5.5(a) goes by bands: 0.94 from 31 to 35 degC at 75 degC insulation, 0.75 to 50; (b): half for 10 to 20.
    near(amps(awg(22, 1.0), 30.0, Among::ALONE), 3.0);
    near(amps(awg(22, 1.0), 31.0, Among::ALONE), 2.82);
    near(amps(awg(18, 1.0), 50.0, together(12)), 7.0 * 0.75 * 0.5);
    // IEC 60204-1 Table D.1 at 41 degC is its 45; D.3: three pairs of 0.5 mm2 carry half, five conductors of 1.5 three quarters;
    // D.2: four such cables together 0.65.
    let cable = |cores: usize, circuits: usize| Among { cable: true, cores, conductors: cores * circuits, circuits };
    near(amps(mm2(1.5, 1.0), 41.0, cable(3, 1)), 13.1 * 0.91);
    near(amps(mm2(0.5, 1.0), 40.0, cable(6, 1)), 3.75);
    near(amps(mm2(1.5, 1.0), 40.0, cable(5, 4)), 13.1 * 0.75 * 0.65);
    assert!(rating(&mm2(1.5, 1.0), Some(65.0), Among::ALONE).is_err());
    assert!(rating(&Core::default(), None, Among::ALONE).is_err());
}

/// What the arm's and the router's circuits come to as data: the wires to a load in order, their amps, the fuses in front.
#[test]
fn the_circuit_as_data() {
    let said = |steps: &[Step]| -> Vec<String> {
        let one = |s: &Step| match &s.what {
            What::Wire { wire, core } => format!("{wire}{}{core}", if core.is_empty() { "" } else { ":" }),
            What::Fuse { pins, .. } => format!("fuse {}", pins[0]),
            What::Contact { pins } => format!("contact {}", pins[0]),
            What::Resistor { ohms, .. } => format!("{ohms} ohm"),
        };
        steps.iter().map(one).collect()
    };
    let arm = circuit(&crate::arm::arm().w);
    let of = |all: &[Fed], load: &str| all.iter().find(|f| f.load[0] == load).unwrap().clone();
    let gripper = of(&arm, "gripper/a/vcc");
    assert_eq!(said(&gripper.ways[0]), ["p1", "fuse f1/a", "p2", "b3-fuse", "fuse f2/a", "b3:2", "b4:2", "b5:2", "b6:2"]);
    assert_eq!(said(&gripper.ways[1]), ["p3", "b3:1", "b4:1", "b5:1", "b6:1"]);
    assert_eq!((gripper.set.len(), gripper.amps, &*gripper.source[0]), (0, (Some(0.65), Some(1.0)), "supply/dc/v+"));
    // By hand: four servos of 0.65 A on the second branch, one of them at 1 A.
    let b3 = &gripper.ways[0][5];
    assert!(b3.part == Some(1.0) && b3.amps.is_some_and(|(run, peak)| (run - 2.6).abs() < 1e-9 && (peak - 2.95).abs() < 1e-9), "{b3:?}");
    assert!(gripper.volts.is_some_and(|v| v > 6.8 && v < 7.1));

    // The drive's coil stands behind the contactor, which a pressed start brings in; pressed, the stop takes it away.
    let cnc = circuit(&crate::cnc::cnc().w);
    assert_eq!(cnc, circuit(&crate::cnc::cnc().w));
    let inverter = of(&cnc, "vfd/in/r");
    assert_eq!(said(&inverter.ways[0]), ["line", "fuse qf1/c/1", "live", "contact k1/main/1", "l-vfd"]);
    assert_eq!(inverter.ways[0][0].amps, Some((10.7, 10.7)));
    assert!(cnc.iter().filter(|f| f.load[0] == "vfd/in/r").all(|f| !f.set.contains(&"estop pressed".to_string())));
    // Nobody says what the controller draws, nor then what its wires carry.
    assert_eq!(of(&cnc, "duet/power/vin").ways[0][0].amps, None);

    // Side by side, each its part.
    let mut b = supply(24.0);
    lamp(&mut b, "bed", 24.0, 4.0);
    b.wire("w1", "psu/out/+", "bed/in/+", &awg(16, 500.0));
    b.wire("w2", "psu/out/-", "bed/in/-", &awg(22, 500.0));
    b.wire("w3", "psu/out/-", "bed/in/-", &awg(22, 1500.0));
    let back = &circuit(&b.w)[0].ways[1];
    assert_eq!(said(back), ["w2", "w3"]);
    assert!((back[0].part.unwrap() - 0.75).abs() < 1e-9 && (back[1].amps.unwrap().0 - 1.0).abs() < 1e-9);
}

/// Two sockets of a board on one copper, as a drawing says it in a row: what goes to the second is no load on the first's contact.
#[test]
fn sockets_of_one_board() {
    let board = |first: f64, second: f64| {
        let mut b = supply(24.0);
        b.w.sources[0].amps = Some(9.0);
        b.w.sources[0].trip = None;
        for port in ["jack", "s0", "s1"] {
            b.port("board", port, "+ -");
        }
        for port in ["board/s0", "board/s1"] {
            b.limit(port, 3.0);
        }
        for pin in ["+", "-"] {
            b.join(&format!("board/jack/{pin}"), &format!("board/s0/{pin}"), How::Copper, vec![]);
            b.join(&format!("board/s0/{pin}"), &format!("board/s1/{pin}"), How::Copper, vec![]);
            b.wire(&format!("in{pin}"), &format!("psu/out/{pin}"), &format!("board/jack/{pin}"), &awg(10, 200.0));
        }
        let together = b.pins("board/s0/+").into_iter().chain(b.pins("board/s1/+")).collect();
        b.w.limits.push(Limit { pins: together, amps: 5.0, ..Limit::default() });
        for (m, port, amps) in [("m0", "s0", first), ("m1", "s1", second)] {
            lamp(&mut b, m, 24.0, amps);
            b.wire(&format!("{m}+"), &format!("board/{port}/+"), &format!("{m}/in/+"), &awg(16, 200.0));
            b.wire(&format!("{m}-"), &format!("board/{port}/-"), &format!("{m}/in/-"), &awg(16, 200.0));
        }
        b.check()
    };
    let said = board(2.0, 2.5);
    assert_eq!(said.of("current", "board/s0/+").value, Some(2.0));
    for pin in ["s0/+", "s0/-", "s1/+", "s1/-"] {
        said.fine("current", &format!("board/{pin}"));
    }
    said.fine("current", "board/(s0/+ s1/+)");
    let said = board(1.0, 3.5);
    said.fine("current", "board/s0/-");
    said.no("current", "board/s1/-", "it carries 3.5 A, and is good for 3 A");
    board(2.6, 2.6).no("current", "board/(s0/+ s1/+)", "it carries 5.2 A, and is good for 5 A");
}

/// A board's spare outputs and a relay's spare contact have nothing on them, and nothing is wrong.
#[test]
fn what_may_stay_bare() {
    let mut b = supply(24.0);
    lamp(&mut b, "board", 24.0, 1.0);
    b.port("board", "io", "3v3 in gnd out");
    b.signal("board/io/in", Way::In).pull = Some(Level::High);
    b.signal("board/io/out", Way::Out);
    b.join("board/io/gnd", "board/in/-", How::Copper, vec![]);
    b.port("k", "aux", "13 14 21 22");
    b.states("k", &["off", "on"]);
    for (from, to, state) in [("13", "14", "on"), ("21", "22", "off")] {
        b.join(&format!("k/aux/{from}"), &format!("k/aux/{to}"), How::Copper, vec![Condition::State { part: "k".into(), state: state.into() }]);
    }
    b.wire("p", "psu/out/+", "board/in/+", &awg(20, 200.0));
    b.wire("n", "psu/out/-", "board/in/-", &awg(20, 200.0));
    b.wire("asks", "board/io/in", "k/aux/13", &awg(24, 200.0));
    b.wire("back", "board/io/gnd", "k/aux/14", &awg(24, 200.0));
    let said = b.check();
    is(said.fine("unwired", "board/io"), NO_FAULT, "whether board/io/3v3, board/io/out may stay bare");
    is(said.fine("unwired", "k/aux"), NO_FAULT, "whether k/aux/21, k/aux/22 may stay bare");
    said.clean();
    // One side of the contact alone is a wire that ends there.
    let mut half = Bench { w: b.w.clone() };
    half.cut("back");
    half.check().no("unwired", "k/aux", "nothing is on k/aux/14");
    b.cut("n");
    b.check().no("power", "board/in/(+ -)", "board/in/- reaches no source");
}

/// A button whose maker says what it breaks of ac alone.
#[test]
fn a_contact_nobody_rates_for_dc() {
    let mut b = supply(24.0);
    lamp(&mut b, "m", 24.0, 0.2);
    b.port("s", "c", "1 2");
    b.join("s/c/1", "s/c/2", How::Copper, vec![]);
    let limits = [(3.0, 240.0), (6.0, 120.0)].map(|(amps, volts)| Contact { duty: None, amps: Some(amps.into()), volts: Some(volts), ac: Some(true) });
    b.w.pins.iter_mut().filter(|p| p.port == "s/c").for_each(|p| p.limits.extend(limits.clone()));
    b.wire("a", "psu/out/+", "s/c/1", &awg(20, 200.0));
    b.wire("b", "s/c/2", "m/in/+", &awg(20, 200.0));
    b.wire("n", "psu/out/-", "m/in/-", &awg(20, 200.0));
    let said = b.check();
    said.clean();
    said.open("current", "s/c/1", "nothing says what its contact carries at 24 V dc, only at 240 V ac, 120 V ac");
    b.w.sources[0].ac = true;
    b.w.loads[0].ac = true;
    b.check().fine("current", "s/c/1");
}

/// A board with a jumper that picks what it feeds a relay, and an output that switches the relay's other end: two switches of one part.
/// The wiring says where the jumper is, and what goes wrong in its other place is no fault of the wiring.
#[test]
fn a_jumper_where_the_wiring_says() {
    let board = |said: Option<&str>, relay: f64| {
        let mut b = supply(36.0);
        b.port("board", "in", "+ -");
        b.port("board", "low", "+ -");
        b.gives("board/low/+ -", 12.0, 0.8);
        b.port("board", "out", "v sw");
        b.states("board", &["at-36", "at-12"]);
        b.states("board", &["out-on", "out-off"]);
        let state = |state: &str| vec![Condition::State { part: "board".into(), state: state.into() }];
        b.join("board/low/-", "board/in/-", How::Copper, vec![]);
        b.join("board/in/+", "board/out/v", How::Copper, state("at-36"));
        b.join("board/low/+", "board/out/v", How::Copper, state("at-12"));
        b.join("board/out/sw", "board/in/-", How::Copper, state("out-on"));
        lamp(&mut b, "relay", relay, 0.05);
        b.wire("p", "psu/out/+", "board/in/+", &awg(16, 200.0));
        b.wire("n", "psu/out/-", "board/in/-", &awg(16, 200.0));
        b.wire("r1", "board/out/v", "relay/in/+", &awg(16, 200.0));
        b.wire("r2", "board/out/sw", "relay/in/-", &awg(16, 200.0));
        b.w.states.extend(said.map(|s| ("board".to_string(), s.to_string())));
        b.check()
    };
    board(None, 12.0).no("power", "relay/in/(+ -)", "36 V");
    is(board(Some("at-12"), 12.0).of("power", "relay/in/(+ -)"), NO_FAULT, "board at-36, and the wiring says it is at-12");
    board(Some("at-12"), 12.0).clean();
    board(Some("at-12"), 5.0).no("power", "relay/in/(+ -)", "12 V");
    board(Some("at-36"), 12.0).no("power", "relay/in/(+ -)", "36 V");
}

/// A thin signal's return beside a thick common: a short comes back by both, each its part by its ohms.
#[test]
fn a_thin_return_beside_a_thick_one() {
    let boards = |common: Option<u8>| {
        let mut b = supply(24.0);
        lamp(&mut b, "a", 24.0, 1.0);
        lamp(&mut b, "b", 24.0, 1.0);
        for (port, part) in [("a/s", "a"), ("b/s", "b")] {
            b.port(part, "s", "gnd");
            b.join(&format!("{port}/gnd"), &format!("{part}/in/-"), How::Copper, vec![]);
        }
        b.wire("p1", "psu/out/+", "a/in/+", &awg(14, 200.0));
        b.wire("p2", "psu/out/+", "b/in/+", &awg(14, 200.0));
        b.wire("n1", "psu/out/-", "a/in/-", &awg(14, 200.0));
        b.wire("thin", "a/s/gnd", "b/s/gnd", &awg(24, 200.0));
        common.into_iter().for_each(|size| b.wire("n2", "a/in/-", "b/in/-", &awg(size, 200.0)));
        b.check()
    };
    let said = boards(Some(14));
    is(said.fine("protected", "thin"), NO_FAULT, "the same with the way beside it gone");
    said.clean();
    boards(None).unless("protected", "thin", "gives 5 A and stops by 6 A, and it is good for 2 A");
    boards(Some(24)).unless("protected", "thin", "of which 2.5 A go this way beside another, and it is good for 2 A");
}

/// The wire before a fuse whose lamp gets no power: what is wrong is the lamp's return, and not the wire.
#[test]
fn a_wire_before_a_fuse_that_feeds_nothing() {
    let lamp_on = |back: &str| {
        let mut b = supply(24.0);
        lamp(&mut b, "m", 24.0, 1.0);
        b.port("m", "s", "sig");
        b.port("f", "c", "1 2");
        b.join("f/c/1", "f/c/2", How::Opens { hold: Some(2.0.into()), trip: Some(2.7.into()), volts: Figure::one(32.0) }, vec![]);
        b.wire("before", "psu/out/+", "f/c/1", &awg(22, 90.0));
        b.wire("after", "f/c/2", "m/in/+", &awg(22, 200.0));
        b.wire("back", "psu/out/-", back, &awg(22, 200.0));
        b.check()
    };
    is(lamp_on("m/in/-").fine("protected", "before"), NO_FAULT, "90 mm further on, stops an overload");
    let said = lamp_on("m/s/sig");
    is(said.fine("protected", "before"), NO_FAULT, "90 mm further on, stops an overload");
    said.no("power", "m/in/(+ -)", "nothing is on m/in/-");
}

/// A supply that nobody says the limit of: a fuse a little further on settles the wire to it, where that fuse is said whole and small enough.
#[test]
fn a_wire_before_a_fuse_from_a_supply_of_no_said_limit() {
    let fused = |hold: f64, trip: Option<f64>| {
        let mut b = supply(24.0);
        b.w.sources[0].trip = None;
        lamp(&mut b, "m", 24.0, 1.0);
        b.port("f", "c", "1 2");
        b.join("f/c/1", "f/c/2", How::Opens { hold: Some(hold.into()), trip: trip.map(Into::into), volts: Figure::one(32.0) }, vec![]);
        b.wire("before", "psu/out/+", "f/c/1", &awg(18, 90.0));
        b.wire("after", "f/c/2", "m/in/+", &awg(18, 200.0));
        b.wire("back", "psu/out/-", "m/in/-", &awg(18, 200.0));
        b.check()
    };
    let said = fused(2.0, Some(2.7));
    is(said.fine("protected", "before"), NO_FAULT, "90 mm further on, stops an overload, but not a short before it");
    said.clean();
    fused(2.0, None).open("protected", "before", "Nobody says what psu/out/(+ -) stops at");
    fused(20.0, Some(27.0)).open("protected", "before", "Nobody says what psu/out/(+ -) stops at");
}

/// A fuse counts for the wire before it only where nothing leaves that wire but through the fuse: no lamp, no wire, no bare live
/// pin, no wire's loose end; and of two wires side by side to it, however named, none is the way.
/// And only where its volts are known to be few enough for it.
#[test]
fn a_wire_beside_a_fuse() {
    #[derive(Clone, Copy, PartialEq)]
    enum Leaves {
        Nothing,
        Pin,
        Wire,
        Lamp,
        Fuse,
        Loose,
        Twice(&'static str),
    }
    let beside = |leaves: Leaves, volts: Option<f64>, lit: bool| {
        let mut b = supply(24.0);
        b.w.sources[0].trip = None;
        if volts.is_none() {
            b.w.sources[0].volts = None;
        }
        let breaks = Figure::one(volts.unwrap_or(1.0));
        b.port("f", "c", "1 2 3 4");
        b.join("f/c/1", "f/c/2", How::Opens { hold: Some(2.0.into()), trip: Some(2.7.into()), volts: breaks }, vec![]);
        match leaves {
            Leaves::Nothing | Leaves::Loose | Leaves::Twice(_) => {}
            Leaves::Fuse => b.join("f/c/1", "f/c/3", How::Opens { hold: Some(20.0.into()), trip: Some(27.0.into()), volts: breaks }, vec![]),
            _ => b.join("f/c/1", "f/c/3", How::Copper, vec![]),
        }
        lamp(&mut b, "m", 24.0, 1.0);
        lamp(&mut b, "n", 24.0, 1.0);
        if let Leaves::Twice(name) = leaves {
            b.port("t", "ways", "1 2");
            b.join("t/ways/1", "t/ways/2", How::Copper, vec![]);
            b.wire("before", "psu/out/+", "t/ways/1", &awg(18, 90.0));
            b.wire("link", "t/ways/2", "f/c/1", &awg(18, 100.0));
            b.wire(name, "t/ways/2", "f/c/1", &awg(18, 4000.0));
        } else {
            b.wire("before", "psu/out/+", "f/c/1", &awg(18, 90.0));
        }
        if leaves == Leaves::Loose {
            b.wire("extra", "f/c/1", "psu/out/+", &awg(18, 200.0));
            b.w.cores.last_mut().expect("just put there").ends[1] = None;
        }
        b.wire("back", "psu/out/-", "m/in/-", &awg(18, 200.0));
        if lit {
            b.wire("after", "f/c/2", "m/in/+", &awg(18, 200.0));
        }
        if matches!(leaves, Leaves::Wire | Leaves::Lamp) {
            b.port("x", "c", "1");
            b.wire("extra", "f/c/3", if leaves == Leaves::Lamp { "n/in/+" } else { "x/c/1" }, &awg(18, 200.0));
            b.wire("extra-back", "psu/out/-", "n/in/-", &awg(18, 200.0));
        }
        b.check()
    };
    for lit in [true, false] {
        is(beside(Leaves::Nothing, Some(32.0), lit).fine("protected", "before"), NO_FAULT, "90 mm further on, stops an overload, but not a short before it");
        for leaves in [Leaves::Pin, Leaves::Wire, Leaves::Lamp, Leaves::Fuse, Leaves::Loose, Leaves::Twice("a-long"), Leaves::Twice("z-long")] {
            beside(leaves, Some(32.0), lit).open("protected", "before", "Nobody says what psu/out/(+ -) stops at");
        }
        beside(Leaves::Nothing, Some(12.0), lit).open("protected", "before", "Nobody says what psu/out/(+ -) stops at");
        beside(Leaves::Nothing, None, lit).open("protected", "before", "Nobody says what psu/out/(+ -) stops at");
    }
}

/// The contact of a plug that the wire to a fuse is on, with nothing between the wire and the socket: what goes through it goes through the fuse.
#[test]
fn a_plug_before_a_fuse() {
    let mut b = supply(24.0);
    b.w.sources[0].trip = None;
    b.port("plug", "c", "1");
    b.limit("plug/c", 3.0);
    b.join("psu/out/+", "plug/c/1", How::Copper, vec![]);
    b.port("f", "c", "1 2");
    b.join("f/c/1", "f/c/2", How::Opens { hold: Some(2.0.into()), trip: Some(2.7.into()), volts: Figure::one(32.0) }, vec![]);
    lamp(&mut b, "m", 24.0, 1.0);
    b.wire("before", "plug/c/1", "f/c/1", &awg(18, 90.0));
    b.wire("after", "f/c/2", "m/in/+", &awg(18, 200.0));
    b.wire("back", "psu/out/-", "m/in/-", &awg(18, 200.0));
    is(b.check().fine("protected", "plug/c/1"), NO_FAULT, "90 mm further on, stops an overload, but not a short before it");
}

/// Two outputs on one wire, one of them by a fuse: the other goes round it.
#[test]
fn a_fuse_that_one_of_two_supplies_goes_round() {
    let mut b = supply(24.0);
    b.port("two", "out", "+ -");
    b.gives("two/out/+ -", 24.0, 5.0);
    (0..2).for_each(|s| b.w.sources[s].trip = None);
    b.port("f", "c", "1 2");
    b.join("f/c/1", "f/c/2", How::Opens { hold: Some(2.0.into()), trip: Some(2.7.into()), volts: Figure::one(32.0) }, vec![]);
    b.port("t", "ways", "1 2 3");
    b.join("t/ways/1", "t/ways/2", How::Copper, vec![]);
    b.join("t/ways/2", "t/ways/3", How::Copper, vec![]);
    lamp(&mut b, "m", 24.0, 1.0);
    b.wire("direct", "psu/out/+", "t/ways/1", &awg(18, 90.0));
    b.wire("by-fuse", "two/out/+", "f/c/1", &awg(18, 90.0));
    b.wire("fused", "f/c/2", "t/ways/2", &awg(18, 90.0));
    b.wire("common", "t/ways/3", "m/in/+", &awg(18, 90.0));
    b.wire("back", "psu/out/-", "m/in/-", &awg(18, 200.0));
    b.wire("back-2", "psu/out/-", "two/out/-", &awg(18, 200.0));
    let said = b.check();
    said.open("protected", "common", "stops at");
    said.open("protected", "direct", "stops at");
}

/// Any two phases give the line-to-line voltage. The third is not a neutral.
#[test]
fn two_of_three_phases() {
    for (first, second, bare) in [("u", "v", "w"), ("v", "w", "u"), ("w", "u", "v")] {
        let mut b = Bench::default();
        b.port("grid", "", "u v w");
        b.gives("grid/u v w", 400., 16.).ac = true;
        b.port("lamp", "in", "a b");
        b.takes("lamp/in/a b", Some(Volts::of(400.)), Some(0.1)).ac = true;
        b.wire("in", &format!("grid/{first}"), "lamp/in/a", &awg(14, 300.));
        b.wire("back", &format!("grid/{second}"), "lamp/in/b", &awg(14, 300.));
        let said = b.check();
        is(said.fine("unwired", "grid"), NO_FAULT, &format!("whether grid/{bare} may stay bare"));
        said.fine("power", "lamp/in/(a b)");
        assert!(said.nos().is_empty(), "{:?}", said.nos());
        b.w.loads[0].volts = Some(Volts::of(230.));
        b.check().no("power", "lamp/in/(a b)", "400 V");
    }
}

/// A supply of three phases with one of them bare: fine for lamps between the other two, and not for a motor. And a drive that waits for
/// an input nothing is on.
#[test]
fn a_bare_pin_that_something_needs() {
    let grid = |motor: bool| {
        let mut b = Bench::default();
        b.port("grid", "", "u v w");
        b.gives("grid/u v w", 400.0, 16.0).ac = true;
        b.port("m", "in", "u v w");
        b.takes(if motor { "m/in/u v w" } else { "m/in/v w" }, Some(Volts::of(400.0)), Some(2.0)).ac = true;
        for pin in ["v", "w"] {
            b.wire(pin, &format!("grid/{pin}"), &format!("m/in/{pin}"), &awg(14, 300.0));
        }
        if motor {
            b.wire("u", "m/in/u", "m/in/v", &awg(14, 300.0));
        }
        b.check()
    };
    grid(true).no("unwired", "grid", "nothing is on grid/u");
    is(grid(false).fine("unwired", "grid"), NO_FAULT, "whether grid/u may stay bare");
    let drive = |pull: Level| {
        let mut b = supply(24.0);
        b.port("d", "in", "+ -");
        b.takes("d/in/+ -", Some(Volts::of(24.0)), Some(0.1));
        b.port("d", "ctl", "run com");
        b.join("d/ctl/com", "d/in/-", How::Copper, vec![]);
        b.signal("d/ctl/run", Way::In).pull = Some(pull);
        b.port("d", "out", "a b");
        let run = Condition::High(b.pin("d/ctl/run"));
        b.gives("d/out/a b", 12.0, 2.0).when = vec![run];
        b.port("m", "in", "a b");
        b.takes("m/in/a b", Some(Volts::of(12.0)), Some(1.0));
        for (name, from, to) in
            [("p", "psu/out/+", "d/in/+"), ("n", "psu/out/-", "d/in/-"), ("a", "d/out/a", "m/in/a"), ("b", "d/out/b", "m/in/b"), ("c", "d/ctl/com", "psu/out/-")]
        {
            b.wire(name, from, to, &awg(16, 200.0));
        }
        b.check()
    };
    drive(Level::Low).no("unwired", "d/ctl", "nothing is on d/ctl/run");
    is(drive(Level::High).fine("unwired", "d/ctl"), NO_FAULT, "whether d/ctl/run may stay bare");
}

/// A board of twelve outputs that nobody says stop with it, fed the wrong way round: whether they give anything then is open, in more ways
/// than are tried. That stays a fault whatever they do, for no contact has a say in it. One that turns on a thing nobody said, a lamp of 5 V
/// on 24 V while an input is low, is told, and not as certain.
#[test]
fn a_fault_among_much_that_nobody_said() {
    let board = |swapped: bool| {
        let mut b = supply(24.0);
        lamp(&mut b, "m", 24.0, 1.0);
        b.port("board", "in", "+ -");
        b.takes("board/in/+ -", Some(Volts::of(24.0)), Some(0.2));
        for k in 0..12 {
            b.port("board", &format!("out{k}"), "+ -");
            b.gives(&format!("board/out{k}/+ -"), 5.0, 1.0);
            b.join(&format!("board/out{k}/-"), "board/in/-", How::Copper, vec![]);
            lamp(&mut b, &format!("lamp{k}"), 5.0, 0.1);
            b.wire(&format!("p{k}"), &format!("board/out{k}/+"), &format!("lamp{k}/in/+"), &awg(20, 200.0));
            b.wire(&format!("n{k}"), &format!("board/out{k}/-"), &format!("lamp{k}/in/-"), &awg(20, 200.0));
        }
        let (plus, minus) = if swapped { ("board/in/-", "board/in/+") } else { ("board/in/+", "board/in/-") };
        b.wire("bp", "psu/out/+", plus, &awg(16, 200.0));
        b.wire("bn", "psu/out/-", minus, &awg(16, 200.0));
        b.wire("mp", "psu/out/+", "m/in/+", &awg(16, 200.0));
        b.wire("mn", "psu/out/-", "m/in/-", &awg(16, 200.0));
        if swapped {
            b.port("door", "c", "1 2");
            b.port("door", "in", "");
            b.signal("door/in", Way::In);
            let low = Condition::Low(b.pin("door/in"));
            b.join("door/c/1", "door/c/2", How::Copper, vec![low]);
            lamp(&mut b, "small", 5.0, 0.1);
            for (name, from, to) in [("dp", "psu/out/+", "door/c/1"), ("sp", "door/c/2", "small/in/+"), ("sn", "psu/out/-", "small/in/-")] {
                b.wire(name, from, to, &awg(16, 200.0));
            }
        }
        b.check()
    };
    board(false).clean();
    let said = board(true);
    said.no("power", "board/in/(+ -)", "+ and - are swapped");
    let f = said.of("power", "small/in/(+ -)");
    is(f, HANGS, "gives 24 V, and it takes 5 V");
    is(f, HANGS, "found with all 13 things that nobody said as the machine starts");
    assert_eq!(said.nos(), ["power on board/in/(+ -)"]);
}

/// A board that takes its volts behind its own fuse, at a pin nobody can wire: the terminal beside its minus is what a wire goes to.
#[test]
fn a_terminal_before_the_boards_own_fuse() {
    let build = |how: How, when: Vec<Condition>, wires: &[&str]| {
        let mut b = supply(24.0);
        for (port, pins) in [("in", "+ -"), ("out", "+ -"), ("aux", "+"), ("bus", "")] {
            b.port("board", port, pins);
        }
        let bus = b.pin("board/bus");
        b.w.pins[bus].unused = true;
        b.join("board/in/+", "board/bus", how, when);
        b.join("board/bus", "board/out/+", How::Copper, vec![]);
        b.join("board/bus", "board/aux/+", How::Opens { hold: Some(2.0.into()), trip: Some(3.0.into()), volts: Figure::one(30.0) }, vec![]);
        b.join("board/in/-", "board/out/-", How::Copper, vec![]);
        b.takes("board/in/+ -", Some(Volts::of(24.0)), Some(0.5)).pins[0] = bus;
        lamp(&mut b, "fan", 24.0, 0.1);
        let all = [
            ("p", "psu/out/+", "board/in/+"),
            ("n", "psu/out/-", "board/in/-"),
            ("f+", "board/out/+", "fan/in/+"),
            ("f-", "board/out/-", "fan/in/-"),
            ("back", "psu/out/+", "board/out/+"),
            ("aux", "psu/out/+", "board/aux/+"),
        ];
        for (name, from, to) in all.into_iter().filter(|(name, ..)| wires.contains(name)) {
            b.wire(name, from, to, &awg(20, 300.0));
        }
        b
    };
    let quiet = |b: &Bench| {
        let said = b.check();
        assert!(
            !said.0.iter().any(|f| f.about.to_string().starts_with("unwired on board") && f.held != Some(NO_FAULT)),
            "{}",
            said.0.iter().filter(|f| f.about.to_string().starts_with("unwired on board")).map(show).collect::<String>()
        );
    };
    let fuse = |trip| How::Opens { hold: Some(7.5.into()), trip, volts: Figure::one(32.0) };
    for how in [fuse(None), fuse(Some(10.0.into())), How::Copper] {
        let board = |wires: &[&str]| build(how.clone(), vec![], wires);
        if how != How::Copper {
            board(&["n", "f+", "f-"]).check().no("unwired", "board/in", "nothing is on board/in/+");
        }
        board(&["n"]).check().no("unwired", "board/in", "nothing is on board/in/+");
        board(&["p", "f+"]).check().no("unwired", "board/in", "nothing is on board/in/-");
        board(&[]).check().no("unwired", "board/in", "nothing is on board/in/+, board/in/-");
        // The spare output behind a fuse of its own stays bare, and what is fed at the rail is fed.
        quiet(&board(&["p", "n"]));
        quiet(&board(&["p", "n", "f+", "f-"]));
        quiet(&board(&["n", "back"]));
        quiet(&board(&["n", "aux"]));
        // A cord at an output whose other end the design does not show may bring it.
        for out in ["board/out/+", "board/aux/+"] {
            let mut b = board(&["n"]);
            b.wire("cord", out, "open", &awg(20, 300.0));
            quiet(&b);
        }
        // Left without power on purpose, it asks for none at its outputs.
        let mut b = board(&[]);
        for pin in ["board/in/+", "board/in/-"] {
            let pin = b.pin(pin);
            b.w.pins[pin].unused = true;
            assert!(!b.check().0.iter().any(|f| f.about.to_string() == "unwired on board/bus"), "it asks at the spare output");
        }
        quiet(&b);
    }
    // Through its own switch, what is past it may be fed from the board as well: open, and each named.
    let on = || vec![Condition::State { part: "board".into(), state: "on".into() }];
    let bare = build(How::Copper, on(), &["n"]).check();
    assert!(!bare.nos().iter().any(|no| no.starts_with("unwired on board")), "{:?}", bare.nos());
    bare.open("unwired", "board/bus", "nothing is on board/aux/+, board/in/+, board/out/+: which of them feeds it is not said");
    quiet(&build(How::Copper, on(), &["p", "n", "f+", "f-"]));
}

/// Thin wires to a fan on a board that hangs on a big fuse: what to do about it, and the board that holds its output back by itself.
#[test]
fn a_thin_wire_behind_a_big_fuse() {
    let board = |own: How| {
        let mut b = supply(24.0);
        (b.w.sources[0].amps, b.w.sources[0].trip) = (Some(10.0), Some(12.0));
        for (port, pins) in [("in", "+ -"), ("bus", ""), ("fan", "+ -")] {
            b.port("board", port, pins);
        }
        b.join("board/in/+", "board/bus", How::Opens { hold: Some(7.5.into()), trip: Some(10.0.into()), volts: Figure::one(32.0) }, vec![]);
        b.join("board/bus", "board/fan/+", own, vec![]);
        b.join("board/in/-", "board/fan/-", How::Copper, vec![]);
        lamp(&mut b, "fan", 24.0, 0.1);
        for (name, from, to, size) in
            [("p", "psu/out/+", "board/in/+", 14), ("n", "psu/out/-", "board/in/-", 14), ("f+", "board/fan/+", "fan/in/+", 26), ("f-", "board/fan/-", "fan/in/-", 26)]
        {
            b.wire(name, from, to, &awg(size, 300.0));
        }
        b
    };
    let b = board(How::Copper);
    let bare = b.check();
    for told in [
        "a fuse at its start that holds 1 A or less, opens by 1.45 A and can break 24 V",
        "or a wire of 16 AWG, which carries 7.5 A there",
        "let that part say so: (opens (hold 1A) (trip 1.45A) 24V dc) on what it joins",
    ] {
        bare.unless("protected", "f+", told);
    }
    board(How::Opens { hold: Some(0.75.into()), trip: Some(1.4.into()), volts: Figure::one(30.0) }).check().clean();

    // Both wires are one finding: one fuse lets them burn. What is said of either is said of it, as of what goes wrong only then.
    let found: Vec<_> = findings(&b.w, &[]).0.into_iter().filter(|f| f.held == Some(HANGS)).collect();
    let alone = bare.0.iter().filter(|f| f.held == Some(HANGS)).count();
    assert_eq!((alone, found.len()), (2, 1), "{found:?}");
    let one = show(&found[0]);
    assert!(found[0].about.on == "f+ and 1 more" && found[0].used.is_empty(), "{one}");
    for told in [
        "once something shorts or draws too much: board/(bus in/+) holds 7.5 A and opens by 10 A; psu/out/(+ -) gives 10 A and stops by 12 A",
        ". That does not protect 2 wires and contacts, the least of them good for 1 A: NFPA",
        "good for 1 A: NFPA 79 Table 12.5.1, 30 degC: f+, f-",
        "a fuse at its start that holds 1 A or less",
    ] {
        assert!(one.contains(told), "{told}\n{one}");
    }
}

/// Four inputs nobody says the level of pick 24 V for a lamp of 5 V in all their settings but one, alone and among many others. It is a
/// fault for sure only where they are said.
#[test]
fn a_fault_that_one_setting_clears() {
    let select = |spare: usize, said: Option<u8>, stop: bool| {
        let mut b = supply(24.0);
        lamp(&mut b, "lamp", if stop { 24.0 } else { 5.0 }, 0.1);
        b.port("mux", "path", "hi lo out");
        b.port("low", "out", "+ -");
        b.gives("low/out/+ -", 5.0, 2.0);
        let mut good: Vec<Condition> = vec![];
        for (i, name) in ["a", "b", "c", "d"].iter().enumerate() {
            b.port("mux", name, "");
            let p = b.pin(&format!("mux/{name}"));
            b.signal(&format!("mux/{name}"), Way::In).undriven = said.map(|k| if k >> i & 1 == 1 { Level::High } else { Level::Low });
            let (is, not) = if i < 2 { (Condition::High(p), Condition::Low(p)) } else { (Condition::Low(p), Condition::High(p)) };
            b.join("mux/path/hi", "mux/path/out", How::Copper, good.iter().cloned().chain([not]).collect());
            good.push(is);
        }
        if stop {
            b.states("mux", &["run", "pressed"]);
            b.join("mux/path/hi", "mux/path/out", How::Copper, vec![Condition::State { part: "mux".into(), state: "run".into() }]);
        } else {
            b.join("mux/path/lo", "mux/path/out", How::Copper, good);
        }
        // (On the same ground: what nothing ties to the lamp has no say in it.)
        if spare > 0 {
            b.port("spare", "g", "");
            b.wire("ground", "psu/out/-", "spare/g", &awg(18, 100.0));
        }
        for i in 0..spare {
            b.port("spare", &format!("in{i}"), "");
            b.signal(&format!("spare/in{i}"), Way::In);
            b.port("spare", &format!("c{i}"), "a b");
            let p = b.pin(&format!("spare/in{i}"));
            b.join(&format!("spare/c{i}/a"), &format!("spare/c{i}/b"), How::Copper, vec![Condition::High(p)]);
        }
        for (name, from, to) in [
            ("hi", "psu/out/+", "mux/path/hi"),
            ("lo", "low/out/+", "mux/path/lo"),
            ("common", "psu/out/-", "low/out/-"),
            ("feed", "mux/path/out", "lamp/in/+"),
            ("back", "lamp/in/-", "psu/out/-"),
        ] {
            b.wire(name, from, to, &awg(18, 100.0));
        }
        b
    };
    let pressed = state("mux", "pressed");
    for said in 0..16 {
        let held = if said == 3 { NO_FAULT } else { Verdict::No };
        is(select(0, Some(said), false).check().of("power", "lamp/in/(+ -)"), held, "");
        is(&unpowered(&select(0, Some(said), true).w, "lamp", &pressed), held, "");
    }
    for spare in [0, 5, 10, 60] {
        let said = select(spare, None, false).check();
        said.clean();
        let f = is(said.of("power", "lamp/in/(+ -)"), HANGS, "psu/out/(+ -) gives 24 V");
        // Four are tried in every setting; among more no setting is offered but one the machine was run in.
        let clears = |n: &String| n.contains("it is none where mux/a goes high, mux/b goes high, mux/c goes low, mux/d goes low");
        assert_eq!(f.notes.iter().any(clears), spare == 0, "{}", show(f));
        is(&unpowered(&select(spare, None, true).w, "lamp", &pressed), HANGS, "still has power, 24 V");
    }
}

/// One input that brings in a whole bank of relays, and a lamp the wrong way round beside them: the bank is too much to try, and the lamp is
/// told at once.
#[test]
fn a_bank_of_relays_and_a_swapped_lamp() {
    let mut b = supply(24.0);
    lamp(&mut b, "wrong", 24.0, 0.1);
    b.port("bank", "en", "");
    b.signal("bank/en", Way::In);
    b.port("bank", "c", "in out");
    let en = b.pin("bank/en");
    b.join("bank/c/in", "bank/c/out", How::Copper, vec![Condition::High(en)]);
    let wire = |b: &mut Bench, name: &str, from: &str, to: &str| b.wire(name, from, to, &awg(16, 100.0));
    wire(&mut b, "x1", "psu/out/+", "wrong/in/-");
    wire(&mut b, "x2", "psu/out/-", "wrong/in/+");
    wire(&mut b, "feed", "psu/out/+", "bank/c/in");
    for i in 0..20 {
        let k = format!("k{i}");
        lamp(&mut b, &k, 24.0, 0.02);
        wire(&mut b, &format!("p{i}"), "bank/c/out", &format!("{k}/in/+"));
        wire(&mut b, &format!("n{i}"), "psu/out/-", &format!("{k}/in/-"));
        b.port(&k, "aux", "a b");
        let coil = powered(&b.pins(&format!("{k}/in/+ -")));
        b.join(&format!("{k}/aux/a"), &format!("{k}/aux/b"), How::Copper, vec![coil]);
    }
    let said = b.check();
    said.no("power", "wrong/in/(+ -)", "+ and - are swapped");
    assert_eq!(said.nos().len(), 1);
}

/// A resistor that is meant to trickle while a selector idles, and 24 V on a lamp of 5 V in its third place, whatever the supplies are called.
#[test]
fn a_trickle_hides_no_overvoltage() {
    // (With a state that feeds it right, and without.)
    for (name, right) in [("x", true), ("a-supply-with-quite-a-long-name-of-its-own", true), ("a-supply-with-quite-a-long-name-of-its-own", false)] {
        let mut b = Bench::default();
        b.states("sw", if right { &["normal", "idle", "high"] } else { &["idle", "high"] });
        for pin in ["low", "r", "hi", "out"] {
            b.port("sw", pin, "");
        }
        lamp(&mut b, "led", 5.0, 0.1);
        for (supply, volts, tap, state, how) in
            [("low", 5.0, "low", "normal", How::Copper), ("rest", 5.0, "r", "idle", How::Ohms(10000.0)), (name, 24.0, "hi", "high", How::Copper)]
        {
            b.port(supply, "out", "+ -");
            b.gives(&format!("{supply}/out/+ -"), volts, 2.0);
            if right || state != "normal" {
                b.join(&format!("sw/{tap}"), "sw/out", how, vec![Condition::State { part: "sw".into(), state: state.into() }]);
                b.wire(&format!("{tap}+"), &format!("{supply}/out/+"), &format!("sw/{tap}"), &awg(18, 100.0));
            }
            if supply != "low" {
                b.wire(&format!("{tap}-"), "low/out/-", &format!("{supply}/out/-"), &awg(18, 100.0));
            }
        }
        b.wire("feed", "sw/out", "led/in/+", &awg(18, 100.0));
        b.wire("back", "low/out/-", "led/in/-", &awg(18, 100.0));
        b.check().no("power", "led/in/(+ -)", "24 V");
    }
}

/// A stop button's contact, good for 0.55 A of a coil at 125 V dc and for 10 A while it is closed: what it switches is held against what goes
/// through it, and what it carries against what a short sends.
#[test]
fn a_contact_that_switches_less_than_it_carries() {
    let button = |amps: f64, thermal: Option<f64>| {
        let mut b = supply(24.0);
        lamp(&mut b, "coil", 24.0, amps);
        b.port("stop", "c", "11 12");
        b.states("stop", &["released", "pressed"]);
        b.join("stop/c/11", "stop/c/12", How::Copper, vec![Condition::State { part: "stop".into(), state: "released".into() }]);
        for p in b.w.pins.iter_mut().filter(|p| p.port == "stop/c") {
            p.limits = vec![Contact { duty: None, amps: Some(0.55.into()), volts: Some(125.0), ac: Some(false) }];
            p.limits.extend(thermal.map(|amps| Contact { amps: Some(amps.into()), ..Contact::default() }));
        }
        for (name, from, to) in [("a", "psu/out/+", "stop/c/11"), ("b", "stop/c/12", "coil/in/+"), ("c", "psu/out/-", "coil/in/-")] {
            b.wire(name, from, to, &awg(16, 200.0));
        }
        b
    };
    let bench = button;
    let button = |amps: f64, thermal: Option<f64>| bench(amps, thermal).check();
    let said = button(0.2, Some(10.0));
    said.clean();
    said.fine("current", "stop/c/11");
    said.fine("protected", "stop/c/11");
    button(1.0, Some(10.0)).no("current", "stop/c/11", "it carries 1 A, and is good for 0.55 A");
    button(0.2, Some(3.0)).unless("protected", "stop/c/11", "it is good for 3 A");
    button(0.2, None).open("protected", "stop/c/11", "nothing says what its contact carries while it is closed, only what it switches");
    // Said of a pin by its name, as `(limit c/11 40A 125V dc)`: neither switching rating says what it carries closed.
    for amps in [4.0, 40.0] {
        let mut b = bench(0.2, None);
        let pin = b.pin("stop/c/11");
        b.w.pins[pin].limits[0].amps = None;
        b.w.limits.push(Limit { duty: None, pins: vec![pin], amps, volts: Some(125.0), ac: Some(false) });
        let said = b.check();
        said.fine("current", "stop/c/11");
        said.open("protected", "stop/c/11", "only what it switches");
        b.w.limits.push(Limit { pins: vec![pin], amps: 40.0, ..Limit::default() });
        b.check().fine("protected", "stop/c/11");
    }
}

/// A sensor's line, and by two contacts of which only one is ever closed, an out of a part on a supply of its own: they never meet, and
/// their returns are right to be apart.
#[test]
fn a_line_that_never_meets_another() {
    let line = |apart: bool| {
        let mut b = supply(24.0);
        b.port("other", "out", "+ -");
        b.gives("other/out/+ -", 24.0, 4.0);
        b.states("selector", &["a", "b"]);
        b.port("selector", "c", "left mid right");
        for (name, from) in [("rx", "psu"), ("sensor", "psu"), ("spare", "other")] {
            lamp(&mut b, name, 24.0, 0.1);
            b.port(name, "pin", "");
            let s = b.signal(&format!("{name}/pin"), if name == "rx" { Way::In } else { Way::Out });
            s.volts = Some(Volts::of(24.0));
            if name == "rx" {
                (s.stands, s.pull) = (Some(30.0), Some(Level::Low));
            } else {
                s.drive = Drive::Sources;
            }
            for pin in ["+", "-"] {
                b.wire(&format!("{name}{pin}"), &format!("{from}/out/{pin}"), &format!("{name}/in/{pin}"), &awg(18, 200.0));
            }
        }
        b.wire("data", "rx/pin", "sensor/pin", &awg(18, 200.0));
        b.wire("left", "rx/pin", "selector/c/left", &awg(18, 200.0));
        b.wire("right", "spare/pin", "selector/c/right", &awg(18, 200.0));
        for (a, z, when) in [("left", "mid", "a"), ("mid", "right", if apart { "b" } else { "a" })] {
            b.join(&format!("selector/c/{a}"), &format!("selector/c/{z}"), How::Copper, vec![Condition::State { part: "selector".into(), state: when.into() }]);
        }
        b.check()
    };
    line(true).clean();
    line(false).no("signal", "rx/pin", "share no return");
}

/// Two supplies that a relay's contact joins till the relay has come in, off one of them: what a coil does on supplies that fight nobody
/// knows, so it is no fault for sure. Joined by a wire it is one, whatever the coil does.
#[test]
fn two_supplies_that_meet_till_a_relay_comes_in() {
    for (wire, held) in [(false, HANGS), (true, Verdict::No)] {
        let mut b = supply(24.0);
        b.port("other", "out", "+ -");
        b.gives("other/out/+ -", 24.0, 5.0);
        lamp(&mut b, "k", 24.0, 0.1);
        b.port("k", "c", "3 4");
        let coil = b.pins("k/in/+ -");
        b.join("k/c/3", "k/c/4", How::Copper, vec![Condition::Unpowered(coil)]);
        for (name, from, to) in [
            ("in", "psu/out/+", "k/in/+"),
            ("home", "psu/out/-", "k/in/-"),
            ("bond", "psu/out/-", "other/out/-"),
            ("one", "psu/out/+", "k/c/3"),
            ("two", "other/out/+", if wire { "k/c/3" } else { "k/c/4" }),
        ] {
            b.wire(name, from, to, &awg(18, 100.0));
        }
        is(b.check().of("power", "psu/out/(+ -)"), held, "two sources meet");
    }
}

/// A resistor beside what feeds a load is not in its way, though a wire of the ring says no size and nothing tells how the ring divides.
#[test]
fn a_resistor_beside_a_wire_of_no_size() {
    let of = |sized: bool, beside: bool| {
        let mut b = supply(24.0);
        lamp(&mut b, "lamp", 24.0, 0.3);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(1100.0), vec![]);
        b.port("bar", "", "");
        b.wire("feed", "psu/out/+", "bar", &awg(18, 300.0));
        b.wire("back", "lamp/in/-", "psu/out/-", &awg(18, 300.0));
        b.wire("r1", "bar", "r/a", &awg(18, 300.0));
        if beside {
            b.wire("lit", "bar", "lamp/in/+", &awg(18, 300.0));
            b.wire("r2", "r/b", "psu/out/-", &awg(18, 300.0));
        } else {
            b.wire("r2", "r/b", "lamp/in/+", &awg(18, 300.0));
            b.wire("r3", "psu/out/+", "r/a", &awg(18, 300.0));
        }
        if !sized {
            b.core("feed").size = None;
        }
        b.check()
    };
    of(true, true).clean();
    of(false, true).clean();
    // In its way it is, however what comes to it divides before.
    for sized in [true, false] {
        of(sized, false).no("power", "lamp/in/(+ -)", "1100 ohm in its way");
    }
}

/// Two supplies on one line give a wire their sum where they are of one volts; not where nobody says that they are.
#[test]
fn two_supplies_of_no_known_volts_are_not_one() {
    let of = |volts: [Option<f64>; 2]| {
        let mut b = supply(24.0);
        b.port("two", "out", "+ -");
        b.gives("two/out/+ -", 24.0, 5.0).trip = Some(6.0);
        lamp(&mut b, "lamp", 24.0, 1.0);
        b.port("bar", "", "a b");
        b.join("bar/a", "bar/b", How::Copper, vec![]);
        for (s, volts) in b.w.sources.iter_mut().zip(volts) {
            (s.shared, s.volts) = (true, volts.map(Volts::of));
        }
        for (name, from, to, gauge) in [
            ("a", "psu/out/+", "bar/a", 14),
            ("b", "two/out/+", "bar/a", 14),
            ("thin", "bar/b", "lamp/in/+", 18),
            ("c", "two/out/-", "psu/out/-", 14),
            ("back", "lamp/in/-", "psu/out/-", 14),
        ] {
            b.wire(name, from, to, &awg(gauge, 200.0));
        }
        b.check()
    };
    of([Some(24.0); 2]).unless("protected", "thin", "good for 7 A");
    of([Some(24.0), None]).clean();
    of([None; 2]).clean();
}

/// Two inputs, each by a contact to a terminal of the 0 V whose wire to the supply is left out: that is one fault, and not of the inputs,
/// whether or not their part says its volts.
#[test]
fn inputs_on_a_return_that_reaches_nothing() {
    for volts in [Some(Volts::of(24.0)), None] {
        let mut b = supply(24.0);
        b.port("mcu", "in", "+ -");
        b.takes("mcu/in/+ -", volts, Some(0.3));
        b.port("t0", "", "");
        b.wire("p", "psu/out/+", "mcu/in/+", &awg(18, 200.0));
        b.wire("n", "mcu/in/-", "t0", &awg(18, 200.0));
        for k in ["1", "2"] {
            b.port("mcu", k, "");
            b.signal(&format!("mcu/{k}"), Way::In);
            b.states(&format!("x{k}"), &["open", "closed"]);
            b.port(&format!("x{k}"), "", "a b");
            b.join(&format!("x{k}/a"), &format!("x{k}/b"), How::Copper, vec![Condition::State { part: format!("x{k}"), state: "closed".into() }]);
            b.wire(&format!("s{k}"), &format!("mcu/{k}"), &format!("x{k}/a"), &awg(18, 200.0));
            b.wire(&format!("r{k}"), &format!("x{k}/b"), "t0", &awg(18, 200.0));
        }
        assert_eq!(b.check().nos().iter().filter(|on| on.starts_with("signal")).count(), 0);
    }
}

/// A supply that gives while its input has power. With nothing on that, the forgotten wire is told once, and what stands behind it waits for
/// one question. Only an input said to stay bare makes a fault of what it was to feed.
#[test]
fn a_supply_that_waits() {
    let bench = |when: &str, plug: Option<&str>| {
        let mut b = supply(24.0);
        lamp(&mut b, "lamp", 24.0, 1.0);
        lamp(&mut b, "fan", 24.0, 1.0);
        for (name, from, to) in [("a", "psu/out/+", "lamp/in/+"), ("b", "psu/out/-", "lamp/in/-"), ("c", "lamp/in/+", "fan/in/+"), ("d", "lamp/in/-", "fan/in/-")] {
            b.wire(name, from, to, &awg(16, 200.0));
        }
        if when == "elsewhere" {
            b.w.sources[0].when = vec![Condition::Elsewhere("(powered in/l in/n)".into())];
            return b.check();
        }
        b.port("psu", "mains", "l n");
        b.takes("psu/mains/l n", Some(Volts(100.0, 240.0)), Some(0.5));
        let pins = b.pins("psu/mains/l n");
        b.w.sources[0].when = vec![powered(&pins)];
        pins.iter().for_each(|&p| b.w.pins[p].unused = when == "unused");
        if let Some(of) = plug {
            b.port("wall", "out", "l n");
            if of == "source" {
                b.gives("wall/out/l n", 230.0, 10.0);
            }
            b.wire("e", "wall/out/l", "psu/mains/l", &awg(16, 200.0));
            b.wire("f", "wall/out/n", "psu/mains/n", &awg(16, 200.0));
        }
        b.check()
    };
    let one = |said: &Said, asks: &str| {
        let f = said.open("power", "psu/out/(+ -)", asks);
        assert!(f.held == Some(NOT_SAID) && f.notes[0].contains("lamp/in/(+ -)") && f.notes[0].contains("fan/in/(+ -)"), "{}", show(f));
        assert!(!said.0.iter().any(|f| f.about.what == "power" && (f.about.on.starts_with("lamp") || f.about.on.starts_with("fan"))));
    };
    let forgot = bench("powered", None);
    one(&forgot, "nothing is on psu/mains/l, psu/mains/n");
    assert_eq!(forgot.of("power", "psu/out/(+ -)").lacks, [ink_claims::lack(ink_claims::Whose::Design, "what brings power to {}", "psu/mains/(l n)")]);
    // To say that its input stays bare would make a fault of each load: nothing offers that.
    assert!(!forgot.0.iter().any(|f| f.notes.concat().contains("(unused")), "{}", forgot.0.iter().map(show).collect::<String>());
    assert_eq!(forgot.nos(), ["unwired on psu/mains"], "the forgotten wire, once");
    let shown = bench("elsewhere", None);
    one(&shown, "only as (powered in/l in/n), and psu has no such pins");
    shown.clean();
    let dead = bench("powered", Some("nothing"));
    one(&dead, "no source reaches that");
    assert_eq!(dead.nos(), ["power on psu/mains/(l n)"]);
    let bare = bench("unused", None);
    for load in ["lamp/in/(+ -)", "fan/in/(+ -)"] {
        bare.no("power", load, "psu/out/(+ -) gives nothing, for its input is said to stay bare");
    }
    bench("powered", Some("source")).fine("power", "lamp/in/(+ -)");
}

/// A fan on a driver that is on, by its maker's table: while the driver does not say what its outputs give, that no source reaches the fan is
/// not known, and once it does the fan has power.
#[test]
fn a_driver_that_does_not_say_what_it_gives() {
    let driver = |gives: bool, change: &dyn Fn(&mut Bench)| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.port("drive", "vm", "+ -");
        b.port("drive", "motors", "a1 a2");
        b.port("fan", "in", "+ -");
        b.port("other", "in", "+ -");
        b.gives("psu/out/+ -", 5.0, 2.0);
        b.takes("drive/vm/+ -", Some(Volts(2.7, 10.8)), Some(0.01));
        b.limit("drive/motors", 1.0);
        b.takes("fan/in/+ -", Some(Volts::of(5.0)), Some(0.24));
        if gives {
            let on = powered(&b.pins("drive/vm/+ -"));
            b.gives("drive/motors/a1 a2", 5.0, 1.0).when = vec![on];
        }
        for (from, to) in [("psu/out/+", "drive/vm/+"), ("psu/out/-", "drive/vm/-"), ("drive/motors/a1", "fan/in/+"), ("drive/motors/a2", "fan/in/-")] {
            b.wire(to, from, to, &awg(20, 100.0));
        }
        change(&mut b);
        b.check().of("power", "fan/in/(+ -)").clone()
    };
    let open = driver(false, &|_| {});
    assert!(matches!(open.held, Some(ink_claims::Verdict::NotAvailable(_))), "{open:?}");
    assert!(open.notes[0].contains("drive/motors/a1, drive/motors/a2 do not say what they give") && open.notes[1].contains("say on drive, by its maker's sheet"), "{open:?}");
    assert_eq!(driver(true, &|_| {}).held, Some(NO_FAULT));
    // A wire left out, pins that are said to stay bare, and nothing but another load on it, are still no.
    let no = Some(ink_claims::Verdict::No);
    assert_eq!(driver(false, &|b| b.cut("fan/in/-")).held, no);
    assert_eq!(driver(false, &|b| b.w.pins.iter_mut().filter(|p| p.port == "drive/motors").for_each(|p| p.unused = true)).held, no);
    let on_a_load = |b: &mut Bench| {
        b.takes("other/in/+ -", Some(Volts::of(5.0)), Some(0.1));
        b.cut("fan/in/+");
        b.cut("fan/in/-");
        b.wire("x", "other/in/+", "fan/in/+", &awg(20, 100.0));
        b.wire("y", "other/in/-", "fan/in/-", &awg(20, 100.0));
    };
    assert_eq!(driver(false, &on_a_load).held, no);
    // So is one on a plug that says what its contacts carry, with nothing on the other side of it.
    let on_a_plug = |b: &mut Bench| {
        b.port("plug", "pins", "1 2");
        b.limit("plug/pins", 3.0);
        b.cut("fan/in/+");
        b.cut("fan/in/-");
        b.wire("x", "plug/pins/1", "fan/in/+", &awg(20, 100.0));
        b.wire("y", "plug/pins/2", "fan/in/-", &awg(20, 100.0));
    };
    assert_eq!(driver(false, &on_a_plug).held, no);
    // And with one pin of it live: the wire to the other was left out.
    let half_a_plug = |b: &mut Bench| {
        on_a_plug(b);
        b.wire("z", "psu/out/+", "plug/pins/1", &awg(20, 100.0));
    };
    let half = driver(false, &half_a_plug);
    assert!(half.held == no && half.notes[0].ends_with(". plug is taken as a plain connector: it says nothing but what its contacts carry"), "{half:?}");
    // A driver that says less of itself: only the amps it takes; and only its signals, with a supply on its input. Without the supply it gives nothing.
    let only_amps = |b: &mut Bench| b.w.loads[0].volts = None;
    assert_eq!(driver(false, &only_amps).held, open.held);
    let only_signals = |b: &mut Bench| {
        b.w.loads.remove(0);
        b.port("drive", "logic", "step dir");
        b.signal("drive/logic/step", Way::In).pull = Some(Level::Low);
        b.signal("drive/logic/dir", Way::In).pull = Some(Level::Low);
    };
    assert_eq!(driver(false, &only_signals).held, open.held);
    let no_supply = |b: &mut Bench| {
        only_signals(b);
        b.cut("drive/vm/+");
    };
    assert_eq!(driver(false, &no_supply).held, no);
    // Its + and - one piece of copper, whatever the driver does.
    let shorted = driver(false, &|b| b.join("fan/in/+", "fan/in/-", How::Copper, vec![]));
    assert!(shorted.held == no && shorted.notes[0].contains("one piece of copper"), "{shorted:?}");
    // That the driver joins an output to a pad says nothing of what drives either.
    let pads = |b: &mut Bench| {
        b.port("drive", "pads", "a1 a2");
        b.join("drive/motors/a1", "drive/pads/a1", How::Copper, vec![]);
        b.join("drive/motors/a2", "drive/pads/a2", How::Copper, vec![]);
    };
    assert_eq!(driver(false, &pads).held, open.held);
}

/// Loads with a + and a - on drivers that one output each turns round: any one is right by what its output asks for, and two on one output that
/// are wired opposite ways never are at once.
#[test]
fn two_loads_that_need_one_output_to_be_opposite() {
    let lamps = |drivers: usize, opposite: bool, silent: bool| {
        let mut b = Bench::default();
        b.port("psu", "out", "+ -");
        b.gives("psu/out/+ -", 5.0, 2.0);
        b.port("mcu", "in", "+ -");
        b.port("mcu", "io", "p0 p1 pad");
        b.takes("mcu/in/+ -", Some(Volts::of(5.0)), Some(0.05));
        b.wire("m+", "psu/out/+", "mcu/in/+", &awg(20, 100.0));
        b.wire("m-", "psu/out/-", "mcu/in/-", &awg(20, 100.0));
        for k in 0..drivers {
            let (drive, pin) = (format!("drive{k}"), format!("mcu/io/p{k}"));
            b.port(&drive, "vm", "+ -");
            b.port(&drive, "in", "a");
            b.port(&drive, "out", "1 2");
            b.takes(&format!("{drive}/vm/+ -"), Some(Volts(2.7, 10.8)), Some(0.01));
            let s = b.signal(&format!("{drive}/in/a"), Way::In);
            (s.volts, s.undriven) = (Some(Volts::of(5.0)), Some(Level::Low));
            let a = b.pin(&format!("{drive}/in/a"));
            for (out, high, low) in [("1", "+", "-"), ("2", "-", "+")] {
                b.join(&format!("{drive}/out/{out}"), &format!("{drive}/vm/{high}"), How::Copper, vec![Condition::High(a)]);
                b.join(&format!("{drive}/out/{out}"), &format!("{drive}/vm/{low}"), How::Copper, vec![Condition::Low(a)]);
            }
            if silent {
                b.join(&pin, "mcu/io/pad", How::Copper, vec![]);
            } else {
                b.signal(&pin, Way::Out).volts = Some(Volts::of(5.0));
            }
            for (from, to) in [("psu/out/+".to_string(), "vm/+"), ("psu/out/-".into(), "vm/-"), (pin, "in/a")] {
                b.wire(&format!("{drive}{to}"), &from, &format!("{drive}/{to}"), &awg(20, 100.0));
            }
        }
        for (k, lamp) in ["one", "two"].into_iter().enumerate() {
            b.port(lamp, "in", "+ -");
            b.takes(&format!("{lamp}/in/+ -"), Some(Volts::of(5.0)), Some(0.1));
            let ends = if k == 1 && opposite { ["2", "1"] } else { ["1", "2"] };
            for (end, pole) in ends.iter().zip(["+", "-"]) {
                b.wire(&format!("{lamp}{pole}"), &format!("drive{}/out/{end}", k.min(drivers - 1)), &format!("{lamp}/in/{pole}"), &awg(20, 100.0));
            }
        }
        let said = b.check();
        ["one", "two"].map(|lamp| said.of("power", &format!("{lamp}/in/(+ -)")).clone())
    };
    let no = Some(ink_claims::Verdict::No);
    let both = lamps(1, true, false);
    assert!(both.iter().all(|f| f.held == no), "{both:?}");
    assert!(both[0].notes.iter().any(|n| n.contains("mcu/io/p0 asks for high") && n.contains("harms two/in/(+ -)")), "{both:?}");
    for (drivers, opposite) in [(1, false), (2, false), (2, true)] {
        let each = lamps(drivers, opposite, false);
        assert!(each.iter().all(|f| f.held == Some(HANGS)), "{drivers} {opposite}: {each:?}");
    }
    // Nothing is said of the pin but a pad that it is joined to: whether it drives is not known.
    assert!(lamps(1, false, true).iter().all(|f| f.held != no));
}

/// The same driver, its outputs told by its maker's table, on a microcontroller: whatever is said of its pins, a motor is never proven dark.
#[test]
fn a_driver_on_a_microcontroller() {
    let motor_on = |mcu: Option<bool>, either_way: bool, inputs: [&str; 2], measured: bool| {
        let mut b = Bench::default();
        for (part, port, pins) in
            [("psu", "out", "+ -"), ("mcu", "in", "+ -"), ("mcu", "io", "p1 p2"), ("drive", "vm", "+ -"), ("drive", "in", "a b"), ("drive", "out", "1 2"), ("fan", "in", "+ -")]
        {
            b.port(part, port, pins);
        }
        b.gives("psu/out/+ -", 5.0, 2.0);
        b.takes("mcu/in/+ -", Some(Volts::of(5.0)), Some(0.05));
        b.takes("drive/vm/+ -", Some(Volts(2.7, 10.8)), measured.then_some(0.01));
        b.takes("fan/in/+ -", Some(Volts::of(5.0)), Some(0.24)).either_way = either_way;
        for pin in ["drive/in/a", "drive/in/b"] {
            let s = b.signal(pin, Way::In);
            (s.volts, s.undriven) = (Some(Volts::of(5.0)), Some(Level::Low));
        }
        let (a, z) = (b.pin("drive/in/a"), b.pin("drive/in/b"));
        b.join("drive/out/1", "drive/vm/+", How::Copper, vec![Condition::High(a), Condition::Low(z)]);
        b.join("drive/out/2", "drive/vm/+", How::Copper, vec![Condition::Low(a), Condition::High(z)]);
        b.join("drive/out/1", "drive/vm/-", How::Copper, vec![Condition::High(z)]);
        b.join("drive/out/2", "drive/vm/-", How::Copper, vec![Condition::High(a)]);
        if let Some(volts) = mcu {
            for pin in ["mcu/io/p1", "mcu/io/p2"] {
                b.signal(pin, Way::Out).volts = volts.then_some(Volts::of(5.0));
            }
        }
        for (from, to) in [
            ("psu/out/+", "mcu/in/+"),
            ("psu/out/-", "mcu/in/-"),
            ("psu/out/+", "drive/vm/+"),
            ("psu/out/-", "drive/vm/-"),
            (inputs[0], "drive/in/a"),
            (inputs[1], "drive/in/b"),
            ("drive/out/1", "fan/in/+"),
            ("drive/out/2", "fan/in/-"),
        ] {
            b.wire(to, from, to, &awg(20, 100.0));
        }
        if !measured {
            // The DRV8833 has no stated supply current and a wire whose route
            // is blocked has no known length. Neither proves a reversal.
            b.w.cores.last_mut().unwrap().length_mm = None;
        }
        b.check().of("power", "fan/in/(+ -)").clone()
    };
    let motor = |mcu, either_way| motor_on(mcu, either_way, ["mcu/io/p1", "mcu/io/p2"], true);
    for mcu in [Some(true), Some(false), None] {
        let f = motor(mcu, true);
        assert!(f.held != Some(ink_claims::Verdict::No), "{mcu:?}: {f:?}");
    }
    assert_eq!(motor(Some(true), true).held, Some(NO_FAULT));
    // One that has a + and a -, on outputs that are said: which way it is fed is what they ask for, and no fault of the wires.
    let f = motor(Some(true), false);
    let says = |start: &str, what: &str| f.notes.iter().any(|n| n.starts_with(start) && n.contains(what));
    assert!(f.held == Some(HANGS) && says("a fault, unless nothing asks for it: + and - are swapped", ""), "{f:?}");
    assert!(says("it is one where", "mcu/io/p2 asks for high") && says("it is right where", "mcu/io/p1 asks for high"), "{f:?}");
    assert!(says("change:", "one direction") && !says("change:", "swap"), "{f:?}");
    let uncertain = motor_on(Some(true), false, ["mcu/io/p1", "mcu/io/p2"], false);
    assert_eq!(uncertain.held, Some(HANGS), "{uncertain:?}");
    assert!(uncertain.notes.iter().any(|n| n.starts_with("it is unsettled where") && n.contains("mcu/io/p1 asks for high")), "{uncertain:?}");
    assert!(uncertain.notes.iter().any(|n| n.starts_with("it is one where") && n.contains("mcu/io/p2 asks for high")));
    // Held by the design, it is what they are held at.
    let held = |inputs| motor_on(Some(true), false, inputs, true).held;
    assert_eq!([held(["psu/out/+", "psu/out/-"]), held(["psu/out/-", "psu/out/+"])], [Some(NO_FAULT), Some(ink_claims::Verdict::No)]);
    // One that has a + and a -, where nothing says what its inputs are: which state harms it, and which is right.
    let f = motor(None, false);
    let (harms, right) = (f.notes[0].contains("swapped"), f.notes.iter().find(|n| n.starts_with("it is right where")));
    assert!(harms && right.is_some_and(|n| n.contains("drive/in/a goes high, drive/in/b goes low: 5 V")), "{f:?}");
}

/// A reversible feed charges the pack. Its output shares those pins but only supplies current with EN high.
#[test]
fn a_disabled_output_on_a_reversible_feed() {
    for other in [false, true] {
        let pack = |direction: &str, enable: &str| {
            let mut b = supply(5.0);
            b.port("psu", "io", "dir");
            b.signal("psu/io/dir", Way::Out).volts = Some(Volts::of(5.0));
            b.port("drive", "in", "dir + -");
            b.port("drive", "out", "a b");
            b.takes("drive/in/+ -", Some(Volts::of(5.0)), Some(0.01));
            let input = b.signal("drive/in/dir", Way::In);
            input.volts = Some(Volts::of(5.0));
            input.undriven = Some(Level::Low);
            let dir = b.pin("drive/in/dir");
            for (out, high, low) in [("drive/out/a", "drive/in/+", "drive/in/-"), ("drive/out/b", "drive/in/-", "drive/in/+")] {
                b.join(out, high, How::Copper, vec![Condition::High(dir)]);
                b.join(out, low, How::Copper, vec![Condition::Low(dir)]);
            }
            b.port("pack", "p", "+ - en");
            b.takes("pack/p/+ -", Some(Volts(4.5, 5.5)), Some(0.24));
            if other {
                // A floating input elsewhere in the same circuit cannot choose direction.
                b.port("pack", "aux", "input tap");
                b.signal("pack/aux/input", Way::In).volts = Some(Volts::of(5.0));
                let input = b.pin("pack/aux/input");
                b.join("pack/p/-", "pack/aux/tap", How::Copper, vec![Condition::High(input)]);
            }
            if enable != "removed" {
                let en = b.pin("pack/p/en");
                let signal = b.signal("pack/p/en", Way::In);
                signal.volts = Some(Volts::of(5.0));
                if enable == "pulled" {
                    signal.undriven = Some(Level::Low);
                }
                b.gives("pack/p/+ -", 5.0, 1.0).when = vec![Condition::High(en)];
                if !matches!(enable, "pulled" | "unknown") {
                    b.wire("enable", enable, "pack/p/en", &awg(20, 100.0));
                }
            }
            if direction != "low" {
                b.wire("direction", direction, "drive/in/dir", &awg(20, 100.0));
            }
            for (from, to) in [("psu/out/+", "drive/in/+"), ("psu/out/-", "drive/in/-"), ("drive/out/a", "pack/p/+"), ("drive/out/b", "pack/p/-")] {
                b.wire(to, from, to, &awg(20, 100.0));
            }
            b.check().of("power", "pack/p/(+ -)").clone()
        };
        for en in ["removed", "psu/out/-", "pulled", "unknown"] {
            let f = pack("psu/io/dir", en);
            assert_eq!(f.held, Some(HANGS), "{en}: {f:?}");
            assert!(!f.notes.iter().any(|n| n.contains("a fault whatever else")), "{f:?}");
        }
        assert_eq!(pack("psu/out/+", "psu/out/-").held, Some(NO_FAULT));
        let no = Some(Verdict::No);
        assert_eq!(pack("psu/out/-", "psu/out/-").held, no);
        let reverse = pack("low", "unknown");
        assert_eq!(reverse.held, no, "{reverse:?}");
        let live = pack("psu/io/dir", "psu/out/+");
        assert!(live.held == no && live.notes.iter().any(|n| n.contains("short")), "{live:?}");
    }
}

/// A permit that draws nothing is a condition as any: from outside it lets the board give, and by the board's own output it never starts.
#[test]
fn a_permit_that_draws_nothing() {
    let lamp = |from: &str| {
        let mut b = Bench::default();
        for (part, port) in [("psu", "out"), ("enable", "v"), ("board", "in"), ("board", "permit"), ("board", "out"), ("lamp", "in")] {
            b.port(part, port, "+ -");
        }
        let (fed, permit) = (powered(&b.pins("board/in/+ -")), powered(&b.pins("board/permit/+ -")));
        b.gives("psu/out/+ -", 24.0, 5.0);
        b.gives("enable/v/+ -", 24.0, 1.0);
        b.takes("board/in/+ -", Some(Volts::of(24.0)), Some(1.0));
        b.takes("board/permit/+ -", Some(Volts::of(24.0)), Some(0.0));
        b.gives("board/out/+ -", 24.0, 1.0).when = vec![fed, permit];
        b.takes("lamp/in/+ -", Some(Volts::of(24.0)), Some(0.5));
        for (a, z) in [("psu/out", "board/in"), ("board/out", "lamp/in"), (from, "board/permit")] {
            for pole in ["+", "-"] {
                b.wire(&format!("{z}{pole}"), &format!("{a}/{pole}"), &format!("{z}/{pole}"), &awg(16, 100.0));
            }
        }
        b.check().of("power", "lamp/in/(+ -)").held
    };
    assert_eq!([lamp("enable/v"), lamp("board/out")], [Some(NO_FAULT), Some(HANGS)]);
}

#[test]
fn an_unmarked_pack_can_stay_live_or_be_shorted_by_a_switch() {
    let mut b = supply(24.0);
    lamp(&mut b, "lamp", 24.0, 1.0);
    b.port("stop", "k", "a b");
    b.states("stop", &["released", "pressed"]);
    let when = |state: &str| vec![Condition::State { part: "stop".into(), state: state.into() }];
    b.join("stop/k/a", "stop/k/b", How::Copper, when("released"));
    let wire = awg(20, 200.0);
    b.wire("a", "psu/out/+", "stop/k/a", &wire);
    b.wire("c", "stop/k/b", "lamp/in/+", &wire);
    b.wire("d", "psu/out/-", "lamp/in/-", &wire);
    b.port("bat", "plug", "left right");
    let pair = [b.pin("bat/plug/left"), b.pin("bat/plug/right")];
    b.w.unknown_polarity.push(pair);
    b.wire("p", "bat/plug/right", "lamp/in/+", &wire);
    b.wire("m", "bat/plug/left", "lamp/in/-", &wire);
    let open = |f: &ink_claims::Fact| matches!(f.held, Some(Verdict::NotAvailable(_))) && f.notes[0].contains("bat/");
    assert!(open(&unpowered(&b.w, "lamp", &[("stop".into(), "pressed".into())])));
    assert!(check(&b.w).iter().any(|f| f.about.on.contains("psu/") && open(f)));
    b.join("bat/plug/left", "bat/plug/right", How::Copper, when("pressed"));
    assert!(check(&b.w).iter().any(|f| f.held == Some(Verdict::No) && f.about.on.contains("bat/") && f.notes[0].contains("short")));
}

#[test]
fn an_unmarked_supply_may_hold_a_relay_across_the_stop() {
    let w = || awg(20, 200.0);
    let is = |part: &str, state: &str| Condition::State { part: part.into(), state: state.into() };
    let relay = |marked: bool, nc: bool| {
        let mut b = supply(24.0);
        lamp(&mut b, "lamp", 24.0, 1.0);
        b.port("stop", "k", "a b");
        b.states("stop", &["released", "pressed"]);
        b.join("stop/k/a", "stop/k/b", How::Copper, vec![is("stop", "released")]);
        b.wire("a", "psu/out/+", "stop/k/a", &w());
        b.wire("c", "stop/k/b", "lamp/in/+", &w());
        b.wire("d", "psu/out/-", "lamp/in/-", &w());
        if marked {
            b.port("bat", "plug", "left right");
            b.gives("bat/plug/right left", 3.8, 1.0);
        } else {
            b.port("bat", "plug", "left right");
            let pair = [b.pin("bat/plug/left"), b.pin("bat/plug/right")];
            b.w.unknown_polarity.push(pair);
        }
        b.port("k1", "coil", "+ -");
        b.port("k1", "c", "a b");
        b.takes("k1/coil/+ -", Some(Volts::of(3.8)), Some(0.05));
        let coil = b.pins("k1/coil/+ -");
        b.join("k1/c/a", "k1/c/b", How::Copper, vec![if nc { Condition::Unpowered(coil) } else { Condition::Powered(coil) }]);
        b.wire("p", "bat/plug/right", "k1/coil/+", &w());
        b.wire("m", "bat/plug/left", "k1/coil/-", &w());
        b.wire("x", "psu/out/+", "k1/c/a", &w());
        b.wire("y", "k1/c/b", "lamp/in/+", &w());
        b
    };
    for nc in [false, true] {
        for marked in [true, false] {
            let b = relay(marked, nc);
            let f = unpowered(&b.w, "lamp", &[("stop".into(), "pressed".into())]);
            let expected = match (marked, nc) {
                (false, _) => Verdict::NotSettled(ink_claims::Unsettled::Hangs),
                (true, true) => Verdict::NotSettled(ink_claims::Unsettled::NoFault),
                (true, false) => Verdict::No,
            };
            assert_eq!(f.held, Some(expected), "{:?}", f.notes);
            if !marked {
                assert!(f.notes.iter().any(|n| n.contains("bat/")), "{:?}", f.notes);
            }
        }
    }
}

#[test]
fn supply_bypass_needs_both_nets_and_the_actual_supply_voltage() {
    let mut b = supply(24.0);
    b.port("driver", "power", "VMOT GND");
    b.port("C1", "leads", "+ -");
    b.wire("hot", "psu/out/+", "driver/power/VMOT", &awg(22, 100.0));
    b.wire("back", "psu/out/-", "driver/power/GND", &awg(22, 110.0));
    let on = "driver/power/(VMOT GND)";
    b.w.capacitance.push(Capacitance {
        pins: [b.pin("driver/power/VMOT"), b.pin("driver/power/GND")],
        uf: 47.0,
        kind: Capacitor::Recommendation { advice: "One way is at least 47 µF".into() },
    });
    b.w.capacitance.push(Capacitance { pins: [b.pin("C1/leads/+"), b.pin("C1/leads/-")], uf: 47.0, kind: Capacitor::Electrolytic { volts: 35.0 } });
    b.wire("pos", "psu/out/+", "C1/leads/+", &awg(22, 25.0));
    b.check().open("capacitance", on, "No electrolytic");
    b.wire("neg", "psu/out/-", "C1/leads/-", &awg(22, 30.0));
    same_in_any_order(&b.w, &[]);
    let f = findings(&b.w, &[]).0.into_iter().find(|f| f.about.what == "capacitance").unwrap();
    assert_eq!((f.held, f.value), (Some(Verdict::Yes), Some(47.0)));
    assert!(f.notes[0].contains("125 mm, return 140 mm"));
    b.w.capacitance[1].pins.reverse();
    b.check().no("capacitance", on, "reversed");
    b.w.capacitance[1].pins.reverse();
    b.w.capacitance[1].kind = Capacitor::Electrolytic { volts: 16.0 };
    b.check().no("capacitance", on, "below the 24 V supply");
    b.w.sources[0].volts = None;
    b.check().open("capacitance", on, "unknown");
    b.w.capacitance[1].kind = Capacitor::Electrolytic { volts: 35.0 };
    b.w.sources[0].volts = Some(Volts::of(24.0));
    b.port("pack", "lead", "a b");
    let leads = [b.pin("pack/lead/a"), b.pin("pack/lead/b")];
    b.w.unknown_polarity.push(leads);
    b.wire("a", "pack/lead/a", "driver/power/VMOT", &RED);
    b.wire("b", "pack/lead/b", "driver/power/GND", &RED);
    b.check().open("capacitance", on, "pack/lead");
    b.w.sources.clear();
    b.check().open("capacitance", on, "pack/lead");
}

#[test]
fn one_shared_capacitor_only_counts_across_permanent_connections() {
    let mut b = supply(24.0);
    for name in ["d1", "d2", "C1"] {
        b.port(name, "p", "+ -");
        let pins = [b.pin(&format!("{name}/p/+")), b.pin(&format!("{name}/p/-"))];
        let kind = if name == "C1" { Capacitor::Electrolytic { volts: 35.0 } } else { Capacitor::Recommendation { advice: "47 µF".into() } };
        b.w.capacitance.push(Capacitance { pins, uf: 47.0, kind });
        b.wire(&format!("return-{name}"), "psu/out/-", &format!("{name}/p/-"), &RED);
        if name != "C1" {
            b.wire(name, "psu/out/+", &format!("{name}/p/+"), &RED);
        }
    }
    b.port("link", "", "a b");
    b.wire("in", "psu/out/+", "link/a", &RED);
    b.wire("out", "link/b", "C1/p/+", &RED);
    b.join("link/a", "link/b", How::Copper, vec![]);
    let claims = |b: &Bench| findings(&b.w, &[]).0.into_iter().filter(|f| f.about.what == "capacitance").collect::<Vec<_>>();
    let both = claims(&b);
    assert_eq!(both.len(), 2);
    assert!(both.iter().all(|f| f.held == Some(Verdict::Yes) && f.notes[0].contains("shared with") && f.notes[0].contains("close enough")));
    b.w.joins[0].how = How::Opens { hold: Some(1.0.into()), trip: Some(2.0.into()), volts: Figure::one(35.0) };
    assert!(claims(&b).iter().all(|f| f.open() && f.notes[0].contains("can open")));
    b.states("link", &["closed", "open"]);
    b.w.joins[0].how = How::Copper;
    b.w.joins[0].when = vec![Condition::State { part: "link".into(), state: "closed".into() }];
    assert!(claims(&b).iter().all(|f| f.open()));
}

#[test]
fn bypass_rating_requires_power_and_a_complete_search() {
    let mut b = supply(24.0);
    for (name, kind) in [("driver", Capacitor::Recommendation { advice: "47 µF".into() }), ("C1", Capacitor::Electrolytic { volts: 35.0 })] {
        b.port(name, "p", "+ -");
        let pins = [b.pin(&format!("{name}/p/+")), b.pin(&format!("{name}/p/-"))];
        b.w.capacitance.push(Capacitance { pins, uf: 47.0, kind });
    }
    b.wire("pos", "driver/p/+", "C1/p/+", &RED);
    b.wire("neg", "driver/p/-", "C1/p/-", &RED);
    b.wire("back", "psu/out/-", "driver/p/-", &RED);
    let claim = |b: &Bench| findings(&b.w, &[]).0.into_iter().find(|f| f.about.what == "capacitance").unwrap();
    assert!(claim(&b).open());
    let switch = |b: &mut Bench, part: &str| {
        b.port(part, "", "a b");
        b.states(part, &["open", "closed"]);
        b.join(&format!("{part}/a"), &format!("{part}/b"), How::Copper, vec![Condition::State { part: part.into(), state: "closed".into() }]);
    };
    switch(&mut b, "main");
    b.wire("in", "psu/out/+", "main/a", &RED);
    b.wire("out", "main/b", "driver/p/+", &RED);
    assert_eq!(claim(&b).held, Some(Verdict::Yes));

    b.w.joins[0].when.clear(); // Keep the 24 V rail on in every state.
    b.port("big", "out", "+ -");
    b.gives("big/out/+ -", 48.0, 1.0);
    switch(&mut b, "k1");
    switch(&mut b, "k2");
    b.wire("i", "big/out/+", "k1/a", &RED);
    b.wire("j", "k1/b", "k2/a", &RED);
    b.wire("k", "k2/b", "driver/p/+", &RED);
    b.wire("l", "big/out/-", "driver/p/-", &RED);
    let f = claim(&b);
    assert!(f.open() && f.left_out.iter().any(|s| s.contains("k1") && s.contains("k2")), "{f:?}");
}

#[test]
fn either_unmarked_lead_can_feed_a_fault() {
    for hold in [2.0, 60.0] {
        let mut b = Bench::default();
        lamp(&mut b, "lamp", 3.8, 1.0);
        b.port("pack", "lead", "a b");
        let pair = [b.pin("pack/lead/a"), b.pin("pack/lead/b")];
        b.w.unknown_polarity.push(pair);
        b.port("f", "c", "1 2");
        b.join("f/c/1", "f/c/2", How::Opens { hold: Some(hold.into()), trip: Some((hold * 2.0).into()), volts: Figure::one(32.0) }, vec![]);
        let thin = awg(22, 100.0);
        b.wire("p", "pack/lead/a", "f/c/1", &thin);
        b.wire("q", "f/c/2", "lamp/in/+", &thin);
        b.wire("m", "pack/lead/b", "lamp/in/-", &thin);
        let claims = b.check();
        claims.open("protected", "m", "short behind it may burn it");
        claims.open("protected", "q", if hold == 2.0 { "has to break" } else { "allows more than this carries" });
    }
}

/// A milliohm shunt in either leg cannot turn a possible overload into a clean bill.
#[test]
fn a_shunt_in_either_leg() {
    for (hot, back) in [("+", "-"), ("-", "+")] {
        let mut b = supply(24.0);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(0.001), vec![]);
        b.port("f", "c", "1 2");
        b.join("f/c/1", "f/c/2", How::Opens { hold: Some(5.0.into()), trip: Some(6.0.into()), volts: Figure::one(32.0) }, vec![]);
        b.limit("f/c", 5.0);
        let wire = awg(20, 2000.0);
        b.wire("first", &format!("psu/out/{hot}"), "r/a", &wire);
        b.wire("next", "r/b", "f/c/1", &wire);
        for name in ["a", "b"] {
            lamp(&mut b, name, 24.0, 1.0);
            b.wire(name, "f/c/2", &format!("{name}/in/{hot}"), &wire);
            b.wire(&format!("{name}-back"), &format!("{name}/in/{back}"), &format!("psu/out/{back}"), &wire);
        }
        let shared = ["first", "next", "f/c/1", "f/c/2", "f/c/(1 2)", "psu/out/(+ -)"];
        let said = b.check();
        for on in shared {
            said.fine("current", on);
        }
        for l in &mut b.w.loads {
            l.peak = Some(5.0);
        }
        let said = b.check();
        for on in shared {
            said.unless("current", on, "0 A to 6 A");
        }
        said.fine("current", "a");
        // Four loaded wires together are good for 4 A each, not 5 A.
        b.w.bundles.push(Bundle { cores: (2..6).collect(), length_mm: Some(2000.0) });
        b.check().unless("current", "a", "4 loaded conductors");
        b.w.bundles.clear();
        b.w.loads[0].amps = Some(9.0);
        b.w.loads[0].peak = None;
        b.w.sources[0].amps = None;
        let said = b.check();
        said.open("current", "psu/out/(+ -)", "0 A to 14 A");
        said.unless("current", "a-back", "0 A to 9 A");
        b.w.joins[0].how = How::Copper;
        b.check().no("current", "a-back", "9 A");
    }
}

/// A second load sees the drop on the common wire, even with a shunt after the fork.
#[test]
fn a_shunt_after_a_shared_wire() {
    let mut b = supply(24.0);
    b.port("s", "", "a b c");
    b.states("s", &["closed", "open"]);
    b.join("s/a", "s/b", How::Copper, vec![Condition::State { part: "s".into(), state: "closed".into() }]);
    b.join("s/b", "s/c", How::Ohms(0.01), vec![]);
    b.limit("s", 5.0);
    lamp(&mut b, "small", 24.0, 0.1);
    lamp(&mut b, "large", 24.0, 9.0);
    let short = awg(20, 100.0);
    b.wire("shared", "psu/out/+", "s/a", &Core { ohm_per_m: Some(0.4), ..awg(20, 1000.0) });
    for (part, pin) in [("small", "s/a"), ("large", "s/c")] {
        b.wire(part, pin, &format!("{part}/in/+"), &short);
        b.wire(&format!("{part}-"), &format!("{part}/in/-"), "psu/out/-", &short);
    }
    let said = b.check();
    said.unless("current", "s/c", "0 A to 9 A");
    said.open("power", "small/in/(+ -)", "depends on the volts");
    b.w.loads[1].amps = Some(1.0);
    b.check().fine("power", "small/in/(+ -)");
}

#[test]
fn a_drive_holds_its_setting_through_a_sense_resistor() {
    for (set, volts) in [("motor", None), ("psu/out", None), ("motor", Some(Volts::of(24.0))), ("psu/out", Some(Volts::of(24.0)))] {
        let mut b = supply(24.0);
        b.w.sources[0].volts = volts;
        b.port("motor", "in", "+ -");
        b.takes("motor/in/+ -", None, Some(2.0)).either_way = true;
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(0.1), vec![]);
        b.wire("p", "psu/out/+", "r/a", &awg(24, 200.0));
        b.wire("q", "r/b", "motor/in/+", &awg(24, 200.0));
        b.wire("m", "motor/in/-", "psu/out/-", &awg(24, 200.0));
        b.set(set, 4.0, None);
        let said = b.check();
        said.no("current", "motor/in/(+ -)", "drives 4 A");
        said.no("current", "p", "carries 4 A");
    }
}

#[test]
fn contacts_share_heat_only_while_loaded_together() {
    let mut b = Bench::default();
    let table = std::sync::Arc::new(ContactLoading {
        at_awg: None,
        source: "reference guideline".into(),
        wire_port: "housing/back".into(),
        single: vec![],
        awg: vec![20, 24],
        loaded: vec![(2, vec![4., 3.]), (6, vec![3., 2.])],
    });
    for port in ["back", "face"] {
        b.port("housing", port, "1 2 3 4");
        b.limit(&format!("housing/{port}"), 5.);
    }
    for p in &mut b.w.pins {
        p.loading = Some(table.clone());
    }
    b.states("select", &["a", "b"]);
    for (i, mode) in [(1, "a"), (3, "b")] {
        let pins = format!("{i} {}", i + 1);
        b.port("in", mode, &pins);
        b.port("out", mode, &pins);
        b.gives(&format!("in/{mode}/{pins}"), 12., 6.).when = vec![Condition::State { part: "select".into(), state: mode.into() }];
        b.takes(&format!("out/{mode}/{pins}"), Some(Volts::of(12.)), Some(3.));
        for k in [i, i + 1] {
            let back = format!("housing/back/{k}");
            let face = format!("housing/face/{k}");
            b.join(&back, &face, How::Copper, vec![]);
            b.wire(&format!("feed{k}"), &format!("in/{mode}/{k}"), &back, &awg(22, 50.));
            b.wire(&format!("trace{k}"), &face, &format!("out/{mode}/{k}"), &awg(20, 50.));
        }
    }
    b.check().fine("current", "housing/face/1");
    b.w.sources[1].when.clear();
    let both = b.check();
    assert_eq!(both.open("current", "housing/face/1", "2 A").held, Some(NOT_SAID));
    assert_eq!(both.of("protected", "housing/face/1").held, Some(NOT_SAID));
    b.core("feed1").size = None;
    assert_eq!(b.check().open("current", "housing/back/1", "wire size").held, Some(NOT_SAID));
    b.core("feed1").size = Some(Size::Awg(20));
    b.check().fine("current", "housing/back/1");
    b.w.loads[0].amps = Some(5.1);
    b.check().no("current", "housing/back/1", "5 A");
    // A rating on one wire size says nothing about the next size, even if the wire itself would carry it.
    let specific =
        std::sync::Arc::new(ContactLoading { at_awg: Some(WireRating { gauge: 22, thickest: 22, max_mm2: 0.35, leads: vec![] }), loaded: vec![], awg: vec![], ..(*table).clone() });
    for p in b.w.pins.iter_mut().filter(|p| p.part == "housing") {
        p.loading = Some(specific.clone());
    }
    b.check().open("current", "housing/face/1", "on 22 AWG only");
    b.core("feed1").size = None;
    b.check().no("current", "housing/face/1", "5 A");
    b.core("feed1").size = Some(Size::Mm2(0.35));
    b.check().no("current", "housing/face/1", "5 A");
    b.core("feed1").size = Some(Size::Awg(22));
    b.check().no("current", "housing/face/1", "5 A");
    b.core("feed1").size = Some(Size::Awg(24));
    b.check().no("current", "housing/face/1", "thinner");
    b.w.loads[0].amps = Some(1.);
    b.check().unless("protected", "housing/face/1", "5 A");
    b.core("feed2").size = Some(Size::Awg(24));
    let grouped = findings(&b.w, &[]).0.into_iter().filter(|f| f.about.on.contains("wired with 24 AWG")).collect::<Vec<_>>();
    assert_eq!(grouped.len(), 1);
    assert!(grouped[0].notes[0].contains("at most 1 A"), "{:?}", grouped[0]);
    let lead = ["maker".into(), "lead".into()];
    let specific = WireRating { gauge: 22, thickest: 20, max_mm2: 0., leads: vec![(lead.clone(), 24, "drawing".into())] };
    for p in b.w.pins.iter_mut().filter(|p| p.part == "housing") {
        std::sync::Arc::make_mut(p.loading.as_mut().unwrap()).at_awg = Some(specific.clone());
    }
    b.core("feed1").part = Some(lead);
    b.core("feed1").size = Some(Size::Mm2(0.205));
    b.core("feed1").loose_size = Some(Size::Awg(24));
    b.check().fine("current", "housing/face/1");
    b.check().open("current", "housing/face/2", "24 AWG");
    b.core("feed2").size = Some(Size::Awg(20));
    b.check().fine("current", "housing/face/2");
}

#[test]
fn a_fitted_plug_shares_its_wire_pin_with_the_board_mate() {
    let mut b = supply(24.);
    b.w.sources[0].amps = Some(1.);
    b.w.sources[0].trip = Some(1.5);
    lamp(&mut b, "load", 24., 0.5);
    b.port("plug", "wire", "");
    b.port("plug", "face", "");
    b.limit("plug/wire", 2.);
    b.join("plug/wire", "plug/face", How::Copper, vec![]);
    b.join("psu/out/+", "plug/wire", How::Copper, vec![]);
    b.wire("red", "plug/wire", "load/in/+", &awg(24, 100.));
    b.wire("black", "psu/out/-", "load/in/-", &awg(24, 100.));
    let p = b.pin("plug/wire");
    b.w.pins[p].loading = Some(std::sync::Arc::new(ContactLoading {
        source: "PH".into(),
        wire_port: "plug/wire".into(),
        single: vec![],
        at_awg: Some(WireRating { gauge: 24, thickest: 24, max_mm2: 0.22, leads: vec![] }),
        awg: vec![],
        loaded: vec![],
    }));
    b.check().open("current", "plug/wire", "Check the wire size");
    b.w.pins[p].fitted = true;
    let said = b.check();
    said.fine("current", "plug/wire");
    said.fine("protected", "plug/wire");
    same_in_any_order(&b.w, &[]);
    b.core("red").loose_size = Some(Size::Awg(26));
    b.check().open("current", "plug/wire", "rating for 26 AWG");
    b.w.loads[0].amps = Some(2.5);
    b.check().no("current", "plug/wire", "thinner");
    b.core("red").loose_size = Some(Size::Awg(22));
    b.check().no("current", "plug/wire", "outside the rated range");
    b.w.loads[0].amps = Some(0.5);
    b.check().open("current", "plug/wire", "rating for 22 AWG");
    b.core("red").loose_size = None;
    b.core("red").size = None;
    b.check().open("current", "plug/wire", "Check the wire size");
    b.core("red").size = Some(Size::Awg(24));
    let board = b.pin("psu/out/+");
    b.w.pins[board].loading = b.w.pins[p].loading.clone();
    b.check().open("current", "plug/wire", "Check the wire size");
    b.w.pins[board].loading = None;
    b.port("other", "contact", "");
    b.join("other/contact", "plug/face", How::Copper, vec![]);
    b.check().open("current", "plug/wire", "Check the wire size");
    b.w.joins.pop();
    // Even a second wire carrying no current makes this ambiguous.
    b.wire("spare", "plug/wire", "open", &awg(28, 100.));
    b.check().open("current", "plug/wire", "Check the wire size");
}

#[test]
fn the_header_and_its_mate_use_the_board_table_and_the_cable_gauge() {
    let mut b = supply(12.);
    lamp(&mut b, "lamp", 12., 3.5);
    for (part, wire_port, amps) in [("plug", "back", 3.), ("header", "face", 4.)] {
        let table = std::sync::Arc::new(ContactLoading {
            at_awg: None,
            source: "maker".into(),
            single: vec![("IEC".into(), 5.), ("UL".into(), 8.)],
            wire_port: format!("{part}/{wire_port}"),
            awg: vec![20, 24],
            loaded: vec![(2, vec![amps, 2.])],
        });
        for port in ["back", "face"] {
            b.port(part, port, "+ -");
            b.limit(&format!("{part}/{port}"), 5.);
            for p in b.w.pins.iter_mut().rev().take(2) {
                p.loading = Some(table.clone());
            }
        }
    }
    for k in ["+", "-"] {
        b.wire(k, &format!("psu/out/{k}"), &format!("plug/back/{k}"), &awg(20, 50.));
        b.join(&format!("plug/face/{k}"), &format!("header/face/{k}"), How::Copper, vec![]);
        for part in ["plug", "header"] {
            b.join(&format!("{part}/back/{k}"), &format!("{part}/face/{k}"), How::Copper, vec![]);
        }
        b.wire(&format!("trace{k}"), &format!("header/back/{k}"), &format!("lamp/in/{k}"), &awg(24, 50.));
    }
    let check = b.check();
    for pin in ["plug/back/+", "header/back/+"] {
        assert!(show(check.fine("current", pin)).contains("4 A"));
    }
    b.w.loads[0].amps = Some(6.);
    let check = b.check();
    for pin in ["plug/back/+", "header/back/+"] {
        assert_eq!(check.open("current", pin, "UL 8 A").held, Some(NOT_SAID));
        assert_eq!(check.of("protected", pin).held, Some(NOT_SAID));
    }
    b.w.loads[0].amps = Some(8.6);
    b.check().no("current", "header/back/+", "8 A");
    b.core("+").size = None;
    b.w.loads[0].amps = Some(20.);
    b.check().no("current", "plug/face/+", "8 A");
}

#[test]
fn a_low_resistance_across_the_supply() {
    let mut b = supply(24.0);
    b.port("r", "", "a b");
    b.join("r/a", "r/b", How::Ohms(0.5), vec![]);
    b.wire("p", "psu/out/+", "r/a", &awg(12, 200.0));
    b.wire("m", "psu/out/-", "r/b", &awg(12, 200.0));
    let said = b.check();
    for on in ["p", "m", "psu/out/(+ -)"] {
        let a = said.no("current", on, "good for").value.unwrap();
        assert!(a > 47.0 && a < 48.0);
    }
    b.w.joins[0].how = How::Ohms(10.0);
    b.check().fine("current", "psu/out/(+ -)");
}

/// A display's reset resistor loses its supply with the board, unless the board also runs from USB.
#[test]
fn a_pull_is_needed_while_the_listener_can_be_powered() {
    let mut b = supply(5.);
    b.states("psu", &["on", "off"]);
    b.w.sources[0].when = vec![Condition::State { part: "psu".into(), state: "on".into() }];
    for part in ["board", "panel"] {
        lamp(&mut b, part, 5., 0.1);
        b.port(part, "reset", "");
        for rail in ["+", "-"] {
            b.wire(&format!("{part}{rail}"), &format!("psu/out/{rail}"), &format!("{part}/in/{rail}"), &RED);
        }
    }
    b.signal("panel/reset", Way::Out).drive = Drive::Sinks;
    b.signal("board/reset", Way::In).volts = Some(Volts::of(5.));
    b.wire("reset", "board/reset", "panel/reset", &RED);
    b.join("panel/reset", "panel/in/+", How::Ohms(10000.), vec![]);
    b.check().fine("signal", "board/reset");
    let pull = b.w.joins.pop().unwrap();
    let missing = b.check();
    let f = missing.open("signal", "board/reset", "pulled up");
    assert!(!f.notes[0].contains("Check the connection"));
    b.w.joins.push(pull);

    b.port("board", "usb", "+ -");
    b.port("battery", "out", "+ -");
    b.gives("battery/out/+ -", 5., 1.);
    for rail in ["+", "-"] {
        b.wire(rail, &format!("battery/out/{rail}"), &format!("board/usb/{rail}"), &RED);
    }
    b.check().open("signal", "board/reset", "battery/out/+");
    b.takes("board/usb/+ -", Some(Volts::of(5.)), Some(0.1));
    b.join("board/usb/-", "board/in/-", How::Copper, vec![]);
    b.check().open("signal", "board/reset", "pulled up");
    b.cut("+");
    b.port("battery", "lead", "");
    b.join("battery/out/+", "battery/lead", How::Ohms(1.), vec![]);
    b.wire("+", "battery/lead", "board/usb/+", &RED);
    b.check().open("signal", "board/reset", "pulled up");
    b.w.sources[1].volts = None;
    b.check().open("signal", "board/reset", "pulled up");

    b.w.sources.pop();
    b.w.unknown_polarity.push([b.pin("battery/out/+"), b.pin("battery/out/-")]);
    b.check().open("signal", "board/reset", "pulled up");
    b.w.unknown_polarity.clear();

    b.cut("+");
    lamp(&mut b, "adapter", 5., 0.1);
    b.port("adapter", "unknown", "");
    b.wire("+", "adapter/unknown", "board/usb/+", &RED);
    b.check().open("signal", "board/reset", "pulled up");
    b.cut("+");
    lamp(&mut b, "bulb", 5., 0.1);
    b.wire("+", "adapter/unknown", "bulb/in/+", &RED);
    b.wire("through", "bulb/in/-", "board/usb/+", &RED);
    b.check().open("signal", "board/reset", "pulled up");
}

#[test]
fn heat_in_a_loom_or_jacket() {
    let make = |cable: bool, pairs: usize, amps: f64, length_mm| {
        let mut b = supply(24.);
        b.w.sources[0].amps = Some(9.);
        b.w.sources[0].trip = Some(10.);
        for i in 0..pairs {
            let l = format!("lamp{i}");
            lamp(&mut b, &l, 24., amps);
            for (k, pin) in ["+", "-"].iter().enumerate() {
                let j = 2 * i + k;
                let name = if cable { format!("lead:{j}") } else { format!("w{j}") };
                b.wire(&name, &format!("psu/out/{pin}"), &format!("{l}/in/{pin}"), &Core { length_mm, ..awg(16, 1.) });
            }
        }
        if !cable {
            b.w.bundles.push(Bundle { cores: (0..2 * pairs).collect(), length_mm });
        }
        b
    };
    let questions = |b: &Bench| findings(&b.w, &[]).0.into_iter().filter(|f| f.notes.iter().any(|n| n.contains("what matters is"))).collect::<Vec<_>>();
    let mut b = make(false, 12, 9., Some(2000.));
    b.check().no("current", "w0", "4.5 A");
    for l in &mut b.w.loads[1..] {
        l.amps = None;
    }
    let said = b.check();
    said.unless("current", "w0", "4.5 A");
    said.unless("protected", "w1", "4.5 A");
    assert_eq!(questions(&b).len(), 1);
    b.w.loads[0].amps = Some(4.);
    b.check().fine("current", "w0");
    b.w.loads[0].amps = Some(11.);
    b.check().no("current", "w0", "10 A");

    let mut b = make(true, 6, 9., None);
    b.check().unless("current", "lead/0", "600 mm");
    assert_eq!(questions(&b).len(), 1);
    for c in &mut b.w.cores {
        c.length_mm = Some(2000.);
    }
    b.check().no("current", "lead/0", "5 A");
    make(true, 2, 7., None).check().fine("current", "lead/0");

    // Only the combination of a long tie and an unknown draw can make four hot wires.
    let mut b = make(false, 2, 9., None);
    b.w.loads[1].amps = None;
    b.check().unless("current", "w0", "600 mm");
    b.w.loads[1].peak = Some(1.);
    b.check().fine("current", "w0");
    b.w.loads[1].peak = None;
    b.core("w0").length_mm = Some(367.);
    b.check().fine("protected", "w0");
    b.core("w0").length_mm = None;
    b.core("w3").length_mm = Some(600.);
    b.check().fine("current", "w0");
}

/// Littelfuse MICRO2, time-current characteristic at 200% of rated current.
#[test]
fn a_fuse_needs_time_to_open() {
    let mut b = supply(12.);
    b.w.sources[0].amps = Some(15.);
    b.w.sources[0].trip = None;
    lamp(&mut b, "lamp", 12., 1.);
    b.w.loads[0].peak = Some(10.);
    b.port("f", "p", "a b");
    b.join("f/p/a", "f/p/b", How::Opens { hold: Some(5.0.into()), trip: Some(6.75.into()), volts: Figure::one(32.) }, vec![]);
    b.wire("in", "psu/out/+", "f/p/a", &awg(20, 100.));
    b.wire("out", "f/p/b", "lamp/in/+", &awg(20, 100.));
    b.wire("back", "lamp/in/-", "psu/out/-", &awg(20, 100.));
    let fuse = "f/p/(a b)";
    b.check().unless("current", fuse, "duration");
    b.check().unless("current", "out", "duration");
    b.w.joins[0].opening = Some([10., 0.15, 5.]);
    b.check().unless("current", fuse, "no sooner than 150 ms");
    b.w.loads[0].duration = Some(0.01);
    b.check().fine("current", fuse);
    b.check().fine("current", "out");
    b.check().fine("current", "back");
    b.w.loads[0].typical_peak = true;
    for on in [fuse, "out"] {
        assert!(show(b.check().fine("current", on)).contains("typical peak of 10 A"), "{on}");
    }
    b.w.loads[0].typical_peak = false;
    b.w.loads[0].amps = None;
    is(b.check().of("current", "out"), NOT_SAID, "at most 0.024 degC");
    is(b.check().of("current", fuse), NOT_SAID, "one pulse from cold");
    b.w.loads[0].amps = Some(1.);
    b.w.loads[0].duration = Some(100.);
    b.check().unless("current", "out", "cannot settle whether it overheats");
    b.w.loads[0].duration = Some(0.15);
    b.check().unless("current", fuse, "within the opening window");
    b.w.loads[0].duration = Some(5.);
    b.check().no("current", fuse, "no later than 5 s");
    b.w.loads[0].peak = Some(9.);
    b.check().unless("current", fuse, "no opening time");
    b.w.loads[0].amps = Some(8.);
    b.check().no("current", fuse, "8 A running");
}

#[test]
fn finder_8041_switching_duty() {
    use LoadKind::*;
    let timer = |load, volts, amps, dc13| {
        let ac = volts != 12.0;
        let mut b = supply(volts);
        b.w.sources[0].ac = ac;
        lamp(&mut b, "load", volts, amps);
        b.w.loads[0].load = Some(load);
        b.w.loads[0].ac = ac;
        b.port("timer", "c", "15 18");
        b.states("timer", &["on", "off"]);
        b.join("timer/c/15", "timer/c/18", How::Copper, vec![Condition::State { part: "timer".into(), state: "on".into() }]);
        for p in b.w.pins.iter_mut().filter(|p| p.port == "timer/c") {
            p.limits = vec![
                Contact { duty: Some((Coil, true)), amps: Some((750. / 230.).into()), volts: Some(230.), ac: Some(true) },
                Contact { duty: Some((Resistive, false)), amps: Some(16.0.into()), volts: Some(250.), ac: Some(true) },
                Contact { duty: Some((Resistive, false)), amps: Some(16.0.into()), volts: Some(24.), ac: Some(false) },
            ];
            if dc13 {
                p.limits.push(Contact { duty: Some((Coil, false)), amps: Some(0.55.into()), volts: Some(125.), ac: Some(false) });
            }
        }
        for (name, from, to) in [("feed", "psu/out/+", "load/in/+"), ("back", "load/in/-", "timer/c/15"), ("return", "timer/c/18", "psu/out/-")] {
            b.wire(name, from, to, &awg(12, 200.));
        }
        b.check()
    };
    timer(Motor, 230., 16., false).open("current", "timer/c/15", "switch for a motor");
    timer(Coil, 12., 0.055, false).open("current", "timer/c/15", "switch for a coil");
    timer(Motor, 230., 25., false).no("current", "timer/c/15", "over even its resistive rating of 16 A");
    timer(Coil, 12., 25., false).no("current", "timer/c/15", "over even its resistive rating of 16 A");
    timer(Resistive, 230., 16., false).fine("current", "timer/c/15");
    timer(Coil, 230., 4., false).no("current", "timer/c/15", "good for 3.26 A");
    timer(Coil, 115., 4., false).open("current", "timer/c/15", "switch for a coil");
    // A contact with a separate DC13 figure must use it, even alongside a higher DC1 rating.
    timer(Coil, 12., 0.055, true).fine("current", "timer/c/15");
    timer(Coil, 12., 1., true).no("current", "timer/c/15", "good for 0.55 A");
}

#[test]
fn even_the_best_contact_rating_may_lack_overload_protection() {
    let mut b = supply(20.);
    b.w.sources[0].volts = Some(Volts(20., 28.8));
    b.w.sources[0].amps = Some(20.);
    b.w.sources[0].trip = None;
    lamp(&mut b, "load", 20., 1.);
    b.port("plug", "p", "1 2");
    b.join("plug/p/1", "plug/p/2", How::Copper, vec![]);
    for p in b.pins("plug/p/1 2") {
        b.w.pins[p].limits.push(Contact { duty: None, amps: Some(5.0.into()), volts: Some(24.), ac: Some(false) });
    }
    for (name, from, to) in [("feed", "psu/out/+", "plug/p/1"), ("out", "plug/p/2", "load/in/+"), ("return", "load/in/-", "psu/out/-")] {
        b.wire(name, from, to, &awg(12, 200.));
    }
    b.check().unless("protected", "plug/p/1", "5 A");
    b.check().open("current", "plug/p/1", "does not cover the whole range");
}

#[test]
fn between_two_dc1_points() {
    use LoadKind::*;
    let rated = |load, Volts(volts, top), amps, exact| {
        let mut b = supply(volts);
        lamp(&mut b, "load", volts, amps);
        b.w.loads[0].load = Some(load);
        b.w.sources[0].volts = Some(Volts(volts, top));
        b.w.loads[0].volts = Some(Volts(volts, top));
        b.port("timer", "c", "15 18");
        b.states("timer", &["on", "off"]);
        b.join("timer/c/15", "timer/c/18", How::Copper, vec![Condition::State { part: "timer".into(), state: "on".into() }]);
        for p in b.pins("timer/c/15 18") {
            for (v, a) in [(24., 16.), (110., 0.3), (220., 0.12)] {
                b.w.pins[p].limits.push(Contact { duty: Some((Resistive, exact && v == 24.)), amps: Some(a.into()), volts: Some(v), ac: Some(false) });
            }
        }
        for (name, from, to) in [("feed", "psu/out/+", "load/in/+"), ("back", "load/in/-", "timer/c/15"), ("return", "timer/c/18", "psu/out/-")] {
            b.wire(name, from, to, &awg(12, 200.));
        }
        b.check()
    };
    let p = "timer/c/15";
    let timer = |load, volts, amps| rated(load, volts, amps, false);
    for range in [Volts(22., 26.), Volts(24., 26.), Volts(22., 24.)] {
        rated(Resistive, range, 1., true).open("current", p, "does not cover the whole range");
    }
    rated(Resistive, Volts::of(24.), 1., true).fine("current", p);
    rated(Resistive, Volts::of(26.), 1., true).no("current", p, "0.3 A");
    timer(Resistive, Volts::of(48.), 0.3).fine("current", p);
    timer(Resistive, Volts(24., 48.), 0.2).fine("current", p);
    timer(Resistive, Volts(24., 48.), 5.).open("current", p, "does not cover the whole range");
    timer(Resistive, Volts(24., 48.), 20.).no("current", p, "16 A");
    for load in [Resistive, Coil, Motor] {
        timer(load, Volts::of(48.), 5.).open("current", p, "the maker gives 0.3 A at 110 V and nothing at 48 V");
        timer(load, Volts::of(48.), 20.).no("current", p, "16 A");
        timer(load, Volts::of(110.), 5.).no("current", p, "0.3 A");
        timer(load, Volts::of(150.), 0.4).no("current", p, "0.3 A");
    }
}

#[test]
fn contact_range_question_once_per_supply() {
    let mut b = supply(24.);
    b.w.sources[0].volts = Some(Volts(20., 28.8));
    b.port("load", "in", "+ -");
    b.takes("load/in/+ -", Some(Volts(20., 28.8)), Some(2.));
    for (pin, volts) in [("+", 24.), ("-", 26.)] {
        let from = format!("psu/out/{pin}");
        let to = format!("load/in/{pin}");
        let p = b.pin(&to);
        b.w.pins[p].limits = vec![Contact { amps: Some(5.0.into()), volts: Some(volts), ..Contact::default() }];
        b.wire(pin, &from, &to, &awg(14, 100.));
    }
    let questions = |b: &Bench| findings(&b.w, &[]).0.into_iter().filter(|f| f.about.on.starts_with("contacts on ")).collect::<Vec<_>>();
    let grouped = questions(&b);
    assert_eq!(grouped.len(), 1);
    let notes = grouped[0].notes.join(" ");
    for text in ["20 to 28.8 V", "24 V: load/in/+", "26 V: load/in/-"] {
        assert!(notes.contains(text), "{notes}");
    }
    for p in b.pins("load/in/+ -") {
        b.w.pins[p].limits[0].volts = Some(30.);
    }
    assert!(questions(&b).is_empty());
    b.check().fine("current", "load/in/+");
}

#[test]
fn switched_board_rails_keep_their_output_limit() {
    let mut b = supply(24.);
    lamp(&mut b, "coil", 24., 0.2);
    b.w.loads[0].load = Some(LoadKind::Coil);
    b.port("board", "in", "+ -");
    b.takes("board/in/+ -", Some(Volts::of(24.)), Some(0.1));
    b.port("board", "out", "+ -");
    b.limit("board/out", 2.);
    b.states("board", &["on", "off"]);
    for pole in ["+", "-"] {
        let input = format!("board/in/{pole}");
        let output = format!("board/out/{pole}");
        b.join(&input, &output, How::Copper, vec![Condition::State { part: "board".into(), state: "on".into() }]);
        b.wire(&format!("supply{pole}"), &format!("psu/out/{pole}"), &input, &awg(16, 200.));
        b.wire(&format!("load{pole}"), &output, &format!("coil/in/{pole}"), &awg(16, 200.));
    }
    b.check().fine("current", "board/out/-");
    b.w.loads[0].amps = Some(3.);
    b.check().no("current", "board/out/-", "good for 2 A");
    // With isolated bare contacts the same coil needs a switching figure.
    b.w.loads.pop();
    b.w.loads[0].amps = Some(0.2);
    b.check().open("current", "board/out/-", "switch for a coil at 24 V dc");
    b.w.loads[0].amps = Some(3.);
    b.check().no("current", "board/out/-", "good for 2 A");
    for p in b.pins("board/out/+ -") {
        b.w.pins[p].limits = vec![Contact { amps: Some(2.0.into()), volts: Some(30.), ac: Some(false), duty: None }];
    }
    b.check().no("current", "board/out/-", "good for 2 A");
    b.w.loads[0].amps = Some(0.2);
    b.w.sources[0].volts = Some(Volts::of(48.));
    b.w.loads[0].volts = Some(Volts::of(48.));
    b.check().no("current", "board/out/-", "48 V dc");
}

#[test]
fn a_strapped_input_needs_a_high_down_to_cut_off() {
    let mut b = supply(5.0);
    lamp(&mut b, "mcu", 5.0, 0.1);
    b.port("mcu", "io", "a");
    b.signal("mcu/io/a", Way::In).volts = Some(Volts::of(5.0));
    b.wire("strap", "psu/out/+", "mcu/io/a", &awg(24, 100.0));
    b.wire("back", "psu/out/-", "mcu/in/-", &awg(24, 100.0));
    b.w.sources[0].volts = Some(Volts(1.5, 5.0));
    b.check().unless("signal", "mcu/io/a", "1.5 V");
    b.w.signals[0].volts = None;
    b.w.signals[0].stands = Some(5.25);
    b.w.sources[0].volts = Some(Volts(9.6, 12.6));
    b.check().no("signal", "mcu/io/a", "stands 5.25 V");
}

#[test]
fn a_shared_pull_sets_both_inputs_without_hiding_excess_voltage() {
    let mut b = supply(5.0);
    lamp(&mut b, "mcu", 5.0, 0.1);
    b.port("mcu", "io", "a b");
    b.port("r", "p", "1 2");
    for rail in ["+", "-"] {
        b.wire(rail, &format!("psu/out/{rail}"), &format!("mcu/in/{rail}"), &awg(22, 100.0));
    }
    for pin in ["mcu/io/a", "mcu/io/b"] {
        b.signal(pin, Way::In).volts = Some(Volts::of(5.0));
        b.wire(pin, pin, "r/p/1", &awg(24, 100.0));
    }
    b.join("r/p/1", "r/p/2", How::Ohms(10000.0), vec![]);
    b.check().no("signal", "mcu/io/a", "only ins");
    b.w.signals[0].pull = Some(Level::High);
    b.check().no("signal", "mcu/io/a", "only ins");
    let other = b.w.signals.pop().unwrap();
    b.check().open("signal", "mcu/io/a", "nothing says what else");
    b.w.signals.push(other);
    b.w.signals[0].pull = None;
    b.wire("bias", "r/p/2", "psu/out/+", &awg(24, 100.0));
    let both = b.check();
    both.fine("signal", "mcu/io/a");
    both.fine("signal", "mcu/io/b");
    b.port("down", "p", "a b");
    b.join("down/p/a", "down/p/b", How::Ohms(10000.0), vec![]);
    b.wire("top", "down/p/a", "mcu/io/a", &awg(24, 100.0));
    b.wire("bottom", "down/p/b", "psu/out/-", &awg(24, 100.0));
    b.check().open("signal", "mcu/io/a", "both high and low");
    b.w.sources[0].volts = Some(Volts(3.0, 5.0));
    b.w.signals[0].stands = Some(3.3);
    b.check().open("signal", "mcu/io/a", "both high and low");
    b.cut("bottom");
    b.port("bias", "out", "+ -");
    b.gives("bias/out/+ -", 1.2, 1.0);
    b.wire("return", "bias/out/-", "psu/out/-", &awg(24, 100.0));
    b.wire("bottom", "down/p/b", "bias/out/+", &awg(24, 100.0));
    b.check().open("signal", "mcu/io/a", "different rails");
    b.w.sources[0].volts = Some(Volts::of(5.0));
    b.cut("top");
    b.check().no("signal", "mcu/io/a", "stands 3.3 V");
    b.cut("mcu/io/b");
    b.check().no("signal", "mcu/io/a", "stands 3.3 V");
    b.w.signals[0].stands = None;
    lamp(&mut b, "sensor", 5.0, 0.1);
    b.port("sensor", "io", "out");
    b.wire("sensor", "sensor/io/out", "mcu/io/a", &awg(24, 100.0));
    b.check().open("signal", "mcu/io/a", "sensor/io/out");
}

#[test]
fn a_flyback_diode_must_be_across_the_winding_after_opening() {
    let mut b = supply(12.0);
    lamp(&mut b, "valve", 12.0, 0.32);
    b.w.loads[0].load = Some(LoadKind::Coil);
    b.port("switch", "p", "a b");
    b.states("switch", &["on", "off"]);
    b.join("switch/p/a", "switch/p/b", How::Copper, vec![Condition::State { part: "switch".into(), state: "on".into() }]);
    b.wire("v", "psu/out/+", "valve/in/+", &awg(22, 100.));
    b.wire("d", "valve/in/-", "switch/p/a", &awg(22, 100.));
    b.wire("g", "switch/p/b", "psu/out/-", &awg(22, 100.));
    b.check().open("flyback", "switch/p/(a b)", "valve/in/-");
    // A bidirectional TVS across the valve is not a forward short.
    let winding = [b.pin("valve/in/+"), b.pin("valve/in/-")];
    b.w.clamps = vec![winding, [winding[1], winding[0]]];
    let protected = b.check();
    protected.fine("power", "psu/out/(+ -)");
    assert!(!protected.0.iter().any(|f| f.about.what == "flyback"));
    // A low-side driver clamps its switched output to its own return.
    b.w.clamps = vec![[b.pin("switch/p/a"), b.pin("switch/p/b")]];
    assert!(!b.check().0.iter().any(|f| f.about.what == "flyback"));
    same_in_any_order(&b.w, &[]);
    b.w.clamps[0].reverse();
    b.check().open("flyback", "switch/p/(a b)", "valve/in/-");
    b.w.clamps.clear();
    b.port("diode", "p", "A K");
    b.wire("a", "diode/p/A", "psu/out/-", &awg(22, 100.));
    b.wire("k", "diode/p/K", "psu/out/+", &awg(22, 100.));
    b.w.flybacks.push([b.pin("diode/p/A"), b.pin("diode/p/K")]);
    b.check().open("flyback", "switch/p/(a b)", "valve/in/-");
    b.cut("a");
    b.wire("a", "diode/p/A", "valve/in/-", &awg(22, 100.));
    let protected = b.check();
    assert!(!protected.0.iter().any(|f| f.about.what == "flyback"));
    protected.fine("power", "psu/out/(+ -)");
    b.w.flybacks[0].reverse();
    b.check().no("power", "psu/out/(+ -)", "forward");
    same_in_any_order(&b.w, &[]);
}

#[test]
fn only_a_switched_nonreversing_winding_asks_once_per_output() {
    let mut b = supply(12.);
    b.port("drive", "p", "v a b g");
    b.states("drive", &["forward", "off", "reverse"]);
    let when = |state: &str| vec![Condition::State { part: "drive".into(), state: state.into() }];
    b.join("drive/p/v", "drive/p/a", How::Copper, when("forward"));
    b.wire("v", "psu/out/+", "drive/p/v", &awg(22, 100.));
    b.wire("g", "drive/p/g", "psu/out/-", &awg(22, 100.));
    b.wire("return", "drive/p/b", "drive/p/g", &awg(22, 100.));
    for m in ["left", "right"] {
        lamp(&mut b, m, 12., 0.2);
        b.wire(&format!("{m}+"), &format!("{m}/in/+"), "drive/p/a", &awg(22, 100.));
        b.wire(&format!("{m}-"), &format!("{m}/in/-"), "drive/p/b", &awg(22, 100.));
    }
    let count = |b: &Bench| b.check().0.iter().filter(|f| f.about.what == "flyback").count();
    b.w.loads[0].load = Some(LoadKind::Resistive);
    assert_eq!(count(&b), 0);
    for l in &mut b.w.loads {
        l.load = Some(LoadKind::Motor);
        l.either_way = true;
    }
    assert_eq!(count(&b), 1);
    b.wire("bypass", "drive/p/v", "drive/p/a", &awg(22, 100.));
    assert_eq!(count(&b), 0);
    b.cut("bypass");
    b.cut("return");
    b.join("drive/p/b", "drive/p/g", How::Copper, when("forward"));
    b.join("drive/p/v", "drive/p/b", How::Copper, when("reverse"));
    b.join("drive/p/a", "drive/p/g", How::Copper, when("reverse"));
    assert_eq!(count(&b), 0);
}

/// The earth of what takes mains is asked for whatever its wiring says of it. Of a supply whose whole input is said to stay bare it is not.
#[test]
fn an_earth_that_stays_bare_on_purpose() {
    let bench = |fed: bool, unused: bool| {
        let mut b = supply(24.0);
        b.port("psu", "in", "l n fg");
        b.takes("psu/in/l n", Some(Volts(100.0, 240.0)), Some(0.5)).ac = true;
        b.earth("psu/in/fg", false);
        b.port("wall", "out", "l n");
        b.gives("wall/out/l n", 230.0, 10.0).ac = true;
        if fed {
            b.wire("l", "wall/out/l", "psu/in/l", &awg(16, 200.0));
            b.wire("n", "wall/out/n", "psu/in/n", &awg(16, 200.0));
        }
        b.w.pins.iter_mut().filter(|p| p.port == "psu/in").for_each(|p| p.unused = unused);
        b.check()
    };
    let asked = |said: &Said| said.0.iter().any(|f| f.about.what == "power" && f.about.on == "psu/in/fg");
    assert!(asked(&bench(true, true)) && asked(&bench(true, false)) && asked(&bench(false, false)));
    assert!(!asked(&bench(false, true)));
    let forgot = bench(true, false);
    let f = forgot.no("unwired", "psu/in", "nothing is on psu/in/fg");
    assert!(!f.notes.concat().contains("(unused"), "{}", show(f));
}

/// Mains are on a box that only passes them, and on what makes them of 24 V: each needs its earth, whatever the wiring says of it.
#[test]
fn an_earth_of_what_takes_no_mains() {
    for (volts, passes, asked) in [(230.0, true, true), (24.0, true, false), (230.0, false, true), (24.0, false, false)] {
        let mut b = Bench::default();
        b.port("box", "out", "l n");
        b.port("box", "frame", "pe");
        b.earth("box/frame/pe", false);
        if passes {
            b.port("wall", "out", "l n");
            b.gives("wall/out/l n", volts, 10.0).ac = true;
            b.port("box", "in", "l n");
            b.join("box/in/l", "box/out/l", How::Copper, vec![]);
            b.join("box/in/n", "box/out/n", How::Copper, vec![]);
            b.wire("l", "wall/out/l", "box/in/l", &awg(16, 200.0));
            b.wire("n", "wall/out/n", "box/in/n", &awg(16, 200.0));
        } else {
            b.gives("box/out/l n", volts, 1.0).ac = true;
        }
        lamp(&mut b, "lamp", volts, 0.5);
        b.w.loads.last_mut().unwrap().ac = true;
        b.wire("x", "box/out/l", "lamp/in/+", &awg(16, 200.0));
        b.wire("y", "box/out/n", "lamp/in/-", &awg(16, 200.0));
        let pe = b.pin("box/frame/pe");
        b.w.pins[pe].unused = true;
        let said = b.check();
        assert_eq!(said.0.iter().any(|f| f.about.what == "power" && f.about.on == "box/frame/pe" && f.held != Some(NO_FAULT)), asked, "{volts} {passes}");
    }
}

/// A bridge can join its supply's + to its -, with every contact closed. A pin on the - alone is not told to be on both, and a motor's is only
/// said to be brought there.
#[test]
fn a_pin_is_where_the_copper_has_it() {
    let mut b = supply(12.0);
    b.port("drive", "vm", "+ -");
    b.takes("drive/vm/+ -", Some(Volts::of(12.0)), Some(0.1));
    b.port("drive", "logic", "vdd gnd en");
    b.takes("drive/logic/vdd gnd", Some(Volts(3.0, 5.5)), Some(0.01));
    b.signal("drive/logic/en", Way::In);
    b.port("drive", "out", "a");
    b.port("m", "in", "1 2");
    b.takes("m/in/1 2", Some(Volts::of(12.0)), Some(1.0));
    b.join("drive/vm/-", "drive/logic/gnd", How::Copper, vec![]);
    let en = b.pin("drive/logic/en");
    b.join("drive/vm/+", "drive/out/a", How::Copper, vec![Condition::High(en)]);
    b.join("drive/vm/-", "drive/out/a", How::Copper, vec![Condition::State { part: "drive".into(), state: "braked".into() }]);
    b.states("drive", &["runs", "braked"]);
    for (wire, from, to) in [("p", "psu/out/+", "drive/vm/+"), ("n", "psu/out/-", "drive/vm/-"), ("a", "drive/out/a", "m/in/1")] {
        b.wire(wire, from, to, &awg(16, 200.0));
    }
    let said = b.check();
    let f = said.no("power", "drive/logic/(vdd gnd)", "drive/logic/gnd is on psu/out/-");
    assert!(!f.notes.concat().contains("psu/out/+"), "{}", show(f));
    said.no("power", "m/in/(1 2)", "m/in/1 is brought by contacts to psu/out/+ and psu/out/-; nothing is on m/in/2");
}

/// Its size is said. How long it is nobody can say of a wire that could not be laid, and the answer names what tells why.
#[test]
fn a_wire_that_is_not_laid() {
    let mut b = supply(24.0);
    lamp(&mut b, "lamp", 24.0, 1.0);
    b.wire("root/loom/far", "psu/out/+", "lamp/in/+", &Core { length_mm: None, ..awg(16, 0.0) });
    b.wire("root/loom/back", "psu/out/-", "lamp/in/-", &awg(16, 200.0));
    let said = b.check();
    let f = said.open("power", "lamp/in/(+ -)", "wire root/loom/far are not known: it is not laid");
    assert!(f.notes.concat().contains("wiring:root/loom/laid/far says why") && f.lacks[0].figure == "the length of wire {}, once it is laid", "{f:?}");
}

/// A supply set to the wrong mains is wrong from the moment it is switched on, and a coil that it pulls in later is no cause of it.
#[test]
fn a_fault_that_was_there_before_the_coil() {
    let mut b = supply(24.0);
    lamp(&mut b, "lamp", 24.0, 1.0);
    b.port("psu", "in", "l n");
    b.takes("psu/in/l n", Some(Volts(90.0, 132.0)), Some(1.0)).ac = true;
    let input = b.pins("psu/in/l n");
    b.w.sources[0].when = vec![powered(&input)];
    b.port("wall", "out", "l n");
    b.gives("wall/out/l n", 230.0, 10.0).ac = true;
    b.port("k", "coil", "1 2");
    b.takes("k/coil/1 2", Some(Volts::of(24.0)), Some(0.1));
    b.port("k", "main", "1 2");
    let coil = b.pins("k/coil/1 2");
    b.join("k/main/1", "k/main/2", How::Copper, vec![powered(&coil)]);
    for (wire, from, to) in [
        ("l", "wall/out/l", "psu/in/l"),
        ("n", "wall/out/n", "psu/in/n"),
        ("c", "psu/out/+", "k/coil/1"),
        ("d", "psu/out/-", "k/coil/2"),
        ("e", "psu/out/+", "k/main/1"),
        ("f", "k/main/2", "lamp/in/+"),
        ("g", "lamp/in/-", "psu/out/-"),
    ] {
        b.wire(wire, from, to, &awg(16, 200.0));
    }
    let said = b.check();
    let f = said.no("power", "psu/in/(l n)", "230 V");
    assert!(!f.notes.concat().contains("so it is after"), "{}", show(f));
}

/// The ohms of a contact say the most that they let through, and not that so much flows.
#[test]
fn what_ohms_let_through() {
    let mut b = supply(24.0);
    lamp(&mut b, "lamp", 24.0, 1.0);
    b.port("s", "c", "1 2");
    b.join("s/c/1", "s/c/2", How::Ohms(0.05), vec![]);
    b.wire("p", "psu/out/+", "s/c/1", &awg(16, 200.0));
    b.wire("q", "s/c/2", "lamp/in/+", &awg(28, 200.0));
    b.wire("m", "psu/out/-", "lamp/in/-", &awg(16, 200.0));
    let said = b.check();
    let told: String = said.0.iter().filter(|f| f.about.what == "protected").map(show).collect();
    assert!(told.contains("0.05 ohm, lets no more than 480 A through at 24 V") && !told.contains("passes"), "{told}");
}
