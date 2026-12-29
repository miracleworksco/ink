//! Sources in series, one after the other from the - of a load to its +, are one source to it.
use crate::build::*;
use ink_claims::{Unsettled, Verdict};
use ink_wiring::*;

/// Batteries `b0`, `b1`... of so many volts, amps and trip each, and loads `l0`... of so many volts and amps, each between the pins it says.
fn string(cells: &[(f64, f64)], loads: &[(f64, f64, &str, &str)], links: &[(&str, &str)]) -> Bench {
    let mut b = Bench::default();
    for (k, (volts, amps)) in cells.iter().enumerate() {
        b.port(&format!("b{k}"), "p", "+ -");
        b.gives(&format!("b{k}/p/+ -"), *volts, *amps).trip = Some(1.2 * amps);
        b.limit(&format!("b{k}/p"), 20.0);
    }
    for (k, (volts, amps, plus, minus)) in loads.iter().enumerate() {
        b.port(&format!("l{k}"), "p", "+ -");
        b.takes(&format!("l{k}/p/+ -"), Some(Volts::of(*volts)), Some(*amps));
        b.limit(&format!("l{k}/p"), 20.0);
        b.wire(&format!("l{k}+"), plus, &format!("l{k}/p/+"), &awg(12, 200.0));
        b.wire(&format!("l{k}-"), minus, &format!("l{k}/p/-"), &awg(12, 200.0));
    }
    for (k, (from, to)) in links.iter().enumerate() {
        b.wire(&format!("s{k}"), from, to, &awg(12, 200.0));
    }
    b
}

const LINK: (&str, &str) = ("b0/p/-", "b1/p/+");
const TWO: [(f64, f64); 2] = [(12.0, 5.0), (12.0, 5.0)];

#[test]
fn a_forward_diode_shorts_the_whole_string_only_when_the_switch_closes() {
    let mut b = string(&TWO, &[(24., 0.32, "b0/p/+", "b1/p/-")], &[]);
    b.w.loads[0].load = Some(LoadKind::Coil);
    b.cut("l0-");
    b.port("sw", "", "a b");
    b.states("sw", &["off", "on"]);
    b.join("sw/a", "sw/b", How::Copper, vec![Condition::State { part: "sw".into(), state: "on".into() }]);
    b.wire("d", "l0/p/-", "sw/a", &awg(18, 100.));
    b.wire("g", "sw/b", "b1/p/-", &awg(18, 100.));
    b.w.flybacks.push([b.pin("l0/p/+"), b.pin("l0/p/-")]);
    let clear = |b: &Bench| {
        let said = b.check();
        for source in ["b0/p/(+ -)", "b1/p/(+ -)"] {
            said.fine("power", source);
        }
    };
    clear(&b); // The link is missing.
    b.wire("link", LINK.0, LINK.1, &awg(12, 200.));
    b.w.states = state("sw", "off");
    clear(&b);
    b.w.states.clear();
    let short = b.check();
    for source in ["b0/p/(+ -)", "b1/p/(+ -)"] {
        short.no("power", source, "forward");
    }
    assert!(!short.0.iter().any(|f| f.about.what == "flyback"));
    b.w.flybacks[0].reverse();
    clear(&b);
    let mut shunt = between(TWO, (24., 0.32), 12, How::Ohms(2.));
    shunt.w.flybacks.push([shunt.pin("l0/p/+"), shunt.pin("l0/p/-")]);
    clear(&shunt);
}

#[test]
fn volts_add_up_along_it() {
    string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK]).check().clean();
    let three = string(&[TWO[0]; 3], &[(36.0, 1.0, "b0/p/+", "b2/p/-")], &[LINK, ("b1/p/-", "b2/p/+")]).check();
    assert!(three.fine("power", "l0/p/(+ -)").notes[0].contains("V of the string of b0/p/(+ -) and b1/p/(+ -) and b2/p/(+ -) reach it"));
    three.clean();
    // A load on one of them beside it, at either end.
    for (plus, minus) in [("b0/p/+", "b0/p/-"), ("b1/p/+", "b1/p/-")] {
        let said = string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-"), (12.0, 1.0, plus, minus)], &[LINK]).check();
        said.clean();
        // Both draw on that one, and only the first on the other.
        let on = &plus[..2];
        for b in ["b0", "b1"] {
            assert_eq!(said.fine("current", &format!("{b}/p/(+ -)")).value, Some(if b == on { 2.0 } else { 1.0 }), "{b} {on}");
        }
    }
    // One that is taken in a state only.
    let mut b = string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[("b0/p/-", "sw/a"), ("sw/b", "b1/p/+")][..0]);
    b.port("sw", "", "a b");
    b.limit("sw", 20.0);
    b.states("sw", &["off", "on"]);
    b.join("sw/a", "sw/b", How::Copper, vec![Condition::State { part: "sw".into(), state: "on".into() }]);
    b.wire("s0", "b0/p/-", "sw/a", &awg(12, 200.0));
    b.wire("s1", "sw/b", "b1/p/+", &awg(12, 200.0));
    b.check().clean();
}

#[test]
fn mistakes_in_it_are_told() {
    let across = [(24.0, 1.0, "b0/p/+", "b1/p/-")];
    let power = "l0/p/(+ -)";
    string(&TWO, &[(12.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK]).check().no("power", power, "the string of b0/p/(+ -) and b1/p/(+ -) gives 24 V, and it takes 12 V");
    string(&[TWO[0], (5.0, 5.0)], &across, &[LINK]).check().no("power", power, "17 V reach it, and it takes 24 V");
    string(&TWO, &[(24.0, 1.0, "b1/p/-", "b0/p/+")], &[LINK]).check().no("power", power, "+ and - are swapped");
    // One of them the other way round, in a string that would come to nothing, and in one that would still come to its volts.
    string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/+")], &[("b0/p/-", "b1/p/-")]).check().no("power", power, "backwards through b");
    let four = string(&[TWO[0]; 4], &[(24.0, 1.0, "b0/p/+", "b3/p/+")], &[LINK, ("b1/p/-", "b2/p/+"), ("b2/p/-", "b3/p/-")]).check();
    four.no("power", power, "backwards through b3/p/(+ -)");
    // Nothing joins the two.
    string(&TWO, &across, &[]).check().no("power", power, "nothing joins the two: no current flows");
    // The smaller of them carries all of it.
    let small = string(&[(12.0, 5.0), (12.0, 1.0)], &[(24.0, 3.0, "b0/p/+", "b1/p/-")], &[LINK]).check();
    small.no("current", "b1/p/(+ -)", "it carries 3 A, and is good for 1 A");
    small.fine("current", "b0/p/(+ -)");
    // Side by side it is that which is wrong.
    let mut beside = string(&[TWO[0]; 4], &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK, ("b2/p/-", "b3/p/+"), ("b0/p/+", "b2/p/+"), ("b1/p/-", "b3/p/-")]);
    let said = beside.check();
    said.no("power", "b0/p/(+ -)", "side by side");
    beside.w.sources.iter_mut().for_each(|s| s.shared = true);
    beside.check().clean();
}

/// A fuse in it has to break the volts of all, and the wire back from it is asked what protects it.
#[test]
fn what_protects_it() {
    let fused = |volts: f64| {
        let mut b = string(&[(12.0, 50.0), (12.0, 50.0)], &[(24.0, 1.0, "f/b", "b1/p/-")][..0], &[LINK]);
        b.port("f", "", "a b");
        b.limit("f", 20.0);
        b.join("f/a", "f/b", How::Opens { hold: Some(5.0.into()), trip: Some(7.0.into()), volts: Figure { ac: Some(250.0), dc: Some(volts) } }, vec![]);
        b.port("l0", "p", "+ -");
        b.takes("l0/p/+ -", Some(Volts::of(24.0)), Some(1.0));
        b.limit("l0/p", 20.0);
        b.wire("hot", "b0/p/+", "f/a", &awg(6, 100.0));
        b.wire("on", "f/b", "l0/p/+", &awg(18, 200.0));
        b.wire("back", "l0/p/-", "b1/p/-", &awg(18, 200.0));
        let fed = circuit(&b.w);
        assert!(fed.iter().flat_map(|f| f.ways.iter().flatten()).any(|step| matches!(step.what, What::Fuse { volts: Some(v), .. } if v == volts)));
        b.check()
    };
    fused(32.0).fine("protected", "on");
    fused(32.0).fine("protected", "back");
    for wire in ["on", "back"] {
        let said = fused(16.0);
        let f = said.of("protected", wire);
        assert!(f.held != Some(ink_claims::Verdict::NotSettled(ink_claims::Unsettled::NoFault)) && f.notes[0].contains("can break 16 V DC, not 24 V DC"), "{}", show(f));
    }
}

