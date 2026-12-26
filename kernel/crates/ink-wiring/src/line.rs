//! Series loads share a current. A rated voltage and draw do not specify a resistance.

use crate::flow::Most;
use crate::row::{two_ways, unidentified_source};
use crate::states::Plan;
use crate::world::World;
use crate::{HANGS, Load, LoadKind, NO_FAULT, NotSaid, Pin, Volts, Wiring, approx_volts, at_most, change, fact, lacking, n, same_pins};
use ink_claims::{Fact, Lack, Verdict, Whose, lack};

/// The loads between the two pins of one source, with nothing else on what joins them.
#[derive(Clone, PartialEq)]
pub struct Line {
    pub source: usize,
    /// Each load, from the + of the source on: which it is, and its pin nearer to that +, and the other.
    pub of: Vec<(usize, Pin, Pin)>,
    /// The resistors in it.
    pub ohms: Vec<(Pin, Pin, f64)>,
    /// What it draws, of the `feeds`.
    pub feed: usize,
}

/// What a line goes through.
#[derive(Clone, Copy, PartialEq)]
enum Thing {
    Load(usize),
    Ohms(usize),
}

/// Whether nothing but another load brings this one to a source, with every contact closed. (Both its pins on one side of a source is no way.)
pub fn only_so(world: &World, load: &Load) -> bool {
    load.pins.len() == 2 && load.known && world.plan.could(load).iter().all(Vec::is_empty)
}

/// The lines that a load is in which has no other way to a source.
pub fn lines(world: &World) -> Vec<Line> {
    let mut all: Vec<Line> = vec![];
    let sources = world.fed_nets(&world.copper);
    for (l, load) in world.w.loads.iter().enumerate() {
        if !world.idle[l] && !all.iter().any(|line| line.of.iter().any(|o| o.0 == l)) {
            all.extend(line(world, l, |p| sources.contains_key(&world.copper.net(p))).filter(|line| line.of.len() > 1 && only_so(world, load)));
        }
    }
    all
}

fn line(world: &World, l: usize, at_source: impl Fn(Pin) -> bool) -> Option<Line> {
    let (w, copper) = (world.w, &world.copper);
    let two = |l: usize| if let (&[a, b], true) = (&w.loads[l].pins[..], w.loads[l].known) { Some((a, b)) } else { None };
    let first = |l: usize| w.loads.iter().position(|o| same_pins(&o.pins, &w.loads[l].pins)) == Some(l);
    let (a, b) = two(l).filter(|&(a, b)| !copper.same(a, b) && first(l))?;
    // From a pin of it on, to where a source is: each thing, by the pin it comes in at and the one it goes out by.
    let on = |from: Pin| -> Option<(Vec<(Thing, Pin, Pin)>, Pin)> {
        let (mut way, mut at, mut last): (Vec<(Thing, Pin, Pin)>, _, _) = (vec![], from, Thing::Load(l));
        while !at_source(at) {
            let here = |p: Pin| copper.same(p, at);
            let loads = (0..w.loads.len()).filter(|&o| !world.idle[o] && first(o) && w.loads[o].pins.iter().any(|&p| here(p))).map(Thing::Load);
            let ohms = (0..copper.ohms.len()).filter(|&o| here(copper.ohms[o].0) || here(copper.ohms[o].1)).map(Thing::Ohms);
            let next: Vec<Thing> = loads.chain(ohms).filter(|t| *t != last).collect();
            let &[thing] = &next[..] else { return None };
            let (x, y) = match thing {
                Thing::Load(o) => two(o)?,
                Thing::Ohms(o) => (copper.ohms[o].0, copper.ohms[o].1),
            };
            if copper.same(x, y) || way.iter().any(|(t, ..)| *t == thing) || thing == Thing::Load(l) || !copper.with(at).all(|p| carries_only(world, p)) {
                return None;
            }
            let (comes, goes) = if here(x) { (x, y) } else { (y, x) };
            way.push((thing, comes, goes));
            (at, last) = (goes, thing);
        }
        Some((way, at))
    };
    let ((before, one), (after, other)) = (on(a)?, on(b)?);
    if unidentified_source(w, copper, &[one, other]).is_some() {
        return None;
    }
    let stands = |s: usize, k: usize, p: Pin| copper.same(w.sources[s].pins[k], p);
    let of = (0..w.sources.len()).filter(|&s| world.gives(s) && !world.fights(s) && w.sources[s].pins.len() == 2);
    let of: Vec<(usize, bool)> = of
        .filter(|&s| !stands(s, 0, one) || !stands(s, 1, one))
        .filter_map(|s| if stands(s, 0, one) && stands(s, 1, other) { Some((s, true)) } else { (stands(s, 1, one) && stands(s, 0, other)).then_some((s, false)) })
        .collect();
    let &[(source, forth)] = &of[..] else { return None };
    // From the end of `a` to that of `b`, and the other way where that is its +.
    let mut all: Vec<(Thing, Pin, Pin)> = before.into_iter().rev().map(|(t, comes, goes)| (t, goes, comes)).chain([(Thing::Load(l), a, b)]).chain(after).collect();
    if !forth {
        all = all.into_iter().rev().map(|(t, comes, goes)| (t, goes, comes)).collect();
    }
    let ohms = all.iter().filter_map(|t| if let Thing::Ohms(o) = t.0 { Some(copper.ohms[o]) } else { None }).collect();
    let of = all.iter().filter_map(|t| if let Thing::Load(o) = t.0 { Some((o, t.1, t.2)) } else { None }).collect();
    Some(Line { source, of, ohms, feed: usize::MAX })
}

