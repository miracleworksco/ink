//! More volts on a conductor or a contact than it is made for, with no load too. The cases are those of the board checker this replaces,
//! by the volts a make states: ac to earth, rms.
use crate::build::*;
use ink_wiring::*;

fn made(size: Size, volts: f64) -> Core {
    Core { size: Some(size), volts: Some(volts), ..awg(20, 200.0) }
}

/// Supplies by name, volts and whether they are ac; `-` of each on `t/0`.
fn supplies(of: &[(&str, f64, bool)]) -> Bench {
    let mut b = Bench::default();
    b.port("t", "", "0 1 2 3");
    for (name, volts, ac) in of {
        b.port(name, "out", "+ -");
        b.gives(&format!("{name}/out/+ -"), *volts, 4.0).ac = *ac;
    }
    b
}

fn together(b: &mut Bench) {
    b.w.bundles.push(Bundle { cores: (0..b.w.cores.len()).collect(), length_mm: Some(100.0) });
}

/// Two wires of `make` from a supply, held together, to a lamp or to a connector good for `contact` volts that nothing is on.
fn pair(volts: f64, ac: bool, make: &Core, contact: Option<f64>) -> Said {
    let mut b = supplies(&[("psu", volts, ac)]);
    b.port("end", "in", "+ -");
    match contact {
        Some(volts) => b.w.pins.iter_mut().filter(|p| p.part == "end").for_each(|p| p.limits = vec![Contact { duty: None, amps: Some(3.0.into()), volts: Some(volts), ac: None }]),
        None => b.takes("end/in/+ -", Some(Volts::of(volts)), Some(0.5)).ac = ac,
    }
    b.wire("plus", "psu/out/+", "end/in/+", make);
    b.wire("minus", "psu/out/-", "end/in/-", make);
    together(&mut b);
    b.check()
}

#[test]
fn a_supply_above_the_insulation() {
    let awg = |volts| made(Size::Awg(20), volts);
    for contact in [None, Some(600.0)] {
        let said = pair(400.0, false, &awg(300.0), contact);
        said.no("insulated", "plus", "it stands at 400 V dc against psu/out/-, and its insulation bears 300 V");
        said.no("insulated", "minus", "400 V dc are between it and plus, held together with it");
        pair(400.0, false, &awg(400.0), contact).clean();
    }
    // Neutrik specifies below 50 V. Its inclusive model ceiling is one microvolt lower.
    pair(50.0, false, &awg(600.0), Some(49.999999)).no("insulated", "end/in/+", "50 V dc against psu/out/-, and its contact is good for just under 50 V");
    pair(50.0002, false, &awg(50.0001), None).no("insulated", "plus", "50.0002 V dc against psu/out/-, and its insulation bears 50.0001 V");
    // A connector that nothing is on, for 24 V.
    let open = pair(400.0, false, &awg(600.0), Some(24.0));
    open.no("insulated", "end/in/+", "it stands at 400 V dc against psu/out/-, and its contact is good for 24 V");
    open.no("insulated", "end/in/-", "400 V dc are between it and end/in/+");
}

/// Mains are said by their rms, and so is what bears them; the peak is told. An IEC cable may bear 1.5 times as much dc, and a make in mm2 may
/// be one: that is asked, not taken.
#[test]
fn rms_and_peak_and_dc() {
    let (awg, metric) = (made(Size::Awg(20), 300.0), made(Size::Mm2(1.5), 300.0));
    let mains = pair(230.0, true, &awg, Some(250.0));
    mains.clean();
    assert!(mains.fine("insulated", "plus").notes[0].contains("230 V ac, rms, 325 at the peak"));
    pair(400.0, true, &awg, None).no("insulated", "plus", "400 V ac, rms, 566 at the peak");
    pair(400.0, true, &metric, None).no("insulated", "plus", "its insulation bears 300 V");
    pair(400.0, false, &metric, None).open("insulated", "plus", "unless its maker allows more of dc, as IEC 60227-1, 3.3 does, 1.5 times");
    pair(460.0, false, &metric, None).no("insulated", "plus", "460 V dc");
    pair(120.0, true, &awg, Some(100.0)).no("insulated", "end/in/+", "good for 100 V");
}

