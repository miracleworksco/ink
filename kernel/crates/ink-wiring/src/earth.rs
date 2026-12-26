//! `protected`, of the wire that earths a part: whether it is thick enough to bring a fault back until something opens.
//!
//! Two standards for machines have a table for it, and nobody says which one a machine is built to. NFPA 79 goes by the device ahead of what is
//! earthed and never over the wires that feed it; IEC 60204-1 by those wires alone, and lets the size be reckoned instead. So a wire too thin
//! by one of them, or by both but no thinner than reckoning may lead to, is a fault unless what is told with it is so. It is one for certain
//! where it is under both tables and under the least copper of any power circuit.
//!
//! A part has a fault for each supply that feeds it, and each is judged by its own wires, volts and devices. What stands at extra-low volts
//! needs no such wire. A wire with another way beside it is told, and not judged.

use crate::copper::area;
use crate::flow::{Edge, Feed, Flows};
use crate::insulated::is_low;
use crate::world::{Copper, World};
use crate::{ByHeat, HANGS, How, NO_FAULT, Pin, Size, amperes, at_most, change, fact, lacking, n, same_pins, worst};
use ink_claims::{Fact, Verdict, Whose, lack};

/// NFPA 79 Table 8.2.2.3 of 2007, which is 8.2.2.4 of 2024, all of it: a device rated or set at no more than so many amps, and the copper that
/// earths what is behind it, in AWG or kcmil and in mm2.
const NFPA_79: [(f64, &str, f64); 22] = [
    (10.0, "16 AWG", 1.31),
    (15.0, "14 AWG", 2.08),
    (20.0, "12 AWG", 3.31),
    (30.0, "10 AWG", 5.26),
    (40.0, "10 AWG", 5.26),
    (60.0, "10 AWG", 5.26),
    (100.0, "8 AWG", 8.37),
    (200.0, "6 AWG", 13.3),
    (300.0, "4 AWG", 21.2),
    (400.0, "3 AWG", 26.7),
    (500.0, "2 AWG", 33.6),
    (600.0, "1 AWG", 42.4),
    (800.0, "1/0 AWG", 53.5),
    (1000.0, "2/0 AWG", 67.4),
    (1200.0, "3/0 AWG", 85.0),
    (1600.0, "4/0 AWG", 107.2),
    (2000.0, "250 kcmil", 126.7),
    (2500.0, "350 kcmil", 177.3),
    (3000.0, "400 kcmil", 202.7),
    (4000.0, "500 kcmil", 253.4),
    (5000.0, "700 kcmil", 354.7),
    (6000.0, "800 kcmil", 405.4),
];
/// IEC 60204-1:2016 Table 5: the least copper of a power circuit, in a cable or inside an enclosure.
const LEAST_POWER: f64 = 0.75;
/// Gauges and mm2 do not meet: 18 AWG is sold as 0.75 mm2. One a tenth thinner is the same size.
const NEAR: f64 = 0.9;

pub fn earths(world: &World, flows: &Flows) -> Vec<Fact> {
    let w = world.w;
    let mut facts = vec![];
    for e in w.earths.iter().filter(|e| !e.origin).map(|e| e.pin) {
        let feeds = flows.feeds.iter().filter_map(|f| Some((f, f.load()?)));
        let lines = flows.lines.iter().flat_map(|line| line.of.iter().map(|o| (&flows.feeds[line.feed], o.0)));
        let of = feeds.chain(lines).filter(|(_, l)| w.part(w.loads[*l].pins[0]) == w.part(e));
        let supplies: Vec<Vec<Option<Ahead>>> = of.flat_map(|(feed, l)| supplies(world, feed, l, e)).collect();
        if supplies.iter().flatten().flatten().next().is_some() {
            facts.extend(ways(world, e).into_iter().flat_map(|(i, alone)| supplies.iter().filter_map(move |of| judge(world, i, e, alone, of))));
        }
    }
    facts
}

/// The wires on a way from `e` to where the building's earth comes in, and whether it is cut off from it without that one.
fn ways(world: &World, e: Pin) -> Vec<(usize, bool)> {
    let (w, wired) = (world.w, &world.plan.wired);
    let ends = |copper: &Copper, p: Pin| w.earths.iter().any(|o| o.origin && copper.same(o.pin, p));
    if !ends(wired, e) {
        return vec![];
    }
    let on = |i: usize| {
        let [Some(a), Some(b)] = w.cores[i].ends else { return None };
        if !wired.same(a, e) || a == b {
            return None;
        }
        let without = wired.without(&|edge| edge == Edge::Core(i), &|_| false);
        let between = |a: Pin, b: Pin| without.same(e, a) && ends(&without, b);
        (between(a, b) || between(b, a)).then(|| (i, !ends(&without, e)))
    };
    (0..w.cores.len()).filter_map(on).collect()
}