/// One supply with +12 V, common and -12 V; the same as two; and what nobody says of two that take their own power.
#[test]
fn outputs_of_supplies() {
    let mut b = Bench::default();
    b.port("psu", "out", "p com n");
    b.gives("psu/out/p com", 12.0, 2.0).trip = Some(3.0);
    b.gives("psu/out/com n", 12.0, 2.0).trip = Some(3.0);
    b.port("amp", "in", "+ -");
    b.takes("amp/in/+ -", Some(Volts::of(24.0)), Some(1.0));
    b.wire("a", "psu/out/p", "amp/in/+", &awg(18, 200.0));
    b.wire("b", "psu/out/n", "amp/in/-", &awg(18, 200.0));
    b.w.pins[1].unused = true;
    let said = b.check();
    assert!(said.fine("power", "amp/in/(+ -)").left_out.iter().all(|l| !l.contains("their makers let")));
    assert!(said.nos().is_empty(), "{:?}", said.nos());

    // Two converters on one battery: were the - of each one with its input's, the lower would be shorted.
    let mut b = string(&[(48.0, 5.0)], &[], &[]);
    for k in ["c0", "c1"] {
        b.port(k, "in", "+ -");
        b.port(k, "out", "+ -");
        b.takes(&format!("{k}/in/+ -"), Some(Volts::of(48.0)), Some(0.3));
        let on = powered(&b.pins(&format!("{k}/in/+ -")));
        b.gives(&format!("{k}/out/+ -"), 12.0, 1.0).when = vec![on];
        b.wire(&format!("{k}+"), "b0/p/+", &format!("{k}/in/+"), &awg(18, 200.0));
        b.wire(&format!("{k}-"), "b0/p/-", &format!("{k}/in/-"), &awg(18, 200.0));
    }
    b.port("amp", "in", "+ -");
    b.takes("amp/in/+ -", Some(Volts::of(24.0)), Some(0.5));
    b.wire("s", "c0/out/-", "c1/out/+", &awg(18, 200.0));
    b.wire("a", "c0/out/+", "amp/in/+", &awg(18, 200.0));
    b.wire("b", "c1/out/-", "amp/in/-", &awg(18, 200.0));
    b.check().clean();
    // (On one - with the battery, so that the upper one's two - would lie across the lower.)
    b.wire("g", "c1/out/-", "b0/p/-", &awg(18, 200.0));
    b.check().open("power", "amp/in/(+ -)", "whether what c0/out/(+ -) gives is apart from what it takes is not known");
}

/// A supply of +12 V and -12 V as two sources that meet on the common: each load on its half, and one across both.
#[test]
fn plus_and_minus() {
    let loads = [(24.0, 1.0, "b0/p/+", "b1/p/-"), (12.0, 1.0, "b0/p/+", "b0/p/-"), (12.0, 1.0, "b1/p/+", "b1/p/-")];
    string(&TWO, &loads, &[LINK]).check().clean();
    string(&TWO, &[(12.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK]).check().no("power", "l0/p/(+ -)", "gives 24 V, and it takes 12 V");
}

/// What only the makers know is left out by name, once for the string and not for each load on it; over the volts of a load it is a no without that.
#[test]
fn what_only_their_makers_say() {
    let across = (24.0, 1.0, "b0/p/+", "b1/p/-");
    let said = string(&TWO, &[across, across], &[LINK]).check();
    let left = |what: &str| said.0.iter().flat_map(|f| &f.left_out).filter(|l| l.contains(what)).count();
    assert_eq!([left("whether their makers let the string of"), left("on the coldest day")], [1, 1]);
    // Panels of 49.6 V each on what bears 150 V: two leave open what the cold adds, and four are over it.
    let panels = |of: usize| {
        let links = [LINK, ("b1/p/-", "b2/p/+"), ("b2/p/-", "b3/p/+")];
        let mut b = string(&vec![(49.6, 13.0); of], &[(100.0, 5.0, "b0/p/+", &format!("b{}/p/-", of - 1))], &links[..of - 1]);
        b.w.loads[0].volts = Some(Volts(60.0, 150.0));
        b.check()
    };
    assert!(panels(2).fine("power", "l0/p/(+ -)").left_out.iter().any(|l| l.contains("gives more on the coldest day")));
    panels(4).no("power", "l0/p/(+ -)", "gives 198 V, and it takes 60 to 150 V");
}

/// A charger of 24 V across two batteries of 12 V: what it may charge them with is open, and no fault.
#[test]
fn a_charger_across_a_string() {
    let mut b = string(&TWO, &[(24.0, 0.1, "b0/p/+", "b1/p/-")], &[LINK]);
    b.gives("l0/p/+ -", 0.0, 0.5).volts = None;
    for k in ["b0", "b1"] {
        b.takes(&format!("{k}/p/+ -"), None, Some(1.0));
    }
    let said = b.check();
    assert!(said.nos().is_empty(), "{:?}", said.nos());
    said.open("charge", "l0/p/(+ -)", "batteries in a row are not followed");
}

/// Contacts say the most volts of a system they may stand in, and are held to those of the whole string.
#[test]
fn contacts_bear_the_volts_of_all() {
    let of = |volts: f64| {
        let mut b = string(&[(49.6, 13.0); 3], &[(148.8, 5.0, "b0/p/+", "b2/p/-")], &[LINK, ("b1/p/-", "b2/p/+")]);
        b.w.pins.iter_mut().flat_map(|p| &mut p.limits).for_each(|l| l.volts = Some(volts));
        b.check()
    };
    assert!(of(1000.0).nos().is_empty());
    assert!(of(100.0).nos().iter().any(|no| no.contains("insulated")));
}

/// Volts that one of them does not say, and waves that may stand any way.
#[test]
fn what_is_not_said_of_it() {
    let mut b = string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK]);
    b.w.sources[1].volts = None;
    b.check().open("power", "l0/p/(+ -)", "nothing says what volts b1/p/(+ -) gives");
    // Two windings of a transformer; and two sockets, whose neutrals are one in the building.
    let ac = |windings: bool| {
        let mut b = string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK]);
        b.w.sources.iter_mut().for_each(|s| s.ac = true);
        b.w.loads[0].ac = true;
        if windings {
            b.port("wall", "p", "l n");
            b.gives("wall/p/l n", 230.0, 10.0).ac = true;
            for k in ["b0", "b1"] {
                b.port(k, "in", "l n");
                b.takes(&format!("{k}/in/l n"), Some(Volts::of(230.0)), Some(0.2)).ac = true;
                b.wire(&format!("{k}l"), "wall/p/l", &format!("{k}/in/l"), &awg(18, 200.0));
                b.wire(&format!("{k}n"), "wall/p/n", &format!("{k}/in/n"), &awg(18, 200.0));
            }
        }
        b.check()
    };
    let windings = ac(true);
    windings.open("power", "l0/p/(+ -)", "nothing says how the waves of");
    assert!(windings.nos().is_empty(), "{:?}", windings.nos());
    ac(false).no("power", "b0/p/(+ -)", "of two sources meet");
}

/// A battery whose + and - nobody knows, `bat/p/a` and `bat/p/b`.
fn unmarked(b: &mut Bench) {
    b.port("bat", "p", "a b");
    let pair = [b.pin("bat/p/a"), b.pin("bat/p/b")];
    b.w.unknown_polarity.push(pair);
}

/// One of a string whose + and - are not identified: whether it adds or takes away is not known, and with one lead loose nothing flows.
#[test]
fn one_that_is_not_marked() {
    for (near, far) in [("bat/p/a", "bat/p/b"), ("bat/p/b", "bat/p/a")] {
        let of = |minus: &str, links: &[(&str, &str)]| {
            let mut b = string(&TWO, &[], &[]);
            unmarked(&mut b);
            b.port("l0", "p", "+ -");
            b.takes("l0/p/+ -", Some(Volts::of(36.0)), Some(1.0));
            b.wire("l+", "b0/p/+", "l0/p/+", &awg(12, 200.0));
            b.wire("l-", minus, "l0/p/-", &awg(12, 200.0));
            links.iter().enumerate().for_each(|(k, (from, to))| b.wire(&format!("s{k}"), from, to, &awg(12, 200.0)));
            b.check()
        };
        // Last of them, and between two.
        for said in [of(far, &[("b0/p/-", near)]), of("b1/p/-", &[("b0/p/-", near), (far, "b1/p/+")])] {
            assert!(said.open("power", "l0/p/(+ -)", "not identified").notes[0].contains("bat/p"));
            assert!(said.nos().is_empty(), "{:?}", said.nos());
        }
        // It hangs on the way by one lead only.
        for said in [of(near, &[]), of("b1/p/-", &[("b0/p/-", near)]), of("b1/p/-", &[("l0/p/+", near), (far, "b0/p/+")])] {
            assert_eq!(said.of("power", "l0/p/(+ -)").held, Some(ink_claims::Verdict::No));
        }
        string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK]).check().clean();
    }
}