/// +48 beside -48 is 96: held together, or side by side in a connector. In one jacket its maker may allow more between two cores than to
/// earth, and that is asked. Apart it is 48 to what they share.
#[test]
fn between_two_that_lie_together() {
    for (jacket, held, bears, fault) in [(true, false, 60.0, true), (true, false, 96.0, false), (false, true, 60.0, true), (false, false, 60.0, false), (false, false, 47.0, true)]
    {
        let mut b = supplies(&[("up", 48.0, false), ("down", 48.0, false)]);
        b.port("ground", "", "pe");
        b.port("end", "", "1 2 3");
        let make = made(Size::Awg(20), bears);
        b.wire("mid", "up/out/-", "down/out/+", &made(Size::Awg(20), 300.0));
        b.earth("ground/pe", true);
        b.wire("bond", "up/out/-", "ground/pe", &made(Size::Awg(20), 300.0));
        b.wire(if jacket { "pwr:1" } else { "a" }, "up/out/+", "end/1", &make);
        b.wire(if jacket { "pwr:2" } else { "b" }, "down/out/-", "end/2", &make);
        if held {
            together(&mut b);
        }
        b.w.pins.iter_mut().filter(|p| p.part == "end").for_each(|p| p.limits = vec![Contact { duty: None, volts: Some(if fault { 60.0 } else { 100.0 }), ..Contact::default() }]);
        let said = b.check();
        for (on, pin) in [(if jacket { "pwr/1" } else { "a" }, "end/1"), (if jacket { "pwr/2" } else { "b" }, "end/2")] {
            let volts = if bears < 48.0 { "48 V dc" } else { "96 V dc" };
            if fault && jacket {
                let f = said.of("insulated", on);
                assert!(
                    f.held == Some(HANGS) && f.notes[0].contains("unless its maker allows more between two cores") && f.notes[0].contains("96 V dc are between it"),
                    "{}",
                    show(f)
                );
                said.no("insulated", pin, "96 V dc");
            } else if fault {
                said.no("insulated", on, volts);
                said.no("insulated", pin, "96 V dc");
            } else {
                said.fine("insulated", on);
                said.fine("insulated", pin);
            }
        }
    }
}

/// 48 V on one leg of a splice is on its trunk and on its other leg, and on a lamp's return that is open.
#[test]
fn what_is_behind_a_splice_or_a_lamp() {
    let mut b = supplies(&[("psu", 48.0, false)]);
    let (thin, good) = (made(Size::Awg(20), 36.0), made(Size::Awg(20), 60.0));
    b.port("lamp", "in", "+ -");
    b.takes("lamp/in/+ -", Some(Volts::of(48.0)), Some(0.5));
    b.states("s", &["on", "off"]);
    b.port("s", "c", "1 2");
    b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
    b.port("far", "", "x");
    for (name, from, to, make) in [
        ("input", "psu/out/+", "t/1", &good),
        ("trunk", "t/1", "lamp/in/+", &thin),
        ("other", "t/1", "far/x", &thin),
        ("return", "lamp/in/-", "s/c/1", &thin),
        ("home", "s/c/2", "psu/out/-", &thin),
    ] {
        b.wire(name, from, to, make);
    }
    let said = b.check();
    let nos: Vec<String> = said.nos().into_iter().filter(|n| n.starts_with("insulated")).collect();
    assert_eq!(nos, ["insulated on other", "insulated on return", "insulated on trunk"]);
    assert!(said.no("insulated", "return", "48 V dc").notes.iter().any(|n| n == "so it is after: s off"));
    // Of a lamp whose amps nobody says the same is known.
    b.w.loads[0].amps = None;
    b.check().no("insulated", "return", "48 V dc");
}