/// Whether nothing at this pin can take of what goes by it, or add to it.
fn carries_only(world: &World, p: Pin) -> bool {
    let w = world.w;
    let load = w.loads.iter().any(|l| l.pins.contains(&p));
    let works = w.sources.iter().any(|s| s.pins.contains(&p)) || w.signals.iter().any(|s| s.pin == p) || w.earths.iter().any(|e| e.pin == p);
    !works && (load || !world.plan.silent[p].is_some_and(|s| s == crate::states::Silent::Out))
}

/// The volts it takes by any of its ratings, as far as it bears more or less.
fn bears(w: &Wiring, l: usize) -> Option<Volts> {
    let of = w.loads.iter().filter(|o| same_pins(&o.pins, &w.loads[l].pins));
    of.map(|o| o.volts.map(Volts::borne)).reduce(|a, b| Some(Volts(a?.0.min(b?.0), a?.1.max(b?.1))))?
}

/// A single rated point. Only an explicitly resistive load establishes ohms.
fn rating(w: &Wiring, l: usize) -> Result<(f64, f64), NotSaid> {
    let (load, name) = (&w.loads[l], w.names(&w.loads[l].pins));
    let missing = |why| NotSaid { why, lack: draw(&name) };
    let Some(volts) = load.volts else { return Err(NotSaid { why: format!("nothing says what volts {name} takes"), lack: lack(Whose::Maker, "the voltage {} works at", &name) }) };
    if !load.curve.is_empty() {
        return Err(missing(format!("{name} has a current curve only within its rated range, so it cannot establish the split outside it")));
    }
    let Some(amps) = load.amps.filter(|a| *a > 0.0) else {
        return Err(NotSaid { why: format!("nothing says what {name} draws"), lack: lack(Whose::Measured, "the current {} draws", &name) });
    };
    if volts.0 != volts.1 || w.loads.iter().filter(|o| same_pins(&o.pins, &load.pins)).count() != 1 {
        return Err(missing(format!("what {name} draws at each voltage is not known")));
    }
    if load.peak.is_some_and(|p| p > amps) {
        return Err(missing(format!("{name} has different peak and running currents")));
    }
    let part = w.part(load.pins[0]);
    if w.signals.iter().any(|s| w.part(s.pin) == part) || w.sources.iter().any(|s| w.part(s.pins[0]) == part) {
        return Err(missing(format!("{name} has other inputs or outputs and its draw can change with their state")));
    }
    Ok((volts.0, amps))
}

fn draw(name: &str) -> Lack {
    lack(Whose::Measured, "the current {} draws at the voltage it is fed", name)
}

pub fn divide(name: &str) -> Lack {
    lack(Whose::Measured, "the voltage {} gets in line with the others", name)
}

impl Line {
    fn supply(&self, world: &World) -> Vec<NotSaid> {
        let name = world.name_of(self.source);
        let Some(row) = world.row(self.source) else {
            return vec![NotSaid { why: format!("nothing says what volts {name} gives"), lack: lack(Whose::Maker, "the voltage {} gives", &name) }];
        };
        row.lacks(world).into_iter().map(|lack| NotSaid { why: row.unknown(world), lack }).collect()
    }