/// A relay beside the stop, its coil on 24 V with such a battery in a row, straight or behind a lamp: whether it holds the lamp on is not known.
/// With its second lead loose it never comes in.
#[test]
fn one_that_is_not_marked_on_a_coil() {
    let of = |marked: bool, loose: bool, behind: bool| {
        let mut b = string(&[(24.0, 5.0)], &[(24.0, 1.0, "stop/k/b", "b0/p/-")][..0], &[]);
        for load in ["lamp", "dim"] {
            b.port(load, "p", "+ -");
            b.takes(&format!("{load}/p/+ -"), Some(Volts::of(24.0)), Some(1.0));
        }
        if marked {
            b.port("bat", "p", "a b");
            b.gives("bat/p/a b", 24.0, 1.0);
        } else {
            unmarked(&mut b);
        }
        b.port("stop", "k", "a b");
        b.states("stop", &["released", "pressed"]);
        b.join("stop/k/a", "stop/k/b", How::Copper, vec![Condition::State { part: "stop".into(), state: "released".into() }]);
        b.port("k1", "coil", "+ -");
        b.port("k1", "c", "a b");
        b.takes("k1/coil/+ -", Some(Volts(20.0, 52.0)), Some(0.05)).either_way = true;
        let coil = b.pins("k1/coil/+ -");
        b.join("k1/c/a", "k1/c/b", How::Copper, vec![Condition::Powered(coil)]);
        let mut wires = vec![("a", "b0/p/+", "stop/k/a"), ("c", "stop/k/b", "lamp/p/+"), ("d", "b0/p/-", "lamp/p/-")];
        wires.extend([("x", "b0/p/+", "k1/c/a"), ("y", "k1/c/b", "lamp/p/+"), ("m", "b0/p/-", "k1/coil/-")]);
        wires.extend(if behind { vec![("p", "bat/p/a", "dim/p/+"), ("q", "dim/p/-", "k1/coil/+")] } else { vec![("p", "bat/p/a", "k1/coil/+")] });
        wires.extend((!loose).then_some(("s", "bat/p/b", "b0/p/+")));
        wires.iter().for_each(|(name, from, to)| b.wire(name, from, to, &awg(16, 200.0)));
        unpowered(&b.w, "lamp", &[("stop".into(), "pressed".into())])
    };
    let no = Some(ink_claims::Verdict::No);
    assert_eq!(of(true, false, false).held, no);
    for behind in [false, true] {
        let f = of(false, false, behind);
        assert!(f.held != no && f.held != Some(ink_claims::Verdict::NotSettled(ink_claims::Unsettled::NoFault)), "{behind} {f:?}");
        assert!(f.notes.iter().any(|n| n.contains("bat/")), "{behind} {f:?}");
        assert_eq!(of(false, true, behind).held, Some(ink_claims::Verdict::NotSettled(ink_claims::Unsettled::NoFault)), "{behind}");
    }
}

/// A capacitor at a load on a string bears the volts of all of them; with one not marked among them they are not known.
#[test]
fn a_capacitor_across_a_string() {
    let of = |volts: f64, marked: bool| {
        let mut b = string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")][..usize::from(marked)], if marked { &[LINK] } else { &[] });
        if !marked {
            unmarked(&mut b);
            b.port("l0", "p", "+ -");
            b.takes("l0/p/+ -", Some(Volts::of(24.0)), Some(1.0));
            b.limit("l0/p", 20.0);
            for (name, from, to) in [("a", "b0/p/+", "l0/p/+"), ("b", "b0/p/-", "bat/p/a"), ("c", "bat/p/b", "l0/p/-")] {
                b.wire(name, from, to, &awg(12, 200.0));
            }
        }
        b.port("c", "p", "+ -");
        b.wire("c+", "l0/p/+", "c/p/+", &awg(12, 100.0));
        b.wire("c-", "l0/p/-", "c/p/-", &awg(12, 100.0));
        for (part, kind) in [("l0", Capacitor::Recommendation { advice: "47 µF".into() }), ("c", Capacitor::Electrolytic { volts })] {
            let pins = [b.pin(&format!("{part}/p/+")), b.pin(&format!("{part}/p/-"))];
            b.w.capacitance.push(Capacitance { pins, uf: 47.0, kind });
        }
        b.check()
    };
    of(16.0, true).no("capacitance", "l0/p/(+ -)", "below the 24 V supply");
    assert_eq!(of(35.0, true).of("capacitance", "l0/p/(+ -)").value, Some(47.0));
    of(35.0, false).open("capacitance", "l0/p/(+ -)", "voltage or polarity is unknown");
}

/// `sh/a` and `sh/b`, with this between them, between the two batteries of a string.
fn between(cells: [(f64, f64); 2], load: (f64, f64), size: u8, how: How) -> Bench {
    let mut b = string(&cells, &[(load.0, load.1, "b0/p/+", "b1/p/-")], &[]);
    b.port("sh", "", "a b");
    b.limit("sh", 20.0);
    b.join("sh/a", "sh/b", how, vec![]);
    b.wire("s0", "b0/p/-", "sh/a", &awg(12, 200.0));
    b.wire("s1", "sh/b", "b1/p/+", &awg(12, 200.0));
    b.w.cores.iter_mut().for_each(|c| c.size = Some(Size::Awg(size)));
    b
}

/// A shunt between two of them is on the way of what flows, and proves no gap; what is lost over it is.
#[test]
fn a_resistor_in_a_string() {
    let of = |ohms: f64, volts: f64| between(TWO, (volts, 1.0), 12, How::Ohms(ohms)).check();
    for ohms in [0.001, 2.0] {
        assert!(of(ohms, 24.0).nos().is_empty(), "{:?}", of(ohms, 24.0).nos());
        of(ohms, 24.0).fine("power", "l0/p/(+ -)");
    }
    // One of 12 ohm that a lamp of 12 V is meant to have in its way; one that leaves next to nothing.
    assert!(of(12.0, 12.0).nos().is_empty(), "{:?}", of(12.0, 12.0).nos());
    of(10_000.0, 24.0).no("power", "l0/p/(+ -)", "in its way leave it");
    // A lamp that does not say its amps: what is lost is not known.
    let mut b = between(TWO, (24.0, 1.0), 12, How::Ohms(2.0));
    b.w.loads[0].amps = None;
    assert!(b.check().of("power", "l0/p/(+ -)").open());
}

/// A fuse between two of them has to break the volts of both. What the first one feeds by itself it does not protect.
#[test]
fn a_fuse_in_a_string() {
    for (volts, cells) in [32.0, 16.0].into_iter().flat_map(|v| [[50.0, 50.0], [100.0, 50.0], [50.0, 100.0]].map(|c| (v, c.map(|amps| (12.0, amps))))) {
        let mut b = between(cells, (24.0, 1.0), 18, How::Opens { hold: Some(3.0.into()), trip: Some(5.0.into()), volts: Figure::one(volts) });
        // A lamp on the one of them after the fuse, by a fuse of its own: a short across both does not go that way.
        b.port("f", "", "a b");
        b.join("f/a", "f/b", How::Opens { hold: Some(3.0.into()), trip: Some(5.0.into()), volts: Figure::one(16.0) }, vec![]);
        b.limit("f", 20.0);
        b.port("l1", "p", "+ -");
        b.takes("l1/p/+ -", Some(Volts::of(12.0)), Some(1.0));
        b.limit("l1/p", 20.0);
        for (wire, from, to, size) in [("t0", "b1/p/+", "f/a", 18), ("t1", "f/b", "l1/p/+", 18), ("t2", "b1/p/-", "l1/p/-", 6)] {
            b.wire(wire, from, to, &awg(size, 200.0));
        }
        let said = b.check();
        let told = |wire: &str| {
            let f = said.of("protected", wire);
            (f.held, f.notes[0].contains("can break 16 V DC, not 24 V DC"), show(f))
        };
        // The wires at the fuse too: a short across both goes through them, and their own side breaks either way.
        for wire in ["l0+", "l0-", "s0", "s1"] {
            let (held, weak, all) = told(wire);
            let strong = volts > 24.0 && wire.starts_with('s');
            // (At the lamp the stronger of two unlike each other may be what is told. What it asks for is a fuse for both.)
            let of_one = cells[0] != cells[1] && wire.starts_with('l');
            assert!(held == Some(if strong { NO_FAULT } else { HANGS }) && (weak == (volts < 24.0) || of_one), "{cells:?} {volts}: {all}");
            assert!(strong || all.contains("can break 24 V DC"), "{cells:?} {volts}: {all}");
        }
        for wire in ["t0", "t1"] {
            let (held, _, all) = told(wire);
            assert!(held == Some(NO_FAULT), "{cells:?} {volts}: {all}");
        }
    }
}