/// Wires of two supplies that share nothing: each bears what the other has. A jacket round the other may part them.
#[test]
fn beside_another_supply() {
    let beside = |cable: bool, volts: f64| {
        let mut b = supplies(&[("wall", 230.0, true), ("psu", 24.0, false)]);
        for (load, volts, ac) in [("heater", 230.0, true), ("fan", 24.0, false)] {
            b.port(load, "in", "+ -");
            b.takes(&format!("{load}/in/+ -"), Some(Volts::of(volts)), Some(0.5)).ac = ac;
        }
        let (mains, low) = (made(Size::Awg(18), 300.0), made(Size::Awg(20), volts));
        for (name, from, to, make) in [
            (if cable { "cord:l" } else { "l" }, "wall/out/+", "heater/in/+", &mains),
            (if cable { "cord:n" } else { "n" }, "wall/out/-", "heater/in/-", &mains),
            ("f+", "psu/out/+", "fan/in/+", &low),
            ("f-", "psu/out/-", "fan/in/-", &low),
        ] {
            b.wire(name, from, to, make);
        }
        together(&mut b);
        b.check()
    };
    beside(false, 60.0).no("insulated", "f+", "it needs a 230 V rating beside l, held together with it, which stands at 230 V ac, rms, 325 at the peak against wall/out/-");
    beside(false, 300.0).clean();
    let parted = beside(true, 60.0);
    parted.clean();
    assert!(parted.fine("insulated", "f+").left_out[0].contains("whether the jacket of the other parts them well enough: it needs a 230 V rating beside cord/l"));
}

/// A wrong wire hangs a heater from the mains on the return of 24 V. What is between the two supplies hangs on what else is at earth: it is
/// said, with the heater, and no wire is accused of it; and what a wire has against its own supply is told as ever.
#[test]
fn two_supplies_that_meet_in_a_load() {
    let said = |lamp: bool, bears: f64| {
        let mut b = supplies(&[("wall", 230.0, true), ("psu", 24.0, false)]);
        b.port("heater", "in", "1 2");
        b.takes("heater/in/1 2", Some(Volts::of(230.0)), Some(0.5)).ac = true;
        b.port("lamp", "in", "1 2");
        b.wire("hot", "wall/out/+", "heater/in/1", &made(Size::Awg(20), bears));
        if lamp {
            // Two in a row, and what is between them.
            b.takes("lamp/in/1 2", Some(Volts::of(230.0)), Some(0.5)).ac = true;
            b.wire("mid", "heater/in/2", "lamp/in/1", &made(Size::Awg(20), 60.0));
            b.wire("wrong", "lamp/in/2", "psu/out/-", &made(Size::Awg(20), 60.0));
        } else {
            b.wire("wrong", "heater/in/2", "psu/out/-", &made(Size::Awg(20), 60.0));
        }
        b.wire("up", "psu/out/+", "t/1", &made(Size::Awg(20), 60.0));
        b.check()
    };
    for lamp in [false, true] {
        let said = said(lamp, 300.0);
        for on in ["hot", "wrong", "up", "mid"].into_iter().filter(|on| lamp || *on != "mid") {
            let not = said.fine("insulated", on).left_out.iter().find(|l| l.contains("which are not known: they meet only through ")).expect(on);
            assert!(["wall/out/-", "psu/out/-", "heater/in/(1 2)"].iter().all(|name| not.contains(name)) && not.contains("lamp/in/(1 2)") == lamp, "{not}");
        }
    }
    said(false, 100.0).no("insulated", "hot", "it stands at 230 V ac, rms, 325 at the peak against wall/out/-");
}

/// A heater's return on earth in place of the neutral, with nothing else on earth: that wire is at earth, not at the 230 V of the heater.
#[test]
fn earth_stands_at_earth() {
    let mut b = supplies(&[("wall", 230.0, true)]);
    b.port("ground", "", "pe");
    let pin = b.pin("ground/pe");
    b.w.earths.push(Earth { pin, origin: true });
    b.port("heater", "in", "1 2");
    b.takes("heater/in/1 2", Some(Volts::of(230.0)), Some(0.5)).ac = true;
    b.wire("hot", "wall/out/+", "heater/in/1", &made(Size::Awg(20), 300.0));
    b.wire("pe", "heater/in/2", "ground/pe", &made(Size::Awg(20), 60.0));
    let said = b.check();
    assert!(said.fine("insulated", "pe").notes[0].contains("0 V dc against ground/pe"));
    assert!(said.fine("insulated", "hot").left_out.iter().any(|l| l.contains("they meet only through heater/in/(1 2)")));
}

