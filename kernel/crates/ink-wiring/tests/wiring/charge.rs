//! A board that charges the cell it runs on, by the same two contacts.
use crate::build::*;
use ink_claims::Verdict;
use ink_wiring::*;

/// A cell that bears `bears` on a board that charges with `pushes` and draws 0.1 A of it; a cell or a board that says nothing of it, without.
fn bench(bears: Option<f64>, pushes: Option<f64>) -> Bench {
    let mut b = Bench::default();
    b.port("cell", "plug", "+ -");
    b.port("board", "battery", "+ -");
    b.gives("cell/plug/+ -", 3.7, 0.5);
    b.takes("board/battery/+ -", Some(Volts(3.2, 4.2)), Some(0.1));
    if let Some(amps) = bears {
        b.takes("cell/plug/+ -", None, Some(amps));
    }
    if let Some(amps) = pushes {
        b.gives("board/battery/+ -", 0.0, amps).volts = None;
    }
    b.wire("p", "cell/plug/+", "board/battery/+", &awg(24, 100.0));
    b.wire("m", "cell/plug/-", "board/battery/-", &awg(24, 100.0));
    b
}

fn charge(b: &Bench) -> Option<ink_claims::Fact> {
    let mut of = b.check().0.into_iter().filter(|f| f.about.what == "charge");
    let one = of.next();
    assert!(of.next().is_none(), "one answer of one cell");
    one
}

#[test]
fn a_charger_that_pushes_more_than_the_cell_bears() {
    let no = charge(&bench(Some(0.15), Some(0.196))).unwrap();
    for said in ["board/battery/(+ -) charges with 0.196 A", "it may be charged with 0.15 A at most", "(set board/battery 0.15A)"] {
        assert!(no.held == Some(Verdict::No) && no.about.on == "cell/plug/(+ -)" && no.notes.concat().contains(said), "{no:?}");
    }
    assert!(no.left_out.iter().any(|l| l.contains("its wires, contacts and fuses")), "{no:?}");
    assert_eq!(charge(&bench(Some(0.5), Some(0.196))).unwrap().held, Some(NO_FAULT));
    assert_eq!(charge(&bench(Some(0.196), Some(0.196))).unwrap().held, Some(NO_FAULT));
    // Either side unsaid is a question, and neither is no answer at all.
    for (bears, pushes) in [(None, Some(0.196)), (Some(0.15), None)] {
        let asked = charge(&bench(bears, pushes)).unwrap();
        assert!(asked.held == Some(NOT_SAID) && asked.about.on == "cell/plug/(+ -)", "{asked:?}");
    }
    assert!(charge(&bench(None, None)).is_none());
    // Both say that they charge, and neither with what: each side's figure is asked of that side.
    let mut b = bench(Some(0.15), Some(0.196));
    b.w.loads.last_mut().unwrap().amps = None;
    b.w.sources.last_mut().unwrap().amps = None;
    let lacks = charge(&b).unwrap().lacks;
    let asked: Vec<_> = lacks.iter().map(|l| (&*l.figure, &*l.of)).collect();
    assert_eq!(asked, [("the current {} charges with", "board/battery/(+ -)"), ("the most current {} may be charged with", "cell/plug/(+ -)")]);
}

/// Charging is not discharging: all else said of the two is as if nothing were said of a charge.
#[test]
fn a_charge_changes_nothing_else() {
    let rest = |b: &Bench| {
        let (volts, other): (Vec<_>, Vec<_>) = b.check().0.into_iter().partition(|f| f.about.what == "charge-voltage");
        assert_eq!(volts.len(), usize::from(b.w.sources.len() > 1));
        for v in volts {
            assert_eq!(v.held, Some(NOT_SAID));
            assert_eq!(v.lacks.len(), 2);
        }
        other.into_iter().filter(|f| f.about.what != "charge").map(|f| format!("{f:?}")).collect::<Vec<_>>()
    };
    let plain = rest(&bench(None, None));
    assert_eq!(rest(&bench(Some(0.05), Some(3.0))), plain);
    // Said of the board's port, what is set is the charge, and not what the board draws there.
    let mut set = bench(Some(0.15), Some(0.196));
    set.set("board/battery", 0.12, None);
    let f = charge(&set).unwrap();
    assert!(f.held == Some(NO_FAULT) && f.notes.concat().contains("(set board/battery 0.12A)"), "{f:?}");
    assert_eq!(rest(&set), plain);
}

