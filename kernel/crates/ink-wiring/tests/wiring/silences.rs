//! A fact left out opens a question; it takes none away. Each fact a machine states is left out in turn: what was asked before is asked still, or
//! one open question of what lacks the fact stands for all that hang on it.
use crate::build::*;
use crate::plants::{mistake, mixed_up, plants};
use crate::safety::with_less;
use ink_claims::{Fact, Unsettled, Verdict};
use ink_wiring::*;
use std::collections::BTreeMap;

/// What is said, by what is asked and by each thing it is asked of: several are told as one that lists them.
type Said = BTreeMap<(String, String), Fact>;

fn said(w: &Wiring) -> Said {
    check(w).into_iter().flat_map(|f| things(&f).into_iter().map(move |on| ((f.about.what.clone(), on), f.clone()))).collect()
}

fn things(f: &Fact) -> Vec<String> {
    let listed = f.notes.iter().filter(|note| note.starts_with("good for ")).filter_map(|note| note.split_once(": ")?.1.split_once(": ").map(|l| l.1));
    let of: Vec<String> = listed.flat_map(|l| l.split(", ")).map(String::from).collect();
    if of.is_empty() || !f.about.on.contains(" more") { vec![f.about.on.clone()] } else { of }
}

fn open(f: &Fact) -> bool {
    matches!(f.held, Some(Verdict::NotAvailable(_)))
}

/// Whether something open there names this very thing or its port; or is new, and names what no longer says the fact.
fn asked(has: &Said, had: &Said, on: &str, lost: &str) -> bool {
    let new = |k: &(String, String), f: &Fact| had.get(k).is_none_or(|h| !open(h) || h.notes != f.notes);
    let words = |f: &Fact| f.notes.iter().any(|note| note.split([' ', ',', ';', ':']).any(|word| word == on));
    // (Of a pin its port, by which the pair it is one of is named.)
    let lost = lost.rsplit_once('/').map_or(lost, |l| l.0);
    let of_it = |f: &Fact| f.about.on.contains(lost) || f.notes[0].contains(lost);
    has.iter().any(|(k, f)| open(f) && (on == k.1 || on.starts_with(&format!("{}/", k.1)) || new(k, f) && (words(f) || of_it(f))))
}

/// What was asked of `had` and is no more, though `has` only says less.
fn gone(had: &Said, has: &Said, lost: &str) -> Vec<String> {
    // (Extra-low volts need no figure to bear them.)
    let low = |k: &(String, String)| k.0 == "insulated" && had[k].value.is_some_and(|v| v <= 50.0);
    // (What is between two contacts is asked of the other still.)
    let other = |k: &(String, String)| has.keys().any(|o| o.0 == k.0 && [" beside ", " between it and "].iter().any(|by| had[k].notes[0].contains(&format!("{by}{},", o.1))));
    had.keys().filter(|k| !has.contains_key(*k) && !asked(has, had, &k.1, lost) && !low(k) && !other(k)).map(|k| format!("{} {} | {}", k.0, k.1, had[k].notes[0])).collect()
}

/// What was a fault, or one unless something is otherwise, and is now said to have none, with nothing new that is open of it.
fn mended(had: &Said, has: &Said, lost: &str) -> Vec<String> {
    let bad = |f: &Fact| [Some(Verdict::No), Some(Verdict::NotSettled(Unsettled::Hangs))].contains(&f.held);
    let fine = |k: &(String, String)| has.get(k).is_some_and(|f| !bad(f) && !open(f)) && !asked(has, had, &k.1, lost);
    had.iter().filter(|(k, f)| bad(f) && fine(k)).map(|(k, f)| format!("{} {}: {} -> {}", k.0, k.1, f.notes[0], has[k].notes[0])).collect()
}

