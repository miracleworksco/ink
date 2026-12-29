//! `charge`: a battery that is charged with more than its maker allows. One contact carries both ways: what is said there with volts is what a
//! battery gives and a board takes of it, and what is said without them is what the board charges it with and what it bears. The second is no
//! part of the circuit that is solved. It is a no only where all of this is shown: one output that always charges, one battery on it, and
//! nothing else on their + that could take of it. Check the charger’s voltage separately against every stated charging target.

use crate::pack;
use crate::power::touched;
use crate::signal::{Reads, reads};
use crate::states::Moves;
use crate::world::{Copper, World};
use crate::{Condition, HANGS, How, Level, Load, NO_FAULT, NOT_SAID, Pin, Set, Source, Wiring, amperes, at_most, change, fact, lacking, n, same_pins, under};
use ink_claims::{Fact, Lack, Verdict, Whose, lack};
use std::collections::BTreeMap;

const GIVES: &str = "say on what charges it what it charges with, without volts, (gives (+ -) AMPS)";
const TAKES: &str = "say on the battery what it may be charged with, without volts, (takes (+ -) AMPS), beside what it gives there";
/// What goes with every answer.
const BESIDE: &str = "that its wires, contacts and fuses bear the charge: what they carry is told of what is drawn, and not of what is charged";

/// Only a declared charge voltage or the full end of a battery range counts. A single discharge
/// voltage may be nominal. In particular, 11.1 V says nothing about the charging method.
fn full(w: &Wiring, pins: &[Pin]) -> Option<f64> {
    if let Some(v) = w.pins[pins[0]].charge_volts {
        return Some(v);
    }
    let mut ratings = w.sources.iter().filter(|s| s.pins == pins);
    let v = ratings.next()?.volts?;
    (v.0 < v.1 && ratings.all(|s| s.volts == Some(v))).then_some(v.1)
}

fn voltage(w: &Wiring, charger: &[Pin], target: String, expected: Option<f64>) -> Fact {
    let source = w.names(charger);
    let on = format!("{source} to {target}");
    let actual = w.pins[charger[0]].charge_volts;
    let (Some(gives), Some(wants)) = (actual, expected) else {
        let missing = [(&source, actual), (&target, expected)].into_iter().filter(|(_, v)| v.is_none()).map(|(name, _)| lack(Whose::Maker, "the charging voltage of {}", name));
        let show = |v: Option<f64>| v.map_or_else(|| "unknown".to_string(), |v| format!("{} V", n(v)));
        return lacking(
            "charge-voltage",
            on,
            missing,
            format!("Charge voltage at {source} is {}. The charging voltage for {target} is {}. Check both maker ratings before connecting", show(actual), show(expected)),
        );
    };
    let (show, _) = crate::voltage_words([gives.max(wants)].into_iter(), [gives.min(wants)].into_iter());
    let says = format!("{source} charges to {} V. The charging voltage for {target} is {} V", show(gives), show(wants));
    if !at_most(gives, wants) || !at_most(wants, gives) {
        let why = if gives > wants { "too high, with a risk of overcharging" } else { "too low to reach full charge" };
        return change(fact("charge-voltage", on, Verdict::No, format!("{says}. The charger is {why}")), "use a charger specified for this pack and its protection board");
    }
    let mut f = fact("charge-voltage", on, NO_FAULT, says);
    f.left_out.push("charge voltage tolerance, cell balance, chemistry, temperature and charge termination".into());
    f
}