/// So has one in a holder whose two contacts have one limit.
#[test]
fn a_fuse_holder_in_a_string() {
    for (volts, held) in [(32.0, NO_FAULT), (16.0, HANGS)] {
        let mut b = between([(12.0, 50.0); 2], (24.0, 1.0), 12, How::Opens { hold: Some(3.0.into()), trip: Some(5.0.into()), volts: Figure::one(volts) });
        let pins = b.pins("sh/a").into_iter().chain(b.pins("sh/b")).collect();
        b.w.limits.push(Limit { pins, amps: 8.0, ..Limit::default() });
        let said = b.check();
        let f = said.of("protected", "sh/(a b)");
        assert!(f.held == Some(held) && f.notes[0].contains("can break 16 V DC, not 24 V DC") == (volts < 24.0), "{volts}: {}", show(f));
    }
}

/// Two that give what they take, as a UPS that passes its neutral on: the live of one on the neutral of the other is a short. Of two that turn
/// the volts down it is not known.
#[test]
fn mains_passed_on() {
    let of = |out: f64| {
        let mut b = Bench::default();
        b.port("wall", "p", "l n");
        b.gives("wall/p/l n", 230.0, 16.0).ac = true;
        for (u, h) in [("u0", "h0"), ("u1", "h1")] {
            b.port(u, "in", "l n");
            b.port(u, "out", "l n");
            b.takes(&format!("{u}/in/l n"), Some(Volts::of(230.0)), Some(3.0)).ac = true;
            b.gives(&format!("{u}/out/l n"), out, 3.0).ac = true;
            b.port(h, "p", "l n");
            let heater = b.takes(&format!("{h}/p/l n"), Some(Volts::of(out)), Some(1.0));
            (heater.ac, heater.either_way) = (true, true);
            for p in ["l", "n"] {
                b.wire(&format!("{u}{p}"), &format!("wall/p/{p}"), &format!("{u}/in/{p}"), &awg(12, 200.0));
                b.wire(&format!("{h}{p}"), &format!("{u}/out/{p}"), &format!("{h}/p/{p}"), &awg(12, 200.0));
            }
        }
        b.wire("wrong", "u0/out/l", "u1/out/n", &awg(12, 200.0));
        b.check()
    };
    of(230.0).no("power", "u0/out/(l n)", "of two sources meet");
    assert!(of(24.0).nos().is_empty(), "{:?}", of(24.0).nos());
    of(24.0).open("power", "u0/out/(l n)", "only if what each gives is apart from the mains it takes");
}

/// A battery that is not marked behind a switch that turns it round, and two of them that a switch puts in a row or side by side.
#[test]
fn not_marked_behind_a_switch() {
    let state = |part: &str, state: &str| vec![Condition::State { part: part.into(), state: state.into() }];
    let mut b = Bench::default();
    unmarked(&mut b);
    b.port("sw", "", "a b x y");
    b.states("sw", &["ahead", "back"]);
    for (from, to, at) in [("a", "x", "ahead"), ("b", "y", "ahead"), ("a", "y", "back"), ("b", "x", "back")] {
        b.join(&format!("sw/{from}"), &format!("sw/{to}"), How::Copper, state("sw", at));
    }
    b.port("motor", "in", "+ -");
    b.takes("motor/in/+ -", Some(Volts::of(12.0)), Some(1.0)).either_way = true;
    for (name, from, to) in [("a", "bat/p/a", "sw/a"), ("b", "bat/p/b", "sw/b"), ("x", "sw/x", "motor/in/+"), ("y", "sw/y", "motor/in/-")] {
        b.wire(name, from, to, &awg(12, 200.0));
    }
    let said = b.check();
    said.open("power", "motor/in/(+ -)", "bat/p");
    assert!(said.nos().is_empty(), "{:?}", said.nos());
    // With one lead off it has no power whatever the switch does.
    b.cut("b");
    assert_eq!(b.check().of("power", "motor/in/(+ -)").held, Some(ink_claims::Verdict::No));

    let mut b = Bench::default();
    for bat in ["b0", "b1"] {
        b.port(bat, "p", "a b");
        let pair = [b.pin(&format!("{bat}/p/a")), b.pin(&format!("{bat}/p/b"))];
        b.w.unknown_polarity.push(pair);
    }
    b.port("sp", "", "am bp ap bm");
    b.states("sp", &["series", "beside"]);
    for (from, to, at) in [("am", "bp", "series"), ("ap", "bp", "beside"), ("am", "bm", "beside")] {
        b.join(&format!("sp/{from}"), &format!("sp/{to}"), How::Copper, state("sp", at));
    }
    b.port("l0", "p", "+ -");
    b.takes("l0/p/+ -", Some(Volts(5.0, 30.0)), Some(1.0));
    let wires = [("sp/am", "b0/p/b"), ("sp/bp", "b1/p/a"), ("sp/ap", "b0/p/a"), ("sp/bm", "b1/p/b"), ("b0/p/a", "l0/p/+"), ("b1/p/b", "l0/p/-")];
    wires.iter().enumerate().for_each(|(i, (from, to))| b.wire(&format!("w{i}"), from, to, &awg(12, 200.0)));
    let said = b.check();
    said.open("power", "l0/p/(+ -)", "not identified");
    assert!(said.nos().is_empty(), "{:?}", said.nos());
}

/// Two in a ring with a load on it are no strings side by side.
#[test]
fn a_ring_with_a_load() {
    let said = string(&TWO, &[(24.0, 1.0, "b0/p/+", "b1/p/-")], &[LINK, ("b1/p/-", "b0/p/+")]).check();
    for b in ["b0", "b1"] {
        let f = said.no("power", &format!("{b}/p/(+ -)"), "a short through all of them");
        assert!(!f.notes.concat().contains("side by side"), "{}", show(f));
    }
}

/// A board with two ways in, `(takes ... alone)`, of which a string feeds one: that is enough. With a supply on the other too it is a fault that
/// names the string, and so it is of a string on each.
#[test]
fn a_string_on_a_board_with_two_ways_in() {
    let board = |strings: &[&str], supply: Option<&str>| {
        let mut b = Bench::default();
        b.port("mcu", "pins", "5v gnd");
        b.port("mcu", "usb", "vbus gnd");
        b.join("mcu/pins/gnd", "mcu/usb/gnd", How::Copper, vec![]);
        for way in ["mcu/pins/5v gnd", "mcu/usb/vbus gnd"] {
            b.takes(way, Some(Volts::of(5.0)), Some(0.2)).alone = true;
        }
        for (k, way) in strings.iter().enumerate() {
            for (cell, volts) in [("hi", 2.0), ("lo", 3.0)] {
                b.port(&format!("{cell}{k}"), "p", "+ -");
                b.gives(&format!("{cell}{k}/p/+ -"), volts, 1.0).trip = Some(1.2);
            }
            for (n, from, to) in
                [("+", format!("hi{k}/p/+"), format!("mcu/{way}")), ("=", format!("hi{k}/p/-"), format!("lo{k}/p/+")), ("-", format!("lo{k}/p/-"), "mcu/pins/gnd".into())]
            {
                b.wire(&format!("s{k}{n}"), &from, &to, &awg(18, 100.0));
            }
        }
        if let Some(way) = supply {
            b.port("psu", "out", "+ -");
            b.gives("psu/out/+ -", 5.0, 1.0).trip = Some(1.2);
            b.wire("p+", "psu/out/+", &format!("mcu/{way}"), &awg(18, 100.0));
            b.wire("p-", "psu/out/-", "mcu/pins/gnd", &awg(18, 100.0));
        }
        b.check()
    };
    for way in ["pins/5v", "usb/vbus"] {
        let said = board(&[way], None);
        assert!(said.nos().is_empty(), "{:?}", said.nos());
    }
    let string = |k: usize| format!("the string of hi{k}/p/(+ -) and lo{k}/p/(+ -)");
    let said = board(&["pins/5v"], Some("usb/vbus"));
    said.no("power", "mcu/pins/(5v gnd)", &format!("{} feeds it while psu/out/(+ -) feeds mcu/usb/(vbus gnd), and it takes one of them at a time", string(0)));
    said.no("power", "mcu/usb/(vbus gnd)", &format!("psu/out/(+ -) feeds it while {} feeds mcu/pins/(5v gnd)", string(0)));
    let said = board(&["pins/5v", "usb/vbus"], None);
    said.no("power", "mcu/pins/(5v gnd)", &format!("{} feeds it while {} feeds mcu/usb/(vbus gnd)", string(0), string(1)));
}