/// Only what is plain is a no: a charger that may be off, alternatives, and what else is on the rails leave it open; and several cells are one group.
#[test]
fn what_is_not_plain_is_open() {
    let held = |b: &Bench| b.check().0.into_iter().filter(|f| f.about.what == "charge").map(|f| (f.about.on, f.held.unwrap())).collect::<Vec<_>>();
    let cell = |held: Verdict| vec![("cell/plug/(+ -)".to_string(), held)];
    let over = || bench(Some(0.15), Some(0.2));
    assert_eq!(held(&over()), cell(Verdict::No));
    // By its input: open; with that said to stay bare, or turned off by the wiring, it charges nothing.
    let mut b = over();
    b.port("board", "usb", "+ -");
    b.takes("board/usb/+ -", Some(Volts::of(5.0)), Some(0.5));
    b.w.sources[1].when = vec![powered(&b.pins("board/usb/+ -"))];
    assert_eq!(held(&b), cell(HANGS));
    b.w.pins.iter_mut().filter(|p| p.port == "board/usb").for_each(|p| p.unused = true);
    assert!(!held(&b).contains(&("cell/plug/(+ -)".into(), HANGS)) && !held(&b).contains(&("cell/plug/(+ -)".into(), Verdict::No)));
    // Said twice it is one or the other, and never both.
    for (other, is) in [(0.2, Verdict::No), (0.3, Verdict::No), (0.1, HANGS)] {
        let mut b = over();
        b.gives("board/battery/+ -", 0.0, other).volts = None;
        assert_eq!(held(&b), cell(is));
    }
    // Another load on the rails may take of it.
    let mut b = over();
    b.port("lamp", "in", "+ -");
    b.takes("lamp/in/+ -", Some(Volts(3.0, 4.2)), Some(0.1));
    b.wire("x", "cell/plug/+", "lamp/in/+", &awg(24, 100.0));
    b.wire("y", "cell/plug/-", "lamp/in/-", &awg(24, 100.0));
    assert_eq!(held(&b), cell(HANGS));
    // So may one of the charger's own part, by another port that it joins to this one; a port that only joins takes nothing.
    let beside = |tell: &dyn Fn(&mut Bench)| {
        let mut b = over();
        b.port("board", "pads", "+ -");
        b.join("board/battery/+", "board/pads/+", How::Copper, vec![]);
        b.join("board/battery/-", "board/pads/-", How::Copper, vec![]);
        tell(&mut b);
        held(&b)
    };
    assert_eq!(beside(&|_| ()), cell(Verdict::No));
    assert_eq!(beside(&|b| b.takes("board/pads/+ -", Some(Volts(3.0, 4.2)), Some(0.1)).peak = None), cell(HANGS));
    // One output, said of both its ports, is not two.
    assert!(beside(&|b| b.gives("board/pads/+ -", 0.0, 0.2).volts = None).iter().all(|(_, h)| *h == HANGS));
    // Of another part, a pin that says nothing may take of it as well.
    let mut b = over();
    b.port("thing", "in", "a b");
    b.wire("x", "cell/plug/+", "thing/in/a", &awg(24, 100.0));
    assert_eq!(held(&b), cell(HANGS));
    // A fuse on the way that may open at less keeps it from the battery; one that holds more does not.
    for (hold, is) in [(Some(0.1), HANGS), (None, HANGS), (Some(1.0), Verdict::No)] {
        let mut b = over();
        b.port("fuse", "f", "a b");
        b.join("fuse/f/a", "fuse/f/b", How::Opens { hold: hold.map(Into::into), trip: hold.map(|h| (2.0 * h).into()), volts: Figure::one(32.0) }, vec![]);
        b.cut("p");
        b.wire("x", "cell/plug/+", "fuse/f/a", &awg(24, 100.0));
        b.wire("y", "fuse/f/b", "board/battery/+", &awg(24, 100.0));
        assert_eq!(held(&b), cell(is));
    }
    // And shorted, none of it need reach the battery.
    let mut b = over();
    b.join("cell/plug/+", "cell/plug/-", How::Copper, vec![]);
    assert!(held(&b).iter().all(|(_, h)| *h != Verdict::No));
    // So may a battery beside it that says nothing of itself.
    let mut b = over();
    b.port("other", "plug", "+ -");
    b.gives("other/plug/+ -", 3.7, 0.5);
    b.wire("x", "cell/plug/+", "other/plug/+", &awg(24, 100.0));
    b.wire("y", "cell/plug/-", "other/plug/-", &awg(24, 100.0));
    assert_eq!(held(&b), [cell(HANGS), vec![("other/plug/(+ -)".to_string(), NOT_SAID)]].concat());
    // Two side by side are told by what charges them: how they share it is not known.
    let two = |amps: f64, row: bool| {
        let mut b = bench(Some(0.15), Some(amps));
        b.port("other", "plug", "+ -");
        b.gives("other/plug/+ -", 3.7, 0.5);
        b.takes("other/plug/+ -", None, Some(0.15));
        if row {
            b.cut("m");
        } else {
            b.wire("q", "other/plug/+", "board/battery/+", &awg(24, 100.0));
        }
        b.wire("r", if row { "cell/plug/-" } else { "other/plug/-" }, if row { "other/plug/+" } else { "board/battery/-" }, &awg(24, 100.0));
        if row {
            b.wire("s", "other/plug/-", "board/battery/-", &awg(24, 100.0));
        }
        held(&b)
    };
    let group = |held: Verdict| vec![("board/battery/(+ -)".to_string(), held)];
    assert_eq!([two(0.14, false), two(0.2, false), two(0.4, false)], [group(NO_FAULT), group(HANGS), group(HANGS)]);
    let row = two(0.4, true);
    assert!(!row.is_empty() && row.iter().all(|(_, h)| *h == NOT_SAID), "{row:?}");
}