// Unlike a voltage supply, a charger may never reach its target under load. Flag
// the exposure on the two actual nets without driving the discharge circuit.
fn shared_rail(world: &World, charger: &[Pin], facts: &mut Vec<Fact>) {
    let (w, copper) = (world.w, &world.copper);
    let pin = &w.pins[charger[0]];
    let Some(target) = pin.charge_volts else { return };
    let high = target + target * pin.charge_tolerance_percent.unwrap_or_default() / 100.0;
    let across = |c: &Copper, p, q| c.same(charger[0], p) && c.same(charger[1], q);
    let inner = std::cell::LazyCell::new(|| w.inner());
    let mut loads = vec![];
    for (i, load) in w.loads.iter().enumerate() {
        let [a, b] = load.pins[..] else { continue };
        if world.idle[i] || load.ac || !load.known {
            continue;
        }
        // Permanent links inside the charger can give its discharge port another
        // name. An externally wired sense pair is still a separate input.
        let connected = |c| across(c, a, b) || load.either_way && across(c, b, a);
        if connected(copper) && (w.part(a) != w.part(charger[0]) || !connected(&inner)) {
            loads.push(load);
        }
    }
    for pins in pairs(loads.iter().map(|l| &l.pins)) {
        // An unknown alternative leaves this open. A higher range that starts
        // above the charge voltage cannot cover the gap between two ratings.
        let Some(ratings) = loads.iter().filter(|l| same_pins(&l.pins, pins)).map(|l| l.volts).collect::<Option<Vec<_>>>() else { continue };
        let applicable = ratings.into_iter().filter(|v| at_most(v.borne().0, high));
        let Some(v) = applicable.max_by(|a, b| a.borne().1.total_cmp(&b.borne().1)) else { continue };
        let limit = v.borne().1;
        if at_most(high, limit) {
            continue;
        }
        let (source, load) = (w.names(charger), w.names(pins));
        let (show, rating) = crate::voltage_words([high].into_iter(), [limit].into_iter());
        let tolerance = pin.charge_tolerance_percent.map_or(String::new(), |p| format!(" with {p}% tolerance (about {} V at the high end)", show(high)));
        let takes = if v.0 == v.1 {
            format!("{} V nominal (assuming 110% or {} V under IEC 60204-1, 4.3)", show(v.0), rating(limit))
        } else {
            format!("rated for {} to {} V", show(v.0), rating(limit))
        };
        let says = format!(
            "{source} targets {} V{tolerance} on the same two rails as {load}, {takes}. What reaches the load while charging depends on current and voltage drop",
            show(target)
        );
        let remedy = if w.part(pins[0]) == w.part(charger[0]) {
            "verify that this input can take the full charging voltage"
        } else {
            "disconnect this load while charging or regulate its supply"
        };
        // A dual-role port can also have a separate battery target question.
        facts.push(change(fact("charge-voltage", format!("{source} to load {load}"), HANGS, says), remedy));
    }
}

/// What is said of one pair of pins, the least and the most of it: said twice, it is one or the other. None where one of them says no amps.
fn amps(of: impl Iterator<Item = Option<[f64; 2]>>) -> Option<[f64; 2]> {
    of.collect::<Option<Vec<_>>>()?.into_iter().reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])
}

/// The pairs of pins of what stands on the same two nets, each once.
fn pairs<'a>(of: impl Iterator<Item = &'a Vec<Pin>>) -> Vec<&'a Vec<Pin>> {
    let mut all: Vec<&Vec<Pin>> = vec![];
    of.for_each(|p| {
        if !all.iter().any(|o| same_pins(o, p)) {
            all.push(p)
        }
    });
    all
}

fn available(w: &Wiring, on: &[bool], s: &Source) -> bool {
    !s.when.iter().any(|c| w.says_set(c) == Some(false) || matches!(c, Condition::Powered(pins) if pins.iter().any(|&p| w.pins[p].unused && !on[p])))
}

// A changeover contact can disconnect the load exactly when it enables charging.
// A control used by the charger alone may have no place in the discharge states.
fn may_run(world: &World, s: &Source) -> bool {
    let moving = || world.plan.moves.iter().zip(world.state.is());
    let high = |p| {
        moving().find_map(|(m, &on)| matches!(m, Moves::Input(q) if world.copper.same(p, *q)).then_some(on)).or_else(|| match reads(world, p) {
            Reads::Only(level) => Some(level == Level::High),
            _ => None,
        })
    };
    let powered = |pins: &[Pin]| moving().find_map(|(m, &on)| matches!(m, Moves::Coil(q) if same_pins(q, pins)).then_some(on)).or_else(|| world.pulls(pins));
    s.when.iter().all(|c| match c {
        Condition::State { part, state } => !world.plan.switches.iter().zip(world.state.set()).any(|(sw, &i)| sw.has(part, state) && sw.states[i] != state),
        Condition::Powered(pins) => powered(pins) != Some(false),
        Condition::Unpowered(pins) => powered(pins) != Some(true),
        Condition::High(p) => high(*p) != Some(false),
        Condition::Low(p) => high(*p) != Some(true),
        Condition::Elsewhere(_) => true,
    })
}