    fn points(&self, w: &Wiring) -> Result<Vec<(f64, f64)>, Vec<NotSaid>> {
        let mut missing = vec![];
        let points = self.of.iter().filter_map(|&(l, ..)| rating(w, l).map_err(|err| missing.push(err)).ok()).collect();
        if missing.is_empty() { Ok(points) } else { Err(missing) }
    }

    /// Which of the ratings its one current rests on are typical figures.
    pub fn typical(&self, w: &Wiring) -> Option<String> {
        let named = |&(l, ..): &(usize, Pin, Pin)| {
            let (load, name) = (&w.loads[l], w.names(&w.loads[l].pins));
            let (maker, _) = load.typical.as_ref()?;
            Some(format!("{}'s typical {}", if maker.is_empty() { &name } else { maker }, crate::amperes(load.amps?)))
        };
        self.of.iter().map(named).fold(None, |all: Option<String>, one| match (all, one) {
            (Some(all), Some(one)) => Some(format!("{all} and {one}")),
            (all, one) => all.or(one),
        })
    }

    pub fn has(&self, w: &Wiring, l: usize) -> bool {
        self.of.iter().any(|o| same_pins(&w.loads[o.0].pins, &w.loads[l].pins))
    }

    /// The pieces of copper in it, each by what it goes from and to: the first is round, through the source.
    pub fn pieces(&self) -> Vec<(Pin, Pin)> {
        let around = |k: usize| (self.of[k].2, self.of[(k + 1) % self.of.len()].1);
        let last = self.of.len() - 1;
        [last].into_iter().chain(0..last).map(around).collect()
    }

    /// Only a plain line of documented resistive loads fixes the current.
    /// Keep the source range, including for the current through every wire.
    pub fn resistive(&self, world: &World) -> Option<(f64, [f64; 2])> {
        let source = world.source(self.source);
        let volts = source.volts?;
        let mut total: f64 = self.ohms.iter().map(|o| o.2).sum();
        for &(l, a, b) in &self.of {
            let load = &world.w.loads[l];
            if load.load != Some(LoadKind::Resistive) || load.ac != source.ac || (!source.ac && !load.either_way && load.pins != [a, b]) {
                return None;
            }
            let (v, amps) = rating(world.w, l).ok()?;
            let r = v / amps;
            if r <= 0. || !r.is_finite() {
                return None;
            }
            total += r;
        }
        let current = [volts.0 / total, volts.1 / total];
        (total.is_finite() && current[1].is_finite()).then_some((total, current))
    }

    /// At least one load is at or below its rated voltage. For loads drawing
    /// more at higher voltage, that bounds the one current through the line.
    pub fn most(&self, world: &World) -> Result<Most, Vec<NotSaid>> {
        let w = world.w;
        let given = world.source(self.source).volts.ok_or_else(|| self.supply(world))?;
        let points = self.points(w)?;
        let total: f64 = points.iter().map(|p| p.0).sum();
        let running = points.iter().map(|p| p.1).fold(0.0, f64::max);
        let name = |l: usize| w.names(&w.loads[l].pins);
        if given.1 > total {
            let why = format!("{} can give more than the {} V the loads in line take together, and their draw there is unknown", world.name_of(self.source), n(total));
            return Err(self.of.iter().map(|&(l, ..)| NotSaid { why: why.clone(), lack: draw(&name(l)) }).collect());
        }
        Ok(Most {
            running,
            peak: running,
            why: NotSaid { why: "the loads in line share one current, assuming each draws no more at lower volts".into(), lack: draw(&name(self.of[0].0)) },
        })
    }
}