/// Three phases of 400 V are 231 V to their middle, and 400 between two.
#[test]
fn three_phases() {
    let said = |size: Size, volts: f64, cores: Option<f64>| {
        let mut b = Bench::default();
        b.port("grid", "out", "1 2 3");
        b.gives("grid/out/1 2 3", 400.0, 4.0).ac = true;
        b.port("m", "in", "1 2 3");
        b.takes("m/in/1 2 3", Some(Volts::of(400.0)), Some(1.0)).ac = true;
        for k in 1..4 {
            b.wire(&format!("cable:{k}"), &format!("grid/out/{k}"), &format!("m/in/{k}"), &Core { between_volts: cores, ..made(size, volts) });
        }
        b.check()
    };
    // To its middle 300 V are enough. Between two of its cores they are not, unless its maker says that they bear more.
    for size in [Size::Awg(18), Size::Mm2(1.5)] {
        let f = said(size, 300.0, None);
        let f = f.of("insulated", "cable/1");
        assert!(f.held == Some(HANGS) && f.notes[0].contains("400 V ac, rms, 566 at the peak are between it and cable/"), "{}", show(f));
        said(size, 300.0, Some(500.0)).clean();
        said(size, 300.0, Some(300.0)).no("insulated", "cable/1", "its insulation bears 300 V");
        said(size, 200.0, Some(500.0)).no("insulated", "cable/1", "231 V ac");
    }
}

/// A make that says no volts is asked for them where the volts are no longer extra-low; where a supply's are not said, it is asked for those, once.
#[test]
fn what_nobody_said() {
    let none = Core { volts: None, ..awg(20, 200.0) };
    pair(230.0, true, &none, None).open("insulated", "plus", "its make does not say what volts its insulation bears");
    pair(24.0, false, &none, None).fine("insulated", "plus");
    let mut b = supplies(&[("psu", 400.0, false)]);
    b.w.sources[0].volts = None;
    b.wire("plus", "psu/out/+", "t/1", &made(Size::Awg(20), 300.0));
    let said = b.check();
    said.open("insulated", "psu/out/(+ -)", "whether what is on it bears them is not known: plus");
    assert_eq!(said.0.iter().filter(|f| f.about.what == "insulated").count(), 1);
}

fn rate(b: &mut Bench, port: &str, volts: f64, ac: Option<bool>) {
    b.w.pins.iter_mut().filter(|p| p.port == port).for_each(|p| p.limits.push(Contact { duty: None, amps: Some(5.0.into()), volts: Some(volts), ac }));
}

/// A relay for 30 V dc switches 24 V on a rail of 48: 24 V are across its gap, and what it says of dc says nothing of the earth.
#[test]
fn what_a_contact_switches_stands_across_its_gap() {
    let switches = |rail: f64, volts: f64, insulated: Option<f64>| {
        let mut b = supplies(&[("rail", rail, false), ("ctrl", volts, false)]);
        b.port("ground", "", "pe");
        b.earth("ground/pe", true);
        b.states("sw", &["open", "closed"]);
        b.port("sw", "c", "a b");
        b.join("sw/c/a", "sw/c/b", How::Copper, vec![Condition::State { part: "sw".into(), state: "closed".into() }]);
        rate(&mut b, "sw/c", 30.0, Some(false));
        insulated.into_iter().for_each(|volts| rate(&mut b, "sw/c", volts, None));
        b.port("lamp", "in", "+ -");
        b.takes("lamp/in/+ -", Some(Volts::of(volts)), Some(0.1));
        let wires = [
            ("bond", "rail/out/-", "ground/pe"),
            ("on", "rail/out/+", "ctrl/out/-"),
            ("hot", "ctrl/out/+", "sw/c/a"),
            ("lit", "sw/c/b", "lamp/in/+"),
            ("back", "lamp/in/-", "ctrl/out/-"),
        ];
        wires.iter().for_each(|(name, from, to)| b.wire(name, from, to, &made(Size::Awg(20), 1000.0)));
        b.check()
    };
    switches(400.0, 24.0, None).clean();
    switches(400.0, 48.0, None).no("insulated", "sw/c/a", "48 V dc are between it and sw/c/b while it is open, and its contact is made to switch 30 V dc");
    switches(48.0, 24.0, Some(60.0)).no("insulated", "sw/c/a", "it stands at 72 V dc against ground/pe, and its contact is good for 60 V");
}