#[test]
fn a_shunt_in_a_string() {
    // Between its two, or in its way out to the load.
    for links in [[("b0/p/-", "r/a"), ("r/b", "b1/p/+")], [("b1/p/-", "r/a"), LINK]] {
        let with = |amps: f64, peak: Option<f64>, how: How| {
            let mut b = string(&TWO, &[], &[]);
            b.port("r", "", "a b");
            b.join("r/a", "r/b", how, vec![]);
            for (k, (from, to)) in links.iter().enumerate() {
                b.wire(&format!("s{k}"), from, to, &awg(12, 200.0));
            }
            b.port("l0", "p", "+ -");
            b.takes("l0/p/+ -", Some(Volts::of(24.0)), Some(amps)).peak = peak;
            b.limit("l0/p", 100.0);
            b.wire("l0+", "b0/p/+", "l0/p/+", &awg(12, 200.0));
            b.wire("l0-", if links[1] == LINK { "r/b" } else { "b1/p/-" }, "l0/p/-", &awg(12, 200.0));
            // It is drawn as one source too, from the first + to the last -.
            let drawn = circuit(&b.w);
            assert_eq!(drawn.iter().map(|f| f.source.join(" ")).collect::<Vec<_>>(), ["b0/p/+ b1/p/-"]);
            b.check()
        };
        let all = ["s0", "s1", "l0+", "l0-", "b0/p/(+ -)", "b1/p/(+ -)"];
        for amps in [1.0, 4.0] {
            let said = with(amps, None, How::Ohms(0.001));
            said.fine("power", "l0/p/(+ -)");
            for on in all {
                let value = said.fine("current", on).value.expect("it has amps");
                assert!((value - amps).abs() < 0.01 * amps, "{on} carries {value} A of {amps}");
            }
        }
        // What it peaks at reaches each of them too, though the least is what its normal draw is.
        let said = with(1.0, Some(60.0), How::Ohms(0.001));
        for on in all {
            said.unless("current", on, "60 A");
        }
        // A fuse in its place.
        let said = with(1.0, None, How::Opens { hold: Some(5.0.into()), trip: Some(7.0.into()), volts: Figure::one(32.0) });
        for on in all {
            assert_eq!(said.fine("current", on).value, Some(1.0));
        }
    }
    // One of the two is not marked.
    for (near, far) in [("bat/p/a", "bat/p/b"), ("bat/p/b", "bat/p/a")] {
        let mut b = string(&TWO, &[], &[]);
        unmarked(&mut b);
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(0.001), vec![]);
        b.port("l0", "p", "+ -");
        b.takes("l0/p/+ -", Some(Volts::of(24.0)), Some(1.0));
        for (name, from, to) in [("l+", "b0/p/+", "l0/p/+"), ("s0", "b0/p/-", "r/a"), ("s1", "r/b", near), ("l-", far, "l0/p/-")] {
            b.wire(name, from, to, &awg(12, 200.0));
        }
        let said = b.check();
        said.open("power", "l0/p/(+ -)", "not identified");
        assert!(said.nos().is_empty(), "{:?}", said.nos());
        // (And no wire of it is said to carry nothing.)
        assert!(said.0.iter().all(|f| f.about.what != "current" || f.held.is_none()), "a wire of it is said to carry something");
    }
}

/// +24 V, a middle and -24 V: x across the upper half and y across the lower, and the middle wire carries what they differ by.
fn halves(x: f64, y: f64) -> Bench {
    let mut b = Bench::default();
    for name in ["p", "n"] {
        b.port(name, "o", "+ -");
        b.gives(&format!("{name}/o/+ -"), 24.0, 30.0).trip = Some(36.0);
    }
    for (name, amps) in [("x", x), ("y", y)] {
        b.port(name, "in", "+ -");
        b.takes(&format!("{name}/in/+ -"), Some(Volts::of(24.0)), Some(amps));
    }
    b.port("t", "k", "a b");
    b.join("t/k/a", "t/k/b", How::Copper, vec![]);
    for (k, (x, y)) in [("p/o/+", "x/in/+"), ("x/in/-", "t/k/a"), ("t/k/a", "y/in/+"), ("y/in/-", "n/o/-"), ("p/o/-", "n/o/+")].iter().enumerate() {
        b.wire(&format!("w{k}"), x, y, &awg(8, 200.0));
    }
    b.wire("middle", "t/k/b", "p/o/-", &awg(16, 200.0));
    b
}

#[test]
fn a_typical_draw_cannot_clear_a_shared_return_by_cancellation() {
    let mut b = halves(20.0, 12.0);
    // Two steady loads really do leave only 8 A. The same running draws can put 20 A through a 10 A wire if y idles.
    for load in &mut b.w.loads {
        load.load = Some(LoadKind::Resistive);
    }
    assert_eq!(b.check().fine("current", "middle").value, Some(8.0));
    for load in &mut b.w.loads {
        load.load = None;
    }
    assert_eq!(b.check().unless("current", "middle", "it carries 8 A").value, Some(20.0));
    // 9 A is too much where it is as warm as elsewhere in the design, just as with nothing against it.
    let mut warm = halves(9.0, 3.0);
    warm.check().fine("current", "middle");
    warm.w.ambient_c = Some([25.0, 50.0]);
    warm.check().open("current", "middle", "up to 9 A go through here");
    // A heater of a typical 5 A may take less, and leave the other 11 A as they are.
    let mut heaters = halves(11.0, 5.0);
    heaters.port("z", "in", "+ -");
    heaters.takes("z/in/+ -", Some(Volts::of(24.0)), Some(6.0));
    heaters.wire("z+", "t/k/a", "z/in/+", &awg(8, 200.0));
    heaters.wire("z-", "z/in/-", "n/o/-", &awg(8, 200.0));
    heaters.w.loads[..2].iter_mut().for_each(|l| l.load = Some(LoadKind::Resistive));
    heaters.check().fine("current", "middle");
    heaters.w.loads[1].typical = Some((String::new(), None));
    assert_eq!(heaters.check().unless("current", "middle", "always draw enough").value, Some(11.0));
    for (i, high) in [(0, 12.0), (1, 20.0)] {
        b.w.loads[i].typical = Some((String::new(), None));
        assert_eq!(b.check().unless("current", "middle", "typical").value, Some(high));
        b.w.loads[i].typical = None;
    }
}

/// Twelve contacts that share a limit, and a lamp of 1 mA against the first: still one load alone is at its peak.
#[test]
fn an_idle_lamp_does_not_put_every_load_at_its_peak() {
    let mut b = halves(1.0, 0.001);
    let names = (0..12).map(|i| format!("a{i}")).collect::<Vec<_>>().join(" ");
    b.port("c", "k", &names);
    b.w.loads[0].peak = Some(2.0);
    b.cut("middle");
    b.wire("in0", "t/k/b", "c/k/a0", &awg(8, 200.0));
    b.wire("out0", "c/k/a0", "p/o/-", &awg(8, 200.0));
    for i in 1..12 {
        let l = format!("l{i}");
        b.port(&l, "in", "+ -");
        b.takes(&format!("{l}/in/+ -"), Some(Volts::of(24.0)), Some(1.0)).peak = Some(2.0);
        for (name, from, to) in [("p", "p/o/+", &*format!("{l}/in/+")), ("m", &format!("{l}/in/-"), &format!("c/k/a{i}")), ("h", &format!("c/k/a{i}"), "p/o/-")] {
            b.wire(&format!("{l}{name}"), from, to, &awg(8, 200.0));
        }
    }
    let pins = b.pins(&format!("c/k/{names}"));
    let mut limited = |amps: f64| {
        b.w.limits = vec![Limit { pins: pins.clone(), amps, ..Limit::default() }];
        let said = b.check();
        said.0.iter().find(|f| f.about.what == "current" && f.about.on.starts_with("c/k/(")).unwrap().clone()
    };
    is(&limited(14.0), Verdict::NotSettled(Unsettled::NoFault), "13 A with one load at its peak");
    assert_eq!(limited(12.9995).held, Some(HANGS));
}