/// What one of the loads in a line has of it.
pub fn told(world: &World, line: &Line, l: usize) -> Fact {
    let w = world.w;
    let (load, name) = (&w.loads[l], w.names(&w.loads[l].pins));
    let (from, source) = (world.name_of(line.source), world.source(line.source));
    let &(_, comes, goes) = line.of.iter().find(|o| same_pins(&w.loads[o.0].pins, &load.pins)).expect("it is in the line");
    let others: Vec<usize> = line.of.iter().map(|o| o.0).filter(|&o| !same_pins(&w.loads[o].pins, &load.pins)).collect();
    let beside = others.iter().map(|&o| w.names(&w.loads[o].pins)).collect::<Vec<_>>().join(" and ");
    let is = format!("it is in line with {beside} on {from}");
    let no = |says: String, to: &str| change(fact("power", &*name, Verdict::No, says), to);
    let open = |says: String, to: &str, lacks: Vec<Lack>| change(lacking("power", &*name, lacks, says), to);
    const APART: &str = "feed each of them straight from a source of its volts";

    let ratings: Vec<&Load> = w.loads.iter().filter(|o| same_pins(&o.pins, &load.pins)).collect();
    if ratings.iter().all(|r| r.ac != source.ac && r.volts.is_some()) {
        let kind = |ac| if ac { "ac" } else { "dc" };
        return no(format!("{is}: it takes {} and {from} gives {}", kind(load.ac), kind(source.ac)), "feed it from a source of its kind");
    }
    if !source.ac && ratings.iter().all(|r| !r.either_way && r.volts.is_some() && r.pins[..] != [comes, goes]) {
        return no(format!("+ and - are swapped: {is}, and its {} is on the side of the +", w.name(comes)), crate::power::polarity_change(world, load, source));
    }
    if !source.voltage_source() && line.of.iter().all(|o| w.loads[o.0].volts.is_none()) {
        return open(
            format!("{is}, which drives a current, and whether it can drive it through all of them is not looked at"),
            "check the drive's voltage limit against the combined voltage required by the windings",
            vec![lack(Whose::Maker, "the most voltage {} can drive", &from)],
        );
    }
    let Some(given) = source.volts else {
        let missing = line.supply(world);
        return open(format!("{is}, and {}", missing[0].why), "say what volts it gives", missing.into_iter().map(|m| m.lack).collect());
    };
    let gives = if given.0 == given.1 { format!("{} V", n(given.1)) } else { format!("{} to {} V", n(given.0), n(given.1)) };

    // However they share it, all of them together have what the source gives.
    let all: Option<Vec<Volts>> = line.of.iter().map(|o| bears(w, o.0)).collect();
    if let Some(all) = all.filter(|_| line.of.iter().all(|o| only_so(world, &w.loads[o.0]))) {
        let (least, most) = all.iter().fold((0.0, 0.0), |s, v| (s.0 + v.0, s.1 + v.1));
        if !at_most(least, given.1) {
            return no(format!("{is}, which gives {gives}, and all of them together take {} V or more: one of them gets too little", n(least)), APART);
        }
        if line.ohms.is_empty() && !at_most(given.0, most) {
            return no(format!("{is}, which gives {gives}, and all of them together bear {} V: one of them gets too much", n(most)), APART);
        }
    }

    if let Some((total, [least, most])) = line.resistive(world) {
        let (v, a) = rating(w, l).expect("one resistive rating");
        let r = v / a;
        let (low, high) = (least * r, most * r);
        let takes = Volts::of(v).borne();
        let span = |a, b| if a == b { n(a) } else { format!("{} to {}", n(a), n(b)) };
        let says = format!(
            "{is}, which gives {gives}. At the rated values the resistive loads and series resistors total {} ohms and carry {}. Its {} ohms get {} V. It takes {} to {} V",
            n(total),
            if least == most { crate::amperes(least) } else { format!("{} to {}", if least < 0.1 { crate::amperes(least) } else { n(least) }, crate::amperes(most)) },
            n(r),
            span(low, high),
            n(takes.0),
            n(takes.1)
        );
        if !at_most(low, takes.1) || !at_most(takes.0, high) {
            // Check sensitivity to nominal ratings, not a maker's tolerance.
            // Move this load and the others to opposite ends of the normal
            // voltage band at rated current. Explicit resistors stay fixed.
            let fixed: f64 = line.ohms.iter().map(|o| o.2).sum();
            let others = (total - fixed - r).max(0.);
            let band = Volts::of(1.).borne();
            let share = |supply, own, rest| supply * r * own / (r * own + fixed + others * rest);
            if at_most(share(given.0, band.0, band.1), takes.1) && at_most(takes.0, share(given.1, band.1, band.0)) {
                let why = format!("a fault, unless the actual resistances change the split: {says}. The result changes within the nominal voltage band at rated current");
                return change(fact("power", name, HANGS, why), "check the resistance of each load at its working temperature");
            }
            return no(says, APART);
        }
        if !at_most(high, takes.1) || !at_most(takes.0, low) {
            return open(says, "check the voltage of the supply under load", vec![lack(Whose::Measured, "the voltage {} gives under load", &from)]);
        }
        return fact("power", name, NO_FAULT, says);
    }

    const CHECK: &str = "check the voltage across each load at startup and while running against its maker's limits, or feed each separately";
    let mut whole: f64 = line.ohms.iter().map(|o| o.2).sum();
    let mut mine = 0.0;
    let points = match line.points(w) {
        Ok(points) => points,
        Err(missing) => return open(format!("{is}, and how they share its {gives} is not known: {}", missing[0].why), CHECK, missing.into_iter().map(|m| m.lack).collect()),
    };
    for (&(i, ..), (v, a)) in line.of.iter().zip(points) {
        whole += v / a;
        if i == l {
            mine = v / a;
        }
    }
    let takes = bears(w, l).expect("one rated voltage");
    let (low, high) = (given.0 * mine / whole, given.1 * mine / whole);
    let gets = if approx_volts(low) == approx_volts(high) { approx_volts(high) } else { format!("{} to {}", approx_volts(low), approx_volts(high)) };
    let says = format!("{is}, which gives {gives}. It gets about {gets} V if each load acts as a resistor at its rated value. It takes {} to {} V", n(takes.0), n(takes.1));
    if !at_most(low, takes.1) || !at_most(takes.0, high) {
        change(fact("power", name, HANGS, format!("a fault, unless the loads share voltage differently: {says}")), CHECK)
    } else {
        open(says, CHECK, vec![divide(&name)])
    }
}