/// Three supplies in a row that nothing ties to the earth: the end is at 48 V or at 24 by which joint is on it, whatever they are called.
#[test]
fn a_string_that_floats() {
    let string = |names: [&str; 3], earth: Option<usize>| {
        let mut b = supplies(&names.map(|name| (name, 24.0, false)));
        let wire = made(Size::Awg(20), 100.0);
        b.wire("one", &format!("{}/out/+", names[0]), &format!("{}/out/-", names[1]), &wire);
        b.wire("two", &format!("{}/out/+", names[1]), &format!("{}/out/-", names[2]), &wire);
        b.wire("bottom", &format!("{}/out/-", names[0]), "t/2", &wire);
        b.wire("top", &format!("{}/out/+", names[2]), "t/1", &made(Size::Awg(20), 30.0));
        if let Some(k) = earth {
            b.port("ground", "", "pe");
            b.earth("ground/pe", true);
            b.wire("bond", "ground/pe", &format!("{}/out/-", names[k]), &wire);
        }
        b.check()
    };
    for names in [["a", "b", "c"], ["c", "b", "a"]] {
        let said = string(names, None);
        let f = said.of("insulated", "top");
        assert!(
            f.held == Some(HANGS) && f.notes[0].contains(&format!("if {}/out/- is the joint that is on the earth, and so with {}/out/-: it stands at 72 V dc", names[0], names[1])),
            "{}",
            show(f)
        );
        string(names, Some(1)).no("insulated", "top", "48 V dc against ground/pe");
        string(names, Some(2)).clean();
    }
}

/// The less a supply is set to, the more may be between two: each of its values is tried.
#[test]
fn what_a_supply_is_set_to() {
    let set = |values: &[Volts]| {
        let mut b = Bench::default();
        b.port("t", "", "1 2");
        b.port("psu", "out", "fixed common other");
        b.wire("back", "psu/out/common", "t/2", &made(Size::Awg(20), 300.0));
        b.port("ground", "", "pe");
        b.earth("ground/pe", true);
        b.gives("psu/out/fixed common", 48.0, 1.0);
        for volts in values {
            b.gives("psu/out/other common", 0.0, 1.0).volts = Some(*volts);
        }
        b.wire("bond", "ground/pe", "psu/out/fixed", &made(Size::Awg(20), 300.0));
        b.wire("other", "psu/out/other", "t/1", &made(Size::Awg(20), 30.0));
        b.check()
    };
    set(&[Volts::of(12.0)]).no("insulated", "other", "36 V dc");
    set(&[Volts::of(48.0)]).clean();
    let both = set(&[Volts::of(12.0), Volts::of(48.0)]);
    let f = both.of("insulated", "other");
    assert!(
        f.held == Some(HANGS)
            && f.notes[0].contains("a fault with psu/out/(other common) at 12 V: it stands at 36 V dc")
            && f.notes.iter().any(|n| n == "it is none with psu/out/(other common) at 48 V"),
        "{}",
        show(f)
    );
    set(&[Volts::of(12.0), Volts::of(15.0)]).no("insulated", "other", "36 V dc");
    // (At 48 V, between its ends, there is nothing left.)
    assert_eq!(set(&[Volts(12.0, 90.0)]).of("insulated", "other").held, Some(HANGS));
}