/// What a charger is set to never stands in for what the board is set to draw.
#[test]
fn a_charge_setting_hides_no_discharge() {
    let mut b = bench(Some(0.15), Some(0.1));
    b.set("board", 2.0, None);
    let over = |b: &Bench| b.check().0.iter().any(|f| f.about.what == "current" && f.about.on == "cell/plug/(+ -)" && f.held == Some(Verdict::No));
    assert!(over(&b));
    b.set("board/battery", 0.1, None);
    assert!(over(&b));
}

#[test]
fn unknown_insulation_does_not_hide_an_unfused_battery() {
    let mut b = bench(Some(0.5), Some(0.2));
    b.core("p").insulation_c = None;
    let report = |b: &Bench| {
        let facts = b.check().0;
        let lead = facts.iter().find(|f| f.about.what == "protected" && f.about.on == "p").unwrap();
        assert_eq!(lead.held, Some(NOT_SAID));
        assert!(lead.notes.concat().contains("insulation"));
        lead.notes.join(" ")
    };
    assert!(report(&b).contains("put a fuse at the battery"));
    b.w.sources[0].trip = Some(1.0);
    assert!(!report(&b).contains("put a fuse"));
    b.w.sources[0].trip = None;
    b.port("fuse", "p", "a b");
    b.cut("p");
    b.wire("p", "fuse/p/a", "cell/plug/+", &Core { insulation_c: None, ..awg(24, 100.0) });
    b.join("fuse/p/a", "fuse/p/b", How::Opens { hold: None, trip: None, volts: Figure::default() }, vec![]);
    b.wire("after", "fuse/p/b", "board/battery/+", &awg(24, 100.0));
    let fused = report(&b);
    assert!(fused.contains("fuse/p") && !fused.contains("put a fuse"), "{fused}");
}

#[test]
fn a_plug_is_not_protection_even_when_the_pack_does_not_say_which_lead_is_live() {
    let mut b = bench(None, None);
    b.port("plug", "pins", "a b");
    for (wire, pin, rail) in [("p", "a", "+"), ("m", "b", "-")] {
        b.cut(wire);
        let contact = format!("plug/pins/{pin}");
        b.join(&format!("cell/plug/{rail}"), &contact, How::Copper, vec![]);
        b.wire(wire, &contact, &format!("board/battery/{rail}"), &Core { insulation_c: None, ..awg(24, 100.0) });
    }
    b.check().open("protected", "p", "put a fuse at the source");
    let source = b.w.sources.remove(0);
    b.w.unknown_polarity.push(source.pins.try_into().unwrap());
    let said = b.check();
    for wire in ["p", "m"] {
        let lead = said.open("protected", wire, "put a fuse at the source");
        assert!(lead.notes.join(" ").contains("may be the live lead"));
    }
}

/// A charger that is a thing of its own, as the guide has it said: `(gives (+ -) 2A)`, without volts, and nothing taken.
fn charger(b: &mut Bench, amps: f64) {
    b.port("charger", "out", "+ -");
    b.gives("charger/out/+ -", 0.0, amps).volts = None;
}

