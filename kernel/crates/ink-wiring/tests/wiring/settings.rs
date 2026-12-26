//! A supply whose slide switch sets the mains it takes. Set wrong, 230 V destroys it: unsaid it is a question, never an assumption.
use crate::build::*;
use ink_claims::{Unsettled, Verdict};
use ink_wiring::*;

const HANGS: Verdict = Verdict::NotSettled(Unsettled::Hangs);
const NO_FAULT: Verdict = Verdict::NotSettled(Unsettled::NoFault);

/// `mains` volts on a supply of 90 to 132 V or 180 to 264 V, and a lamp on its 24 V.
fn bench(mains: Option<f64>, set: Option<&str>) -> Bench {
    let mut b = Bench::default();
    b.port("inlet", "out", "l n");
    b.port("psu", "in", "l n");
    b.port("psu", "out", "+ -");
    b.port("lamp", "in", "+ -");
    let of = b.gives("inlet/out/l n", 230.0, 16.0);
    (of.ac, of.volts) = (true, mains.map(Volts::of));
    b.states("psu", &["115V", "230V"]);
    for (state, volts, amps) in [("115V", Volts(90.0, 132.0), 4.0), ("230V", Volts(180.0, 264.0), 2.2)] {
        let l = b.takes("psu/in/l n", Some(volts), Some(amps));
        (l.ac, l.when) = (true, vec![Condition::State { part: "psu".into(), state: state.into() }]);
    }
    let input = b.pins("psu/in/l n");
    b.gives("psu/out/+ -", 24.0, 8.8).when = vec![powered(&input)];
    b.takes("lamp/in/+ -", Some(Volts::of(24.0)), Some(1.0));
    for (name, from, to) in [("l", "inlet/out/l", "psu/in/l"), ("n", "inlet/out/n", "psu/in/n"), ("p", "psu/out/+", "lamp/in/+"), ("m", "psu/out/-", "lamp/in/-")] {
        b.wire(name, from, to, &awg(14, 300.0));
    }
    b.w.states.extend(set.map(|s| ("psu".into(), s.into())));
    b
}

fn power(b: &Bench) -> ink_claims::Fact {
    b.check().0.into_iter().find(|f| f.about.what == "power" && f.about.on == "psu/in/(l n)").expect("it is fed")
}