/// What a fault on a part is fed by, and how it ends: by one supply at one of what it may be set to.
struct Ahead {
    source: usize,
    /// The thinnest of the wires that feed the part, and those of which nobody says a size.
    line: Size,
    unsized_: Vec<usize>,
    rated: Option<f64>,
    comes_back: bool,
}

/// The supplies that may feed a load, those on the same pins as one that is set to one of them. None of what needs no earth, or feeds it by
/// no wire of a known size.
fn supplies(world: &World, feed: &Feed, l: usize, e: Pin) -> Vec<Vec<Option<Ahead>>> {
    let w = world.w;
    let mut all: Vec<Vec<usize>> = vec![];
    for &(s, _) in &feed.by {
        match all.iter_mut().find(|of| same_pins(&world.source(of[0]).pins, &world.source(s).pins)) {
            Some(of) => of.push(s),
            None => all.push(vec![s]),
        }
    }
    let load = &w.loads[l];
    let suits = |s: &usize| !world.suited(&load.pins, *s).is_empty();
    // (What suits none of its loads is told by `power`; where one does the supply is not set to the others.)
    all.iter_mut().filter(|of| of.iter().any(suits)).for_each(|of| of.retain(suits));

    let (unsized_, sized): (Vec<usize>, Vec<usize>) =
        feed.shares.keys().filter_map(|e| if let Edge::Core(c) = e { Some(*c) } else { None }).partition(|&c| w.cores[c].size.is_none());
    let line = sized.iter().filter_map(|&c| w.cores[c].size).min_by(|a, b| area(*a).total_cmp(&area(*b)));
    let ahead = |s: usize| {
        let low = world.source(s).volts.is_some_and(|v| is_low(v.1, world.source(s).ac));
        let line = line.filter(|_| !low)?;
        Some(Ahead { source: s, line, unsized_: unsized_.clone(), rated: rated(world, &load.pins, s), comes_back: comes_back(world, s, e) })
    };
    all.into_iter().map(|of| of.into_iter().map(ahead).collect()).collect()
}

/// What core `i`, which earths `e`, has to be for one supply: a fault for certain where it is one at everything that may be set to.
fn judge(world: &World, i: usize, e: Pin, alone: bool, settings: &[Option<Ahead>]) -> Option<Fact> {
    let each: Vec<Fact> = settings.iter().flatten().map(|ahead| earths_enough(world, i, e, alone, ahead)).collect();
    let sure = each.len() == settings.len() && each.iter().all(|f| f.held == Some(Verdict::No));
    let mut f = worst(each)?;
    if f.held == Some(Verdict::No) && !sure {
        let source = settings.iter().flatten().next()?.source;
        (f.held, f.strength) = (Some(HANGS), None);
        f.notes[0] = format!("a fault, unless {} is set to another of what it gives: {}", world.name_of(source), f.notes[0]);
    }
    Some(f)
}

fn earths_enough(world: &World, i: usize, e: Pin, alone: bool, ahead: &Ahead) -> Fact {
    let (w, name, what) = (world.w, world.w.core_name(i), world.w.name(e));
    if !alone {
        let mut f = fact("protected", name, NO_FAULT, format!("it earths {what} beside another way to the earth"));
        f.left_out.push("whether the ways that earth it are thick enough together, and each without the other".into());
        return f;
    }
    let Some(size) = w.cores[i].size else {
        return change(
            lacking("protected", &*name, [lack(Whose::Design, "the size of wire {}", &name)], format!("it earths {what}, and its make does not say how thick it is")),
            "say it in its make",
        );
    };
    let (has, line, source) = (area(size), area(ahead.line), world.name_of(ahead.source));
    let enough = |wants: f64| has >= NEAR * wants;
    let (nfpa, iec) = (ahead.rated.map(|amps| by_nfpa(line, amps)), by_iec(line));
    let device = ahead.rated.map_or("what nobody says the amps of".into(), amperes);
    let nfpa_says = match &nfpa {
        Some(Some((_, says))) => format!("{says} (Table 8.2.2.3)"),
        Some(None) => "what its table has no row for".into(),
        None => "what goes by those amps (Table 8.2.2.3)".into(),
    };
    let iec_says = if line <= 16.0 { "as much copper as those wires".into() } else { format!("{} mm2", n(iec)) };
    let says = format!(
        "it earths {what} and is {}. What feeds that is {} behind {device}: IEC 60204-1 wants {iec_says} (Table 1), and NFPA 79 {nfpa_says}",
        copper(size),
        copper(ahead.line)
    );

    let wants = nfpa.flatten().map(|(wants, _)| wants);
    // (Where it is under NFPA's first row, and thinner than the wires, no device makes it right.)
    let by_nfpa = wants.map(enough).or_else(|| by_nfpa(line, 0.0).filter(|least| !enough(least.0)).map(|_| false));
    let (iec_alone, nfpa_alone) = ("the machine is built to IEC 60204-1 and not to NFPA 79", "the machine is built to NFPA 79 and not to IEC 60204-1");
    let reckoned = "its size was reckoned (IEC 60364-5-54, 543.1.2)";
    let mut unless: Vec<String> = match (enough(iec), by_nfpa) {
        (true, Some(true)) => return fact("protected", name, NO_FAULT, says),
        (true, None) => {
            let mut f = fact("protected", name, NO_FAULT, says);
            f.left_out.push(format!("whether it is enough by NFPA 79, which wants {nfpa_says}"));
            return f;
        }
        (true, Some(false)) => vec![iec_alone.into()],
        (false, Some(true)) => vec![nfpa_alone.into(), reckoned.into()],
        (false, None) => vec![format!("{nfpa_alone}, and what is ahead of it allows that"), reckoned.into()],
        // (No reckoning leads under what a power circuit has at the least.)
        (false, Some(false)) => {
            if enough(LEAST_POWER) {
                vec![reckoned.into()]
            } else {
                vec![]
            }
        }
    };
    // What nobody said, and would clear it.
    let unsized_: Vec<String> = ahead.unsized_.iter().map(|&c| w.core_name(c)).collect();
    unless.extend((!unsized_.is_empty()).then(|| format!("{}, of which nobody says the size, is as thin", unsized_.join(" or "))));
    unless.extend(world.source(ahead.source).volts.is_none().then(|| format!("{source} gives extra-low volts, which nobody says")));
    unless.extend(ahead.rated.is_none().then(|| "what is ahead of it opens before that harms, which nobody says".into()));
    unless.extend((!ahead.comes_back).then(|| format!("nothing comes back to {source} by the earth, for nobody says that it stands on it")));
    let (held, start) = if unless.is_empty() {
        (Verdict::No, "once something live touches what it earths, it is too thin".into())
    } else {
        (HANGS, format!("a fault, unless {}", unless.join(", or ")))
    };
    let mut f = change(fact("protected", name, held, format!("{start}: {says}")), format!("earth it by {}, as thick as what feeds it", copper(ahead.line)));
    // (Of several that it earths the one that wants the most is told.)
    (f.value, f.unit) = (Some(wants.map_or(iec, |wants| wants.max(iec))), "mm2".into());
    f
}