/// It is no second source that fights the battery, and what it charges with is held against what the battery bears.
#[test]
fn a_charger_by_itself() {
    let wired = |plus: &str, minus: &str, bears: Option<f64>, amps: f64| {
        let mut b = bench(bears, None);
        charger(&mut b, amps);
        b.wire("cp", "charger/out/+", plus, &awg(24, 100.0));
        b.wire("cm", "charger/out/-", minus, &awg(24, 100.0));
        b
    };
    let right = |bears, amps| wired("cell/plug/+", "cell/plug/-", bears, amps);
    let said = right(Some(1.3), 2.0).check();
    assert_eq!(said.nos().len(), 0, "the board on the battery may take of it");
    let f = said.open("charge", "cell/plug/(+ -)", "board/battery/+ takes its part of that");
    assert!(f.held == Some(HANGS) && f.left_out.iter().any(|l| l.contains("the volts the battery is made for")), "{f:?}");
    said.fine("power", "board/battery/(+ -)");
    assert_eq!(charge(&right(Some(2.0), 2.0)).unwrap().held, Some(NO_FAULT));
    // Of one of which nothing but that it gives is said, nobody says that it charges.
    let mut b = right(Some(2.0), 2.0);
    b.w.sources.last_mut().unwrap().amps = None;
    b.check().no("power", "charger/out/(+ -)", "of two sources meet");
    // The wrong way round it is a short, whatever it is.
    let round = wired("cell/plug/-", "cell/plug/+", Some(2.0), 2.0).check();
    round.no("power", "charger/out/(+ -)", "a short through all of them");
    // A battery that does not say that it may be charged may be no battery: whoever wired it is asked, and it is no proof of either.
    let f = right(None, 2.0).check().open("power", "cell/plug/(+ -)", "unless cell/plug/(+ -) is a battery that charger/out/(+ -) charges").clone();
    assert!(f.held == Some(HANGS) && f.notes.concat().contains("(takes (+ -) AMPS)"), "{f:?}");
    // A supply that runs off something is none, and neither is a drive on the battery's own rails a charger.
    let mut b = right(None, 2.0);
    b.port("cell", "mains", "l n");
    b.takes("cell/mains/l n", Some(Volts::of(230.0)), Some(0.1)).ac = true;
    let said = b.check();
    let f = said.unless("power", "charger/out/(+ -)", "of two sources meet");
    assert!(!f.notes.concat().contains("is a battery"), "{}", show(f));
    let mut b = right(Some(2.0), 2.0);
    b.port("charger", "vm", "+ -");
    b.takes("charger/vm/+ -", Some(Volts(3.0, 5.0)), Some(0.1));
    b.wire("vp", "charger/vm/+", "cell/plug/+", &awg(24, 100.0));
    b.wire("vm", "charger/vm/-", "cell/plug/-", &awg(24, 100.0));
    b.check().no("power", "charger/out/(+ -)", "of two sources meet");
    // Nor where its input comes past a switch.
    b.cut("vp");
    b.port("s", "p", "1 2");
    b.join("s/p/1", "s/p/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
    b.states("s", &["on", "off"]);
    b.wire("vp", "s/p/2", "charger/vm/+", &awg(24, 100.0));
    b.wire("vs", "cell/plug/+", "s/p/1", &awg(24, 100.0));
    b.check().no("power", "charger/out/(+ -)", "of two sources meet");
    // Nor past the shunt that reads what the drive takes. A sense resistor of 100 kohm feeds nothing.
    for (ohms, fed) in [(0.01, true), (100e3, false)] {
        let mut b = right(Some(2.0), 2.0);
        b.port("charger", "vm", "+ -");
        b.takes("charger/vm/+ -", Some(Volts(3.0, 5.0)), Some(0.1));
        b.port("r", "p", "1 2");
        b.join("r/p/1", "r/p/2", How::Ohms(ohms), vec![]);
        b.wire("vs", "cell/plug/+", "r/p/1", &awg(24, 100.0));
        b.wire("vp", "r/p/2", "charger/vm/+", &awg(24, 100.0));
        b.wire("vm", "charger/vm/-", "cell/plug/-", &awg(24, 100.0));
        let said = b.check();
        if fed {
            said.no("power", "charger/out/(+ -)", "of two sources meet");
        } else {
            said.unless("power", "charger/out/(+ -)", "unless charger/out/(+ -) is a charger");
        }
    }
    // A drive says of its output what a charger does. One fed by another battery, with a signal or with two outputs may be either, until it says
    // what it takes of the battery.
    let more: [fn(&mut Bench); 3] = [
        |b| {
            b.port("charger", "vm", "+ -");
            b.takes("charger/vm/+ -", Some(Volts::of(48.0)), Some(1.0));
        },
        |b| {
            b.port("charger", "io", "step");
            b.signal("charger/io/step", Way::In);
        },
        |b| {
            b.port("charger", "two", "+ -");
            b.gives("charger/two/+ -", 0.0, 2.0).volts = None;
        },
    ];
    for more in more {
        let mut b = right(Some(2.0), 2.0);
        more(&mut b);
        let f = b.check().unless("power", "charger/out/(+ -)", "unless charger/out/(+ -) is a charger").clone();
        assert!(f.notes.concat().contains("(takes (+ -) VOLTS 0A)"), "{}", show(&f));
        b.takes("charger/out/+ -", Some(Volts(3.0, 4.2)), Some(0.0));
        let said = b.check();
        said.fine("power", "charger/out/(+ -)");
        said.fine("power", "cell/plug/(+ -)");
        assert_eq!(charge(&b).unwrap().held, Some(NO_FAULT));
    }
}

/// Behind a switch it is no fight either; and with the battery cut off, what the charger alone is on is not told to be dead.
#[test]
fn a_charger_past_a_switch() {
    let mut b = bench(Some(2.0), None);
    b.w.cores.clear();
    charger(&mut b, 1.0);
    b.port("s", "c", "1 2");
    b.states("s", &["on", "off"]);
    b.join("s/c/1", "s/c/2", How::Copper, vec![Condition::State { part: "s".into(), state: "on".into() }]);
    for (wire, from, to) in [
        ("p", "cell/plug/+", "s/c/1"),
        ("q", "s/c/2", "board/battery/+"),
        ("m", "cell/plug/-", "board/battery/-"),
        ("cp", "charger/out/+", "board/battery/+"),
        ("cm", "charger/out/-", "board/battery/-"),
    ] {
        b.wire(wire, from, to, &awg(24, 100.0));
    }
    assert_eq!(b.check().nos().len(), 0);
    is(&unpowered(&b.w, "board", &state("s", "off")), Verdict::No, "charger/out/+");
}

#[test]
fn a_cutout_must_disconnect_the_charger_and_the_load() {
    for switched in ["+", "-"] {
        let mut b = bench(Some(0.5), Some(0.4));
        b.w.loads.remove(0); // A dedicated charger has no draw on the cell.
        assert!(b.w.pack_warnings().join(" ").contains("No battery protection"));
        assert_eq!(charge(&b).unwrap().held, Some(NO_FAULT));
        assert!(!b.check().0.iter().any(|f| f.notes.concat().contains("two sources meet")));
        b.states("guard", &["normal", "tripped"]);
        b.port("guard", "cell", "B+ B-");
        b.port("guard", "bus", "P+ P-");
        b.port("lamp", "in", "+ -");
        b.takes("lamp/in/+ -", Some(Volts::of(3.7)), Some(0.1));
        for (wire, rail) in [("p", "+"), ("m", "-")] {
            b.cut(wire);
            let cell = format!("guard/cell/B{rail}");
            let bus = format!("guard/bus/P{rail}");
            let when = (switched == rail).then(|| Condition::State { part: "guard".into(), state: "normal".into() });
            let how = if switched == "-" && rail == "-" { How::Opens { hold: Some(2.0.into()), trip: Some(3.0.into()), volts: Figure::default() } } else { How::Copper };
            b.join(&cell, &bus, how, when.into_iter().collect());
            b.wire(wire, &format!("cell/plug/{rail}"), &cell, &RED);
            b.wire(&format!("charge{rail}"), &bus, &format!("board/battery/{rail}"), &RED);
            b.wire(&format!("lamp{rail}"), &bus, &format!("lamp/in/{rail}"), &RED);
        }
        assert!(b.w.pack_warnings().is_empty());
        assert!(!b.check().0.iter().any(|f| f.about.what == "cutout"));
        let f = charge(&b).unwrap();
        assert!(f.held == Some(NO_FAULT) && f.notes.concat().contains("upper bound"), "{f:?}");
        let guard = b.pin("guard/cell/B+");
        let charger = b.pin("board/battery/+");
        b.w.pins[guard].charge_volts = Some(4.2);
        b.w.pins[charger].charge_volts = Some(8.4);
        let on = "board/battery/(+ -) to guard";
        let said = b.check();
        said.no("charge-voltage", on, "overcharging");
        said.open("charge-voltage", "board/battery/(+ -) to cell/plug/(+ -)", "unknown");
        b.w.pins[charger].charge_volts = Some(4.2);
        b.check().fine("charge-voltage", on);
        b.w.sources[1].amps = Some(0.6);
        assert_eq!(charge(&b).unwrap().held, Some(HANGS));
        b.w.sources[1].amps = Some(0.4);
        // A tap on the unswitched, common rail does not bypass the switch.
        let common = if switched == "+" { "-" } else { "+" };
        let bus = b.pin(&format!("guard/bus/P{common}"));
        let cell = b.pin(&format!("guard/cell/B{common}"));
        b.core(&format!("charge{common}")).ends[0] = Some(cell);
        assert!(!b.check().0.iter().any(|f| f.about.what.starts_with("cutout")));
        b.core(&format!("charge{common}")).ends[0] = Some(bus);
        let raw = b.pin(&format!("guard/cell/B{switched}"));
        b.core(&format!("charge{switched}")).ends[0] = Some(raw);
        b.check().no("cutout", "board/battery/(+ -)", "bypasses guard");
        assert!(charge(&b).is_none());
        b.core(&format!("lamp{switched}")).ends[0] = Some(raw);
        b.check().unless("cutout", "lamp/in/(+ -)", "maker");
        let pos = b.pin("lamp/in/+");
        b.port("lamp", "out", "+ -");
        b.gives("lamp/out/+ -", 3.3, 0.1);
        b.check().unless("cutout", "lamp/in/(+ -)", "maker");
        b.w.pins[pos].pack_role = PackRole::CellSide;
        assert!(!b.check().0.iter().any(|f| f.about.what == "cutout" && f.about.on.starts_with("lamp")));
        // A current shunt still conducts. It cannot replace the cutout.
        b.port("shunt", "p", "a b");
        b.join("shunt/p/a", "shunt/p/b", How::Ohms(0.01), vec![]);
        let after = b.pin("shunt/p/b");
        b.core(&format!("lamp{switched}")).ends[0] = Some(after);
        b.wire("sense", &format!("guard/cell/B{switched}"), "shunt/p/a", &RED);
        b.w.pins[pos].pack_role = PackRole::Power;
        b.check().no("cutout", "lamp/in/(+ -)", "bypasses guard");
        same_in_any_order(&b.w, &[]);
        // Even below the nominal 0.1 A, a path around the open contact can drain the cell.
        for ohms in [38., 1e6] {
            b.w.joins.last_mut().unwrap().how = How::Ohms(ohms);
            b.check().unless("cutout", "lamp/in/(+ -)", "leakage");
        }
        b.w.loads.last_mut().unwrap().amps = None;
        b.check().unless("cutout", "lamp/in/(+ -)", "resistance");
    }
}

#[test]
fn a_switch_on_the_charge_lead_is_not_a_pack_cutout() {
    let mut b = bench(Some(0.5), Some(0.4));
    b.w.loads.remove(0);
    b.states("switch", &["on", "off"]);
    b.port("switch", "p", "a b c d");
    let switch = |state: &str| vec![Condition::State { part: "switch".into(), state: state.into() }];
    b.cut("p");
    b.wire("p", "cell/plug/+", "switch/p/a", &RED);
    b.wire("q", "switch/p/b", "board/battery/+", &RED);
    b.join("switch/p/a", "switch/p/b", How::Copper, switch("on"));
    assert_eq!(charge(&b).unwrap().held, Some(NO_FAULT));
    assert!(b.w.pack_warnings().join(" ").contains("No battery protection"));
    b.cut("m");
    b.wire("m", "cell/plug/-", "switch/p/c", &RED);
    b.wire("n", "switch/p/d", "board/battery/-", &RED);
    b.join("switch/p/c", "switch/p/d", How::Copper, switch("off"));
    assert_eq!(charge(&b).unwrap().held, Some(NOT_SAID));
}

#[test]
fn the_fuse_does_not_cover_the_lead_to_it() {
    let mut b = bench(Some(0.5), None);
    b.port("fuse", "in", "a b");
    b.port("splice", "pin", "x");
    b.join("fuse/in/a", "fuse/in/b", How::Opens { hold: Some(1.0.into()), trip: None, volts: Figure::default() }, vec![]);
    b.cut("p");
    b.wire("lead", "cell/plug/+", "splice/pin/x", &awg(16, 500.0));
    b.wire("tail", "splice/pin/x", "fuse/in/a", &awg(16, 115.0));
    b.wire("after", "fuse/in/b", "board/battery/+", &RED);
    b.w.pins[0].pack_role = PackRole::BuiltIn;
    let warnings = b.w.pack_warnings();
    assert!(warnings.len() == 1 && warnings[0].contains("615 mm"), "{warnings:?}");
}

#[test]
fn voltage_is_checked_independently_of_current() {
    let mut b = bench(Some(0.5), Some(0.2));
    b.w.sources[0].volts = Some(Volts(3.0, 4.2));
    let on = "board/battery/(+ -) to cell/plug/(+ -)";
    let p = b.pin("board/battery/+");
    let missing = b.check().open("charge-voltage", on, "unknown").lacks.clone();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].of, "board/battery/(+ -)");
    b.w.pins[p].charge_volts = Some(4.2);
    b.check().fine("charge-voltage", on);
    b.w.pins[p].charge_volts = Some(8.4);
    b.w.loads[1].amps = None;
    let said = b.check();
    said.open("charge", "cell/plug/(+ -)", "nothing says");
    said.no("charge-voltage", on, "overcharging");
    b.w.pins[p].charge_volts = Some(3.6);
    b.check().no("charge-voltage", on, "too low");
    b.w.sources[0].volts = None;
    b.w.sources[0].nominal = Some(Nominal { volts: 3.7, why: "example".into(), example: Some(4.2) });
    b.check().open("charge-voltage", on, "unknown");
    same_in_any_order(&b.w, &[]);
}