#[test]
fn a_switch_for_the_mains_is_asked_for_and_its_wrong_place_is_a_fault() {
    for (mains, right, wrong) in [(230.0, "230V", "115V"), (120.0, "115V", "230V")] {
        let unsaid = power(&bench(Some(mains), None));
        assert_eq!(unsaid.held, Some(HANGS), "{unsaid:?}");
        for said in ["unless psu is set to \"", right, "90 to 132 V where psu is set to \"115V\"", "180 to 264 V where psu is set to \"230V\"", &format!("(state psu \"{right}\")")]
        {
            assert!(unsaid.notes.concat().contains(said), "{said}: {unsaid:?}");
        }
        assert_eq!(power(&bench(Some(mains), Some(right))).held, Some(NO_FAULT));
        let no = power(&bench(Some(mains), Some(wrong)));
        assert!(no.held == Some(Verdict::No) && no.notes[0].contains(&format!("psu is set to \"{wrong}\"")), "{no:?}");
        // Nobody moves it while the machine runs, and what it feeds is as it is.
        for set in [None, Some(right)] {
            let all = bench(Some(mains), set).check().0;
            assert!(all.iter().all(|f| f.held != Some(Verdict::No) && !f.notes.concat().contains("so it is after")), "{all:?}");
            assert!(all.iter().any(|f| f.about.on == "lamp/in/(+ -)" && f.held == Some(NO_FAULT)), "{all:?}");
        }
    }
    // Said twice, and not alike, it is a fault whichever stands first, and neither is believed.
    for two in [["115V", "230V"], ["230V", "115V"]] {
        let mut b = bench(Some(230.0), Some(two[0]));
        b.w.states.push(("psu".into(), two[1].into()));
        let all = b.check().0;
        assert!(all.iter().any(|f| f.about.what == "state" && f.about.on == "psu" && f.held == Some(Verdict::No)), "{all:?}");
        assert_eq!(power(&b).held, Some(HANGS));
    }
    // Volts that no place is for are told a source, never a place; and those that one is for, that place.
    let told = |mains: f64, set: &str| power(&bench(Some(mains), Some(set))).notes.concat();
    assert!(!told(155.0, "230V").contains("set the switch") && !told(155.0, "115V").contains("set the switch"), "{}", told(155.0, "115V"));
    assert!(told(230.0, "115V").contains("(state psu \"230V\")"));
    // Dc, which one place alone takes.
    let dc = |set: Option<&str>| {
        let mut b = bench(Some(300.0), None);
        b.w.sources[0].ac = false;
        let l = b.takes("psu/in/l n", Some(Volts(240.0, 370.0)), None);
        l.when = vec![Condition::State { part: "psu".into(), state: "230V".into() }];
        b.w.states.extend(set.map(|s| ("psu".into(), s.into())));
        b
    };
    assert_eq!([None, Some("230V"), Some("115V")].map(|s| power(&dc(s)).held), [Some(HANGS), Some(NO_FAULT), Some(Verdict::No)]);
    assert!(power(&dc(None)).notes.concat().contains("180 to 264 V ac or 240 to 370 V dc where psu is set to \"230V\""), "{:?}", power(&dc(None)));
    let mut ac = dc(Some("230V"));
    ac.w.sources[0].ac = true;
    assert!(power(&ac).notes[0].contains("gives 300 V ac, and it takes 180 to 264 V ac or 240 to 370 V dc"), "{:?}", power(&ac));
    assert!(dc(Some("230V")).check().0.iter().all(|f| f.held != Some(Verdict::No)), "{:?}", dc(Some("230V")).check().0);
    // A place that nothing is said of is none that suits.
    let mut b = bench(Some(230.0), None);
    b.w.loads.retain(|l| l.volts != Some(Volts(90.0, 132.0)));
    assert_eq!(power(&b).held, Some(HANGS));
    // Where both would do it is still to be said: what it draws goes by it.
    let mut b = bench(Some(200.0), None);
    b.w.loads.iter_mut().for_each(|l| l.volts = l.volts.map(|v| Volts(v.0, 264.0)));
    let both = power(&b);
    assert!(matches!(both.held, Some(Verdict::NotAvailable(_))) && both.notes[0].contains("nothing says how psu is set"), "{both:?}");
    // Of mains that may be either, no place is the right one: which it is, is asked, and none is advised. So of an inverter that a switch sets.
    for (set, states) in [(None, false), (Some("115V"), false), (Some("230V"), false), (None, true)] {
        let mut b = bench(Some(115.0), set);
        let mut other = Source { volts: Some(Volts::of(230.0)), ..b.w.sources[0].clone() };
        if states {
            b.states("inlet", &["low", "high"]);
            for (s, state) in [(&mut b.w.sources[0], "low"), (&mut other, "high")] {
                s.when = vec![Condition::State { part: "inlet".into(), state: state.into() }];
            }
        }
        b.w.sources.push(other);
        // Said, one of the inverter's own places is a fault, and to set it for that is the other's.
        if states {
            for place in ["115V", "230V"] {
                let mut said = bench(None, None);
                said.w = b.w.clone();
                said.w.states.push(("psu".into(), place.into()));
                let no = power(&said);
                assert!(no.held == Some(Verdict::No) && no.notes[1].contains("say which volts it is fed"), "{no:?}");
            }
        }
        let asked = power(&b);
        assert!(asked.held == Some(HANGS) && asked.notes[1].contains("say which volts it is fed") && !asked.notes.concat().contains("(state "), "{asked:?}");
    }
    // So where one of them is not known; and what the wiring sets otherwise is none of them.
    let inverter = |high: Option<f64>, stands: Option<&str>, set: Option<&str>| {
        let mut b = bench(Some(115.0), set);
        b.states("inlet", &["low", "high"]);
        b.w.sources.push(Source { volts: high.map(Volts::of), ..b.w.sources[0].clone() });
        for (s, state) in [(0, "low"), (2, "high")] {
            b.w.sources[s].when = vec![Condition::State { part: "inlet".into(), state: state.into() }];
        }
        b.w.states.extend(stands.map(|s| ("inlet".into(), s.into())));
        power(&b)
    };
    for set in [None, Some("230V")] {
        let asked = inverter(None, None, set);
        assert!(asked.notes[1].contains("say which volts it is fed") && !asked.notes.concat().contains("(state "), "{asked:?}");
    }
    let fixed = inverter(Some(230.0), Some("high"), None);
    assert!(fixed.held == Some(HANGS) && fixed.notes.concat().contains("(state psu \"230V\")"), "{fixed:?}");
    // It is no state to stop a machine by.
    let asked = unpowered(&bench(Some(230.0), None).w, "lamp", &state("psu", "230V"));
    assert!(asked.notes[0].contains("is set before power is on"), "{asked:?}");
    // Neither place is for this one, and of a mains nobody knows the volts of the switch is still asked for.
    assert_eq!(power(&bench(Some(400.0), None)).held, Some(Verdict::No));
    assert!(power(&bench(None, None)).notes.concat().contains("nor how psu is set"));
}

fn asks(b: &Bench) -> Vec<String> {
    unsaid(&b.w).into_iter().map(|ask| ask.says).collect()
}