#[test]
fn a_required_peak_is_no_upper_bound_on_a_shared_return() {
    let mut b = halves(14., 4.);
    b.w.sources[1].volts = Some(Volts(19.2, 25.2));
    b.w.loads[1].volts = Some(Volts(18., 28.));
    b.takes("y/in/+ -", Some(Volts(18., 21.)), None);
    b.limit("t/k", 5.);
    b.limit("y/in", 2.);
    let said = b.check();
    said.no("current", "y/in/+", "at least 4 A");
    said.open("current", "t/k/b", "nothing says");
}

/// What the firm figures prove of a wire two loads share stays a fault, whichever way the typical draw runs.
#[test]
fn a_typical_draw_running_against_another_takes_no_proof_away() {
    // At x's stated peak 13 A of its 14 A come back by the middle, whatever it draws the rest of the time.
    let mut b = halves(6.0, 1.0);
    b.limit("t/k", 10.0);
    b.w.loads[0].peak = Some(14.0);
    b.check().no("current", "t/k/b", "13 A");
    b.w.loads[0].typical = Some((String::new(), None));
    b.check().no("current", "t/k/b", "at least 13 A with one load at its peak");
    // One more beside x can only add to it. Beside y it may take from it.
    b.port("z", "in", "+ -");
    b.takes("z/in/+ -", Some(Volts::of(24.0)), None);
    b.wire("z+", "p/o/+", "z/in/+", &awg(8, 200.0));
    b.wire("z-", "z/in/-", "t/k/a", &awg(8, 200.0));
    b.check().no("current", "t/k/b", "at least 13 A with one load at its peak");
    b.cut("z+");
    b.cut("z-");
    b.wire("z+", "t/k/a", "z/in/+", &awg(8, 200.0));
    b.wire("z-", "z/in/-", "n/o/-", &awg(8, 200.0));
    assert_ne!(b.check().of("current", "t/k/b").held, Some(Verdict::No));
    // A peak that is typical as well proves nothing.
    let mut b = halves(6.0, 1.0);
    b.limit("t/k", 10.0);
    (b.w.loads[0].peak, b.w.loads[0].typical, b.w.loads[0].typical_peak) = (Some(14.0), Some((String::new(), None)), true);
    b.check().unless("current", "t/k/b", "typical");

    // Where both are typical y may take any of x's peak away in the middle, but not at the contact that x's own wire comes to.
    let mut b = halves(6.0, 1.0);
    b.limit("t/k", 10.0);
    b.w.loads[0].peak = Some(14.0);
    for y in [Some(1.0), None] {
        b.w.loads[0].typical = Some((String::new(), None));
        (b.w.loads[1].amps, b.w.loads[1].typical) = (y, y.map(|_| (String::new(), None)));
        b.check().no("current", "t/k/a", "at least 14 A with one load at its peak");
        assert_ne!(b.check().of("current", "t/k/b").held, Some(Verdict::No));
    }
    // Of 14 A, y's own peak of 2 A takes away 2 at the most.
    (b.w.loads[1].amps, b.w.loads[1].typical, b.w.loads[1].peak) = (Some(1.0), Some((String::new(), None)), Some(2.0));
    b.check().no("current", "t/k/b", "at least 12 A with one load at its peak");
    // So with x's firm 14 A all the time. They come back to its supply by a contact that y's go through too, in by one wire and out by another.
    let mut b = halves(14.0, 1.0);
    b.limit("t/k", 10.0);
    b.limit("p/o", 10.0);
    b.w.loads[1].typical = Some((String::new(), None));
    b.check().no("current", "p/o/-", "at least 14 A");
    assert!(!show(b.check().no("current", "t/k/a", "at least 14 A")).contains("at its peak"));
    b.check().unless("current", "t/k/b", "typical");
    b.port("z", "in", "+ -");
    b.takes("z/in/+ -", Some(Volts::of(24.0)), None);
    b.wire("z+", "p/o/+", "z/in/+", &awg(8, 200.0));
    b.wire("z-", "z/in/-", "t/k/a", &awg(8, 200.0));
    b.check().unless("current", "t/k/b", "less than typical: it carries at least 13 A");

    // y loses 5.5 V in its own thin wires. What x may draw through the short middle, of all its supply gives, brings back little of it.
    let mut b = halves(3.2, 6.0);
    for name in ["w2", "w3"] {
        b.cut(name);
    }
    b.wire("w2", "t/k/a", "y/in/+", &awg(24, 5500.0));
    b.wire("w3", "y/in/-", "n/o/-", &awg(24, 5500.0));
    b.check().no("power", "y/in/(+ -)", "it takes");
    b.w.loads[0].typical = Some((String::new(), None));
    b.check().no("power", "y/in/(+ -)", "unless x/in/(+ -) draws more than its supply gives");
    // Through a long one, or from a supply that says no most, it may bring back all of it.
    b.core("middle").ohm_per_m = Some(1.0);
    b.check().unless("power", "y/in/(+ -)", "typical");
    b.w.loads[0].peak = Some(4.0);
    b.check().no("power", "y/in/(+ -)", "it takes");
}

/// x and y cancel in the middle till y is at its peak. What z beside x draws may take that away.
#[test]
fn an_unsaid_draw_runs_against_a_peak_where_the_rest_cancel() {
    for y in [2.0, 2.1] {
        let mut b = halves(2.0, y);
        b.limit("t/k", 3.0);
        b.w.loads[1].peak = Some(6.0);
        b.check().no("current", "t/k/b", "with one load at its peak");
        b.port("z", "in", "+ -");
        b.takes("z/in/+ -", Some(Volts::of(24.0)), None);
        b.wire("z+", "p/o/+", "z/in/+", &awg(8, 200.0));
        b.wire("z-", "z/in/-", "t/k/a", &awg(8, 200.0));
        let said = b.check();
        said.no("current", "t/k/a", "6 A with one load at its peak");
        said.open("current", "t/k/b", "nothing says what z/in/(+ -) draws");
    }
}

/// An unknown draw burdens the common wire, never a different load's own pair.
#[test]
fn shared_drop_on_a_string() {
    let mut b = string(&TWO, &[(24., 1., "b0/p/+", "b1/p/-"), (24., 1., "b0/p/+", "b1/p/-")], &[LINK]);
    b.w.loads[1].amps = None;
    for name in ["l0+", "l0-"] {
        b.core(name).ohm_per_m = Some(1.);
    }
    // Two 0.2 Ω legs carry 1 A. Putting the whole 6 A through them would lose over 2.4 V.
    b.check().fine("power", "l0/p/(+ -)");
    // A further 0.3 Ω between the batteries can carry all 6 A. Warm, 2.2 V becomes 2.72 V.
    b.core("s0").ohm_per_m = Some(1.5);
    is(b.check().of("power", "l0/p/(+ -)"), NOT_SAID, "l1/p/(+ -)");
    // At a 2 A peak the private pair loses 0.8 V cold. The common 0.18 Ω
    // already allows for that peak within the 6 A trip, so 1.88 V cold, 2.32 V warm.
    b.w.loads[0].peak = Some(2.);
    b.core("s0").ohm_per_m = Some(0.9);
    b.check().fine("power", "l0/p/(+ -)");
}