#[test]
fn a_charge_target_can_exceed_the_load_rating_on_the_same_two_rails() {
    let mut b = bench(Some(0.5), None);
    charger(&mut b, 0.2);
    b.wire("cp", "charger/out/+", "cell/plug/+", &RED);
    b.wire("cm", "charger/out/-", "cell/plug/-", &RED);
    for pin in ["charger/out/+", "cell/plug/+"] {
        let p = b.pin(pin);
        b.w.pins[p].charge_volts = Some(4.2);
    }
    b.w.loads[0].volts = Some(Volts(3.2, 4.1));
    let on = "charger/out/(+ -) to load board/battery/(+ -)";
    let said = b.check();
    said.fine("power", "board/battery/(+ -)");
    said.fine("charge-voltage", "charger/out/(+ -) to cell/plug/(+ -)");
    said.unless("charge-voltage", on, "4.1 V");
    same_in_any_order(&b.w, &[]);

    // Another applicable rating on those pins can cover the target.
    let absent = |b: &Bench| assert!(!b.check().0.iter().any(|f| f.about.on == on));
    b.takes("board/battery/+ -", Some(Volts(9., 12.)), Some(0.1));
    b.check().unless("charge-voltage", on, "4.1 V");
    b.w.loads.last_mut().unwrap().volts = None;
    absent(&b);
    b.w.loads.last_mut().unwrap().volts = Some(Volts(3.2, 4.2));
    absent(&b);
    let p = b.pin("charger/out/+");
    b.w.pins[p].charge_tolerance_percent = Some(1.0);
    b.check().unless("charge-voltage", on, "1% tolerance");
    b.set("charger/out", 0.0, None);
    absent(&b);
    b.w.sets.clear();
    // A common positive alone is not a circuit.
    b.cut("m");
    absent(&b);
    // Both rails must be connected in the state where the charger is enabled.
    b.states("charger", &["run", "charge"]);
    let when = |state: &str| vec![Condition::State { part: "charger".into(), state: state.into() }];
    b.w.sources.last_mut().unwrap().when = when("charge");
    b.join("cell/plug/-", "board/battery/-", How::Copper, when("run"));
    absent(&b);
    b.w.joins.last_mut().unwrap().when = when("charge");
    b.check().unless("charge-voltage", on, "1% tolerance");
}