/// Whether some way leads by other loads from this one to both sides of a source, with every contact closed. (Two windings across two outputs of
/// a drive, which gives each its own current, are no line: they are on the wrong pins.)
pub fn ever(plan: &Plan, load: &Load) -> bool {
    let (w, net) = (plan.w, |p: Pin| plan.ever.net(p));
    let &[a, b] = &load.pins[..] else { return false };
    let pairs = |pins: &[Pin]| (0..pins.len()).flat_map(|k| (0..k).map(move |i| (i, k))).map(|(i, k)| (net(pins[i]), net(pins[k]))).collect::<Vec<_>>();
    let sources: Vec<(usize, usize)> = w.sources.iter().flat_map(|s| pairs(&s.pins)).collect();
    let mut links: Vec<(usize, usize)> = plan.ever.ohms.iter().map(|o| (net(o.0), net(o.1))).collect();
    links.extend(&sources);
    let leads = |links: &[(usize, usize)]| sources.iter().any(|s| two_ways(links, [net(a), net(b)], [s.0, s.1]));
    // (What sources alone lead round, one of them backwards, is no matter of loads.)
    let without = leads(&links);
    links.extend(w.loads.iter().filter(|o| !same_pins(&o.pins, &load.pins)).flat_map(|o| pairs(&o.pins)));
    load.known && !without && leads(&links)
}

/// What comes to a load that only others bring to a source, where they are no plain line: how the volts divide is told, and settled by nobody.
pub fn beside(world: &World, l: usize, mine: &str, others: &str, ways: &str) -> Fact {
    let w = world.w;
    let load = &w.loads[l];
    let ratings = || w.loads.iter().filter(|o| same_pins(&o.pins, &load.pins)).filter_map(|o| o.volts);
    let (least, top) = ratings().fold((f64::INFINITY, 0.0f64), |v, r| (v.0.min(r.borne().0), v.1.max(r.borne().1)));
    let is = format!("{mine} gets its power only through {others}");
    let mut f = match crate::volts::beside(world, &load.pins, true) {
        _ if top == 0.0 => {
            lacking("power", w.names(&load.pins), [lack(Whose::Maker, "the voltage {} works at", &w.names(&load.pins))], format!("{is}, and nothing says what volts it takes"))
        }
        Some(has) if has.least > top || has.most < least => {
            let gets =
                if approx_volts(has.least) == approx_volts(has.most) { approx_volts(has.most) } else { format!("{} to {}", approx_volts(has.least), approx_volts(has.most)) };
            let says = format!("a fault, unless what they draw is not what they state: {is}, and gets about {gets} V. It takes {} to {} V", n(least), n(top));
            fact("power", w.names(&load.pins), HANGS, says)
        }
        Some(has) if has.most - has.least < 0.05 => lacking(
            "power",
            w.names(&load.pins),
            [divide(&w.names(&load.pins))],
            format!("{is}: about {} V, if each draws what it states. That is no plain line of loads, and it is not settled", approx_volts(has.most)),
        ),
        _ => lacking("power", w.names(&load.pins), [divide(&w.names(&load.pins))], format!("{is}, and what volts it gets there is not known")),
    };
    f = change(f, "feed it straight from a source of its volts");
    f.notes.push(ways.into());
    f
}