// An open cutout in one state says nothing about the charge current in another.
pub fn unreached(w: &Wiring, tried: &crate::states::Tried) -> Vec<Fact> {
    if w.cells.is_empty() {
        return vec![];
    }
    let on = touched(w);
    let mut facts = vec![];
    for pins in pairs(w.cells.iter().map(|c| &c.pins)) {
        let reaches = |s: &Source| {
            available(w, &on, s)
                && tried.states().any(|v| {
                    pins.iter().zip(&s.pins).all(|(&a, &b)| v.copper.same(a, b)) || w.charge_string(&v.copper, &s.pins).is_some_and(|row| row.iter().any(|b| b.pins == *pins))
                })
        };
        if !pins.iter().all(|&p| on[p]) || w.chargers.iter().any(reaches) {
            continue;
        }
        let mut f = fact("charge", w.names(pins), NOT_SAID, "nothing that copper joins to it says that it charges it, or with what");
        f.notes.push(format!("change: {GIVES}"));
        f.lacks.push(lack(Whose::Design, "the current {} is charged with", &w.names(pins)));
        f.left_out.push(BESIDE.into());
        facts.push(f);
    }
    facts
}

pub fn charge(world: &World) -> Vec<Fact> {
    let (w, copper, on) = (world.w, &world.copper, touched(world.w));
    let nets = |pins: &[Pin]| (copper.net(pins[0]), copper.net(pins[1]));
    let mut there: BTreeMap<(usize, usize), (Vec<&Source>, Vec<&Load>)> = BTreeMap::new();
    w.chargers.iter().filter(|s| available(w, &on, s)).for_each(|s| there.entry(nets(&s.pins)).or_default().0.push(s));
    w.cells.iter().for_each(|l| there.entry(nets(&l.pins)).or_default().1.push(l));
    let mut facts = pack::bypass(world);
    for (at, (chargers, cells)) in &there {
        if chargers.is_empty() {
            continue;
        }
        let own = |p: Pin| chargers.iter().any(|c| w.part(c.pins[0]) == w.part(p));
        // Batteries here that do not say what they may be charged with.
        let silent = w.sources.iter().filter(|s| !s.ac && s.voltage_source() && s.pins.len() == 2 && nets(&s.pins) == *at && !own(s.pins[0]));
        let silent = pairs(silent.filter(|s| !cells.iter().any(|c| w.part(c.pins[0]) == w.part(s.pins[0]))).map(|s| &s.pins));
        let batteries = pairs(cells.iter().map(|c| &c.pins));
        // What a charger puts out is its own to say, and what a battery bears is the battery's. (No figure is missing where something is not followed.)
        let gives = |pins: &[Pin]| lack(Whose::Maker, "the current {} charges with", &w.names(pins));
        let takes = |pins: &[Pin]| lack(Whose::Maker, "the most current {} may be charged with", &w.names(pins));
        let bypass = facts.iter().any(|f| f.about.what == "cutout" && chargers.iter().any(|c| f.about.on == w.names(&c.pins)));
        // Compare each connection independently. A board rating can reveal a mismatch even
        // when the cells say nothing. A matching board never supplies the missing pack rating.
        let from = pairs(chargers.iter().map(|c| &c.pins));
        let row = if batteries.is_empty() && silent.is_empty() { w.charge_string(copper, from[0]) } else { None };
        let set = |c: &Source| w.charges_with(c).map(|s| [s.amps, s.peak.unwrap_or(s.amps).max(s.amps)]).or(c.amps.map(|a| [a, a]));
        if at.0 != at.1 {
            for charger in &from {
                let live = |s: &&Source| s.pins == **charger && set(s).is_none_or(|[_, peak]| peak > 0.0) && may_run(world, s);
                if (!batteries.is_empty() || !silent.is_empty() || row.is_some()) && chargers.iter().any(live) {
                    shared_rail(world, charger, &mut facts);
                }
                for battery in batteries.iter().chain(&silent) {
                    facts.push(voltage(w, charger, w.names(battery), full(w, battery)));
                }
                if let Some(row) = &row {
                    let name = row.iter().map(|b| w.names(&b.pins)).collect::<Vec<_>>().join(" in series with ");
                    let sum = row.iter().map(|b| full(w, &b.pins)).sum::<Option<f64>>();
                    facts.push(voltage(w, charger, name, sum));
                }
                for board in w.cutouts().filter(|b| nets(b) == *at) {
                    facts.push(voltage(w, charger, w.part(board[0]).into(), w.pins[board[0]].charge_volts));
                }
            }
        }
        let mut say = |on: &[Pin], held: Verdict, says: String, to: Option<String>, lacks: Vec<Lack>| {
            let mut f = fact("charge", w.names(on), held, says);
            f.lacks = lacks;
            f.notes.extend(to.map(|to| format!("change: {to}")));
            f.left_out.push(BESIDE.into());
            facts.push(f);
        };
        let names = from.iter().map(|p| w.names(p)).collect::<Vec<_>>().join(" and ");
        for pins in &silent {
            say(pins, NOT_SAID, format!("{names} charges it, and nothing says what it may be charged with"), Some(TAKES.into()), vec![takes(pins)]);
        }
        // What reaches one side of a battery alone goes through another, and nothing here follows it.
        let ends = |a: &Load, b: &Load| copper.same(a.pins[0], from[0][0]) && copper.same(b.pins[1], from[0][1]) && !same_pins(&a.pins, &b.pins);
        if batteries.is_empty() {
            if row.is_some() || (silent.is_empty() && w.cells.iter().any(|a| w.cells.iter().any(|b| ends(a, b)))) {
                say(from[0], NOT_SAID, "charge current and balancing in batteries in a row are not followed".into(), None, vec![]);
            }
            continue;
        }
        // What an output charges with, or what it is set to; and what a battery bears.
        let sum = |of: Vec<Option<[f64; 2]>>| of.into_iter().try_fold([0.0, 0.0], |a, b| b.map(|b| [a[0] + b[0], a[1] + b[1]]));
        let pushes: Vec<Option<[f64; 2]>> = from.iter().map(|p| amps(chargers.iter().filter(|c| same_pins(&c.pins, p)).map(|c| set(c)))).collect();
        let each: Vec<Option<[f64; 2]>> =
            batteries.iter().map(|p| amps(cells.iter().filter(|c| same_pins(&c.pins, p)).map(|c| c.amps.filter(|_| c.typical.is_none()).map(|a| [a, a])))).collect();
        let alone = chargers.iter().any(|c| !w.loads.iter().any(|l| w.part(l.pins[0]) == w.part(c.pins[0]) && nets(&[l.pins[0], *l.pins.last().unwrap_or(&l.pins[0])]) == *at));
        // Several are told as one, by what charges them: how they share it, nothing says.
        let on_it = if let [one] = batteries[..] { one } else { from[0] };
        let mute = |of: &[Option<[f64; 2]>], pins: &[&Vec<Pin>], figure: &dyn Fn(&[Pin]) -> Lack| {
            of.iter().zip(pins).filter(|(a, _)| a.is_none()).map(|(_, p)| figure(p)).collect::<Vec<_>>()
        };
        let lacks = [mute(&pushes, &from, &gives), mute(&each, &batteries, &takes)].concat();
        let (Some([least, most]), Some([_, bears])) = (sum(pushes.clone()), sum(each.clone())) else {
            let (what, to) = match (sum(pushes), sum(each)) {
                (None, None) => ("with what amps, nothing says, nor what it may be charged with", format!("{GIVES}; and {TAKES}")),
                (None, _) => ("with what amps, nothing says", GIVES.into()),
                _ => ("what it may be charged with, nothing says", TAKES.into()),
            };
            say(on_it, NOT_SAID, format!("{names} charges it, and {what}"), Some(to), lacks);
            continue;
        };
        let weakest = each.iter().flatten().map(|b| b[0]).fold(f64::INFINITY, f64::min);
        let with = if least == most { amperes(least) } else { format!("{} to {}", amperes(least), amperes(most)) };
        let may = if batteries.len() == 1 {
            format!("it may be charged with {} at most", amperes(bears))
        } else {
            format!("the {} batteries on it bear {} together, and one of them {}", batteries.len(), amperes(bears), amperes(weakest))
        };
        let says = format!("{names} {} with {with}, and {may}", if from.len() == 1 { "charges" } else { "charge" });
        // All that the output gives goes into the battery only where the two are alone on the + net, and it is no net of the - too. A pin of
        // any part there that does more than join, or says nothing of itself, may take of it.
        let plain = |q: Pin| {
            let of = |pins: &[Pin]| !pins.contains(&q) || same_pins(pins, from[0]) || same_pins(pins, batteries[0]);
            let ends = from[0].contains(&q) || batteries[0].contains(&q);
            let joins = w.pins[q].unused || w.joins.iter().any(|j| (j.a == q || j.b == q) && w.part(j.a) == w.part(j.b));
            (ends || joins) && w.loads.iter().all(|l| of(&l.pins)) && w.sources.iter().all(|s| of(&s.pins)) && !w.signals.iter().any(|s| s.pin == q)
        };
        let ohms = copper.ohms.iter().any(|(a, b, _)| [a, b].iter().any(|&&p| copper.net(p) == at.0));
        let unsure = if at.0 == at.1 {
            Some("its + and - are joined, and it goes round the battery".to_string())
        } else if from.len() > 1 {
            Some("they are one output, or do not charge at once".into())
        } else if batteries.len() > 1 || !silent.is_empty() {
            Some("each takes no more of it than it bears: how they share it, nothing says".into())
        } else if chargers.iter().any(|c| !c.when.is_empty()) {
            Some("it never does: its part says that it charges only in some state".into())
        } else if let Some(q) = (0..w.pins.len()).find(|&q| copper.net(q) == at.0 && !plain(q)) {
            Some(format!("{} takes its part of that", w.name(q)))
        } else if let Some(j) = w.joins.iter().find(|j| {
            let opens = matches!(&j.how, How::Opens { hold, .. } if hold.as_ref().is_none_or(|h| !at_most(most, h.rated())));
            opens && [j.a, j.b].iter().any(|&p| copper.net(p) == at.0 || copper.net(p) == at.1)
        }) {
            Some(format!("the fuse at {} opens first", w.name(j.a)))
        } else if ohms {
            Some("a resistor beside it takes its part of that".into())
        } else {
            at_most(least, bears).then(|| "it is set to less".into())
        };
        let to = (from.len() == 1 && batteries.len() == 1).then(|| {
            let port = &w.pins[from[0][0]].port;
            format!("a battery that may be charged with {} or more, or a charger of {} or less; where its maker lets you change what it charges with, change it and say so, (set {} {}A)", amperes(most), amperes(bears), w.called(port), bears)
        });
        match unsure {
            _ if bypass && at_most(most, weakest) => continue,
            _ if at_most(most, weakest) => say(on_it, NO_FAULT, says, None, vec![]),
            Some(why) => say(on_it, HANGS, format!("a fault, unless {why}: {says}"), to, vec![]),
            None => say(on_it, Verdict::No, says, to, vec![]),
        }
        let f = facts.last_mut().expect("just said");
        if batteries.len() == 1 && w.loads.iter().any(|l| !chargers.iter().any(|c| c.pins == l.pins)) {
            f.notes.push("The upper bound assumes all the charge current goes into the battery, with none taken by other loads.".into());
        }
        f.notes.extend(chargers.iter().filter_map(|c| w.charges_with(c)).map(|s| format!("it rests on (set {} {}A)", s.path, s.amps)));
        f.notes.dedup();
        if alone {
            f.left_out.push("the volts the battery is made for are checked separately under charge-voltage".into());
        }
    }
    facts
}