#[test]
fn a_load_on_a_dual_role_port_keeps_its_charge_question() {
    let mut b = bench(Some(0.5), None);
    charger(&mut b, 0.2);
    b.port("charger", "aux", "+ -");
    b.takes("charger/aux/+ -", Some(Volts(3., 4.1)), Some(0.1));
    for rail in ["+", "-"] {
        let out = format!("charger/out/{rail}");
        b.join(&out, &format!("charger/aux/{rail}"), How::Copper, vec![]);
        b.wire(&format!("c{rail}"), &out, &format!("cell/plug/{rail}"), &RED);
    }
    let p = b.pin("charger/out/+");
    b.w.pins[p].charge_volts = Some(4.2);
    b.gives("board/battery/+ -", 3.7, 0.5);
    b.w.loads[0].volts = Some(Volts::of(3.7));
    let said = b.check();
    assert!(!said.0.iter().any(|f| f.about.what == "charge-voltage" && f.about.on.contains("charger/aux")));
    assert_eq!(said.open("charge-voltage", "charger/out/(+ -) to board/battery/(+ -)", "unknown").lacks.len(), 1);
    said.unless("charge-voltage", "charger/out/(+ -) to load board/battery/(+ -)", "3.7 V nominal (assuming 110%");
}

#[test]
fn a_mains_charger_can_sense_a_pack() {
    let mut b = bench(Some(2.), None);
    charger(&mut b, 1.);
    b.port("charger", "mains", "l n");
    b.takes("charger/mains/l n", Some(Volts::of(230.)), Some(1.)).ac = true;
    b.port("wall", "mains", "l n");
    b.gives("wall/mains/l n", 230., 10.).ac = true;
    b.wire("l", "charger/mains/l", "wall/mains/l", &RED);
    b.wire("n", "charger/mains/n", "wall/mains/n", &RED);
    b.port("charger", "sense", "+ -");
    b.takes("charger/sense/+ -", Some(Volts(3., 4.2)), Some(0.001));
    for rail in ["+", "-"] {
        for port in ["sense", "out"] {
            b.wire(&format!("{port}{rail}"), &format!("charger/{port}/{rail}"), &format!("cell/plug/{rail}"), &RED);
        }
    }
    assert!(!b.check().0.iter().any(|f| f.notes.concat().contains("two sources meet")));
    assert_eq!(charge(&b).unwrap().held, Some(NO_FAULT));
    b.w.loads.last_mut().unwrap().amps = Some(1.);
    b.check().no("power", "charger/out/(+ -)", "two sources meet");
}