/// Two waves whose neutrals are one: what each has against it is known, and what is between the two hangs on how they stand.
#[test]
fn two_waves_on_one_neutral() {
    let of = |plug: f64, other: f64| {
        let mut b = supplies(&[("mains", 230.0, true), ("aux", 100.0, true)]);
        b.port("plug", "p", "l n a");
        b.wire("shared", "mains/out/-", "aux/out/-", &made(Size::Awg(20), 600.0));
        for (name, from, volts) in [("l", "mains/out/+", 600.0), ("n", "mains/out/-", 600.0), ("a", "aux/out/+", other)] {
            b.wire(name, from, &format!("plug/p/{name}"), &made(Size::Awg(20), volts));
        }
        rate(&mut b, "plug/p", plug, Some(true));
        b.check()
    };
    of(125.0, 90.0).no("insulated", "plug/p/l", "230 V ac");
    of(125.0, 90.0).no("insulated", "a", "100 V ac");
    let open = of(300.0, 600.0);
    let f = open.of("insulated", "plug/p/a");
    assert!(f.held == Some(HANGS) && f.notes[0].contains("130 to 330 V ac"), "{}", show(f));
    of(330.0, 600.0).clean();
}

/// 120 V ac beside 48 V dc in a connector for 250 V ac or 30 V dc: the dc pair is a fault though the ac is more.
#[test]
fn each_pair_by_its_own_figure() {
    let mut b = supplies(&[("mains", 120.0, true), ("psu", 48.0, false)]);
    b.port("plug", "p", "l n d");
    b.wire("shared", "mains/out/-", "psu/out/-", &made(Size::Awg(20), 600.0));
    for (name, from) in [("l", "mains/out/+"), ("n", "mains/out/-"), ("d", "psu/out/+")] {
        b.wire(name, from, &format!("plug/p/{name}"), &made(Size::Awg(20), 600.0));
    }
    rate(&mut b, "plug/p", 250.0, Some(true));
    rate(&mut b, "plug/p", 30.0, Some(false));
    // (They lie by each other whatever else is said of one.)
    let at = b.pin("plug/p/n");
    b.w.pins[at].limits.push(Contact { duty: None, amps: Some(2.0.into()), volts: None, ac: None });
    let said = b.check();
    said.no("insulated", "plug/p/d", "48 V dc");
    let f = said.of("insulated", "plug/p/l");
    assert!(f.held == Some(HANGS) && f.notes[0].contains("unless it bears ac and dc together"), "{}", show(f));
}

/// Both ends of a wire that is a resistor; a spare core that is on nothing; and a core where its jacket is off.
#[test]
fn all_of_a_wire() {
    for name in ["adapter", "supply"] {
        let mut b = supplies(&[(name, 48.0, false)]);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(36.0), vec![]);
        b.wire("feed", &format!("{name}/out/+"), "r/a", &Core { ohm_per_m: Some(60.0), ..made(Size::Awg(20), 40.0) });
        b.wire("back", &format!("{name}/out/-"), "r/b", &made(Size::Awg(20), 60.0));
        b.check().no("insulated", "feed", "it stands at 48 V dc");
    }
    let cord = |spare: f64, loose: Option<f64>| {
        let mut b = supplies(&[("mains", 230.0, true)]);
        for (core, from, volts) in [("l", "mains/out/+", 300.0), ("n", "mains/out/-", 300.0), ("spare", "open", spare)] {
            b.wire(&format!("cord:{core}"), from, "open", &Core { loose_volts: loose, ..made(Size::Awg(20), volts) });
        }
        b.check()
    };
    cord(300.0, None).clean();
    cord(60.0, None).no("insulated", "cord/spare", "it needs a 230 V rating beside cord/l, in one jacket with it");
    cord(300.0, Some(60.0)).no("insulated", "cord/l", "its insulation bears 60 V where its jacket is off");
}

#[test]
fn one_missing_dc_rating_per_connector_row() {
    let mut b = supplies(&[("psu", 240.0, false)]);
    b.port("end", "row", "1 2 3 4");
    for pin in b.w.pins.iter_mut().filter(|p| p.part == "end") {
        let ac = (pin.name != "end/row/4").then_some(true);
        pin.limits.push(Contact { duty: None, amps: None, volts: Some(if ac.is_some() { 250.0 } else { 100.0 }), ac });
    }
    b.wire("plus", "psu/out/+", "end/row/1", &awg(20, 200.0));
    b.wire("minus", "psu/out/-", "end/row/4", &awg(20, 200.0));
    let said = b.check();
    said.open("insulated", "end/row/(250 V missing dc)", "3 contacts lack a dc voltage rating");
    said.no("insulated", "end/row/4", "100 V");
}
