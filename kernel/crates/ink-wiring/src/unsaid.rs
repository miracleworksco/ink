//! What only the designer can say of a machine and has not: how a switch that sets a part's volts stands, what a drive is set to, what a
//! charger charges with. Each once, however many answers wait for it.

use crate::flow::{to_set, unset};
use crate::power::{SAY_SO, touched, volts_of};
use crate::world::Copper;
use crate::{Condition, HANGS, Load, NOT_SAID, Pin, Source, Wiring, amperes};
use ink_claims::Fact;
use std::collections::BTreeSet;

pub struct Ask {
    /// The part or the port that is set.
    pub of: String,
    /// What is asked, with lines as the machine's own wiring takes them.
    pub says: String,
    /// What the answers that lack it say of it.
    lack: Vec<Lack>,
}

enum Lack {
    /// These words, among others that it may lack.
    Words(String),
    /// All of an answer on this, which begins so.
    Whole(&'static str, String),
    /// How the switch of the part stands, which decides whether its volts are a fault: those stay told.
    Switch,
}

impl Ask {
    fn waits(&self) -> String {
        format!("waits for the setting of {} above", self.of)
    }

    /// Whether what an answer says is that it waits for this.
    pub fn holds_up(&self, note: &str) -> bool {
        note.contains(&self.waits())
    }
}

/// What is dangerous first.
pub fn unsaid(w: &Wiring) -> Vec<Ask> {
    let w = &w.in_order();
    let on = touched(w);
    let wired = |pins: &[Pin]| pins.iter().all(|&p| on[p]);
    let mut said: Vec<Ask> = vec![];
    let sets = |l: &Load| if let [Condition::State { part, .. }] = &l.when[..] { Some(part.clone()) } else { None };
    let switches: BTreeSet<String> = w.loads.iter().filter(|l| wired(&l.pins) && l.when.iter().any(|c| w.says_set(c).is_none())).filter_map(sets).collect();
    for part in switches {
        // Its places in the order its maker has them, and none advised: what it is fed is `power`'s to say.
        let at = |place: &str| -> Vec<&Load> {
            let set = Condition::State { part: part.clone(), state: place.into() };
            w.loads.iter().filter(|l| l.when.contains(&set)).collect()
        };
        let places = w.parts.iter().filter(|p| p.path == part).flat_map(|p| &p.states);
        let each: Vec<(&String, Vec<&Load>)> = places.map(|p| (p, at(p))).filter(|(_, of)| !of.is_empty()).collect();
        let takes = each.iter().map(|(p, of)| format!("\"{p}\" for {}", volts_of(of))).collect::<Vec<_>>().join(", ");
        let lines = each.iter().map(|(p, _)| format!("(state {} \"{p}\")", w.called(&part))).collect::<Vec<_>>().join(" or ");
        let says = format!(
            "SAY HOW THE SWITCH OF {part} STANDS: {takes}. On more volts than it is set for it may be destroyed, and on less it does not run. Set it before power is on, \
             and say in the wiring where it stands: {lines}"
        );
        said.push(Ask { says, lack: vec![Lack::Whole("power", format!("nothing says how {part} is set,")), Lack::Switch], of: part });
    }
    let ever = Copper::new(w, |_| true);
    for s in w.sources.iter().filter(|s| !s.voltage_source() && w.set_of(&s.pins).is_none()) {
        let drives = |l: &&Load| l.volts.is_none() && l.pins.iter().all(|&p| s.pins.iter().any(|&q| ever.same(p, q))) && w.set_of(&l.pins).is_none();
        for load in w.loads.iter().filter(drives) {
            let Some(takes) = load.amps.or(load.peak).filter(|a| unset(load, s, load.peak.unwrap_or(*a))) else { continue };
            let port = w.pins[s.pins[0]].port.clone();
            let lack = Lack::Words(match (load.amps, load.peak) {
                (None, Some(peak)) => format!("{}; {} peaks at {}", to_set(w, s, "..."), w.names(&load.pins), amperes(peak)),
                _ => to_set(w, s, &takes.to_string()),
            });
            // (Of the coils of one motor, once.)
            if let Some(ask) = said.iter_mut().find(|a| a.of == port) {
                ask.lack.push(lack);
                continue;
            }
            let gives = s.rated().map_or(String::new(), |a| format!(" can give {}, and", amperes(a)));
            let most = if load.amps.is_none() { " at its peak" } else { "" };
            let says = format!(
                "SAY WHAT {port} IS SET TO: it{gives} drives {}, which takes {}{most}. In the wiring, with what it is set to: (set {} {}A)",
                w.names(&load.pins),
                amperes(takes),
                w.called(&port),
                takes
            );
            said.push(Ask { of: port, says, lack: vec![lack] });
        }
    }
    let charged =
        |c: &Source| w.sources.iter().filter(|s| s.voltage_source()).map(|s| &s.pins).any(|p| p.len() == 2 && w.part(p[0]) != w.part(c.pins[0]) && ever.same(p[0], c.pins[0]));
    for c in w.chargers.iter().filter(|c| c.rated().is_none() && w.charges_with(c).is_none() && charged(c)) {
        let port = w.pins[c.pins[0]].port.clone();
        let lack = Lack::Whole("charge", format!("{} charges it, and with what amps, nothing says", w.names(&c.pins)));
        let says = format!(
            "SAY WHAT {port} CHARGES WITH: a battery is on it, and too many amps may set it on fire. In the wiring, with the amps it charges with: (set {} 0.1A)",
            w.called(&port)
        );
        // (Of one that charges in several states, once.)
        match said.iter_mut().find(|a| a.says == says) {
            Some(ask) => ask.lack.push(lack),
            None => said.push(Ask { of: port, says, lack: vec![lack] }),
        }
    }
    said
}

/// Answers that lack only what is asked above them say no more than that they wait for it, and one that is a fault unless it stands otherwise says
/// that after its volts.
pub fn wait(asks: &[Ask], facts: &mut [Fact]) {
    for f in facts.iter_mut().filter(|f| matches!(f.held, Some(NOT_SAID | HANGS)) && !f.notes.is_empty()) {
        for ask in asks {
            let waits = ask.waits();
            for lack in &ask.lack {
                match lack {
                    Lack::Whole(what, words) if f.held == Some(NOT_SAID) && f.about.what == *what && f.notes[0].starts_with(words) => f.notes = vec![waits.clone()],
                    Lack::Switch if f.about.what == "power" => {
                        let rests = format!("{} is set to \"", ask.of);
                        let Some(told) = f.notes.iter().rposition(|note| note.contains(&rests)) else { continue };
                        // What to write is above: here stands no more than when it is set.
                        match f.notes.last_mut().filter(|note| note.starts_with("change: ")) {
                            Some(to) => *to = format!("{}; {waits}", to.split_once(SAY_SO).map_or(&**to, |(set, _)| set)),
                            None => f.notes[told] += &format!("; {waits}"),
                        }
                    }
                    Lack::Words(words) if f.notes[0].contains(words) => f.notes[0] = f.notes[0].replace(words, &waits),
                    _ => {}
                }
            }
            // (Once, of two coils on one wire.)
            let twice = format!("{waits}; {waits}");
            while f.notes[0].contains(&twice) {
                f.notes[0] = f.notes[0].replace(&twice, &waits);
            }
        }
    }
}