#[test]
fn either_lead_can_bypass_a_cutout_with_an_unspecified_switched_line() {
    for raw in ["+", "-"] {
        let mut b = bench(Some(0.15), Some(0.2));
        b.w.loads.remove(0);
        b.states("guard", &["normal", "tripped"]);
        b.port("guard", "cell", "B+ B-");
        b.port("guard", "bus", "P+ P-");
        let guard = b.pin("guard/cell/B+");
        b.w.pins[guard].pack_role = PackRole::UnknownCutoutLine;
        for (wire, rail) in [("p", "+"), ("m", "-")] {
            b.cut(wire);
            let cell = format!("guard/cell/B{rail}");
            let bus = format!("guard/bus/P{rail}");
            b.join(&cell, &bus, How::Copper, vec![Condition::State { part: "guard".into(), state: "normal".into() }]);
            b.wire(wire, &format!("cell/plug/{rail}"), &cell, &RED);
            b.wire(rail, &bus, &format!("board/battery/{rail}"), &RED);
        }
        assert!(!b.check().0.iter().any(|f| f.about.what.starts_with("cutout")));
        let tap = b.pin(&format!("guard/cell/B{raw}"));
        b.core(raw).ends[0] = Some(tap);
        b.check().unless("cutout-line", "board/battery/(+ -)", "P+ and P-");
        assert_eq!(charge(&b).unwrap().held, Some(Verdict::No));
        b.w.sources.pop();
        b.takes("board/battery/+ -", Some(Volts::of(3.7)), Some(0.1));
        b.check().unless("cutout-line", "board/battery/(+ -)", "which line opens");
        // A leakage path in parallel with the other pole cannot rule
        // out the full load current through a permanently closed link.
        let other = if raw == "+" { "-" } else { "+" };
        b.port("shunt", "p", "a b");
        b.join("shunt/p/a", "shunt/p/b", How::Ohms(1e6), vec![]);
        b.wire("shunt-a", &format!("guard/cell/B{other}"), "shunt/p/a", &RED);
        b.wire("shunt-b", &format!("guard/bus/P{other}"), "shunt/p/b", &RED);
        let said = b.check();
        said.unless("cutout", "board/battery/(+ -)", "leakage");
        said.unless("cutout-line", "board/battery/(+ -)", "which line opens");
    }
}