/// What only the designer can say stands first, each once, and is gone when it is said.
#[test]
fn what_nobody_said_is_asked_first() {
    let mut b = bench(Some(230.0), None);
    b.port("board", "drive", "a b c d");
    b.port("motor", "coil", "a b c d");
    for pair in ["a b", "c d"] {
        b.gives(&format!("board/drive/{pair}"), 0.0, 4.4).volts = None;
        b.takes(&format!("motor/coil/{pair}"), None, Some(1.0));
    }
    for p in ["a", "b", "c", "d"] {
        b.wire(&format!("m{p}"), &format!("board/drive/{p}"), &format!("motor/coil/{p}"), &awg(20, 300.0));
    }
    let said = asks(&b);
    let [switch, drive] = &said[..] else { panic!("{said:?}") };
    assert!(switch.starts_with("SAY HOW THE SWITCH OF psu STANDS: \"115V\" for 90 to 132 V, \"230V\" for 180 to 264 V."), "{switch}");
    assert!(drive.starts_with("SAY WHAT board/drive IS SET TO: it can give 4.4 A") && drive.ends_with("(set board/drive 1A)"), "{drive}");
    // Below them, each answer that lacks one only waits for it, and a fault unless the switch stands right says its volts too.
    let mut facts = check(&b.w);
    wait(&unsaid(&b.w), &mut facts);
    let fed = facts.iter().find(|f| f.about.what == "power" && f.about.on == "psu/in/(l n)").expect("it is fed");
    assert!(fed.held == Some(HANGS) && fed.notes[0].starts_with("a fault, unless psu is set to \"230V\"") && fed.notes[0].contains("230 V"), "{fed:?}");
    assert_eq!(fed.notes[1], "change: set the switch before power is on; waits for the setting of psu above");
    let of = |what: &str, on: &str| facts.iter().find(|f| f.about.what == what && f.about.on == on).unwrap_or_else(|| panic!("{what} {on}")).notes.join("; ");
    assert_eq!(of("current", "ma"), "waits for the setting of board/drive above; it is good for 5 A: NFPA 79 Table 12.5.1, 30 degC; wire ma from board/drive/a to motor/coil/a");
    assert!(!facts.iter().any(|f| f.held == Some(NOT_SAID) && f.notes[0].contains("(set board/drive")), "each");
    // Of a motor that says only its peak, too.
    b.w.loads.iter_mut().filter(|l| l.volts.is_none()).for_each(|l| (l.amps, l.peak) = (None, Some(2.0)));
    assert!(asks(&b)[1].contains("takes 2 A at its peak") && asks(&b)[1].ends_with("(set board/drive 2A)"), "{:?}", asks(&b));
    b.w.states.push(("psu".into(), "230V".into()));
    b.set("board/drive", 0.8, None);
    assert!(asks(&b).is_empty(), "{:?}", asks(&b));
    // One that no wire goes to is asked nothing.
    let mut bare = bench(Some(230.0), None);
    bare.w.cores.clear();
    assert!(asks(&bare).is_empty());
}

/// What a charger charges with is said of its port. Of its board it says what that draws, and the question stays.
#[test]
fn what_a_charger_charges_with_is_asked_till_its_port_says_it() {
    let mut b = Bench::default();
    b.port("board", "bat", "+ -");
    b.port("pack", "out", "+ -");
    b.takes("board/bat/+ -", Some(Volts::of(3.7)), Some(0.1));
    let charger = b.gives("board/bat/+ -", 0.0, 0.0);
    (charger.volts, charger.amps, charger.trip) = (None, None, None);
    b.gives("pack/out/+ -", 3.7, 2.0);
    b.takes("pack/out/+ -", None, Some(0.5));
    b.wire("p", "board/bat/+", "pack/out/+", &awg(20, 100.0));
    b.wire("n", "board/bat/-", "pack/out/-", &awg(20, 100.0));
    // In either of its states, and once for both.
    b.states("board", &["slow", "fast"]);
    let mut fast = b.w.sources[0].clone();
    for (c, state) in [(&mut b.w.sources[0], "slow"), (&mut fast, "fast")] {
        c.when = vec![Condition::State { part: "board".into(), state: state.into() }];
    }
    b.w.sources.push(fast);
    let asked = |b: &Bench| {
        let mut facts = check(&b.w);
        wait(&unsaid(&b.w), &mut facts);
        let charge = facts.into_iter().find(|f| f.about.what == "charge").expect("charge").notes[0].clone();
        assert_eq!(charge.contains("waits for the setting of board/bat above"), !asks(b).is_empty(), "{charge}");
        asks(b).iter().filter(|a| a.starts_with("SAY WHAT board/bat CHARGES WITH")).count()
    };
    assert_eq!(asked(&b), 1, "{:?}", asks(&b));
    b.set("board", 0.2, None);
    assert_eq!(asked(&b), 1, "{:?}", asks(&b));
    b.w.sets.clear();
    b.set("board/bat", 0.2, None);
    assert_eq!(asked(&b), 0, "{:?}", asks(&b));
}