fn silences(w: &Wiring) -> Vec<String> {
    let had = said(w);
    let of = |(what, less): &(String, Wiring)| -> Vec<String> {
        let has = said(less);
        // (A contact of several that say what they carry together is looked at with them.)
        let together =
            |s: &String| less.limits.iter().any(|l| l.pins.iter().any(|&p| ["current", "protected"].iter().any(|what| s.starts_with(&format!("{what} {} ", less.pins[p].name)))));
        let lost = what.rsplit(' ').next().unwrap();
        gone(&had, &has, lost).into_iter().filter(|s| !together(s)).chain(mended(&had, &has, lost)).map(|s| format!("without the {what}: {s}")).collect()
    };
    // (A part without states is another part, not less said of it.)
    let all: Vec<_> = with_less(w).into_iter().filter(|(what, _)| !what.starts_with("states of")).collect();
    std::thread::scope(|s| {
        let parts: Vec<_> = all.chunks(all.len().div_ceil(16)).map(|part| s.spawn(|| part.iter().flat_map(of).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    })
}

#[test]
fn no_question_goes_with_a_fact() {
    let mut all: Vec<String> = [crate::arm::arm().w, crate::cnc::cnc().w].iter().flat_map(silences).collect();
    all.extend(plants(31, 8, |k, mut p, dice| {
        if k % 3 == 1 {
            mistake(&mut p, dice);
        }
        if k % 2 == 1 {
            mixed_up(&mut p, dice);
        }
        silences(&p.b.w).join("\n")
    }));
    assert!(all.is_empty(), "{}", all.join("\n"));
}

/// A supply with these facts of its one pair of pins, amps and the most it feeds, straight on a load that draws so much.
fn straight(gives: &[(Option<f64>, Option<f64>)], draws: f64) -> Bench {
    let mut b = Bench::default();
    b.port("src", "p", "+ -");
    b.port("load", "p", "+ -");
    for (amps, most) in gives {
        let source = b.gives("src/p/+ -", 24.0, 0.0);
        (source.amps, source.most) = (*amps, *most);
    }
    b.takes("load/p/+ -", Some(Volts::of(24.0)), Some(draws));
    b.wire("plus", "src/p/+", "load/p/+", &awg(10, 100.0));
    b.wire("minus", "src/p/-", "load/p/-", &awg(10, 100.0));
    b
}

/// The load's two contacts are good for so many amps together.
fn together(b: &mut Bench, amps: f64) {
    let pins = b.pins("load/p/+ -");
    b.w.limits.push(Limit { pins, amps, ..Limit::default() });
}

fn volts_alone(b: &mut Bench) {
    b.w.pins.iter_mut().filter(|p| p.part == "load").for_each(|p| p.limits = vec![Contact { duty: None, amps: None, volts: Some(32.0), ac: None }]);
}

/// What contacts bear in volts takes nothing from what is asked of their amps.
#[test]
fn volts_of_contacts_that_say_their_amps_together() {
    for (gives, draws, held) in [((None, None), 0.4, None), ((Some(3.0), Some(3.0)), 0.4, Some(HANGS)), ((Some(3.0), Some(3.0)), 2.5, Some(Verdict::No))] {
        let mut b = straight(&[gives], draws);
        together(&mut b, 2.0);
        let had = b.check();
        volts_alone(&mut b);
        let has = b.check();
        for said in [had, has] {
            let f = said.of("protected", "load/p/(+ -)");
            assert!(f.held == held || held.is_none() && open(f), "{f:?}");
        }
    }
}

/// Contacts with one limit are held to all that may go through them, out and back, and those of them that say their own to that too.
#[test]
fn what_goes_through_several_at_once() {
    let of = |amps: f64, own: bool| {
        let mut b = straight(&[(Some(amps), Some(amps))], 0.4);
        together(&mut b, 2.0);
        if own {
            b.limit("load/p", 5.0);
        }
        b.check()
    };
    for own in [false, true] {
        of(0.9, own).fine("protected", "load/p/(+ -)");
        of(1.5, own).open("protected", "load/p/(+ -)", "how much goes through them all at once: it may be 3 A");
        of(3.0, own).unless("protected", "load/p/(+ -)", "once something shorts");
    }
    // Two of them side by side share it.
    let mut b = straight(&[(Some(1.5), Some(1.5))], 0.4);
    b.port("load", "q", "+ -");
    b.wire("plus2", "src/p/+", "load/q/+", &awg(10, 100.0));
    b.join("load/p/+", "load/q/+", How::Copper, vec![]);
    let pins = [b.pins("load/p/+")[0], b.pins("load/q/+")[0]].to_vec();
    b.w.limits.push(Limit { pins, amps: 2.0, ..Limit::default() });
    b.check().fine("protected", "load/(p/+ q/+)");
}

/// What a supply is rated to give does not say what stops a short on it: each is asked for by itself, and only its own answer closes it.
#[test]
fn a_rating_is_no_limit_on_a_short() {
    let of = |amps: Option<f64>, most: Option<f64>| {
        let mut b = Bench::default();
        b.port("src", "p", "+ -");
        let gives = b.gives("src/p/+ -", 24.0, 3.0);
        (gives.amps, gives.most) = (amps, most);
        b.limit("src/p", 20.0);
        b.port("load", "p", "+ -");
        b.takes("load/p/+ -", Some(Volts::of(24.0)), Some(1.0));
        b.limit("load/p", 20.0);
        b.wire("plus", "src/p/+", "load/p/+", &awg(14, 100.0));
        b.wire("minus", "src/p/-", "load/p/-", &awg(14, 100.0));
        b.check()
    };
    let figure = |said: &crate::build::Said, what: &str, on: &str| said.of(what, on).lacks.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let short = "the current src/p/(+ -) surely cuts off at, or else the most it goes on giving into a short";
    assert_eq!(figure(&of(Some(3.0), None), "protected", "plus"), [short]);
    of(Some(3.0), Some(3.0)).fine("protected", "plus");
    let silent = of(None, Some(3.0));
    silent.fine("protected", "plus");
    assert_eq!(figure(&silent, "current", "src/p/(+ -)"), ["the most current src/p/(+ -) is rated to give"]);
}

/// Two outputs with one limit, each with a fuse after it: the two fuses together are held to it.
#[test]
fn fuses_after_several_with_one_limit() {
    let of = |hold: f64| {
        let mut b = Bench::default();
        b.port("src", "p", "+ -");
        b.gives("src/p/+ -", 24.0, 20.0).most = Some(20.0);
        b.port("hub", "in", "+ -");
        b.limit("hub/in", 20.0);
        b.wire("in+", "src/p/+", "hub/in/+", &awg(10, 100.0));
        b.wire("in-", "src/p/-", "hub/in/-", &awg(10, 100.0));
        for k in ["1", "2"] {
            let (out, fuse, load) = (format!("out{k}"), format!("f{k}"), format!("l{k}"));
            b.port("hub", &out, "+");
            b.join("hub/in/+", &format!("hub/{out}/+"), How::Copper, vec![]);
            b.port(&fuse, "", "a b");
            b.limit(&fuse, 20.0);
            b.join(&format!("{fuse}/a"), &format!("{fuse}/b"), How::Opens { hold: Some(hold.into()), trip: Some((1.45 * hold).into()), volts: Figure::one(32.0) }, vec![]);
            b.port(&load, "p", "+ -");
            b.takes(&format!("{load}/p/+ -"), Some(Volts::of(24.0)), Some(0.5));
            b.limit(&format!("{load}/p"), 20.0);
            b.wire(&format!("a{k}"), &format!("hub/{out}/+"), &format!("{fuse}/a"), &awg(14, 50.0));
            b.wire(&format!("b{k}"), &format!("{fuse}/b"), &format!("{load}/p/+"), &awg(14, 100.0));
            b.wire(&format!("c{k}"), &format!("{load}/p/-"), "hub/in/-", &awg(14, 100.0));
        }
        let pins = [b.pins("hub/out1/+")[0], b.pins("hub/out2/+")[0]].to_vec();
        b.w.limits.push(Limit { pins, amps: 6.0, ..Limit::default() });
        b.check()
    };
    let fine = of(3.0);
    assert!(fine.fine("protected", "hub/(out1/+ out2/+)").notes[0].contains("50 mm further on, stops an overload"), "{:?}", fine.0);
    let high = of(5.0);
    let group = high.open("protected", "hub/(out1/+ out2/+)", "how much goes through them all at once: it may be 10 A");
    assert!(!group.notes.iter().any(|line| line.contains("stops an overload") || line.contains("change:")));
    of(7.0).unless("protected", "hub/(out1/+ out2/+)", "once something shorts");
}

/// Said twice of the same pins, once without its amps: what runs is over all the same, and in either order.
#[test]
fn one_of_two_that_does_not_say_its_amps() {
    let full = (Some(3.0), Some(3.0));
    for gives in [[full, full], [(None, None), full], [full, (None, None)], [(None, None); 2]] {
        let of = |draws: f64| {
            let mut b = straight(&gives, draws);
            b.limit("load/p", 2.0);
            b.check()
        };
        assert!(of(2.5).nos().iter().any(|no| no.contains("protected")), "{gives:?}");
        let said = of(0.4);
        let f = said.0.iter().find(|f| f.about.what == "protected" && f.about.on.starts_with("load/p/+")).unwrap();
        assert!(f.held == Some(HANGS) || open(f) && gives != [full, full], "{f:?}");
    }
}

/// The two pins share their limit. Reversing their order doesn't turn another rating into a second constraint.
#[test]
fn contact_ratings_follow_the_supply() {
    for shared in [false, true] {
        let of = |volts: Option<f64>, ac: bool, amps: f64| {
            let draw = if shared { amps / 2.0 } else { amps };
            let mut b = straight(&[(Some(draw), Some(draw))], draw);
            b.w.sources[0].volts = volts.map(Volts::of);
            b.w.sources[0].ac = ac;
            b.w.loads[0].ac = ac;
            b.w.loads[0].volts = volts.map(Volts::of);
            let mut pins = b.pins("load/p/+ -");
            for (amps, volts) in [(3.0, 240.0), (6.0, 120.0)] {
                let (volts, ac) = (Some(volts), Some(true));
                if shared {
                    b.w.limits.push(Limit { duty: None, pins: pins.clone(), amps, volts, ac });
                    pins.reverse();
                } else {
                    b.w.pins[pins[0]].limits.push(Contact { duty: None, amps: Some(amps.into()), volts, ac });
                }
            }
            b.check()
        };
        let on = if shared { "load/p/(+ -)" } else { "load/p/+" };
        of(Some(120.0), true, 4.0).fine("current", on);
        of(Some(240.0), true, 4.0).no("current", on, "good for 3 A");
        of(Some(24.0), false, 0.1).open("current", on, "nothing says what its contact carries");
        of(None, false, 0.1).open("current", on, "nothing says what its contact carries");
        let silent = of(None, true, 3.0);
        let ask = silent.open("current", on, "nobody says what volts");
        assert!(ask.notes[0].contains("Say its volts, by its maker's sheet"));
        of(None, true, 4.0).open("current", on, "nobody says what volts");
        of(None, true, 7.0).no("current", on, "good for 6 A");
        of(Some(120.0), true, 1.0).fine("protected", on);
        of(Some(240.0), true, 4.0).no("protected", on, "carries more");
    }
}

#[test]
fn a_contact_must_be_over_at_every_offered_voltage_to_prove_a_fault() {
    let mut b = straight(&[(Some(8.0), Some(10.0))], 4.0);
    b.w.sources[0].volts = Some(Volts::of(120.0));
    b.w.sources[0].ac = true;
    b.w.loads[0].volts = Some(Volts::of(120.0));
    b.w.loads[0].ac = true;
    b.gives("src/p/+ -", 240.0, 8.0).ac = true;
    let p = b.pins("load/p/+")[0];
    b.w.pins[p].limits.extend([(3.0, 240.0), (6.0, 120.0)].map(|(amps, volts)| Contact { duty: None, amps: Some(amps.into()), volts: Some(volts), ac: Some(true) }));
    b.check().open("current", "load/p/+", "offers");
}

#[test]
fn a_rating_without_volts_still_applies_above_the_last_stated_voltage() {
    let mut b = straight(&[(Some(8.0), Some(8.0))], 4.0);
    b.w.sources[0].volts = None;
    let p = b.pin("load/p/+");
    b.w.pins[p].limits = vec![Contact { amps: Some(2.0.into()), ..Contact::default() }, Contact { duty: None, amps: Some(6.0.into()), volts: Some(120.0), ac: Some(false) }];
    b.check().open("current", "load/p/+", "nobody says what volts");
}

#[test]
fn a_drive_voltage_ceiling_can_clear_a_contact_but_cannot_prove_an_overload() {
    let mut b = straight(&[(Some(8.0), Some(8.0))], 4.0);
    b.w.sources[0].volts = None;
    b.w.loads[0].volts = None;
    b.set("src/p", 4.0, None);
    let p = b.pin("load/p/+");
    b.w.pins[p].limits = [(3.0, 60.0), (6.0, 35.0)].map(|(amps, volts)| Contact { duty: None, amps: Some(amps.into()), volts: Some(volts), ac: None }).into();
    b.check().open("current", "load/p/+", "(set src/p 4A (most VOLTS))");
    b.w.sets[0].max_volts = Some(48.0);
    b.check().open("current", "load/p/+", "48 V");
    b.w.sets[0].max_volts = Some(35.0);
    let said = b.check();
    assert!(said.fine("current", "load/p/+").notes.iter().any(|n| n.contains("design's limit of 35 V")));
    b.w.sets[0].amps = 7.0;
    b.check().no("current", "load/p/+", "good for 6 A");
    b.w.sources[0].volts = Some(Volts::of(48.0));
    let said = b.check();
    said.no("current", "src/p/(+ -) voltage setting", "output gives 48 V");
    said.no("current", "load/p/+", "good for 3 A");
}