#[test]
fn a_bleeder_across_a_series_pack_does_not_hide_a_bypass() {
    let mut b = Bench::default();
    b.states("guard", &["normal", "tripped"]);
    b.port("guard", "cell", "B+ B-");
    b.port("guard", "bus", "P+ P-");
    let guard = b.pin("guard/cell/B+");
    b.w.pins[guard].pack_role = PackRole::UnknownCutoutLine;
    for rail in ["+", "-"] {
        b.join(&format!("guard/cell/B{rail}"), &format!("guard/bus/P{rail}"), How::Copper, vec![Condition::State { part: "guard".into(), state: "normal".into() }]);
    }
    for cell in ["one", "two", "three"] {
        b.port(cell, "p", "+ -");
        b.gives(&format!("{cell}/p/+ -"), 3.7, 2.);
    }
    b.wire("p", "one/p/+", "guard/cell/B+", &RED);
    b.wire("a", "one/p/-", "two/p/+", &RED);
    b.wire("b", "two/p/-", "three/p/+", &RED);
    b.wire("m", "three/p/-", "guard/cell/B-", &RED);
    b.port("lamp", "in", "+ -");
    b.takes("lamp/in/+ -", Some(Volts::of(11.1)), Some(0.1));
    b.wire("+", "guard/cell/B+", "lamp/in/+", &RED);
    b.wire("-", "guard/bus/P-", "lamp/in/-", &RED);
    b.check().unless("cutout-line", "lamp/in/(+ -)", "which line opens");
    b.port("shunt", "p", "a b");
    b.join("shunt/p/a", "shunt/p/b", How::Ohms(1e6), vec![]);
    b.wire("shunt-a", "guard/cell/B+", "shunt/p/a", &RED);
    b.wire("shunt-b", "guard/cell/B-", "shunt/p/b", &RED);
    b.check().unless("cutout-line", "lamp/in/(+ -)", "which line opens");
}