impl Wiring {
    /// A single directed string, from the charger's + back to its -. A gap, a reversed
    /// cell, branching or a ring cannot establish a series charge path.
    pub(crate) fn charge_string(&self, c: &Copper, pins: &[Pin]) -> Option<Vec<&Source>> {
        let [mut at, back] = *pins else { return None };
        let mut row = vec![];
        while !c.same(at, back) {
            let mut next = self.sources.iter().filter(|s| self.is_cell(s) && c.same(at, s.pins[0]));
            let cell = next.next()?;
            if next.next().is_some() || row.contains(&cell) {
                return None;
            }
            at = cell.pins[1];
            row.push(cell);
        }
        (row.len() > 1).then_some(row)
    }

    /// Whether this is said of a charger's port, `(set PORT AMPS)`: then it is what it charges with, and not what the board draws there.
    pub fn is_charged_at(&self, pins: &[Pin], set: &Set) -> bool {
        self.chargers.iter().any(|c| same_pins(&c.pins, pins)) && set.path.len() > self.part(pins[0]).len()
    }

    /// What a charger is said to charge with.
    pub fn charges_with(&self, c: &Source) -> Option<&Set> {
        let on = self.sets.iter().filter(|s| c.pins.iter().all(|&p| under(self.name(p), &s.path)) && self.is_charged_at(&c.pins, s));
        on.max_by_key(|s| s.path.len())
    }
}