/// A contact that bears less at more volts is judged by the volts of the whole string, and behind a shunt by all that may flow.
#[test]
fn a_rated_contact_on_a_string_or_a_shunt() {
    let of = |cells: &[f64], amps: f64, how: How| {
        let mut b = string(&cells.iter().map(|&v| (v, 50.0)).collect::<Vec<_>>(), &[], &[]);
        if cells.len() == 2 {
            b.wire("s0", LINK.0, LINK.1, &awg(12, 200.0));
        }
        b.port("x", "", "a b");
        b.join("x/a", "x/b", how, vec![]);
        for pin in ["x/a", "x/b"] {
            let pin = b.pin(pin);
            b.w.pins[pin].limits = [(5.0, 30.0), (1.0, 60.0)].map(|(amps, volts)| Contact { duty: None, amps: Some(amps.into()), volts: Some(volts), ac: Some(false) }).to_vec();
        }
        b.port("l0", "p", "+ -");
        b.takes("l0/p/+ -", Some(Volts::of(cells.iter().sum())), Some(amps));
        b.wire("in", "b0/p/+", "x/a", &awg(12, 200.0));
        b.wire("out", "x/b", "l0/p/+", &awg(12, 200.0));
        b.wire("back", "l0/p/-", if cells.len() == 2 { "b1/p/-" } else { "b0/p/-" }, &awg(12, 200.0));
        b.check()
    };
    for pin in ["x/a", "x/b"] {
        of(&[12.0, 12.0], 2.0, How::Copper).fine("current", pin);
        of(&[24.0, 24.0], 2.0, How::Copper).no("current", pin, "good for 1 A");
        let shunt = || How::Ohms(0.001);
        of(&[24.0], 3.0, shunt()).fine("current", pin);
        for (cells, amps) in [(&[24.0][..], 9.0), (&[12.0, 12.0][..], 9.0)] {
            let said = of(cells, amps, shunt());
            assert_ne!(said.of("current", pin).held, Some(NO_FAULT), "{amps} A through a contact of 5 A");
        }
        assert_ne!(of(&[48.0], 3.0, shunt()).of("current", pin).held, Some(NO_FAULT));
    }
}

/// A pack nobody says the volts of, behind a shunt: the contact after it wants the volts of that pack, not of the other one.
#[test]
fn a_silent_pack_behind_a_shunt_is_the_one_asked_of() {
    for silent in [0, 1] {
        let mut b = string(&TWO, &[], &[LINK]);
        b.w.sources[silent].volts = None;
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(0.001), vec![]);
        b.port("x", "", "a");
        let pin = b.pin("x/a");
        b.w.pins[pin].limits = [(5.0, 30.0), (1.0, 60.0)].map(|(amps, volts)| Contact { duty: None, amps: Some(amps.into()), volts: Some(volts), ac: Some(false) }).to_vec();
        b.port("l0", "p", "+ -");
        b.takes("l0/p/+ -", Some(Volts::of(24.0)), Some(3.0));
        b.wire("in", "b0/p/+", "r/a", &awg(12, 200.0));
        b.wire("on", "r/b", "x/a", &awg(12, 200.0));
        b.wire("out", "x/a", "l0/p/+", &awg(12, 200.0));
        b.wire("back", "l0/p/-", "b1/p/-", &awg(12, 200.0));
        let said = b.check();
        let of: Vec<_> = said.open("current", "x/a", "").lacks.iter().map(|l| (&*l.figure, &*l.of)).collect();
        assert_eq!(of, [("the voltage {} gives", &*format!("b{silent}/p/(+ -)"))]);
    }
}

/// Triad VPT24-1040, secondary connections for 24 V at 1.04 A.
#[test]
fn a_series_jumper_between_secondary_windings() {
    let mut b = Bench::default();
    b.port("xfmr", "p", "black red orange yellow");
    for pins in ["xfmr/p/black red", "xfmr/p/orange yellow"] {
        b.gives(pins, 12., 1.04).ac = true;
    }
    b.port("lamp", "p", "a b");
    b.takes("lamp/p/a b", Some(Volts::of(24.)), Some(1.)).ac = true;
    b.wire("jumper", "xfmr/p/red", "xfmr/p/orange", &awg(20, 100.));
    b.wire("out", "xfmr/p/black", "lamp/p/a", &awg(20, 100.));
    b.wire("back", "xfmr/p/yellow", "lamp/p/b", &awg(20, 100.));
    let said = b.check();
    for winding in ["xfmr/p/(black red)", "xfmr/p/(orange yellow)"] {
        is(said.of("power", winding), NOT_SAID, "maker's series jumper");
    }
    said.open("power", "lamp/p/(a b)", "nothing says how the waves");
    assert!(said.nos().is_empty(), "{:?}", said.nos());
    same_in_any_order(&b.w, &[]);
    b.wire("short", "xfmr/p/black", "xfmr/p/yellow", &awg(20, 100.));
    b.check().no("power", "xfmr/p/(black red)", "of two sources meet");
    b.cut("short");
    let black = b.pin("xfmr/p/black");
    b.core("jumper").ends[0] = Some(black);
    b.check().no("power", "xfmr/p/(black red)", "of two sources meet");
}

#[test]
fn a_double_socket_is_not_a_split_secondary() {
    let mut b = Bench::default();
    b.port("wall", "p", "l1 n1 l2 n2");
    for pins in ["wall/p/l1 n1", "wall/p/l2 n2"] {
        b.gives(pins, 230., 10.).ac = true;
    }
    b.port("lamp", "in", "a b");
    b.takes("lamp/in/a b", Some(Volts::of(230.)), Some(1.)).ac = true;
    b.wire("line", "wall/p/l1", "lamp/in/a", &awg(12, 200.));
    b.wire("back", "wall/p/n1", "lamp/in/b", &awg(12, 200.));
    b.wire("fault", "wall/p/l1", "wall/p/n2", &awg(12, 200.));
    let said = b.check();
    for outlet in ["wall/p/(l1 n1)", "wall/p/(l2 n2)"] {
        said.no("power", outlet, "of two sources meet");
    }
}

/// Hammond 166JB24, 12 V + 12 V, with one green/yellow centre tap.
#[test]
fn a_centre_tap_is_one_terminal() {
    for whole in [false, true] {
        let mut b = Bench::default();
        b.port("tx", "p", "a ct b");
        for pins in ["tx/p/a ct", "tx/p/ct b"] {
            b.gives(pins, 12., 1.).ac = true;
        }
        b.port("lamp", "p", "a ct b");
        if whole {
            b.takes("lamp/p/a b", Some(Volts::of(24.)), Some(0.1)).ac = true;
        } else {
            for pins in ["lamp/p/a ct", "lamp/p/ct b"] {
                b.takes(pins, Some(Volts::of(12.)), Some(0.1)).ac = true;
            }
            b.wire("tap", "tx/p/ct", "lamp/p/ct", &awg(18, 100.));
        }
        b.wire("out", "tx/p/a", "lamp/p/a", &awg(18, 100.));
        b.wire("back", "tx/p/b", "lamp/p/b", &awg(18, 100.));
        let said = b.check();
        assert!(said.nos().is_empty(), "{:?}", said.nos());
        if whole {
            said.open("power", "lamp/p/(a b)", "nothing says how the waves");
        }
        same_in_any_order(&b.w, &[]);
        b.wire("short", "tx/p/a", "tx/p/b", &awg(18, 100.));
        for winding in ["tx/p/(a ct)", "tx/p/(ct b)"] {
            b.check().no("power", winding, "of two sources meet");
        }
    }
}

#[test]
fn full_voltage_is_a_limit_and_low_voltage_is_a_cut_off() {
    let mut b = between([(11.1, 50.0); 2], (24.0, 1.0), 18, How::Opens { hold: Some(3.0.into()), trip: Some(5.0.into()), volts: Figure::one(24.0) });
    for s in &mut b.w.sources {
        s.volts = Some(Volts(9.6, 12.6));
    }
    let said = b.check();
    said.unless("power", "l0/p/(+ -)", "21.6 V");
    said.unless("power", "l0/p/(+ -)", "19.2 V");
    assert!(said.of("protected", "l0+").notes[0].contains("can break 24 V DC, not 25.2 V DC"));
    b.w.loads[0].volts = Some(Volts(6.0, 24.0));
    b.check().no("power", "l0/p/(+ -)", "25.2 V");
    b.w.loads[0].volts = Some(Volts(6.0, 30.0));
    assert!(b.check().fine("power", "l0/p/(+ -)").notes[0].contains("19.2 to 25.2 V range"));
}