/// Its table, and never thicker than the wires that feed it; none past its last row.
fn by_nfpa(line: f64, rated: f64) -> Option<(f64, String)> {
    let row = NFPA_79.iter().find(|r| at_most(rated, r.0))?;
    Some(if row.2 < line { (row.2, row.1.into()) } else { (line, "no more than those wires".into()) })
}

/// IEC 60204-1:2016 Table 1, which is Table 54.2 of IEC 60364-5-54:2011, for copper.
fn by_iec(line: f64) -> f64 {
    match line {
        s if s <= 16.0 => s,
        s if s <= 35.0 => 16.0,
        s => 0.5 * s,
    }
}

/// What the device ahead of a load is rated for: the least of those in a row on the way from the source to it, and of its live pins the one
/// that has the most. A supply is that device where nothing else is and it says that it stops. None where one of them does not say.
fn rated(world: &World, load: &[Pin], s: usize) -> Option<f64> {
    let (w, source) = (world.w, world.source(s));
    let ahead = |p: Pin| source.hot().iter().any(|&hot| world.copper.same(hot, p));
    let guards = |j: &usize| world.closed[*j] && matches!(w.joins[*j].how, How::Opens { .. }) && ahead(w.joins[*j].a);
    let without: Vec<(usize, Copper)> = (0..w.joins.len()).filter(guards).map(|j| (j, world.copper.without(&|e| e == Edge::Join(j), &|_| false))).collect();
    let mut most: Option<f64> = None;
    for &hot in source.hot() {
        for &p in load.iter().filter(|&&p| world.copper.same(p, hot)) {
            let on: Vec<usize> = without.iter().filter(|(_, copper)| !copper.same(p, hot)).map(|o| o.0).collect();
            let holds = |&j: &usize| if let How::Opens { hold, .. } = &w.joins[j].how { hold.as_ref().map(ByHeat::rated) } else { None };
            let amps = if on.is_empty() { source.trip.and(source.rated())? } else { on.iter().map(holds).collect::<Option<Vec<f64>>>()?.into_iter().fold(f64::INFINITY, f64::min) };
            most = Some(most.map_or(amps, |m| m.max(amps)));
        }
    }
    most
}

/// Whether what leaks to the earth comes back to the source: its return is on that earth, or it stands with the building's.
fn comes_back(world: &World, s: usize, e: Pin) -> bool {
    let (w, source) = (world.w, world.source(s));
    let back = source.pins.iter().any(|p| !source.hot().contains(p) && world.plan.wired.same(*p, e));
    back || source.ac && w.earths.iter().any(|o| o.origin && w.part(o.pin) == w.part(source.pins[0]))
}

fn copper(size: Size) -> String {
    match size {
        Size::Awg(awg) => format!("{awg} AWG"),
        Size::Mm2(area) => format!("{} mm2", n(area)),
    }
}