#[test]
fn a_standalone_charger_must_match_the_whole_string() {
    let mut b = string(&TWO, &[], &[LINK]);
    for k in ["b0", "b1"] {
        b.takes(&format!("{k}/p/+ -"), None, Some(2.));
    }
    b.w.sources.iter_mut().for_each(|s| s.volts = Some(Volts(9.6, 12.6)));
    b.port("charger", "out", "+ -");
    b.gives("charger/out/+ -", 0., 1.).volts = None;
    b.wire("hot", "charger/out/+", "b0/p/+", &RED);
    b.wire("back", "charger/out/-", "b1/p/-", &RED);
    let p = b.pin("charger/out/+");
    b.w.pins[p].charge_volts = Some(25.2);
    let on = "charger/out/(+ -) to b0/p/(+ -) in series with b1/p/(+ -)";
    let said = b.check();
    assert!(said.nos().is_empty(), "{:?}", said.nos());
    said.fine("charge-voltage", on);
    b.w.pins[p].charge_volts = Some(12.6);
    b.check().no("charge-voltage", on, "too low");
    b.w.sources[1].pins.reverse();
    assert!(!b.check().0.iter().any(|f| f.about.what == "charge-voltage"));
}

/// Two equal currents cancel on the middle wire. If y idles, that fourth loaded wire cuts the rating of its neighbours.
#[test]
fn an_idle_load_can_leave_the_other_wires_in_the_loom_warmer() {
    let mut b = halves(9.0, 9.0);
    for name in ["w0", "w1", "middle"] {
        let c = b.core(name);
        (c.size, c.length_mm) = (Some(Size::Awg(16)), Some(2000.0));
    }
    b.port("z", "in", "+ -");
    b.takes("z/in/+ -", Some(Volts::of(24.0)), Some(9.0));
    b.wire("live", "p/o/+", "z/in/+", &awg(16, 2000.0));
    b.wire("return", "z/in/-", "p/o/-", &awg(16, 2000.0));
    b.w.bundles.push(Bundle { cores: vec![0, 1, 5, 6], length_mm: Some(2000.0) });
    b.w.loads[1].load = Some(LoadKind::Resistive);
    b.w.loads[0].load = Some(LoadKind::Resistive);
    b.check().fine("current", "live");
    b.w.loads[1].load = None;
    b.check().unless("current", "live", "4 loaded conductors");
}

#[test]
fn size_protection_for_a_shared_return_even_with_one_load_idle() {
    let mut b = halves(12.0, 3.0);
    let said = b.check();
    let f = said.unless("protected", "middle", "up to 12 A while a load is idle");
    assert!(!f.notes.concat().contains("take one that melts"));
    assert!(f.notes.concat().contains("no resettable fuse"));
    b.w.joins[0].how = How::Opens { hold: Some(6.0.into()), trip: Some(8.0.into()), volts: Figure::one(48.0) };
    b.check().no("current", "t/k/(a b)", "up to 12 A while a load is idle");
}

#[test]
fn a_shared_return_with_an_unknown_rating_still_gives_the_load() {
    let mut b = halves(12.0, 3.0);
    b.core("middle").insulation_c = None;
    b.core("middle").size = Some(Size::Awg(20));
    b.check().open("current", "middle", "up to 12 A while a load is idle");
}

#[test]
fn a_peak_on_a_steady_load_is_not_an_idle_load() {
    let mut b = halves(12.0, 3.0);
    for load in &mut b.w.loads {
        load.load = Some(LoadKind::Resistive);
    }
    b.w.loads[0].peak = Some(20.0);
    let said = b.check();
    let f = said.of("protected", "middle");
    assert!(!f.notes.concat().contains("while a load is idle"));
}

/// Equal loads leave nothing on this plug contact at work, and all of either one's current while the other idles.
#[test]
fn a_balanced_return_still_counts_on_its_connector() {
    let mut b = halves(3.5, 3.5);
    for port in ["back", "face"] {
        b.port("plug", port, "1 2 3");
    }
    b.cut("middle");
    b.wire("home", "t/k/b", "plug/back/1", &awg(8, 200.0));
    b.wire("middle", "plug/face/1", "p/o/-", &awg(8, 200.0));
    b.port("z", "in", "+ -");
    b.takes("z/in/+ -", Some(Volts::of(24.0)), Some(1.0));
    for (k, p) in [(2, "+"), (3, "-")] {
        b.wire(&format!("to-{k}"), &format!("p/o/{p}"), &format!("plug/back/{k}"), &awg(8, 200.0));
        b.wire(&format!("on-{k}"), &format!("plug/face/{k}"), &format!("z/in/{p}"), &awg(8, 200.0));
    }
    for k in 1..4 {
        b.join(&format!("plug/back/{k}"), &format!("plug/face/{k}"), How::Copper, vec![]);
    }
    b.check().open("current", "plug/back", "up to 3.5 A");
    b.w.loads[2].amps = Some(3.5);
    b.w.limits.push(Limit { pins: b.pins("plug/back/1"), amps: 3.0, ..Limit::default() });
    b.check().unless("current", "plug/back/1", "up to 3.5 A");
    b.w.limits.clear();
    let table = std::sync::Arc::new(ContactLoading {
        at_awg: None,
        source: "table".into(),
        wire_port: "plug/back".into(),
        single: vec![],
        awg: vec![8],
        loaded: vec![(2, vec![4.0]), (3, vec![3.0])],
    });
    for port in ["back", "face"] {
        b.limit(&format!("plug/{port}"), 5.0);
    }
    b.w.pins.iter_mut().filter(|p| p.part == "plug").for_each(|p| p.loading = Some(table.clone()));
    let said = b.check();
    said.unless("current", "plug/back/1", "3 loaded here");
    said.open("current", "plug/back/2", "3 loaded here");
}

/// A three-phase motor on the other contacts does not keep a shared DC return at its running current.
#[test]
fn a_shared_return_beside_a_motor_on_one_connector() {
    let mut b = halves(12.0, 3.0);
    b.port("drive", "out", "a b c");
    b.gives("drive/out/a b c", 24.0, 5.0).ac = true;
    b.port("motor", "in", "a b c");
    b.takes("motor/in/a b c", Some(Volts::of(24.0)), Some(1.0)).ac = true;
    b.port("plug", "k", "a b c g");
    for p in ["a", "b", "c"] {
        b.wire(&format!("to-{p}"), &format!("drive/out/{p}"), &format!("plug/k/{p}"), &awg(16, 200.0));
        b.wire(&format!("from-{p}"), &format!("plug/k/{p}"), &format!("motor/in/{p}"), &awg(16, 200.0));
    }
    b.cut("middle");
    b.wire("back", "t/k/b", "plug/k/g", &awg(8, 200.0));
    b.wire("middle", "plug/k/g", "p/o/-", &awg(8, 200.0));
    b.w.limits.push(Limit { pins: b.pins("plug/k/a b c g"), amps: 13.0, ..Limit::default() });
    assert_eq!(b.check().unless("current", "plug/k/(a b c g)", "up to 15 A").value, Some(15.0));
    b.w.limits[0].amps = 15.0;
    b.check().fine("current", "plug/k/(a b c g)");
}

/// Two 1 A lamps on different pairs of phases draw √3 A on the shared leg. A DC return shares its connector limit.
#[test]
fn a_shared_return_beside_two_lamps_on_one_phase() {
    let mut b = halves(12.0, 3.0);
    b.port("ac", "out", "u v w");
    b.gives("ac/out/u v w", 24.0, 5.0).ac = true;
    b.port("plug", "k", "u g");
    b.wire("to-u", "ac/out/u", "plug/k/u", &awg(16, 200.0));
    b.port("tee", "out", "u");
    b.wire("u", "plug/k/u", "tee/out/u", &awg(16, 200.0));
    for p in ["v", "w"] {
        b.port(p, "in", "+ -");
        let load = b.takes(&format!("{p}/in/+ -"), Some(Volts::of(24.0)), Some(1.0));
        load.ac = true;
        load.either_way = true;
        b.wire(&format!("to-{p}"), &format!("ac/out/{p}"), &format!("{p}/in/-"), &awg(16, 200.0));
        b.wire(&format!("from-{p}"), "tee/out/u", &format!("{p}/in/+"), &awg(16, 200.0));
    }
    b.cut("middle");
    b.wire("back", "t/k/b", "plug/k/g", &awg(8, 200.0));
    b.wire("middle", "plug/k/g", "p/o/-", &awg(8, 200.0));
    b.w.limits.push(Limit { pins: b.pins("plug/k/u g"), amps: 12.0, ..Limit::default() });
    let expected = 12.0 + 3f64.sqrt();
    let said = b.check();
    let amps = said.unless("current", "plug/k/(g u)", "up to").value.unwrap();
    assert!((amps - expected).abs() < 1e-9, "{amps}");
    b.w.limits[0].amps = expected;
    b.check().fine("current", "plug/k/(g u)");
}
