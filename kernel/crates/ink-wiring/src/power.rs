//! `unwired`, `power`, `unpowered` and `earthed`.

use crate::flow::{Draw, Edge, Feed, Flows, On, Split, flows, stands};
use crate::game::Counts;
use crate::line;
use crate::row::{Between, between, two_ways, unidentified_ever, unidentified_source};
use crate::states::{Plan, Silent, Tried};
use crate::volts::across;
use crate::world::{Copper, World, suits};
use crate::{
    Condition, Core, HANGS, How, Level, Load, NO_FAULT, NOT_SAID, NotSaid, Pin, Source, Volts, Wiring, amperes, approx_volts, change, copper, fact, lacking, n, same_pins, under,
    worst,
};
use ink_claims::{Fact, Lack, Unavailable, Verdict, Whose, lack};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The pins with something on them: a conductor, or the other half of a plug.
pub fn touched(w: &Wiring) -> Vec<bool> {
    let mut on = vec![false; w.pins.len()];
    w.cores.iter().flat_map(|c| c.ends).flatten().for_each(|p| on[p] = true);
    for j in w.joins.iter().filter(|j| w.part(j.a) != w.part(j.b)) {
        (on[j.a], on[j.b]) = (true, true);
    }
    on
}

/// Copper inside each part alone: which pins are one piece whatever is wired.
fn within(w: &Wiring) -> Copper {
    let joins = w.joins.iter().enumerate().filter(|(_, j)| j.when.is_empty() && j.how == How::Copper && w.part(j.a) == w.part(j.b));
    Copper::of(w.pins.len(), joins.map(|(i, j)| (Edge::Join(i), j.a, j.b)).collect(), vec![])
}

/// Two halves of a secondary can name the very same terminal. This
/// connection is inside the winding, even with no wire on its tap.
fn tap(a: &Source, b: &Source, p: Pin) -> bool {
    a.ac && b.ac && matches!((&a.pins[..], &b.pins[..]), ([x, t], [u, y]) if *t == p && *u == p && x != y)
}

/// A hand-wired input can occupy the very same places as a new port. Report coincidence only,
/// never a connection. Require one unambiguous DC pair and the right polarity and supply.
fn matching_pads(w: &Wiring, bare: &[Pin], on: &[bool], ever: &Copper, ports: &BTreeMap<&str, Vec<Pin>>) -> Option<String> {
    let [a, b] = *bare else { return None };
    let mut loads = w.loads.iter().filter(|l| l.pins.contains(&a) || l.pins.contains(&b));
    let load = loads.next()?;
    let [pos, neg] = *load.pins else { return None };
    if loads.next().is_some() || !load.known || load.ac || load.either_way || !bare.contains(&pos) || !bare.contains(&neg) {
        return None;
    }
    let old = |p: Pin| {
        let at = w.pins[p].position?;
        let mut others = w.pins.iter().enumerate().filter(|(q, pad)| *q != p && pad.position == Some(at));
        let (q, pad) = others.next()?;
        (others.next().is_none() && on[q] && under(w.part(p), &pad.part) && ports[pad.port.as_str()].len() == 1).then_some(q)
    };
    let (plus, minus) = (old(pos)?, old(neg)?);
    let fixed = Copper::new(w, |i| w.joins[i].when.is_empty());
    // Closing opposite throws together can put a downstream output on its own
    // return. That output cannot drive the return it permanently shares.
    let mut supplies = w.sources.iter().filter(|s| {
        let common = !s.ac && matches!(s.pins[..], [hot, back] if fixed.same(minus, back) && !fixed.same(minus, hot));
        s.pins.iter().any(|&p| ever.same(plus, p)) || (!common && s.hot().iter().any(|&p| ever.same(minus, p)))
    });
    let supply = supplies.next()?;
    let [hot, back] = *supply.pins else { return None };
    if supplies.next().is_some()
        || supply.ac
        || supply.volts?.0 < load.volts?.0
        || supply.volts?.1 > load.volts?.1
        || !fixed.same(plus, hot)
        || !fixed.same(minus, back)
        || ever.same(plus, minus)
    {
        return None;
    }
    Some(format!(
        "the wires on {} and {} are at the same places as this part’s own pins {} and {}. If those pins are intended, name them after checking function and polarity. Recheck before power",
        w.name(plus),
        w.name(minus),
        w.name(pos),
        w.name(neg)
    ))
}

pub fn unwired(plan: &Plan) -> Vec<Fact> {
    let w = plan.w;
    let on = touched(w);
    let within = within(w);
    let mut ports: BTreeMap<&str, Vec<Pin>> = BTreeMap::new();
    for (p, pin) in w.pins.iter().enumerate() {
        ports.entry(&pin.port).or_default().push(p);
    }
    // A load needs each of its pins, and what a source gives or a cord brings needs its way back and its earth. Of any other pin, an
    // output or a spare contact, nothing is wrong while nothing is on it.
    let reached = |p: Pin| within.with(p).any(|q| on[q]);
    // A wire on a rail the part also gives can go to a sensor. Only a source other than the rail itself can feed it instead.
    let live = std::cell::LazyCell::new(|| plan.supplied());
    let given = |l: &Load| plan.could(l).iter().any(|way| way.iter().all(|&s| live[s] && !same_pins(&w.sources[s].pins, &l.pins)));
    let fed = |l: &Load| l.pins.iter().all(|&p| w.pins[p].unused || reached(p)) && given(l);
    let ever = &plan.ever;
    // What a part takes at a pin nobody wires, behind its own fuse, comes in at the terminal beside the load's other pin.
    let any = w.joins.iter().enumerate().filter(|(_, j)| w.part(j.a) == w.part(j.b));
    let through = Copper::of(w.pins.len(), any.map(|(i, j)| (Edge::Join(i), j.a, j.b)).collect(), vec![]);
    let fused = w.joins.iter().enumerate().filter(|(_, j)| w.part(j.a) == w.part(j.b) && (matches!(j.how, How::Opens { .. }) || j.how == How::Copper && j.when.is_empty()));
    let fused = Copper::of(w.pins.len(), fused.map(|(i, j)| (Edge::Join(i), j.a, j.b)).collect(), vec![]);
    let mut taken: HashSet<Pin> = HashSet::new();
    let mut unsaid: BTreeMap<Pin, Vec<Pin>> = BTreeMap::new();
    for l in w.loads.iter().filter(|l| !instead(w, l).any(fed)) {
        let inner = |&&p: &&Pin| w.pins[p].unused;
        taken.extend(l.pins.iter().filter(|p| !inner(p)));
        // (All of it marked so, the load is left out on purpose.)
        if l.pins.iter().all(|p| inner(&p)) || !l.pins.iter().any(|p| inner(&p)) || given(l) {
            continue;
        }
        for &p in l.pins.iter().filter(inner) {
            let beside: Vec<Pin> = fused.with(p).filter(|&q| q != p && l.pins.iter().any(|&o| o != p && w.pins[o].port == w.pins[q].port)).collect();
            // Another way in does as well, unless its wire goes no further than what takes power too.
            let ends_there = |q: Pin| {
                let loose = |c: &Core| c.ends.contains(&None) && c.ends.iter().flatten().any(|&e| ever.same(e, q));
                ever.with(q).all(|h| w.part(h) == w.part(q) || w.loads.iter().any(|l| l.pins.contains(&h))) && !w.cores.iter().any(loose)
            };
            let other = through.with(p).any(|q| on[q] && !ends_there(q));
            if other || beside.iter().any(|&q| reached(q) || w.pins[q].unused) {
                continue;
            }
            if beside.is_empty() {
                // A fuse has no direction and a contact may lead out: which way it is fed is the part's to say.
                let bare: Vec<Pin> = through.with(p).filter(|&q| !w.pins[q].unused && !reached(q)).collect();
                unsaid.extend((!bare.is_empty()).then_some((p, bare)));
            } else {
                taken.extend(beside);
            }
        }
    }
    let load = |p: Pin| taken.contains(&p);
    // Of three phases, one that something of three on the others would need.
    let phase = |s: &Source, p: Pin| {
        let meets = |l: &Load| l.pins.len() == 3 && l.pins.iter().any(|&q| s.pins.iter().any(|&h| h != p && ever.same(q, h)));
        s.pins.len() == 3 && s.pins.contains(&p) && w.loads.iter().any(meets)
    };
    // An input that a source in use waits for, and that by itself stays the other way.
    let rests = |p: Pin| w.signals.iter().find(|s| s.pin == p).and_then(|s| s.pull.or(s.undriven));
    let waits = |s: &Source, p: Pin| {
        let not = |c: &Condition| match c {
            Condition::High(q) => *q == p && rests(p) == Some(Level::Low),
            Condition::Low(q) => *q == p && rests(p) == Some(Level::High),
            _ => false,
        };
        s.when.iter().any(not) && s.hot().iter().any(|&h| on[h])
    };
    let needed = |p: Pin| {
        let back = |s: &Source| s.pins.len() == 2 && s.pins[1] == p && on[s.pins[0]] && !w.sources.iter().any(|b| tap(s, b, p) && on[b.pins[1]]);
        load(p) || w.earths.iter().any(|e| e.pin == p) || w.sources.iter().any(|s| back(s) || phase(s, p) || waits(s, p))
    };
    // What a contact, a fuse or a resistor passes on needs somewhere to go: with wires on one side of it alone, they end there.
    let works: HashSet<Pin> = w.sources.iter().flat_map(|s| &s.pins).chain(w.loads.iter().flat_map(|l| &l.pins)).copied().collect();
    let works = |p: Pin| works.contains(&p) || w.signals.iter().any(|s| s.pin == p) || w.earths.iter().any(|e| e.pin == p);
    let ends = |p: Pin| {
        let wired: Vec<Pin> = through.with(p).filter(|&q| on[q]).collect();
        !wired.is_empty() && wired.iter().all(|&q| within.same(q, wired[0])) && !within.same(p, wired[0]) && !through.with(p).any(works)
    };
    let needed = |p: Pin| needed(p) || ends(p);
    // What stands bare here may do so on purpose, but not where something wired waits for power there, nor the earth of what takes mains: to say
    // so of those makes a fault of a question.
    let runs = |when: &[Condition], of: &[Pin], p: Pin| {
        of.iter().any(|&q| on[q]) && when.iter().any(|c| matches!(c, Condition::Powered(pins) | Condition::Unpowered(pins) if pins.contains(&p)))
    };
    let may_be_bare = |p: Pin| {
        let earths = w.earths.iter().any(|e| e.pin == p && !e.origin) && (takes_mains(w, w.part(p), |_| true) || has_mains(plan, w.part(p)));
        !earths && !w.sources.iter().any(|s| runs(&s.when, &s.pins, p)) && !w.joins.iter().any(|j| runs(&j.when, &[j.a, j.b], p))
    };
    let names = |pins: &[Pin]| pins.iter().map(|&p| w.name(p)).collect::<Vec<_>>().join(", ");
    let mut facts = vec![];
    for (p, bare) in unsaid {
        let says = format!(
            "{} takes power behind a fuse or a contact of its own part, no supply reaches it, and nothing is on {}: which of them feeds it is not said",
            w.name(p),
            names(&bare)
        );
        let which = lack(Whose::Maker, "which terminal feeds {}", w.name(p));
        facts.push(change(lacking("unwired", w.name(p), [which], says), "wire the one that feeds it"));
    }
    // An entirely disconnected fuse or normally closed contact cannot interrupt anything.
    // Only ask once per device, never for a spare pole of a wired part, nor of a board that takes or gives power and has a fuse on it.
    let powers: HashSet<&str> = w.loads.iter().map(|l| &l.pins).chain(w.sources.iter().map(|s| &s.pins)).flatten().map(|&p| w.part(p)).collect();
    let used_parts: HashSet<_> = w.pins.iter().enumerate().filter(|(i, _)| on[*i]).map(|(_, p)| &*p.part).collect();
    let mut bare_devices = BTreeMap::<_, BTreeSet<_>>::new();
    for j in &w.joins {
        let part = w.part(j.a);
        if part != w.part(j.b) || used_parts.contains(part) || powers.contains(part) {
            continue;
        }
        let closed = matches!(&j.when[..], [Condition::State { part: owner, state }] if owner == part
            && w.parts.iter().any(|p| p.path == part && p.states.first() == Some(state)));
        if matches!(j.how, How::Opens { .. }) || closed {
            bare_devices.entry(part).or_default().extend([j.a, j.b].into_iter().filter(|&p| !w.pins[p].unused));
        }
    }
    for (part, pins) in bare_devices {
        if pins.is_empty() {
            continue;
        }
        let ends = pins.iter().map(|&p| w.called(w.name(p))).collect::<Vec<_>>().join(" ");
        let why = format!("no wire goes to {part}, so it cannot interrupt any circuit");
        let f = lacking("unwired", part, [lack(Whose::Design, "whether {} is meant to be disconnected", part)], why);
        facts.push(change(f, format!("wire it in series with what it must cut off, or say (unused {ends})")));
    }
    // Connectors of a part that do something and have nothing on them.
    let mut bare_ports: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (&port, pins) in &ports {
        let used = pins.iter().any(|&p| on[p]);
        // (Its ground may be the board's.)
        let idle = |p: Pin| works(p) && !w.pins[p].unused && !within.with(p).any(|q| on[q]);
        if !used && !pins.iter().any(|&p| needed(p) && !w.pins[p].unused) && pins.iter().any(|&p| idle(p)) {
            bare_ports.entry(w.part(pins[0])).or_default().push(port);
        }
        let bare = pins.iter().copied().filter(|&p| (used || needed(p)) && !w.pins[p].unused && !on[p]);
        let (free, alone): (Vec<Pin>, Vec<Pin>) = bare.partition(|&p| !needed(p) || within.with(p).any(|q| on[q]));
        if !alone.is_empty() {
            let said = names(&alone);
            let remedy = matching_pads(w, &alone, &on, ever, &ports).unwrap_or_else(|| {
                let or = alone.iter().find(|&&p| may_be_bare(p)).map_or(String::new(), |&p| format!(", or say {}", bare_on_purpose(w, p)));
                format!("wire {said}{or}")
            });
            facts.push(change(fact("unwired", port, Verdict::No, format!("nothing is on {said}")), remedy));
        } else if used || !free.is_empty() {
            let mut f = fact("unwired", port, NO_FAULT, "each pin of it that has to be wired has something on it");
            if !free.is_empty() {
                f.left_out.push(format!("whether {} may stay bare: nothing is on it but what its part joins it to", names(&free)));
            }
            facts.push(f);
        }
    }
    for (part, ports) in bare_ports {
        let more = if ports.len() > 12 { format!(" and {} more", ports.len() - 12) } else { String::new() };
        let says = format!("not one wire is on {}{more}, and nothing says whether that is meant", ports[..ports.len().min(12)].join(", "));
        facts.push(change(lacking("unwired", part, [lack(Whose::Design, "whether the bare ports of {} are meant to be bare", part)], says), "wire what the machine needs of them"));
    }
    facts
}

/// Whether a part takes more than extra-low volts at pins that are `on`.
fn takes_mains(w: &Wiring, part: &str, on: impl Fn(Pin) -> bool) -> bool {
    let low = |l: &Load| l.volts.is_some_and(|v| crate::insulated::is_low(v.1, l.ac));
    w.loads.iter().any(|l| w.part(l.pins[0]) == part && !low(l) && l.pins.iter().any(|&p| on(p)))
}

/// Whether more than extra-low volts are on a part, though it may take none: it makes them, or passes them on.
fn has_mains(plan: &Plan, part: &str) -> bool {
    let w = plan.w;
    let high = w.sources.iter().filter(|s| s.volts.is_some_and(|v| !crate::insulated::is_low(v.1, s.ac)));
    high.flat_map(|s| s.hot()).any(|&h| plan.ever.with(h).any(|q| w.part(q) == part))
}

fn bare_on_purpose(w: &Wiring, at: Pin) -> String {
    format!("in the wiring what stays bare on purpose, (unused {})", w.called(w.name(at)))
}

/// Red on the 0 V of a dc supply and black on its live side: no fault, for the current does not mind, but whoever works on it will. Told once.
/// Black alone on a live side is right where the return is blue or white (NFPA 79, 13.2.4.3), and what turns either way has no + of its own.
pub fn colours(w: &Wiring) -> Option<Fact> {
    // (Past what opens too: a fuse and a switch are of one colour before and after.)
    let copper = Copper::new(w, |j| w.joins[j].when.is_empty() && !matches!(w.joins[j].how, How::Ohms(_)));
    let dc = || w.sources.iter().filter(|s| !s.ac && s.pins.len() == 2 && s.voltage_source());
    let turns = |s: &Source| {
        let both = |l: &Load| l.pins.len() == 2 && copper.same(l.pins[0], s.pins[0]) && copper.same(l.pins[1], s.pins[1]);
        w.loads.iter().any(|l| l.known && !l.ac && !l.either_way && l.volts.is_some() && (both(l) || other_way_round(&copper, l, s)))
    };
    let on = |net: Pin, color: &str| {
        let is = |c: &&crate::Core| c.color.as_deref() == Some(color) && c.ends.iter().flatten().any(|&p| copper.same(p, net));
        w.cores.iter().position(|c| is(&c))
    };
    // A + of one supply that is the - of the next is neither.
    let one = |p: Pin, k: usize| !dc().any(|s| copper.same(s.pins[1 - k], p));
    let (red, black, s) = dc().filter(|s| turns(s) && one(s.pins[0], 0) && one(s.pins[1], 1)).find_map(|s| Some((on(s.pins[1], "red")?, on(s.pins[0], "black")?, s)))?;
    let [red, black] = [red, black].map(|i| w.core_name(i));
    let says = format!("no fault, but the colours are the other way round: {red} is red and on {}, {black} is black and on {}", w.name(s.pins[1]), w.name(s.pins[0]));
    Some(change(fact("colours", red, NOT_SAID, says), "red on + and black on -, or whoever works on it takes one for the other"))
}

fn other_way_round(copper: &Copper, l: &Load, s: &Source) -> bool {
    l.pins.len() == 2 && copper.same(l.pins[0], s.pins[1]) && copper.same(l.pins[1], s.pins[0])
}

/// The way from one pin to another, by the wires, contacts and fuses on it.
pub fn by(w: &Wiring, way: &[Edge]) -> String {
    let said: Vec<String> = way
        .iter()
        .filter_map(|e| match e {
            Edge::Core(i) => Some(format!("wire {}", w.core_name(*i))),
            Edge::Source(..) => None,
            Edge::Join(i) => (w.joins[*i].how != How::Copper || !w.joins[*i].when.is_empty()).then(|| w.join_name(*i)),
        })
        .collect();
    if said.is_empty() { "straight".into() } else { format!("by {}", said.join(", ")) }
}

pub fn power(world: &World, flows: &Flows) -> Vec<Fact> {
    let w = world.w;
    let mut facts = sources(world);
    let mut loads: Vec<Fact> = flows.feeds.iter().filter(|f| !f.by.is_empty()).filter_map(|f| Some(fed(world, &w.names(&w.loads[f.load()?].pins), f, flows))).collect();
    // (What only their makers say of a string is told once, on the first load across it.)
    let of_makers: HashSet<String> = world.rows.iter().flat_map(|row| row.unsaid(world)).collect();
    let mut told = HashSet::new();
    loads.iter_mut().for_each(|f| f.left_out.retain(|l| !of_makers.contains(l) || told.insert(l.clone())));
    facts.extend(loads);
    facts.extend((0..w.loads.len()).filter_map(|l| through_others(world, flows, l)));
    // (An earth said to stay bare is asked for only where mains are on the part.)
    let on = touched(w);
    let bare = |p: Pin| w.pins[p].unused && !takes_mains(w, w.part(p), |q| on[q]) && !has_mains(world.plan, w.part(p)) && bonds(w, &[p]).iter().all(|&q| !on[q]);
    facts.extend(w.earths.iter().filter(|e| !e.origin && !bare(e.pin)).map(|e| earth(world, flows, "power", w.name(e.pin), &[e.pin])));
    facts
}

/// Either lead can be live. Use only the contacts closed in this state.
fn unmarked(world: &World, pins: &[Pin]) -> Option<Pin> {
    world.w.unknown_polarity.iter().flatten().copied().find(|&q| pins.iter().any(|&p| p != q && world.copper.same(p, q)))
}

/// What nobody says of a source whose leads are not told apart.
fn poles(w: &Wiring, q: Pin) -> Lack {
    let of = w.unknown_polarity.iter().find(|pair| pair.contains(&q)).map_or_else(|| w.name(q).to_string(), |pair| w.names(pair));
    lack(Whose::Maker, "which of {} is + and which is -", &of)
}

fn polarity(w: &Wiring, q: Pin) -> String {
    format!("{} belongs to a source whose + and - are not identified", w.name(q))
}

/// A source shorted, live on the earth, or two live sides together.
pub fn sources(world: &World) -> Vec<Fact> {
    let (w, on) = (world.w, touched(world.w));
    let rings = rings(world, true);
    let diodes = forward(world);
    let mut facts = vec![];
    for pair @ &[a, b] in &w.unknown_polarity {
        if world.copper.same(a, b) {
            let says = format!("{} and {} of one source are joined: a short, {}", w.name(a), w.name(b), by(w, &world.copper.way(a, b).unwrap_or_default()));
            facts.push(change(fact("power", w.names(pair), Verdict::No, says), "take off the wire that joins them"));
        }
    }
    for (s, source) in w.sources.iter().enumerate() {
        if !world.gives(s) || !source.pins.iter().any(|&p| world.copper.with(p).any(|q| on[q])) {
            continue;
        }
        let name = w.names(&source.pins);
        // (Whoever put strings side by side is not to take the string for the fault.)
        let string =
            if world.rows.iter().any(|r| r.of.contains(&s)) { ". That it is in series with others is no fault: it is that strings of them stand side by side" } else { "" };
        let mut found = vec![fact("power", &*name, NO_FAULT, "its live side meets neither its return, nor the earth, nor another source")];
        if let Some(&[a, k]) = diodes.get(&s) {
            let why = format!("the flyback path from {} to {} conducts forward across the supply, a short", w.name(a), w.name(k));
            found.push(change(fact("power", &*name, Verdict::No, why), "reverse the diode so its cathode is on the positive side"));
        }
        let mut asks = vec![];
        let mut meets = |p: Pin, q: Pin, says: String, to: &str| {
            let says = format!("{says}, {}", by(w, &world.copper.way(p, q).unwrap_or_default()));
            found.push(change(fact("power", &*name, Verdict::No, says), to));
        };
        for (k, &p) in source.pins.iter().enumerate() {
            for &q in source.pins[..k].iter().filter(|&&q| world.copper.same(p, q)) {
                meets(p, q, format!("{} and {} of one source are joined: a short", w.name(q), w.name(p)), "take off the wire that joins them");
            }
            let hot = source.hot().contains(&p);
            if let Some(e) = on_earth(world, s, p).filter(|_| hot) {
                meets(p, e, format!("its live side is on the earth of {}", w.name(e)), "take the live wire off the earth");
            }
            for (_, other) in w.sources.iter().enumerate().filter(|&(t, o)| t != s && world.gives(t) && !same_pins(&source.pins, &o.pins)) {
                for &q in other.pins.iter().filter(|&&q| world.copper.same(p, q)) {
                    if p == q && (tap(source, other, p) || tap(other, source, p)) {
                        continue;
                    }
                    let theirs = other.hot().contains(&q);
                    // A return may meet a return, and a dc + the return of another, two in a row; mains nothing but a return, for all of a building
                    // have one, and a part that gives the volts it takes passes it on. (One that gives other volts than it takes may be a winding
                    // apart from the mains, which nobody says.)
                    let charged = |s: &Source, b: &Source| w.charges(s, b, &world.plan.ever, &world.plan.ever);
                    let fine = (source.shared && other.shared)
                        || hot && theirs && (charged(source, other) || charged(other, source))
                        || !(hot && theirs) && (hot == theirs || !(source.ac || other.ac))
                        || hot && theirs && common_positive(world, source, other);
                    let turns = |s: &Source| {
                        let mut takes = w.loads.iter().filter(|l| l.ac && w.part(l.pins[0]) == w.part(s.pins[0])).filter_map(|l| l.volts).peekable();
                        s.ac && s.volts.is_some_and(|v| takes.peek().is_some() && takes.all(|t| v.1 < t.0 || v.0 > t.1))
                    };
                    // A single jumper between two separate AC outputs of one
                    // part can put its secondaries in series. The four pins
                    // alone tell neither isolation nor phase. A mains outlet
                    // passing on its input still needs the check below.
                    let windings = || {
                        source.ac
                            && other.ac
                            && hot != theirs
                            // Two mains outlets on one part are not evidence of
                            // separate windings. Keep their L-to-N fault.
                            && [source, other].iter().all(|s| s.volts.is_some_and(|v| crate::insulated::is_low(v.1, true)))
                            && source.pins.len() == 2
                            && other.pins.len() == 2
                            && source.pins.iter().chain(&other.pins).all(|&pin| w.part(pin) == w.part(p))
                            && source.pins.iter().all(|&a| !other.pins.contains(&a) && other.pins.iter().all(|&b| (a == p && b == q) || !world.copper.same(a, b)))
                            && !w.loads.iter().any(|l| l.ac && w.part(l.pins[0]) == w.part(p))
                    };
                    if !fine && windings() {
                        let says = format!("{} and {} meet. Check the maker's series jumper and winding isolation before adding their AC voltages", w.name(p), w.name(q));
                        asks.push(lacking("power", &*name, [lack(Whose::Maker, "the series jumper and winding isolation of {}", w.part(p))], says));
                    } else if !(fine || hot && theirs) && turns(source) && turns(other) {
                        let says = format!("{} and {} of two sources meet, in a row only if what each gives is apart from the mains it takes", w.name(p), w.name(q));
                        asks.push(change(
                            lacking("power", &*name, [lack(Whose::Maker, "whether what {} gives is apart from the mains it takes", &name)], says),
                            "look in their makers' sheets whether each output is a winding of its own, isolated",
                        ));
                    } else if !fine && let Some((s, b)) = [(source, other), (other, source)].into_iter().find(|(s, b)| hot && theirs && may_charge(world, s, b)) {
                        let cell = w.is_cell(b);
                        let (s, b) = (w.names(&s.pins), w.names(&b.pins));
                        let (is, to) = if cell {
                            (
                                format!("{s} is a charger, and no drive's output"),
                                format!(
                                    "say on {s}, if its maker says that it charges a battery, what it takes there, (takes (+ -) VOLTS 0A) with the battery's volts; else part them"
                                ),
                            )
                        } else {
                            (
                                format!("{b} is a battery that {s} charges"),
                                format!("say on {b}, if it is one, what it may be charged with, by its maker's sheet, without volts, (takes (+ -) AMPS); else part them"),
                            )
                        };
                        let says = format!("a fault, unless {is}: {} and {} of two sources meet", w.name(p), w.name(q));
                        asks.push(change(fact("power", &*name, HANGS, says), to));
                    } else if !fine {
                        meets(
                            p,
                            q,
                            format!("{} and {} of two sources meet", w.name(p), w.name(q)),
                            &format!("part them; only sources that both say (shared) may feed one line{string}"),
                        );
                    }
                }
            }
        }
        if rings.contains(&s) && found.len() == 1 {
            found.push(change(
                fact("power", &*name, Verdict::No, "it stands in a ring of sources, each on the next: a short through all of them"),
                if beside(world, s) { format!("open the ring{string}") } else { "open the ring".into() },
            ));
        }
        found.extend(asks);
        if let Some(q) = unmarked(world, &source.pins) {
            found.push(lacking("power", &*name, [poles(w, q)], format!("it meets another supply: {}", polarity(w, q))));
        }
        facts.extend(worst(found));
    }
    facts
}

/// Whether `s` may charge `b`, though not all of it is said: that `s` is a charger, or that `b` is a battery. One that gives by itself and takes
/// nothing may be that.
fn may_charge(world: &World, s: &Source, b: &Source) -> bool {
    let (w, ever) = (world.w, &world.plan.ever);
    let by_itself = || b.when.is_empty() && !w.loads.iter().any(|l| w.part(l.pins[0]) == w.part(b.pins[0]));
    (w.is_cell(b) || by_itself()) && w.may_charge(s, b, ever, ever)
}

/// Two DC outputs may share their positive as the common of separate negative rails.
/// Look for a permanent common and a load across each output. A contact that
/// brings two live lines together cannot establish a common reference.
fn common_positive(world: &World, a: &Source, b: &Source) -> bool {
    let ([p, n], [q, m]) = (&a.pins[..], &b.pins[..]) else { return false };
    let feeds = |plus, minus| {
        world.w.loads.iter().any(|l| {
            let [x, y] = l.pins[..] else { return false };
            let across = |x, y| world.plan.ever.same(plus, x) && world.plan.ever.same(minus, y);
            !l.ac && (across(x, y) || l.either_way && across(y, x))
        })
    };
    !a.ac && !b.ac && world.plan.wired.same(*p, *q) && !world.copper.same(*n, *m) && (!bonded(world, *n) || !bonded(world, *m)) && feeds(*p, *n) && feeds(*q, *m)
}

/// A forward diode closes a short through every live DC source on a path
/// from its anode to its cathode, following each source from + to -.
/// Use copper only: a resistor between cells can limit the current.
fn forward(world: &World) -> BTreeMap<usize, [Pin; 2]> {
    let w = world.w;
    let mut shorts = BTreeMap::new();
    if w.flybacks.is_empty() {
        return shorts;
    }
    let net = |p| world.copper.net(p);
    let sources = || {
        w.sources.iter().enumerate().filter_map(|(s, source)| {
            let [high, low] = source.pins[..] else { return None };
            (!source.ac && world.gives(s) && net(high) != net(low)).then(|| (s, [net(high), net(low)]))
        })
    };
    for &[a, k] in &w.flybacks {
        if net(a) == net(k) {
            continue;
        }
        let reach = |start, end, side: usize| {
            let mut seen = HashSet::from([start]);
            let mut todo = vec![start];
            while let Some(at) = todo.pop() {
                for (_, pair) in sources() {
                    let next = pair[1 - side];
                    if pair[side] == at && seen.insert(next) && next != end {
                        todo.push(next);
                    }
                }
            }
            seen
        };
        let from = reach(net(a), net(k), 0);
        if !from.contains(&net(k)) {
            continue;
        }
        let to = reach(net(k), net(a), 1);
        for (s, [high, low]) in sources() {
            if high != net(k) && low != net(a) && from.contains(&high) && to.contains(&low) {
                shorts.entry(s).or_insert([a, k]);
            }
        }
    }
    shorts
}

/// The sources that are shorted, straight or in a ring with others: what they give then nobody knows.
pub fn fighting(world: &World) -> HashSet<usize> {
    let pins = |s: usize| &world.w.sources[s].pins;
    let shorted = |&s: &usize| world.gives(s) && (0..pins(s).len()).any(|k| pins(s)[..k].iter().any(|&q| world.copper.same(pins(s)[k], q)));
    rings(world, false).into_iter().chain(forward(world).into_keys()).chain((0..world.w.sources.len()).filter(shorted)).collect()
}

/// An earth the live pin `p` of source `s` is on: mains on any, dc where its return is on it too. A dc supply whose + alone is earthed is
/// one way to earth it.
fn on_earth(world: &World, s: usize, p: Pin) -> Option<Pin> {
    let source = &world.w.sources[s];
    let back = *source.pins.last()?;
    let mut on: Vec<Pin> = world.w.earths.iter().filter(|e| world.copper.same(e.pin, p)).map(|e| e.pin).collect();
    on.sort_by_key(|&e| !world.w.earths.iter().any(|o| o.pin == e && o.origin));
    let short = world.w.earths.iter().any(|e| world.copper.same(e.pin, back)) && on.iter().any(|&e| bonded(world, e));
    on.first().copied().filter(|_| source.ac || short)
}

/// Whether an earth pin stands on the building's.
fn bonded(world: &World, e: Pin) -> bool {
    world.w.earths.iter().any(|o| o.origin && world.copper.same(o.pin, e))
}

/// Whether a string that `s` is of stands beside another source, + on +.
fn beside(world: &World, s: usize) -> bool {
    let live = |t: usize| world.w.sources[t].pins[0];
    world.rows.iter().filter(|r| r.of.contains(&s)).any(|r| world.hot().any(|(t, h)| !r.of.contains(&t) && world.copper.same(h, live(r.of[0]))))
}

/// The sources that lie in a ring of sources, unless all of them may share.
fn rings(world: &World, sure: bool) -> HashSet<usize> {
    let w = world.w;
    let mut on: Vec<(usize, usize, usize)> = vec![];
    // (A charger beside its battery is no ring. One that may be such is no fault for `sure`, and what the two give together nobody knows.)
    let charges = |s: &Source| w.sources.iter().any(|b| sure && may_charge(world, s, b) || w.charges(s, b, &world.plan.ever, &world.plan.ever));
    for (s, source) in w.sources.iter().enumerate().filter(|(s, o)| world.gives(*s) && o.pins.len() == 2 && !charges(o)) {
        // Of several ratings of one source, one.
        if !w.sources[..s].iter().any(|o| same_pins(&o.pins, &source.pins)) {
            on.push((s, world.copper.net(source.pins[0]), world.copper.net(source.pins[1])));
        }
    }
    // What hangs by one end is in no ring: take it off until nothing does.
    loop {
        let ends: Vec<usize> = on.iter().flat_map(|o| [o.1, o.2]).collect();
        let before = on.len();
        on.retain(|o| [o.1, o.2].iter().all(|e| ends.iter().filter(|x| *x == e).count() > 1) && o.1 != o.2);
        if on.len() == before {
            break;
        }
    }
    if on.iter().all(|o| w.sources[o.0].shared) { HashSet::new() } else { on.into_iter().map(|o| o.0).collect() }
}

/// The other loads that do as well as this one. The other ways in beside one that is fed `alone`; or the part gives the same with power on either,
/// `(gives (3v3 gnd) 3.3V (when (powered vin gnd)))` and the same `(when (powered usb/vbus usb/gnd))`. A rail the part can also take from outside
/// stands in for the input that makes it, and vice versa, only where that input alone is enough.
fn instead<'a>(w: &'a Wiring, load: &'a Load) -> impl Iterator<Item = &'a Load> {
    let waits = |s: &Source, l: &Load| s.when.iter().any(|c| matches!(c, Condition::Powered(pins) if same_pins(pins, &l.pins)));
    let either =
        move |l: &Load| w.sources.iter().any(|a| waits(a, load) && !waits(a, l) && w.sources.iter().any(|b| same_pins(&a.pins, &b.pins) && waits(b, l) && !waits(b, load)));
    let makes = move |a: &Load, b: &Load| w.sources.iter().any(|s| s.when.len() == 1 && waits(s, a) && same_pins(&s.pins, &b.pins));
    let others = other_ways(w, load);
    w.loads.iter().filter(move |l| either(l) || makes(load, l) || makes(l, load) || others.iter().any(|o| same_pins(&o.pins, &l.pins)))
}

/// The ways into a part beside this one, of which one may be fed at a time: each says `alone`. Two sockets on one copper are one way.
fn other_ways<'a>(w: &'a Wiring, load: &Load) -> Vec<&'a Load> {
    if !load.alone {
        return vec![];
    }
    let within = within(w);
    let one = |l: &Load| l.pins.iter().all(|&p| load.pins.iter().any(|&q| within.same(p, q)));
    let first = |i: usize| !w.loads[..i].iter().any(|o| o.alone && same_pins(&o.pins, &w.loads[i].pins));
    w.loads.iter().enumerate().filter(|(i, l)| l.alone && w.part(l.pins[0]) == w.part(load.pins[0]) && !one(l) && first(*i)).map(|(_, l)| l).collect()
}

/// Why a source gives in no state tried, by which source that lies with: it waits for power on what has nothing on it or is not shown, which is
/// a question, or on what is said to stay bare, and then it never gives.
#[derive(Clone, Copy, PartialEq)]
enum Asleep {
    Waits(usize),
    Bare(usize),
}

/// What of a machine is asleep.
struct Sleep<'a> {
    plan: &'a Plan<'a>,
    /// The pins with nothing on them, by whatever of their part is one piece with them.
    bare: Vec<bool>,
}

impl<'a> Sleep<'a> {
    fn new(plan: &'a Plan<'a>) -> Sleep<'a> {
        let (w, on) = (plan.w, touched(plan.w));
        let within = within(w);
        Sleep { plan, bare: (0..w.pins.len()).map(|p| !within.with(p).any(|q| on[q])).collect() }
    }
}

impl Plan<'_> {
    /// With every contact closed, start with the sources that need no power and follow what they can feed.
    /// Two boards wired output to output do not supply one another without power reaching one of them first.
    fn supplied(&self) -> Vec<bool> {
        let supplies = |c: &Condition| {
            let Condition::Powered(pins) = c else { return None };
            Some(self.w.loads.iter().find(|l| same_pins(&l.pins, pins)).map_or_else(Vec::new, |l| self.could(l)))
        };
        let needs: Vec<Vec<_>> = self.w.sources.iter().map(|s| s.when.iter().filter_map(supplies).collect()).collect();
        let mut live = vec![false; needs.len()];
        loop {
            let mut changed = false;
            for (s, inputs) in needs.iter().enumerate() {
                if !live[s] && inputs.iter().all(|from| from.iter().any(|way| way.iter().all(|&t| live[t]))) {
                    live[s] = true;
                    changed = true;
                }
            }
            if !changed {
                return live;
            }
        }
    }

    /// The sources that could feed a load with every contact closed and every resistor passed: each one by itself, or where none could, a string.
    pub fn could(&self, load: &Load) -> Vec<Vec<usize>> {
        let w = self.w;
        let on: Vec<HashSet<usize>> = load.pins.iter().map(|&p| self.ever.spread(p, &HashSet::new())).collect();
        if self.wired.same(load.pins[0], load.pins[load.pins.len() - 1]) {
            return vec![];
        }
        let feeds = |s: &usize| {
            let at: Vec<HashSet<usize>> = on.iter().map(|on| (0..w.sources[*s].pins.len()).filter(|&k| on.contains(&self.ever.net(w.sources[*s].pins[k]))).collect()).collect();
            at.iter().flatten().collect::<HashSet<_>>().len() > 1 && (!load.known || at.iter().all(|at| !at.is_empty()))
        };
        let one: Vec<Vec<usize>> = (0..w.sources.len()).filter(feeds).map(|s| vec![s]).collect();
        match load.pins.len() == 2 && load.known && one.is_empty() {
            true => {
                if let Between::Row(of) = between(w, &self.ever, &load.pins) {
                    vec![of]
                } else {
                    vec![]
                }
            }
            false => one,
        }
    }
}

impl Sleep<'_> {
    /// Why this source gives nothing, where that is known. `seen`: those on the way here.
    fn of(&self, s: usize, seen: &mut Vec<usize>) -> Option<Asleep> {
        if seen.contains(&s) {
            return None;
        }
        seen.push(s);
        let w = self.plan.w;
        let whys: Vec<Asleep> = w.sources[s]
            .when
            .iter()
            .filter_map(|c| match c {
                Condition::Elsewhere(_) => Some(Asleep::Waits(s)),
                Condition::Powered(pins) if pins.iter().any(|&p| self.bare[p] && w.pins[p].unused) => Some(Asleep::Bare(s)),
                Condition::Powered(pins) if pins.iter().any(|&p| self.bare[p]) => Some(Asleep::Waits(s)),
                // (That no source reaches it is told of it.)
                Condition::Powered(pins) => match &self.plan.could(w.loads.iter().find(|l| same_pins(&l.pins, pins))?)[..] {
                    [] => Some(Asleep::Waits(s)),
                    from => self.all(from, seen),
                },
                _ => None,
            })
            .collect();
        seen.pop();
        whys.iter().copied().find(|why| matches!(why, Asleep::Bare(_))).or(whys.first().copied())
    }

    /// Why all of these give nothing, a string where one of it gives nothing. A question is one while any of them is.
    fn all(&self, ways: &[Vec<usize>], seen: &mut Vec<usize>) -> Option<Asleep> {
        let whys: Vec<Asleep> = ways.iter().map(|way| way.iter().find_map(|&s| self.of(s, seen))).collect::<Option<_>>()?;
        whys.iter().copied().find(|why| matches!(why, Asleep::Waits(_))).or(whys.first().copied())
    }

    /// The one question that all that a source would feed waits for.
    fn asks(&self, s: usize, behind: &[String]) -> Fact {
        let w = self.plan.w;
        let source = &w.sources[s];
        let bare = |c: &Condition| if let Condition::Powered(pins) = c { pins.iter().copied().filter(|&p| self.bare[p]).collect() } else { vec![] };
        let bare: Vec<Pin> = source.when.iter().flat_map(bare).collect();
        let named = bare.iter().map(|&p| w.name(p)).collect::<Vec<_>>().join(", ");
        let shown = source.when.iter().find_map(|c| if let Condition::Elsewhere(said) = c { Some(said) } else { None });
        let (why, to) = match shown {
            Some(said) => (
                format!("only as {said}, and {} has no such pins", w.part(source.pins[0])),
                format!("say on {} what it gives as it stands here, (gives ...) without a (when ...), or place the whole part and wire those pins", w.part(source.pins[0])),
            ),
            None if bare.is_empty() => {
                let input = source.when.iter().flat_map(|c| if let Condition::Powered(pins) = c { &pins[..] } else { &[] });
                match input.flat_map(|&p| untold(self.plan, p, Silent::Out)).next() {
                    Some(q) if w.unknown_polarity.iter().any(|pair| pair.contains(&q)) => {
                        (format!("only with power on its input, where {}", polarity(w, q)), "identify + and - before connecting the source".into())
                    }
                    Some(q) => (
                        format!("only with power on its input, and {} there does not say what it gives", w.name(q)),
                        format!("say on {} what it gives there, by its maker's sheet", w.part(q)),
                    ),
                    None => ("only with power on its input, and no source reaches that".into(), "bring power to its input".into()),
                }
            }
            None => (format!("only with power on its input, and nothing is on {named}"), format!("wire {named}")),
        };
        let more = if behind.len() > 12 { format!(" and {} more", behind.len() - 12) } else { String::new() };
        let says = format!("it gives {why}: whether what it feeds has power is not known, nor what goes on there: {}{more}", behind[..behind.len().min(12)].join(", "));
        {
            let of = w.names(&source.pins);
            // (With nothing on its input it is no figure of the part that is missing.)
            let lacks = if shown.is_none() && !bare.is_empty() {
                lack(Whose::Design, "what brings power to {}", &w.names(&bare))
            } else {
                lack(Whose::Maker, "the voltage {} gives as it stands here", &of)
            };
            change(lacking("power", &*of, [lacks], says), to)
        }
    }
}

/// The pins of other parts that `p` meets, with every contact closed, of which their part says nothing and that are so.
fn untold(plan: &Plan, p: Pin, so: Silent) -> Vec<Pin> {
    let w = plan.w;
    let nets = plan.ever.spread(p, &HashSet::new());
    (0..w.pins.len()).filter(|&q| nets.contains(&plan.ever.net(q)) && w.part(q) != w.part(p) && plan.silent[q] == Some(so)).collect()
}

/// Two of these pins that are one net whatever moves: joined with no contact between them but what the wiring says stands closed.
fn one_net(plan: &Plan, pins: &[Pin]) -> Option<(Pin, Pin)> {
    let w = plan.w;
    let copper = Copper::new(w, |j| w.joins[j].how == How::Copper && w.joins[j].when.iter().all(|c| w.says_set(c) == Some(true)));
    pins.iter().enumerate().find_map(|(k, &a)| pins[k + 1..].iter().find(|&&z| copper.same(a, z)).map(|&z| (a, z)))
}

/// The loads that no state tried feeds. That is a fault where nothing could, every contact closed and every source on.
pub fn never(plan: &Plan, tried: &Tried) -> Vec<Fact> {
    let w = plan.w;
    let mut facts = vec![];
    let on = touched(w);
    let sleep = Sleep::new(plan);
    let mut waits: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (l, load) in w.loads.iter().enumerate() {
        // (One that is to stay bare is not asked for power.)
        if load.pins.iter().any(|&p| w.pins[p].unused && !on[p]) {
            continue;
        }
        // (With a part in another state than the wiring says it is in, it is another machine.)
        let here = || tried.states().filter(|world| world.otherwise().is_none());
        let fed = |load: &Load| here().any(|world| !world.fed(load).is_empty());
        let ran = fed(load) || instead(w, load).any(fed) || here().any(|world| world.idle[l]);
        if ran || w.loads[..l].iter().any(|o| same_pins(&o.pins, &load.pins)) {
            continue;
        }
        let name = w.names(&load.pins);
        // (That nothing is on what a supply waits for is told of its pins, `unwired`.)
        let input = |s: &Source| s.when.iter().any(|c| matches!(c, Condition::Powered(pins) if same_pins(pins, &load.pins)));
        if load.pins.iter().all(|&p| sleep.bare[p]) && w.sources.iter().any(input) {
            continue;
        }
        if let Some(pair) = unidentified_ever(plan, &load.pins, false).filter(|_| one_net(plan, &load.pins).is_none()) {
            let says = format!("whether it has power is unknown: {} is a source whose + and - are not identified", w.names(pair));
            facts.push(change(lacking("power", name, [poles(w, pair[0])], says), "identify + and - before connecting the source"));
            continue;
        }
        let from = plan.could(load);
        let asleep = if from.is_empty() { None } else { sleep.all(&from, &mut vec![]) };
        if let Some(Asleep::Waits(s)) = asleep {
            waits.entry(s).or_default().push(name);
            continue;
        }
        let fixed: HashSet<usize> = w.sources.iter().flat_map(|s| &s.pins).map(|&q| plan.ever.net(q)).collect();
        // The sources it stands on, straight or through a resistor.
        let on = |p: Pin| -> Vec<(usize, usize)> {
            let nets = plan.ever.trickle(p, &fixed);
            w.sources.iter().enumerate().flat_map(|(s, o)| o.pins.iter().enumerate().filter(|(_, q)| nets.contains(&plan.ever.net(**q))).map(move |(k, _)| (s, k))).collect()
        };
        let at: Vec<Vec<(usize, usize)>> = load.pins.iter().map(|&p| on(p)).collect();
        // With every contact closed a bridge joins + and -. What is said of a pin is where it is as the machine runs, or else where it can get to.
        let now = &tried.states().next().expect("the machine has a state").copper;
        let stands = |p: Pin| -> Vec<Pin> {
            let nets: HashSet<usize> = w.sources.iter().flat_map(|s| &s.pins).map(|&q| now.net(q)).collect();
            let nets = now.trickle(p, &nets);
            w.sources.iter().flat_map(|s| &s.pins).copied().filter(|&q| nets.contains(&now.net(q))).collect()
        };
        let says: Vec<String> = load
            .pins
            .iter()
            .zip(&at)
            .map(|(&p, on)| {
                if on.is_empty() {
                    let met: Vec<&str> = plan.ever.with(p).filter(|&q| w.part(q) != w.part(p)).map(|q| w.name(q)).take(3).collect();
                    if met.is_empty() { format!("nothing is on {}", w.name(p)) } else { format!("{} reaches no source, only {}", w.name(p), met.join(", ")) }
                } else {
                    let here = stands(p);
                    let is = if here.is_empty() { "is brought by contacts to" } else { "is on" };
                    let on = if here.is_empty() { on.iter().map(|&(s, k)| w.sources[s].pins[k]).collect() } else { here };
                    let mut met: Vec<&str> = on.into_iter().map(|q| w.name(q)).collect();
                    met.dedup();
                    format!("{} {is} {}{}", w.name(p), met[..met.len().min(3)].join(" and "), if met.len() > 3 { " and others" } else { "" })
                }
            })
            .collect();
        let said = says.join("; ");
        // That no source reaches a pin is known only where all it meets is told.
        let reaches_none: Vec<Pin> = load.pins.iter().zip(&at).filter(|(_, on)| on.is_empty()).map(|(&p, _)| p).collect();
        // A lone lead cannot supply both sides. Complete unmarked pairs were checked above.
        let may: Vec<Vec<Pin>> =
            reaches_none.iter().map(|&p| untold(plan, p, Silent::Out).into_iter().filter(|q| !w.unknown_polarity.iter().any(|pair| pair.contains(q))).collect()).collect();
        facts.push(if let Some(Asleep::Bare(s)) = asleep {
            let says = format!("{said}; and {} gives nothing, for its input is said to stay bare", w.names(&w.sources[s].pins));
            change(fact("power", name, Verdict::No, says), "wire that input, or bring this to a source that gives")
        } else if from.iter().any(|way| way.len() == 1) {
            let runs = tried.states().next().expect("the machine has a state");
            // (What is open on the way to one source, its + to + and its - to -; a contact elsewhere is none of its business.)
            let ways = |s: &Source| load.pins.iter().zip(&s.pins).map(|(&p, &q)| plan.ever.way(p, q)).collect::<Option<Vec<_>>>();
            let open: BTreeSet<usize> = w
                .sources
                .iter()
                .filter(|s| s.pins.len() == load.pins.len())
                .find_map(ways)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| if let Edge::Join(j) = e { Some(j) } else { None })
                .filter(|&j| !runs.closed[j])
                .collect();
            let open: Vec<String> = open.into_iter().take(4).map(|j| runs.contact(j)).collect();
            let to = if open.is_empty() {
                "bring each of its pins to its source".into()
            } else {
                format!("bring its source to it past what is open as the machine runs: {}", open.join(", "))
            };
            let other = tried.states().filter(|world| !world.fed(load).is_empty()).find_map(|world| world.otherwise());
            if let Some(other) = other {
                fact("power", name, NO_FAULT, format!("it is wired to a source, and has no power in any state tried but with {other}"))
            } else if tried.is_cut() {
                fact("power", name, NO_FAULT, "it is wired to a source, and has no power with all open that moves")
            } else {
                let not = tried.not_at_once().map_or(String::new(), |n| format!(", as with {n}"));
                let f = fact(
                    "power",
                    name,
                    HANGS,
                    format!("a fault, unless it is fed in a state not tried{not}: it is wired to a source, and has no power in any state tried. {said}"),
                );
                change(f, to)
            }
        } else if let Some((a, z)) = one_net(plan, &load.pins).filter(|_| load.known) {
            let says = format!("nothing can give it volts: {} and {} are one piece of copper", w.name(a), w.name(z));
            change(fact("power", name, Verdict::No, says), "take the two apart")
        } else if load.known && !may.is_empty() && may.iter().all(|u| !u.is_empty()) {
            let mut pins: Vec<Pin> = may.into_iter().flatten().collect();
            pins.sort_unstable();
            pins.dedup();
            let (names, part) = (pins.iter().map(|&p| w.name(p)).collect::<Vec<_>>().join(", "), w.part(pins[0]));
            let gives = if pins.len() == 1 { "does not say what it gives" } else { "do not say what they give" };
            let says = format!("whether it has power is not known: {names} {gives}, and no other source reaches it");
            let lacks: Vec<_> = pins.iter().map(|&p| lack(Whose::Maker, "the voltage {} gives", w.name(p))).collect();
            change(
                lacking("power", &*name, lacks, says),
                format!("say on {part}, by its maker's sheet, what it gives there, (gives (+ -) VOLTS AMPS), or what its inputs join it to, (joins OUT VM (when (high IN)))"),
            )
        } else if from.iter().all(Vec::is_empty)
            && load.pins.len() == 2
            // Both terminals may land on the same rail with a pilot switch closed.
            // Two separate outputs, however, are still a wiring error.
            && (at.iter().any(Vec::is_empty) || plan.ever.same(load.pins[0], load.pins[1]))
            && one_net(plan, &load.pins).is_none()
            && here().any(|world| through_others(world, &flows(world), l).is_some())
        {
            // (What comes to it by way of others is told there.)
            continue;
        } else if from.iter().all(Vec::is_empty) && at.iter().any(Vec::is_empty) && line::ever(plan, load) {
            let says = format!("a fault, unless it is fed in a state not tried: only another load brings it to a source, and that in no state tried. {said}");
            change(fact("power", name, HANGS, says), "bring each of its pins to its source")
        } else if !load.known {
            lacking("power", &*name, [lack(Whose::Maker, PINS, &name)], format!("{said}. Nobody says which of its pins is which"))
        } else {
            let of: Vec<usize> = at.iter().flatten().map(|o| o.0).collect();
            let apart = load.pins.len() == 2 && of.windows(2).any(|s| s[0] != s[1]) && !w.sources[of[0]].ac;
            let between = if apart && at.iter().all(|at| !at.is_empty()) { Some(between(w, &plan.ever, &load.pins)) } else { None };
            let name_of = |s: usize| w.names(&w.sources[s].pins);
            let (said, held) = match &between {
                Some(Between::Backwards(back)) => {
                    let back = back.iter().map(|&s| name_of(s)).collect::<Vec<_>>().join(", ");
                    (format!("{said}: from one to the other it goes backwards through {back}"), Verdict::No)
                }
                Some(Between::Nothing) => (format!("{said}, and nothing joins the two: no current flows"), Verdict::No),
                Some(Between::Row(_)) => {
                    (format!("a fault, unless it is fed in a state not tried: it is across sources in series, and has no power in any state tried. {said}"), HANGS)
                }
                None => (said, Verdict::No),
            };
            let to = if matches!(between, Some(Between::Backwards(_))) {
                "turn that round, or bring its pins to the pins of one source"
            } else if matches!(between, Some(Between::Nothing)) && load.volts.is_some() {
                "bring its pins to the pins of one source: they are on different ones; or, for the volts of both together, join the - of the one to the + of the other"
            } else if at.iter().any(Vec::is_empty) {
                "wire the pin that reaches none"
            } else if of.windows(2).any(|s| s[0] != s[1]) {
                "bring its pins to the pins of one source: they are on different ones"
            } else {
                "bring each of its pins to a different pin of the source"
            };
            // (Whoever left out what a part does sees here that it was not said.)
            let plugs: BTreeSet<&str> = reaches_none.iter().flat_map(|&p| untold(plan, p, Silent::Plug)).map(|q| w.part(q)).collect();
            let plugs = plugs.into_iter().map(|part| format!(". {part} is taken as a plain connector: it says nothing but what its contacts carry")).collect::<String>();
            change(fact("power", name, held, said + &plugs), to)
        });
    }
    facts.extend(waits.iter().map(|(&s, behind)| sleep.asks(s, behind)));
    facts
}

/// A load on its sources, and whether its part is fed another way in beside it. What is wrong with this one by itself comes first and stays, with its
/// own change: with the other taken off it is as wrong as before.
fn fed(world: &World, name: &str, f: &Feed, flows: &Flows) -> Fact {
    let w = world.w;
    let own = by_itself(world, name, f, flows);
    let load = &w.loads[f.load().expect("a load is fed")];
    // (What the part gives itself there is no way in, and a string is one where any of it is another's.)
    let own_all = |s: usize| world.row(s).map_or(&[s][..], |r| &r.of).iter().all(|&s| w.part(w.sources[s].pins[0]) == w.part(load.pins[0]));
    let by = |l: &Load| world.fed(l).iter().filter(|(s, _)| !own_all(*s)).map(|(s, _)| world.name_of(*s)).min();
    let others: BTreeMap<String, (String, &Load)> = other_ways(w, load).into_iter().filter_map(|l| Some((w.names(&l.pins), (by(l)?, l)))).collect();
    let (Some(from), false) = (by(load), others.is_empty()) else { return own };
    let feeds: Vec<String> = others.iter().map(|(way, (from, _))| format!("{from} feeds {way}")).collect();
    let says = format!("{from} feeds it while {}, and it takes one of them at a time", feeds.join(" and "));
    let wrong =
        |way: &Load| flows.feeds.iter().any(|f| f.load().is_some_and(|l| same_pins(&w.loads[l].pins, &way.pins)) && by_itself(world, name, f, flows).held == Some(Verdict::No));
    if own.held == Some(Verdict::No) {
        let right = others.values().any(|(_, way)| !wrong(way));
        return own.with(format!("besides, {says}{}", if right { ": this is the one to take off" } else { "" }));
    }
    let off: Vec<String> = others.iter().filter(|(_, (_, way))| wrong(way)).map(|(way, (from, _))| format!("{from} off {way}")).collect();
    let to = match (off.is_empty(), others.len()) {
        (false, _) => format!("take {}: that is wrong there by itself", off.join(" and ")),
        (true, 1) => "take one of the two off".into(),
        (true, _) => "leave one of them on".into(),
    };
    let no = change(fact("power", name, Verdict::No, says), to);
    if own.held == Some(NO_FAULT) { no } else { own.notes.into_iter().fold(no, |no, note| no.with(note)) }
}

/// A load on its sources, whatever else its part is on: its order, its kind, and the volts that reach it.
fn by_itself(world: &World, name: &str, f: &Feed, flows: &Flows) -> Fact {
    let w = world.w;
    let any = &w.loads[f.load().expect("a load is fed")];
    if !any.known {
        return lacking("power", name, [lack(Whose::Maker, PINS, name)], format!("it is wired to {}, but nobody says which of its pins is which", world.name_of(f.by[0].0)));
    }
    let of: Vec<Fact> = f.by.iter().map(|(s, on)| from(world, name, f, *s, on, flows)).collect();
    // Of several sources on the same pins one gives, and nobody said which: a fault with each of them is one.
    let same = f.by.iter().all(|a| same_pins(&world.source(a.0).pins, &world.source(f.by[0].0).pins));
    if of.len() > 1 && same && of.iter().any(|o| o.held != Some(Verdict::No)) {
        // (But what the wrong mains destroys is asked, whatever the rest is: its switch is set for one of them.)
        if let Some(no) = of.iter().find(|o| o.held == Some(Verdict::No) && !any.when.is_empty()) {
            let says = format!("a fault, unless {} never gives that: {}", world.name_of(f.by[0].0), no.notes[0]);
            return change(fact("power", name, HANGS, says), SETTLE);
        }
        return of.into_iter().find(|o| o.held != Some(Verdict::No)).expect("one is");
    }
    worst(of).expect("it is fed")
}

fn from(world: &World, name: &str, f: &Feed, s: usize, on: &On, flows: &Flows) -> Fact {
    let w = world.w;
    let source = world.source(s);
    let from = world.name_of(s);
    let any = &w.loads[f.load().expect("a load is fed")];
    let ratings: Vec<&Load> = w.loads.iter().filter(|l| same_pins(&l.pins, &any.pins)).collect();
    let suited = world.suited(&any.pins, s);
    let load = suited.iter().map(|&l| &w.loads[l]).find(|l| **l == *any).unwrap_or(any);
    let order: Vec<usize> = load.pins.iter().filter_map(|&p| stands(on, p)).collect();
    let turned = other_way(&order);
    let on_what = || load.pins.iter().map(|&p| format!("{} is on {}", w.name(p), stands(on, p).map_or("nothing", |k| w.name(source.pins[k])))).collect::<Vec<_>>().join(", ");
    // Several ratings on the same pins are alternatives, and any that fits may be the one it runs at: all of them say it is changed over, or it
    // is a question, whichever of them is said first or takes more. If only a higher cut-off could make a rating fit,
    // that rating must still accept the polarity at full charge.
    let two = load.pins.len() == 2;
    let fit: Vec<&Load> = if ratings.len() == 1 {
        ratings.clone()
    } else if suited.is_empty()
        && let Some(v) = source.volts.filter(|v| v.0 < v.1)
    {
        ratings.iter().copied().filter(|l| l.ac == source.ac && l.volts.is_some_and(|b| crate::at_most(v.1, b.borne().1) && crate::at_most(b.borne().0, v.1))).collect()
    } else {
        suited.iter().map(|&l| &w.loads[l]).collect()
    };
    let forbids = |l: &&Load| two && !source.ac && !l.ac && !l.either_way && turned == (l.pins == load.pins);
    let forbidden = !fit.is_empty() && fit.iter().all(forbids);
    let remedy = || polarity_change(world, load, source);
    if !forbidden && fit.iter().any(forbids) {
        let mut of: Vec<String> = fit.iter().map(|l| rating(w, l)).collect();
        of.sort();
        let says = format!("a fault, unless it runs as one of its ratings that may stand so, and nothing says which it runs at: {}. {}", of.join(", "), on_what());
        return change(fact("power", name, HANGS, says), remedy());
    }
    let swapped = || change(fact("power", name, Verdict::No, format!("+ and - are swapped: {}", on_what())), remedy());
    let Some(wants) = load.volts else {
        // What names a + and a - and no volts is no motor for that: a speed controller's sheet may give its supply in cells alone.
        if signed(w, load) && source.voltage_source() {
            if source.ac && fit.iter().all(|l| !l.ac && !l.either_way) {
                return change(fact("power", name, Verdict::No, format!("it has a + and a -, and {from} gives ac")), "feed it from a source of its kind");
            }
            if forbidden {
                return swapped();
            }
        }
        if forbidden {
            let says = format!("a fault, unless it may be fed either way round, which nothing says: {}", on_what());
            return change(fact("power", name, HANGS, says), remedy());
        }
        if f.through_ohms && load.load == Some(crate::LoadKind::Resistive) {
            return lacking("power", name, [lack(Whose::Maker, "the working voltage of {}", name)], "it is fed through a resistor and nothing says what voltage it takes");
        }
        let mut f = fact("power", name, NO_FAULT, format!("driven by {from}"));
        f.notes.extend((turned && !(two && (load.ac || source.ac))).then(|| "its ends are the other way round than their names: it turns the other way".into()));
        return f;
    };
    let unsaid = Unsaid::of(w, &ratings);
    // All that may ever feed it, by whatever contact: a place of its switch is right only where it is for each, and each says its volts. (What the
    // wiring sets otherwise gives nothing here.)
    let may = |s: &&Source| !s.when.iter().any(|c| w.says_set(c) == Some(false)) && any.pins.iter().all(|&p| s.pins.iter().any(|&q| world.plan.ever.same(p, q)));
    let feeds: Vec<&Source> = if load.when.is_empty() { vec![] } else { w.sources.iter().filter(may).collect() };
    let for_all = |place: &[&Load]| feeds.iter().all(|s| s.volts.is_some() && place.iter().any(|l| suits(l, s)));
    // How the part would have to be set, where it is said to be set otherwise and there is such a place.
    let set_right = |mut f: Fact| {
        if f.held == Some(Verdict::No) && !load.when.is_empty() && unsaid.is_none() {
            f.notes[0] += &format!(", as {}", set_so(&load.when));
            let others: Vec<&Load> = w.otherwise.iter().filter(|l| same_pins(&l.pins, &any.pins)).collect();
            if let Some(right) = others.iter().find(|l| suits(l, source)) {
                let place: Vec<&Load> = others.iter().filter(|l| l.when == right.when).copied().collect();
                let set = || format!("set the switch before power is on{SAY_SO}{}", said_so(w, &right.when));
                f.notes[1] = format!("change: {}", if for_all(&place) { set() } else { SETTLE.into() });
            }
        }
        f
    };
    if ratings.iter().all(|l| l.ac != source.ac) {
        let kind = |ac| if ac { "ac" } else { "dc" };
        return set_right(change(
            fact("power", name, Verdict::No, format!("it takes {} and {from} gives {}", kind(load.ac), kind(source.ac))),
            "feed it from a source of its kind",
        ));
    }
    if forbidden || (!two && !load.ac && turned && !load.either_way) {
        return swapped();
    }
    let Some(given) = source.volts else {
        if let Some(v) = &source.nominal {
            let bears = wants.borne();
            let says = format!(
                "{}. This load needs at least {} V at its pins and bears at most {} V. Check the cut-off against that minimum plus wire loss",
                v.describe(&from),
                n(bears.0),
                n(bears.1)
            );
            return change(
                lacking("power", name, [lack(Whose::Maker, "the operating voltage range of {}", &from)], says),
                "use the maker's limits in (gives ... (range LO HI) ...), or regulate the supply and set a low-voltage cut-off",
            );
        }
        let says = world.row(s).map_or_else(|| format!("nothing says what volts {from} gives"), |row| row.unknown(world));
        let lacks = world.row(s).map_or_else(|| vec![lack(Whose::Maker, "the voltage {} gives", &from)], |row| row.lacks(world));
        let mut f = crate::lacking("power", name, lacks, says);
        f.lacks.extend(unsaid.as_ref().map(|u| lack(Whose::Design, "how {} is set", u.part())));
        f.notes.extend(unsaid.as_ref().map(|u| format!("nor how {} is set: it takes {}", u.part(), u.takes())));
        return f;
    };
    // (Of what kind they are, where the part takes some of either.)
    let gives = format!(
        "{from} gives {} V{}",
        n(given.1),
        if !both_kinds(&ratings) {
            ""
        } else if source.ac {
            " ac"
        } else {
            " dc"
        }
    );
    let settings: Vec<_> = unsaid.iter().flat_map(|u| &u.0).filter(|(_, of)| of.iter().any(|l| suits(l, source))).collect();
    if let Some(unsaid) = unsaid.as_ref().filter(|_| !settings.is_empty()) {
        let fit: Vec<_> = settings.iter().filter(|(_, of)| for_all(of)).collect();
        let Some(first) = fit.first() else {
            let mut volts: Vec<String> = feeds.iter().map(|s| s.volts.map_or("volts that nobody says".into(), |v| format!("{} V", n(v.1)))).collect();
            volts.sort();
            volts.dedup();
            let says = format!("a fault, unless what feeds it is one and its switch is set for that: it may be given {}, and it takes {}", volts.join(" or "), unsaid.takes());
            return change(fact("power", name, HANGS, says), SETTLE);
        };
        let to = format!("set the switch before power is on{SAY_SO}{}", said_so(w, first.0));
        if fit.len() < unsaid.places(w) {
            let right = fit.iter().map(|(set, _)| set_so(set)).collect::<Vec<_>>().join(" or ");
            let says = format!("a fault, unless {right}, and nothing says how it is set: {gives}, and it takes {}", unsaid.takes());
            return change(fact("power", name, HANGS, says), to);
        }
        let says = format!("nothing says how {} is set, and what it draws goes by that: {gives}, and it takes {}", unsaid.part(), unsaid.takes());
        let set = lack(Whose::Design, "how {} is set", unsaid.part());
        return change(crate::lacking("power", name, [set], says), to);
    }
    if suited.is_empty() && ratings.len() > 1 && ratings.iter().all(|l| l.volts.is_some()) {
        let takes = volts_of(&ratings);
        if !fit.is_empty() {
            return change(
                fact("power", name, HANGS, format!("it takes {takes}. Check the setting and cut-off before {from} falls to {} V", n(given.0))),
                "regulate the supply or set a cut-off within one rating",
            );
        }
        return set_right(change(fact("power", name, Verdict::No, format!("{gives}, and it takes {takes}")), "a source of one of its volts"));
    }
    let drop = lost(world, f, flows);
    let mut answer = at_volts(world, name, f, flows, &drop, &from, given, wants);
    if drop.possible_rise() > 0.0 {
        answer = raised(world, name, f, &drop, &from, given, wants, answer);
    }
    if f.through_ohms
        && let Some(on) = &f.typical
    {
        on_typical(&mut answer, std::iter::once(on));
    }
    if let Some(row) = world.row(s).filter(|_| answer.held == Some(NO_FAULT)) {
        answer = row.joined_inside(world, name).unwrap_or(answer);
        answer.left_out.extend(row.unsaid(world));
    }
    answer = set_right(answer);
    answer.notes.extend((turned && load.pins.len() > 2).then(|| "its phases go round the other way than their names: it turns the other way".into()));
    answer.notes.extend(f.rests.as_ref().map(|rests| format!("it rests on {rests}")));
    answer
}

/// What comes to a load that no source feeds in this state by way of others: two lamps in a row, once the plug on their common is out. How the volts
/// divide goes by what each lets through then, which may be nothing: no fault of it is proven, and none left out.
fn through_others(world: &World, flows: &Flows, l: usize) -> Option<Fact> {
    let (w, copper, load) = (world.w, &world.copper, &world.w.loads[l]);
    let first = || w.loads.iter().position(|o| same_pins(&o.pins, &load.pins)) == Some(l);
    let fed = || flows.feeds.iter().any(|f| !f.by.is_empty() && f.load().is_some_and(|o| same_pins(&w.loads[o].pins, &load.pins)));
    let &[a, b] = &load.pins[..] else { return None };
    if world.idle[l] || !load.known || !first() || fed() || copper.same(a, b) {
        return None;
    }
    if let Some(line) = flows.lines.iter().find(|line| line.has(w, l)).filter(|_| line::only_so(world, load)) {
        return Some(line::told(world, line, l));
    }
    let ratings = || w.loads.iter().filter(|o| same_pins(&o.pins, &load.pins)).filter_map(|o| o.volts);
    let (least, top) = ratings().fold((f64::INFINITY, 0.0f64), |v, r| (v.0.min(r.0), v.1.max(r.borne().1)));
    // Volts come to it where one way leads from it to each side of a source, by loads, resistors and other sources.
    let net = |p: Pin| copper.net(p);
    let two = |pins: &[Pin]| if let &[p, q] = pins { Some([p, q]) } else { None };
    let beside = w.loads.iter().enumerate().filter(|(o, other)| !world.idle[*o] && !same_pins(&other.pins, &load.pins));
    let mut links: Vec<(usize, usize, Option<usize>)> = copper.ohms.iter().map(|&(a, b, _)| (net(a), net(b), None)).collect();
    links.extend(beside.flat_map(|(o, l)| l.pins.iter().enumerate().flat_map(move |(k, &p)| l.pins[..k].iter().map(move |&q| (net(p), net(q), Some(o))))));
    // (Where nothing else ever brings it to a source, that is how it is meant to run, or it is a mistake; of three phases, between any two.)
    let only = std::cell::LazyCell::new(|| line::only_so(world, load));
    let pairs = |s: usize| match w.sources[s].pins[..] {
        [p, q, r] if *only => vec![[p, q], [q, r], [r, p]],
        _ => two(&w.sources[s].pins).into_iter().collect(),
    };
    let sources: Vec<[Pin; 2]> = (0..w.sources.len()).filter(|&s| world.gives(s)).flat_map(pairs).collect();
    links.extend(sources.iter().map(|s| (net(s[0]), net(s[1]), None)));
    let bare: Vec<(usize, usize)> = links.iter().map(|l| (l.0, l.1)).collect();
    // The loads on the shortest way from a pin to one side of a source that does not go by its other side, and the first source pin on it.
    let by = |from: Pin, to: Pin, not: Pin| -> Option<(Vec<usize>, Pin)> {
        let first = |at: usize| sources.iter().flatten().copied().find(|&s| net(s) == at);
        let (mut next, mut seen) = (std::collections::VecDeque::from([(net(from), vec![], first(net(from)))]), HashSet::from([net(from), net(not)]));
        while let Some((at, by, on)) = next.pop_front() {
            if at == net(to) {
                return Some((by, on.unwrap_or(to)));
            }
            for &(p, q, o) in links.iter().filter(|l| l.0 == at || l.1 == at) {
                let to = if p == at { q } else { p };
                if seen.insert(to) {
                    next.push_back((to, by.iter().copied().chain(o).collect(), on.or_else(|| first(to))));
                }
            }
        }
        None
    };
    let ways = sources.iter().filter(|s| two_ways(&bare, [net(a), net(b)], s.map(net))).flat_map(|&[p, q]| [[p, q], [q, p]]);
    let ends = ways.filter_map(|[p, q]| Some([(a, by(a, p, q)?), (b, by(b, q, p)?)])).min_by_key(|[x, y]| x.1.0.len() + y.1.0.len())?;
    let mut others: Vec<usize> = ends.iter().flat_map(|(_, (by, _))| by.iter().copied()).collect();
    others.sort_unstable();
    others.dedup();
    if others.is_empty() || top == 0.0 {
        return None;
    }
    let part = |l: &Load| if w.part(l.pins[0]) == w.part(a) { w.names(&l.pins) } else { w.part(l.pins[0]).to_string() };
    let of = |by: &[usize]| by.iter().map(|&o| part(&w.loads[o])).collect::<Vec<_>>().join(" and ");
    let cut: Vec<&str> = ends.iter().filter(|(_, (by, _))| !by.is_empty()).map(|(p, _)| w.name(*p)).collect();
    let (is, at) = (if cut.len() > 1 { "are" } else { "is" }, if world.how.is_empty() { "As it runs".into() } else { format!("With {}", world.how.join(", then ")) });
    let mine = if others.iter().any(|&o| w.part(w.loads[o].pins[0]) == w.part(a)) { w.names(&load.pins) } else { w.part(a).to_string() };
    let begins = format!("{at}, {} {is} cut off from its supply. {mine} then sits in line with {}", cut.join(" and "), of(&others));
    let ways = ends
        .iter()
        .map(|(p, (by, s))| if by.is_empty() { format!("{} is on {}", w.name(*p), w.name(*s)) } else { format!("{} reaches {} only through {}", w.name(*p), w.name(*s), of(by)) });
    let ways = ways.collect::<Vec<_>>().join("; ");
    let takes = ratings().map(|v| if v.0 == v.1 { n(v.0) } else { format!("{} to {}", n(v.0), n(v.1)) }).collect::<Vec<_>>().join(" or ");
    if *only {
        return Some(line::beside(world, l, &mine, &of(&others), &ways));
    }
    let says = |held: Verdict, gets: String| {
        let to = "join the shared wire ahead of what opens there, or let that cut both sides of each";
        let mut f = change(fact("power", w.names(&load.pins), held, format!("{begins}{gets} It takes {takes} V")), to);
        if held == NOT_SAID {
            let silent = others.iter().map(|&o| &w.loads[o]).chain([load]).filter(|l| l.amps.is_none());
            f.lacks = silent.map(|l| lack(Whose::Measured, "the current {} draws", &w.names(&l.pins))).collect();
            if f.lacks.is_empty() {
                f.lacks = vec![line::divide(&w.names(&load.pins))];
            }
        }
        f.notes.push(ways.clone());
        Some(f)
    };
    // What is said of each, reckoned as resistances; and what is left for this one if it lets next to nothing through.
    let (Some(said), Some(alone)) = (crate::volts::beside(world, &load.pins, true), crate::volts::beside(world, &load.pins, false)) else {
        return says(NOT_SAID, ". What volts it gets there is not known.".into());
    };
    let back = |v: f64| !load.ac && !load.either_way && v < -0.1 * least;
    let (most, turned) = (said.most.max(alone.most), said.first[0].min(alone.first[0]));
    if said.least > top || back(said.first[1]) {
        let how = if back(said.first[1]) { " the wrong way round" } else { "" };
        let up = if most > said.least + 0.05 { format!(", up to {} V if it draws less than stated", approx_volts(most)) } else { String::new() };
        return says(HANGS, format!(" and gets about {} V{how}{up}.", approx_volts(said.least)));
    }
    if most <= top && !back(turned) {
        return None;
    }
    let up = if most <= top { format!("{} V may reach it the wrong way round", approx_volts(-turned)) } else { format!("{} V may reach it", approx_volts(most)) };
    says(NOT_SAID, format!(". How the volts divide depends on what each draws; up to {up}."))
}

/// `(takes (+ -) 24 V 0.2 A either-way)`, as the part has it.
fn rating(w: &Wiring, l: &Load) -> String {
    let volts = l.volts.map(|v| if v.0 == v.1 { format!(" {} V", n(v.0)) } else { format!(" {} to {} V", n(v.0), n(v.1)) });
    let amps = l.amps.map(|a| format!(" {}", amperes(a)));
    let how = if l.either_way { " either-way" } else { "" };
    format!("(takes {}{}{}{}{how})", w.names(&l.pins), volts.unwrap_or_default(), amps.unwrap_or_default(), if l.ac { " ac" } else { "" })
}

/// Whether a load's own names say which of its two pins is + and which -, `bat+` and `gnd`, and it is no winding of several: those name their ends
/// so and mind no turning.
fn signed(w: &Wiring, load: &Load) -> bool {
    let [plus, minus] = load.pins[..] else { return false };
    let last = |p: Pin| w.name(p).rsplit('/').next().unwrap_or_default().trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase();
    let names = last(plus).ends_with('+') && (last(minus).ends_with('-') || ["gnd", "com", "0v", "ret", "return"].contains(&&*last(minus)));
    let winding = |l: &Load| l.pins.len() == 2 && l.volts.is_none() && w.part(l.pins[0]) == w.part(plus) && !l.pins.iter().any(|p| load.pins.contains(p));
    names && !w.loads.iter().any(winding)
}

/// Swapping leads on a reversing bridge just moves the fault to the other direction.
/// Offer a swap only for a fixed crossed pair with no way to feed it the other way.
pub(crate) fn polarity_change(world: &World, load: &Load, source: &Source) -> &'static str {
    let (wired, ever) = (&world.plan.wired, &world.plan.ever);
    if let ([p, n], [hot, back]) = (&load.pins[..], &source.pins[..])
        && wired.same(*p, *back)
        && wired.same(*n, *hot)
        && !world.w.sources.iter().any(|s| matches!(s.pins[..], [a, b] if ever.same(*p, a) && ever.same(*n, b)))
    {
        return "swap the two wires; or, where it may be fed either way round, as a brushed motor or a heater may, say so on the part, (takes (+ -) 2A either-way)";
    }
    "keep + on + and - on - in every powered state. A polarised part cannot take a reversing output. Limit the drive to one direction or use a part rated for either polarity"
}

/// What comes after it is a line of the wiring.
pub const SAY_SO: &str = ", and say so in the wiring, ";
const SETTLE: &str = "say which volts it is fed, one source of them, and then how its switch is set: no place of it is for all";

/// Settings of a part that nothing says which it stands in, each with what it takes then.
struct Unsaid<'a>(Vec<(&'a [Condition], Vec<&'a Load>)>);

impl<'a> Unsaid<'a> {
    /// Of the ratings of one load. None where nothing of them is a switch's to say, or the wiring says how that stands.
    fn of(w: &Wiring, ratings: &[&'a Load]) -> Option<Unsaid<'a>> {
        let mut all: Vec<(&[Condition], Vec<&Load>)> = vec![];
        for &l in ratings.iter().filter(|l| l.when.iter().any(|c| w.says_set(c).is_none())) {
            match all.iter_mut().find(|(set, _)| *set == &l.when[..]) {
                Some((_, of)) => of.push(l),
                None => all.push((&l.when, vec![l])),
            }
        }
        (!all.is_empty()).then_some(Unsaid(all))
    }

    /// How many places the switch has: one that nothing is said to be taken in is none that suits.
    fn places(&self, w: &Wiring) -> usize {
        let of = |c: &Condition| if let Condition::State { part, state } = c { w.parts.iter().find(|p| p.path == *part && p.states.contains(state)) } else { None };
        self.0.iter().flat_map(|(set, _)| *set).find_map(of).map_or(0, |p| p.states.len()).max(self.0.len())
    }

    /// `90 to 132 V where root/psu is set to "115V", 180 to 264 V where ...`.
    fn takes(&self) -> String {
        let one = |(set, of): &(&[Condition], Vec<&Load>)| format!("{} where {}", volts_of(of), set_so(set));
        self.0.iter().map(one).collect::<Vec<_>>().join(", ")
    }

    /// The part that is set.
    fn part(&self) -> &str {
        self.0.iter().flat_map(|(set, _)| *set).find_map(|c| if let Condition::State { part, .. } = c { Some(&**part) } else { None }).unwrap_or_default()
    }
}

/// `root/psu is set to "115V"`.
fn set_so(set: &[Condition]) -> String {
    let one = |c: &Condition| if let Condition::State { part, state } = c { Some(format!("{part} is set to \"{state}\"")) } else { None };
    set.iter().filter_map(one).collect::<Vec<_>>().join(" and ")
}

/// The same as a wiring says it.
fn said_so(w: &Wiring, set: &[Condition]) -> String {
    let one = |c: &Condition| if let Condition::State { part, state } = c { Some(format!("(state {} \"{state}\")", w.called(part))) } else { None };
    set.iter().filter_map(one).collect::<Vec<_>>().join(" and ")
}

/// Whether there are some of ac and some of dc.
fn both_kinds(ratings: &[&Load]) -> bool {
    ratings.iter().any(|l| l.ac) && ratings.iter().any(|l| !l.ac)
}

/// The volts of ratings, to read: a range or the one number of each, and of what kind where they are of both.
pub fn volts_of(ratings: &[&Load]) -> String {
    let both = both_kinds(ratings);
    let one = |l: &&Load| {
        let v = l.volts?;
        let volts = if v.0 == v.1 { format!("{} V", n(v.0)) } else { format!("{} to {} V", n(v.0), n(v.1)) };
        Some(if both { format!("{volts} {}", if l.ac { "ac" } else { "dc" }) } else { volts })
    };
    ratings.iter().filter_map(one).collect::<Vec<_>>().join(" or ")
}

/// Which pin is which, of a part that takes power.
const PINS: &str = "which of the pins of {} is which";

/// What marks too little through a resistor: the least volts it runs by.
const TRICKLE: &str = "least";

/// Too few volts, which another way beside it could bring.
pub fn too_little(f: &Fact) -> bool {
    trickles(f) || f.about.what == "power" && f.margin.is_some_and(|m| m < 0.0)
}

pub fn trickles(f: &Fact) -> bool {
    f.held == Some(Verdict::No) && f.terms.iter().any(|t| t.0 == TRICKLE)
}

/// A trickle while a contact is open is how a line is watched. It is a fault of a load that no state feeds otherwise.
pub fn but_trickles<T>(found: &mut Vec<(T, Fact)>) {
    if found.iter().any(|(_, f)| f.about.what == "power" && !trickles(f)) {
        found.retain(|(_, f)| !trickles(f));
    }
}

/// Whether pins come in the other sense of rotation: of two, swapped; of three, any two swapped, and not all moved on by one.
fn other_way(order: &[usize]) -> bool {
    let swaps: usize = (0..order.len()).map(|i| order[..i].iter().filter(|&&k| k > order[i]).count()).sum();
    swaps % 2 == 1
}

fn on_typical<'a>(answer: &mut Fact, on: impl Iterator<Item = &'a String>) {
    let on = on.map(String::as_str).collect::<Vec<_>>().join(", ");
    if on.is_empty() {
        return;
    }
    if answer.held == Some(Verdict::No) {
        answer.held = Some(HANGS);
        answer.strength = None;
        answer.notes[0] = format!("a fault, unless the actual draw differs from typical: {}", answer.notes[0]);
    }
    answer.notes[0].push_str(&format!(", based on {on}"));
}

/// A current flowing back through a shared return can lift the voltage at this load.
/// Keep any fault already found when checking the load on its own.
#[allow(clippy::too_many_arguments)]
fn raised(world: &World, name: &str, f: &Feed, drop: &Loss, from: &str, given: Volts, wants: Volts, mut answer: Fact) -> Fact {
    // Of each volt the source gives, what comes to a tap between resistors.
    let part = if f.through_ohms { f.at_tap(world, Volts::of(1.)).1 } else { 1. };
    let (supply, given) = (given.1, Volts(given.0 * part, given.1 * part));
    let (bears, load) = (wants.borne(), &world.w.loads[f.load().expect("a load is fed")]);
    // A coil or a heater always draws, and loses some of it on its own way.
    let always = load.amps.filter(|_| matches!(load.load, Some(crate::LoadKind::Resistive | crate::LoadKind::Coil)));
    let keeps = always.map_or(1., |amps| wants.1 / (wants.1 + amps * f.resistance(world)));
    let most = (given.1 + drop.rise) * keeps;
    let asks = !crate::at_most(most + drop.unsaid * keeps, bears.1);
    // Neither a fault nor cleared: how much of it there is when this load draws nothing, nobody can tell.
    let beside = drop.tied + if asks { 0. } else { drop.unsaid };
    let left = (drop.tied > 0. && crate::at_most(given.1, bears.1) && !crate::at_most(most + beside * keeps, bears.1))
        .then(|| format!("whether the draw of {}, which may go with this load's own, can lift this over {} V through the shared return", drop.tied_by.join(" and "), n(bears.1)));
    let why = drop.unsaid_by.iter().map(|u| &*u.why).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", and ");
    if crate::at_most(most, bears.1) {
        if answer.held == Some(NO_FAULT) && asks {
            let says = format!("the shared return carries another current in the opposite direction, which may lift this over {} V: {why}", n(bears.1));
            answer = lacking("power", name, drop.unsaid_by.iter().map(|u| u.lack.clone()).collect::<BTreeSet<_>>(), says);
        } else if asks {
            answer.left_out.push(format!("whether another current in the shared return can lift this over {} V: {why}", n(bears.1)));
        }
        answer.left_out.extend(left);
        return answer;
    }
    if drop.raised_by.is_empty() {
        // The source alone is already high. Do not attribute it to a draw that nobody stated.
        if drop.unsaid > 0. {
            answer.left_out.push(format!("how much further the shared return can raise the voltage: {why}"));
        }
        answer.left_out.extend(left);
        return answer;
    }
    // Compare before formatting. Even a 0.4 V rise can disappear when displayed above 100 V.
    let least = given.1 - drop.worst;
    let (show, rating) = crate::voltage_words([most, least].into_iter(), [bears.1, supply].into_iter());
    // Those that add the most. A machine's other rail may have a dozen small loads.
    let by = match &drop.raised_by[..] {
        [first, second, rest @ ..] if !rest.is_empty() => format!("{first}, {second} and less from {} more", rest.len()),
        few => few.join(" and "),
    };
    let little = if always.is_some() { "" } else { " while it draws little" };
    let more = if n(most) == n(most + drop.unsaid * keeps) { String::new() } else { format!(", and more may reach it: {why}") };
    let up = format!("up to {} V reach it{little} because the shared return carries {by} in the opposite direction{more}", show(most));
    // Include the resistance of the common lead. Never round a proposed upper limit up, nor propose one that leaves too little at full draw,
    // with the others off.
    let ceiling = ((bears.1 / keeps - drop.possible_rise()) / part * 1000.).floor() / 1000.;
    let source = (ceiling * part - drop.worst - drop.relief >= bears.0).then(|| format!("a source of at most {ceiling} V at these currents"));
    if answer.held == Some(Verdict::No) || !crate::at_most(given.1, bears.1) {
        // (What suits a lamp behind its resistor needs no lower source.)
        let to = source.filter(|_| answer.held != Some(NO_FAULT) && !crate::at_most(given.1, bears.1)).map_or(String::new(), |source| format!(". That leaves room for {source}"));
        answer.notes.push(up + &to);
        answer.left_out.extend(left);
        return answer;
    }
    let source = source.map_or(String::new(), |source| format!(". Another option is {source}"));
    // (A return of its own for the others is no way out where they are one inside a part, as the grounds of a board.)
    let to = format!("run two wires of its own from this load to the part that gives {from}, or reduce the shared resistance{source}");
    let says = format!("{up}. {from} gives {} V and the load takes at most {} V", show(supply), rating(bears.1));
    let mut high = if drop.tied > 0. || crate::at_most(least, bears.1) {
        let when = if always.is_some() { "the other loads draw less" } else { "this load always draws enough to stay in range or the others draw less" };
        change(fact("power", name, HANGS, format!("a fault, unless {when}. {says}")), to)
    } else {
        change(fact("power", name, Verdict::No, format!("{} V reach it with all at full draw, and {says}", show(least))), to)
    };
    on_typical(&mut high, drop.typical.union(&drop.raised_typical).filter(|&on| !f.through_ohms || f.typical.as_ref() != Some(on)));
    if answer.held != Some(NO_FAULT) {
        high.notes.append(&mut answer.notes);
    }
    high.left_out.extend(left);
    (high.value, high.unit, high.margin) = (Some(most), "V".into(), Some(bears.1 - most));
    high
}

#[allow(clippy::too_many_arguments)]
fn at_volts(world: &World, name: &str, f: &Feed, flows: &Flows, drop: &Loss, from: &str, given: Volts, wants: Volts) -> Fact {
    let bears = wants.borne();
    let takes = if wants.0 == wants.1 { format!("{} V, 90 to 110 % (IEC 60204-1, 4.3)", n(wants.0)) } else { format!("{} to {} V", n(wants.0), n(wants.1)) };
    let no = |says: String, to: String| change(fact("power", name, Verdict::No, says), to);
    // A ceiling at the load is not a ceiling at the source when return current can lift the load.
    // Only `raised` knows whether a lower source would still be enough at full draw.
    let source = || {
        if drop.possible_rise() > 0. { "a supply that stays in range at the load with the other loads on and off".into() } else { format!("a source of at most {} V", n(bears.1)) }
    };
    if f.through_ohms {
        let given = f.at_tap(world, given);
        // A resistor in its way sets the point it works at: near what a plain resistance would do, or what a lamp that keeps its volts
        // would. It is a fault where it is one for both.
        let load = &world.w.loads[f.load().expect("a load is fed")];
        // The volts lost in a resistor go with what is drawn: while the load draws little, all that is given reaches it. (A coil or a heater always
        // draws.)
        let always = matches!(load.load, Some(crate::LoadKind::Resistive | crate::LoadKind::Coil));
        let idle = !always && !crate::at_most(given.1, bears.1);
        let (ohms, Some(amps)) = (f.resistance(world), load.amps.as_ref()) else {
            let high = if idle { format!(". While that is little, up to {} V from {from} reach it, and it takes {takes}", n(given.1)) } else { String::new() };
            let says = format!("it is fed through a resistor, and nothing says what it draws{high}");
            return lacking("power", name, [lack(Whose::Measured, "the current {} draws", name)], says);
        };
        if !f.ohms_known(world.w) {
            return lacking(
                "power",
                name,
                [lack(Whose::Design, "the size and length of the wires beside the resistors of {}", name)],
                "it is fed through resistors, and nothing says how what it draws divides between them: a wire beside them says no size or no length",
            );
        }
        let mid = 0.5 * (wants.0 + wants.1);
        let plain = |volts: f64| volts * (mid / amps) / (mid / amps + ohms);
        let through = |volts: f64| (volts - mid) / ohms;
        let overdriven = crate::flow::overdriven(given.1, wants, *amps, ohms);
        // Even at the least volts it runs by, hardly a tenth of its amps come through.
        let trickle = plain(given.1) < bears.0 && (given.1 - bears.0) / ohms < 0.1 * amps;
        if let Some(&Volts(low, high)) = f.load().and_then(|l| flows.divided.get(&l)) {
            let span = if n(low) == n(high) { n(low) } else { format!("{} to {}", n(low), n(high)) };
            let says = format!("through {} ohm from {from} it gets {span} V at the rated values. It takes {takes}", n(ohms));
            let under = !crate::at_most(bears.0, high);
            if under || !crate::at_most(low, bears.1) {
                if wants.0 == wants.1 && !overdriven && !trickle {
                    return change(
                        fact("power", name, HANGS, format!("a fault, unless its working range includes that voltage: {says}")),
                        "check the maker's working voltage range",
                    );
                }
                let mut answer = no(says, "choose the series resistance for the load's working voltage".into());
                if under {
                    answer.terms.push((TRICKLE.into(), bears.0));
                }
                return answer;
            }
            if !crate::at_most(bears.0, low) || !crate::at_most(high, bears.1) {
                return lacking("power", name, [lack(Whose::Measured, "the voltage across {} under load", name)], says);
            }
            return fact("power", name, NO_FAULT, says);
        }
        // One figure, behind a resistor that by itself holds the current to its rating, is how a lamp is said.
        let source = source();
        let peak = given.1 + drop.possible_rise();
        let held = through(peak) <= 1.1 * amps;
        let resistor = |e: &Edge| matches!(e, Edge::Join(i) if matches!(world.w.joins[*i].how, How::Ohms(_)));
        // A divider's unloaded voltage and resistance both change with the replacement.
        let limit = if f.shares.iter().any(|(edge, share)| resistor(edge) && share.how != Split::Whole) {
            "recalculate the peak load current with the new resistor in the full circuit".into()
        } else if *amps > 0.0 && peak.is_finite() && peak > wants.0 {
            // Current peaks at the lowest forward voltage. Never round a minimum down.
            let minimum = ((peak - wants.0) / amps * 1000.).ceil() / 1000.;
            let resistor = format!("a resistor of {minimum} ohm or more");
            if always { resistor } else { format!("if current drives it, as it does an LED, {resistor}. Otherwise use {source}") }
        } else {
            source.clone()
        };
        // A nominal lamp can suit its own supply and still be overdriven by the other rail.
        if idle && !trickle && wants.0 == wants.1 && !held && through(given.1) <= 1.1 * amps {
            if !peak.is_finite() {
                return change(
                    fact("power", name, HANGS, "a fault unless the shared return keeps the current within its rating"),
                    "bound the opposing current before sizing the resistor",
                );
            }
            let says = format!(
                "a fault, unless the opposing current in the shared return stays low enough. At {} V, {} ohm can pass {} and it takes {}",
                n(peak),
                n(ohms),
                amperes(through(peak)),
                amperes(*amps)
            );
            return change(fact("power", name, HANGS, says), limit);
        }
        if idle && !trickle && (wants.0 != wants.1 || !held && !overdriven) {
            // (`lost` reckons an overdriven load as a short.)
            let full = given.1 - if overdriven { amps * ohms } else { drop.worst };
            let sure = !crate::at_most(full, bears.1);
            let most = f.most.as_ref().map(|m| m.peak).or(f.amps.as_ref().ok().map(|a| a.1)).unwrap_or(*amps);
            let others = f.shares.iter().any(|(e, mine)| resistor(e) && flows.on[e].iter().filter(|(_, o)| o.part * mine.part > 0.).count() > 1);
            let still = if sure { "still " } else { "" };
            let at = if overdriven {
                "at its own full draw"
            } else if others {
                "with all on that resistance at full draw"
            } else {
                "at full draw"
            };
            let at_full = if full > 0.0 { format!(", {still}{} V {at}", n(full)) } else { String::new() };
            let says = format!("up to {} V from {from} come through {} ohm while it draws little{at_full}, and it takes {takes}", n(given.1), n(ohms));
            // Its own draw may not be enough, where that of others on the same resistor is.
            let together = others && !sure && !crate::at_most(given.1 - most * ohms, bears.1);
            let who = if together { "the loads that share its resistance together" } else { "it" };
            let mut answer = if sure {
                no(says, limit)
            } else {
                let led = if held { "current drives it, as it does an LED, or " } else { "" };
                let says = format!("a fault, unless {led}{who} always draw{} enough to keep its volts down: {says}", if together { "" } else { "s" });
                let to = if held { format!("for a current-driven load only, omit volts from (takes ...). Otherwise use {source}") } else { limit };
                change(fact("power", name, HANGS, says), to)
            };
            if let Some((why, _)) = drop.shortfall(name, given.0, bears.0).filter(|_| !overdriven && given.0 <= bears.1) {
                answer.notes.push(format!("it may also get less than {} V: {why}", n(bears.0)));
            }
            // (Overdriven, it is judged by its own draw alone.)
            on_typical(&mut answer, drop.typical.iter().chain(&drop.typical_peaks).filter(|&on| !overdriven && f.typical.as_ref() != Some(on)));
            (answer.value, answer.unit) = (Some(given.1), "V".into());
            return answer;
        }
        if overdriven {
            return no(format!("{from} drives {} through {} ohm in its way, and it takes {}", amperes(through(given.1)), n(ohms), amperes(*amps)), limit);
        }
        if trickle {
            let mut f = no(
                format!("{} ohm in its way leave it {} V of {from}'s {} V, and it takes {takes}", n(ohms), n(plain(given.1)), n(given.1)),
                if idle { format!("take the resistor out of its way, and give it {source}") } else { "take the resistor out of its way".into() },
            );
            f.terms = vec![(TRICKLE.into(), bears.0)];
            return f;
        }
        if given.0 <= bears.1
            && let Some((why, lacks)) = drop.shortfall(name, given.0, bears.0)
        {
            let mut answer = lacking("power", name, lacks, format!("it may get less than {} V: {why}", n(bears.0)));
            // (Its own running draw is named where every answer of it is.)
            on_typical(&mut answer, drop.typical.iter().chain(&drop.typical_peaks).filter(|&on| f.typical.as_ref() != Some(on)));
            return answer;
        }
        if f.load().is_some_and(|l| world.w.loads[l].load == Some(crate::LoadKind::Resistive)) {
            return lacking("power", name, [lack(Whose::Measured, "the voltage across {} under load", name)], "the voltage across this load through its resistor is not known");
        }
        let lamp = if idle {
            format!(". That suits a load that current drives, as an LED. Any other gets up to {} V while it draws little, and it takes {takes}", n(given.1))
        } else {
            String::new()
        };
        return fact("power", name, NO_FAULT, format!("{from} feeds it through {} ohm{lamp}", n(ohms)));
    }
    if given.1 > bears.1 * (1.0 + 1e-9) {
        let f = no(format!("{from} gives {} V, and it takes {takes}", n(given.1)), source());
        // (Told before what is too little in another state.)
        return Fact { value: Some(given.1), unit: "V".into(), ..f };
    }
    // Lost for certain, whatever the loads whose typical draw alone is stated take.
    let independent = given.1 - drop.firm < bears.0 * (1.0 - 1e-9);
    let lost = if independent { drop.firm } else { drop.least };
    let has = given.0 - lost;
    // This is an upper bound on what arrives at the low supply voltage.
    // The high end of the source range was checked separately above.
    let reaches = || {
        if given.0 == given.1 {
            format!("{} V of {from} reach it", n(has))
        } else {
            format!("at the low end of {from}'s {} to {} V range, {} V reach it", n(given.0), n(given.1), n(has))
        }
    };
    let mut answer = if given.1 - lost < bears.0 * (1.0 - 1e-9) {
        let to = if given.1 < bears.0 { "a source of its volts".into() } else { format!("thicker or shorter wires: {} V are lost on the way", n(lost)) };
        no(format!("{} V of {from}'s {} V reach it, and it takes {takes}", n(given.1 - lost), n(given.1)), to)
    } else if given.0 != given.1 && !crate::at_most(bears.0, has) {
        let says = format!("it needs {} V at its pins. With a supply cut-off of {} V at {from}, it can stop early: at most {} V reach it there", n(bears.0), n(given.0), n(has));
        change(fact("power", name, HANGS, says), "set the cut-off high enough to cover the minimum plus wire loss, or regulate the supply")
    } else if let Some((why, lacks)) = drop.shortfall(name, given.0, bears.0) {
        lacking("power", name, lacks, format!("{} at the most, and {why}", reaches()))
    } else {
        let when = if !drop.unknown.is_empty() || drop.least != drop.cold { "at the most" } else { "with everything on it running and the copper at 20 degC" };
        fact("power", name, NO_FAULT, format!("{} {when}, and it takes {takes}", reaches()))
    };
    if !independent {
        // A fault rests on the running draws alone, every other answer on the peaks too.
        let peaks = drop.typical_peaks.iter().filter(|_| answer.held != Some(Verdict::No)).collect::<Vec<_>>();
        on_typical(&mut answer, drop.typical.iter().chain(peaks));
    } else {
        answer.notes.extend(drop.bounded.iter().map(|load| format!("unless {load} draws more than its supply gives")));
    }
    // How far off it is, so that of several states the worst is told.
    (answer.value, answer.unit) = (Some(has), "V".into());
    answer.margin = Some((has - bears.0).min(bears.1 - given.1));
    answer
}

/// The volts lost on the way to a load, where all of it is known.
pub fn reaches(world: &World, f: &Feed, flows: &Flows) -> Option<f64> {
    let drop = lost(world, f, flows);
    drop.unknown.is_empty().then_some(drop.cold)
}

struct Loss {
    least: f64,
    /// The least without the loads whose typical draw alone is stated.
    firm: f64,
    cold: f64,
    worst: f64,
    /// What of the loss in `worst` the currents that run against it make up for.
    relief: f64,
    unknown: Vec<NotSaid>,
    typical: BTreeSet<String>,
    /// Those of them that `firm` lets run against it by no more than what feeds them gives.
    bounded: BTreeSet<String>,
    /// The typical peaks `worst` allows for.
    typical_peaks: BTreeSet<String>,
    /// The most that others can add to the volts of a dc load that draws nothing, by what draws of whom, the most first, and the typical figures in that.
    rise: f64,
    raised_by: Vec<String>,
    raised_typical: BTreeSet<String>,
    /// The most that draws nobody states could add, by what their supplies give and the resistors in their way let through.
    unsaid: f64,
    unsaid_by: Vec<NotSaid>,
    /// The most that could be added by what goes up and down with its own draw, and whose that is.
    tied: f64,
    tied_by: Vec<String>,
}

impl Loss {
    fn possible_rise(&self) -> f64 {
        self.rise + self.unsaid + self.tied
    }

    /// Why less than it needs may be left of the supply's volts, and the figures that lacks.
    fn shortfall(&self, name: &str, supply: f64, needs: f64) -> Option<(String, Vec<Lack>)> {
        let left = supply - self.worst;
        if left >= needs {
            return None;
        }
        // The source allowance bounds a missing draw. It is not a prediction of the load voltage.
        if let Some(why) = self.unknown.last() {
            let mut lacks: Vec<_> = self.unknown.iter().map(|u| u.lack.clone()).collect();
            lacks.sort();
            lacks.dedup();
            return Some((why.why.clone(), lacks));
        }
        let says = format!(
            "with warm copper, allowing for one load at its peak where stated, the estimate is {} V. It needs {} V. Check how hot the wires run under load",
            n(left),
            n(needs)
        );
        Some((says, vec![lack(Whose::Measured, "how hot the wires to {} run with a load at its peak", name)]))
    }
}

/// What of a wire nobody can tell the ohms of. Its length is known once it is laid.
fn no_ohms(core: &crate::Core, wire: String) -> NotSaid {
    let sized = core.size.is_some() || core.ohm_per_m.is_some();
    let (is_not, figure) = match core.length_mm {
        Some(_) => ("its make says no size".into(), "the size of wire {}"),
        None => {
            // (`root/loom/laid/m-l` is what is asked of wire `root/loom/m-l`.)
            let laid = core.wire.rsplit_once('/').map_or(String::new(), |(of, name)| format!(": wiring:{of}/laid/{name} says why"));
            let size = if sized { "" } else { "its make says no size, and " };
            (format!("{size}it is not laid, so how long it is nobody knows{laid}"), if sized { "the length of wire {}, once it is laid" } else { "the size and length of wire {}" })
        }
    };
    NotSaid { why: format!("the ohms of wire {wire} are not known: {is_not}"), lack: lack(Whose::Design, figure, &wire) }
}

/// The draws, of the `feeds`, that power comes to this one by: the input its source names in `(when (powered ...))`, what feeds that input, and so
/// on. Another input of that part goes its own way. A source that names none may live on any of them.
pub fn upstream(world: &World, flows: &Flows, f: &Feed) -> BTreeSet<usize> {
    let (w, mut all) = (world.w, BTreeSet::new());
    let mut next = vec![f];
    while let Some(f) = next.pop() {
        for &(s, _) in &f.by {
            for source in world.row(s).map_or(&[s][..], |r| &r.of).iter().map(|&s| &w.sources[s]) {
                let named = |l: usize| source.when.iter().any(|c| matches!(c, Condition::Powered(pins) if same_pins(pins, &w.loads[l].pins)));
                let any = !(0..w.loads.len()).any(named);
                let input = |l: usize| if any { w.part(w.loads[l].pins[0]) == w.part(source.pins[0]) } else { named(l) };
                for (g, feed) in flows.feeds.iter().enumerate() {
                    let is = match feed.draw {
                        Draw::Load(l) => input(l),
                        Draw::Line(_) => flows.lines.iter().any(|line| line.feed == g && line.of.iter().any(|o| input(o.0))),
                        Draw::Ohms(_) => false,
                    };
                    if is && all.insert(g) {
                        next.push(feed);
                    }
                }
            }
        }
    }
    all
}

/// By Tellegen, each edge contributes its drop times the share of this load going that way.
/// Keep the cold running figure for a definite fault. For clearance use warm copper and add
/// the largest single load's increase, summed over its whole path including shared returns.
fn lost(world: &World, f: &Feed, flows: &Flows) -> Loss {
    let w = world.w;
    let mut drop = Loss {
        least: 0.,
        firm: 0.,
        cold: 0.,
        worst: 0.,
        relief: 0.,
        unknown: vec![],
        typical: BTreeSet::new(),
        bounded: BTreeSet::new(),
        typical_peaks: BTreeSet::new(),
        rise: 0.,
        raised_by: vec![],
        raised_typical: BTreeSet::new(),
        unsaid: 0.,
        unsaid_by: vec![],
        tied: 0.,
        tied_by: vec![],
    };
    // The most volts that one ampere of each other draw adds to this load.
    let mut against = BTreeMap::<usize, f64>::new();
    let dc = |f: &Feed| !f.by.is_empty() && f.by.iter().all(|&(s, _)| !world.source(s).ac && world.source(s).pins.len() == 2);
    let mut rises = BTreeMap::<usize, f64>::new();
    for (&e, mine) in &f.shares {
        let (cold, hot) = match e {
            Edge::Join(i) => match w.joins[i].how {
                How::Ohms(r) => (r, r),
                _ => continue,
            },
            Edge::Source(..) => continue,
            Edge::Core(i) => {
                let Some(pair) = copper::ohms(&w.cores[i]) else {
                    let wire = w.core_name(i);
                    drop.unknown.push(no_ohms(&w.cores[i], wire));
                    drop.worst = f64::INFINITY;
                    continue;
                };
                pair
            }
        };
        let wave = mine.wave();
        let along = |other: &crate::flow::Share| {
            let v = other.wave();
            wave[0] * v[0] + wave[1] * v[1]
        };
        let mut running = 0.;
        let mut peaks = Vec::new();
        let mut unbounded = false;
        for (g, share) in &flows.on[&e] {
            let along = along(share);
            let feed = &flows.feeds[*g];
            if share.how != crate::flow::Split::Unknown && mine.how != crate::flow::Split::Unknown {
                *against.entry(*g).or_default() -= along * if along < 0. { hot } else { cold };
            }
            let (amps, peak) = match feed.least() {
                Ok(pair) => pair,
                Err(why) if along > 0. => {
                    drop.unknown.extend_from_slice(why);
                    if let Some(peak) = feed.peak.and_then(|p| p.most) {
                        running += hot * along * peak;
                        drop.typical_peaks.extend(feed.typical_peak.clone());
                    } else {
                        unbounded = true;
                    }
                    continue;
                }
                Err(why) => {
                    if along < 0. {
                        drop.least = f64::NEG_INFINITY;
                        drop.firm = f64::NEG_INFINITY;
                        drop.unknown.extend_from_slice(why);
                    }
                    continue;
                }
            };
            if share.how == crate::flow::Split::Unknown || mine.how == crate::flow::Split::Unknown {
                continue;
            }
            let (run, top) = feed.most.as_ref().map_or((amps, peak), |m| (m.running, m.peak));
            if run != amps && along != 0. {
                drop.unknown.extend(feed.most.as_ref().map(|m| m.why.clone()));
            }
            // Opposing currents reduce the drop. Do not count on their increase.
            let least = if along < 0. { run } else { amps };
            let high = if along < 0. { cold } else { hot };
            drop.cold += cold * along * least;
            let surely = if along < 0. { hot } else { cold } * along * least;
            drop.least += surely;
            if let Some(on) = &feed.typical {
                // It may draw less, or more where it runs against this one: no more than its stated peak, or than comes of what feeds it.
                if along < 0. {
                    let peak = feed.load().map(|l| &w.loads[l]).and_then(|l| l.peak.filter(|_| !l.typical_peak));
                    if hot > 0. && peak.is_none() {
                        drop.bounded.insert(crate::current::drawer(w, feed.draw));
                    }
                    let comes = || feed.by.iter().map(|&(s, _)| world.source(s).at_most()).sum::<f64>();
                    if hot > 0. {
                        drop.firm += hot * along * peak.unwrap_or_else(comes);
                    }
                }
                if along != 0. {
                    drop.typical.insert(on.clone());
                }
            } else {
                drop.firm += surely;
            }
            running += high * along * if along < 0. { amps } else { run };
            // (Resistors across a supply always draw.)
            drop.relief -= if matches!(feed.draw, Draw::Ohms(_)) { 0. } else { cold * along.min(0.) * amps };
            if top > run && along > 0. {
                peaks.push((*g, hot * along * (top - run)));
                drop.typical_peaks.extend(feed.typical_peak.clone());
            }
        }
        // An unknown draw can load a common trunk up to its supply, not the private
        // wires of a different load. A battery string is one source here.
        let known = running;
        if unbounded {
            let mut part = BTreeMap::<usize, f64>::new();
            for (g, share) in &flows.on[&e] {
                let scale = along(share);
                if scale > 0. {
                    for &(source, _) in &flows.feeds[*g].by {
                        let most = part.entry(source).or_default();
                        *most = most.max(scale);
                    }
                }
            }
            let all = part.into_iter().map(|(s, scale)| scale * world.source(s).at_most()).sum::<f64>();
            running = running.max(hot * all);
        }
        // Only the part of a peak beyond the allowance on this edge adds to it.
        for (g, extra) in peaks {
            *rises.entry(g).or_default() += (known + extra - running).max(0.);
        }
        drop.worst += running;
    }
    let mut raise: Vec<(f64, f64, f64, String)> = vec![];
    let mut unsaid = BTreeMap::<usize, (f64, f64)>::new();
    let above = if against.values().any(|&volts| volts > 1e-9) { upstream(world, flows, f) } else { BTreeSet::new() };
    for (g, volts) in against.into_iter().filter(|&(g, volts)| volts > 1e-9 && dc(f) && dc(&flows.feeds[g])) {
        let feed = &flows.feeds[g];
        let known = match (&feed.amps, &feed.most, feed.peak.and_then(|p| p.most)) {
            (Ok(_), Some(most), _) => Some((most.running, most.peak)),
            (Ok(pair), ..) => Some(*pair),
            (_, _, Some(peak)) => Some((peak, peak)),
            _ => None,
        };
        let bound = || feed.by.iter().map(|&(s, _)| world.source(s).at_most()).sum::<f64>().min(feed.most.as_ref().map_or(f64::INFINITY, |m| m.peak));
        let most = volts * known.map_or_else(bound, |k| k.1);
        // What a converter takes goes by what is on it: with the one idle the other is no longer at its full draw.
        if above.contains(&g) || upstream(world, flows, feed).iter().any(|&up| std::ptr::eq(&flows.feeds[up], f)) {
            if most > 0. {
                drop.tied += most;
                drop.tied_by.push(crate::current::drawer(w, feed.draw));
            }
            continue;
        }
        let Some((run, peak)) = known else {
            for &(s, _) in &feed.by {
                let (highest, all) = unsaid.entry(s).or_default();
                (*highest, *all) = (volts.max(*highest), *all + most);
            }
            drop.unsaid_by.extend(feed.amps.as_ref().err().into_iter().flatten().cloned());
            continue;
        };
        if peak <= 0. {
            continue;
        }
        raise.push((volts, run, peak, crate::current::drawer(w, feed.draw)));
        drop.raised_typical.extend(feed.typical.iter().chain(&feed.typical_peak).cloned());
    }
    // All that nobody states is together no more than its supply gives.
    drop.unsaid = unsaid.into_iter().map(|(s, (volts, all))| all.min(volts * world.source(s).at_most())).sum();
    raise.sort_by(|a, b| a.3.cmp(&b.3));
    // One of them at its peak, as for what is lost.
    if let Some(one) = raise.iter_mut().max_by(|a, b| (a.0 * (a.2 - a.1)).total_cmp(&(b.0 * (b.2 - b.1)))) {
        one.1 = one.2;
    }
    drop.rise = raise.iter().map(|(volts, amps, ..)| volts * amps).sum();
    raise.sort_by(|a, b| (b.0 * b.1).total_cmp(&(a.0 * a.1)).then_with(|| a.3.cmp(&b.3)));
    drop.raised_by = raise.into_iter().filter(|r| r.1 > 0.).map(|(_, amps, _, of)| format!("the {} of {of}", crate::amperes(amps))).collect();
    let phases = if w.loads[f.load().expect("a load is fed")].pins.len() == 3 { 1.0 / 3f64.sqrt() } else { 1.0 };
    drop.least = phases * drop.least.max(0.);
    drop.firm = phases * drop.firm.max(0.);
    drop.cold = phases * drop.cold.max(0.);
    drop.worst = phases * (drop.worst + rises.into_values().fold(0., f64::max));
    drop
}

pub fn earthed(world: &World, path: &str) -> Fact {
    let pins: Vec<Pin> = (0..world.w.pins.len()).filter(|&p| under(world.w.name(p), path)).collect();
    if pins.is_empty() {
        return change(fact("earthed", path, Verdict::No, "it has no pin or frame a wire goes to"), "wire an earth screw on it to the earth bar");
    }
    earth(world, &flows(world), "earthed", path, &pins)
}

/// Of `pins`, where the metal itself is: where it says earth, and where nothing does, a screw nothing more is said of.
pub fn bonds(w: &Wiring, pins: &[Pin]) -> Vec<Pin> {
    let earths: Vec<Pin> = pins.iter().copied().filter(|&p| w.earths.iter().any(|e| e.pin == p)).collect();
    let works = |p: Pin| w.sources.iter().any(|s| s.pins.contains(&p)) || w.loads.iter().any(|l| l.pins.contains(&p)) || w.signals.iter().any(|s| s.pin == p);
    let terminal = |p: Pin| works(p) || w.joins.iter().any(|j| (j.a == p || j.b == p) && w.part(j.a) == w.part(j.b));
    if earths.is_empty() { pins.iter().copied().filter(|&p| !terminal(p)).collect() } else { earths }
}

/// What marks metal that something live is on.
const LIVE: &str = "live";

pub fn is_live(f: &Fact) -> bool {
    f.terms.iter().any(|t| t.0 == LIVE)
}

/// Whether metal lacks its bond through unloaded wires and solid copper, or is live.
fn earth(world: &World, flows: &Flows, what: &str, name: &str, pins: &[Pin]) -> Fact {
    let w = world.w;
    let origins: Vec<Pin> = w.earths.iter().filter(|e| e.origin).map(|e| e.pin).collect();
    let bonds = bonds(w, pins);
    for (s, h) in world.hot() {
        if let Some(&p) = bonds.iter().find(|&&p| world.copper.same(p, h) && on_earth(world, s, h).or(w.sources[s].ac.then_some(p)).is_some()) {
            let way = by(w, &world.copper.way(h, p).unwrap_or_default());
            let f = fact(what, name, Verdict::No, format!("{} is live, and is joined to {} {way}", w.name(h), w.name(p)));
            return Fact { terms: vec![(LIVE.into(), 1.0)], ..change(f, "take the live wire off the earth") };
        }
    }
    if origins.is_empty() {
        let to = "identify the protective earth terminal at the building supply. Use an inlet model that declares it as the earth origin";
        return change(lacking(what, name, [lack(Whose::Design, "where the building's earth comes in", "")], "nothing says where the building's earth comes in"), to);
    }
    // A neutral terminal cannot substitute for PE even when the supply
    // bonds them internally. A PELV star point can have a separate bond.
    let neutrals: HashSet<Pin> =
        w.sources.iter().filter(|s| s.ac && s.pins.len() == 2 && !s.volts.is_some_and(|v| crate::insulated::is_low(v.1, true))).map(|s| s.pins[1]).collect();
    let neutral = |p| neutrals.contains(&p);
    let loaded = |e| flows.on.get(&e).is_some_and(|on| on.iter().any(|(f, _)| !flows.feeds[*f].by.is_empty()));
    let free = world.plan.wired.without(&|e| loaded(e) && crate::current::on_edge(flows, e).known().is_none_or(|(_, peak)| peak > 0.), &neutral);
    if let Some((p, o)) = bonds.iter().find_map(|&p| origins.iter().find(|&&o| free.same(p, o)).map(|&o| (p, o))) {
        let mut f = fact(what, name, NO_FAULT, format!("{} goes to {} {}, past nothing that opens", w.name(p), w.name(o), by(w, &free.way(p, o).unwrap_or_default())));
        f.left_out.push("how good the bond is: its ohms are to be measured (IEC 60204-1, 18.2)".into());
        return f;
    }
    let around = |copper: &Copper| bonds.iter().find_map(|&p| origins.iter().find_map(|&o| copper.way(p, o)));
    // An unknown draw or an uncertain split cannot prove a shared return.
    let possible = world.plan.wired.without(&|e| loaded(e) && crate::current::on_edge(flows, e).surely() > 0., &neutral);
    if let Some(way) = around(&possible) {
        return lacking(
            what,
            name,
            [lack(Whose::Measured, "the load current in the earth path of {}", name)],
            format!("it reaches the building's earth {}, but whether that path also carries load current is unknown", by(w, &way)),
        );
    }
    let (says, to) = match (around(&world.plan.wired), around(&world.plan.ever)) {
        (Some(way), _) if !neutrals.is_empty() && around(&world.plan.wired.without(&|_| false, &neutral)).is_none() => {
            (format!("it reaches the building's earth only {}, through a mains neutral terminal", by(w, &way)), "wire its frame directly to protective earth")
        }
        (Some(way), _) => (format!("it reaches the building's earth only {}, by a wire that carries a supply's current", by(w, &way)), "a wire of its own to the earth bar"),
        (_, Some(way)) => (format!("it reaches the building's earth only {}, which can open", by(w, &way)), "take the earth past what opens"),
        _ => ("no wire joins it to where the building's earth comes in".into(), "wire it to the earth bar"),
    };
    change(fact(what, name, Verdict::No, says), to)
}

/// Whether what is asked with those states set has power left. `looked` is told of each search after a stop.
pub fn unpowered(plan: &Plan, cold: &Tried, path: &str, asked: &[(String, String)], looked: &mut dyn FnMut(&Tried)) -> Fact {
    let w = plan.w;
    const WHAT: &str = "unpowered";
    let loads: Vec<usize> = (0..w.loads.len()).filter(|&l| w.loads[l].pins.iter().all(|&p| under(w.name(p), path))).collect();
    if loads.is_empty() {
        return lacking(WHAT, path, [lack(Whose::Design, "that {} takes power", path)], "nothing says that it takes power");
    }
    if asked.is_empty() {
        return change(lacking(WHAT, path, [lack(Whose::Design, "in which state {} is to be dead", path)], "it is not said in which state"), "(state PART STATE)");
    }
    let sets = |part: &str, state: &str| {
        let mut all = w.loads.iter().chain(&w.otherwise).flat_map(|l| &l.when);
        all.any(|c| matches!(c, Condition::State { part: p, state: s } if p == part && w.one_switch(&(p.clone(), s.clone()), &(part.into(), state.into()))))
    };
    for (part, state) in asked {
        if sets(part, state) {
            let says = format!("\"{state}\" is how a switch of {part} is set before power is on, for the volts it takes: nobody puts it there to stop a machine that runs");
            return change(fact(WHAT, path, NOT_SAID, says), "ask with what is pressed");
        }
        let has: Vec<&str> = plan.switches.iter().filter(|s| s.part == part).flat_map(|s| s.states.iter().copied()).collect();
        if !has.contains(&&**state) {
            let has = if has.is_empty() { "no states".into() } else { format!("the states {}", has.join(", ")) };
            return fact(WHAT, path, NOT_SAID, format!("{part} has {has}, not {state}"));
        }
    }
    // One switch is in one state.
    let of = |(part, state): &(String, String)| plan.switches.iter().position(|s| s.has(part, state));
    if let Some((a, b)) = asked.iter().enumerate().find_map(|(i, b)| asked[..i].iter().find(|a| a.1 != b.1 && of(a) == of(b)).map(|a| (a, b))) {
        return fact(WHAT, path, Verdict::NotAvailable(Unavailable::Empty), format!("it asks for {} {} and {} at once: that is one switch, in one of the two", a.0, a.1, b.1));
    }
    let state = asked.iter().map(|(p, s)| format!("{p} {s}")).collect::<Vec<_>>().join(", ");
    let mut found = vec![];
    for &l in &loads {
        let pins = &w.loads[l].pins;
        let name = w.names(pins);
        let runs = |(_, r): &(usize, &World)| {
            let flows = flows(r);
            let feed = flows.feeds.iter().find(|f| f.load().is_some_and(|o| same_pins(&w.loads[o].pins, pins)));
            feed.is_some_and(|f| !f.by.is_empty() && fed(r, &name, f, &flows).held != Some(Verdict::No))
        };
        // (A machine may run and go round without end, as one with a buzzer. With a switch elsewhere than the wiring fixes it, it is another.)
        let runs: Vec<(usize, &World)> = cold.each().filter(|r| r.1.otherwise().is_none()).filter(runs).collect();
        if runs.is_empty() {
            if cold.states().any(|r| r.otherwise().is_none() && through_others(r, &flows(r), l).is_some()) {
                found.push(lacking(WHAT, path, [line::divide(&name)], format!("{name} can draw through another load, and whether {state} stops it is unknown")));
                continue;
            }
            // Nothing can feed it: that is a fault. Else the state it runs in was not found, and there is nothing to take away.
            let never = never(plan, cold).into_iter().find(|f| f.about.on == name);
            let says = format!("{name} has not the power it runs by in any state tried, so there is nothing for {state} to take away");
            if let Some(pair) = unidentified_ever(plan, pins, false).filter(|_| one_net(plan, pins).is_none()) {
                found.push(lacking(WHAT, path, [poles(w, pair[0])], polarity(w, pair[0])));
                continue;
            }
            found.push(match never.filter(|f| f.held == Some(Verdict::No)) {
                Some(f) => change(fact(WHAT, path, Verdict::No, format!("{says}: {}", f.notes[0])), "see its `power`"),
                None => cold.told(fact(WHAT, path, NO_FAULT, says)),
            });
            continue;
        }
        // First what is pressed alone, from wherever it runs: each a state of its own, by all that the machine remembers. Then each other switch
        // meanwhile. Those with the switches alike go on through the same states, and are looked at in one search.
        let mut alike: BTreeMap<&[usize], Vec<(usize, &World)>> = BTreeMap::new();
        runs.iter().for_each(|r| alike.entry(r.1.state.set()).or_default().push(*r));
        for others in [false, true] {
            let mut of: Vec<(Vec<usize>, Fact)> = vec![];
            for runs in alike.values() {
                let then = plan.then(&runs.iter().map(|r| r.1).collect::<Vec<_>>(), asked, others, cold.by);
                looked(&then);
                // (What comes on and goes off again while it is stopped was on.)
                let mut comes = then.comes(|world| still_live(world, pins).is_some());
                if comes.contains(&NO_FAULT) {
                    let possible = then.comes(|world| unmarked(world, pins).is_some() || possible_backfeed(world, pins));
                    for (held, may) in comes.iter_mut().zip(possible) {
                        if *held == NO_FAULT && may != NO_FAULT {
                            *held = NOT_SAID;
                        }
                    }
                }
                of.extend(runs.iter().zip(comes).map(|((i, run), held)| (vec![*i], fact(WHAT, path, held, run.how.join(", ")))));
            }
            let decided = cold.decide(&mut of, Counts::Once, &[]);
            if !others && (of[decided.0].1.held, decided.1) != (Some(Verdict::No), true) {
                continue;
            }
            // What is told is how it goes on from the one that decides it.
            let run = runs.iter().find(|r| r.0 == of[decided.0].0[0]).expect("it is one of them").1;
            let then = plan.then(&[run], asked, others, cold.by);
            let each = |rest: &World| {
                vec![match still_live(rest, pins) {
                    Some((says, to)) => change(fact(WHAT, path, Verdict::No, format!("with {state}, {says}")), to).with(format!("so it is after: {}", rest.how.join(", then "))),
                    None if let Some(q) = unmarked(rest, pins) => lacking(WHAT, path, [poles(w, q)], format!("with {state}, {}. It may still be live", polarity(w, q))),
                    None if possible_backfeed(rest, pins) => lacking(
                        WHAT,
                        path,
                        [lack(Whose::Measured, "the voltage remaining across {} after the stop", &name)],
                        format!("with {state}, backfeed through other loads or supplies may keep {name} live. Check its voltage over the full supply range"),
                    ),
                    None => then.told(fact(WHAT, path, NO_FAULT, format!("{name} has power as the machine runs, and with {state} no live side of a supply was found on it"))),
                }]
            };
            of[decided.0].1 = then.found(each, |_| Counts::AtAMoment).pop().expect("it was tried from one");
            found.push(cold.conclude(&of, decided));
            break;
        }
    }
    let mut f = worst(found).expect("something was tried");
    if f.held == Some(NO_FAULT) {
        f.left_out.push("a contact that welds, a wire that comes loose, what a capacitor or a turning motor still holds".into());
        f.notes.push("this is no safety certificate: faults were looked for, and nothing here proves that the stop is safe".into());
    }
    f
}

trait With {
    fn with(self, note: String) -> Self;
}

impl With for Fact {
    fn with(mut self, note: String) -> Fact {
        self.notes.push(note);
        self
    }
}

// No direct live wire does not rule out backfeed. A failed voltage solve or a range
// crossing the release threshold must leave the stop open.
fn possible_backfeed(world: &World, pins: &[Pin]) -> bool {
    across(world, pins).is_none_or(|v| v.most > v.least && v.most > 0.1 * working_voltage(world, pins).min(1e9))
}

fn working_voltage(world: &World, pins: &[Pin]) -> f64 {
    world.w.loads.iter().filter(|l| same_pins(&l.pins, pins)).filter_map(|l| l.volts).map(|v| v.0).fold(f64::INFINITY, f64::min)
}

/// What is still live on a load: power, or one side of it. And what to do.
fn still_live(world: &World, pins: &[Pin]) -> Option<(String, &'static str)> {
    let w = world.w;
    let name = w.names(pins);
    // Polarity describes the load, not which pole remains live against earth.
    let hot = world.hot().find_map(|(s, h)| {
        let source = &w.sources[s];
        let reaches = |live| pins.iter().find(|&&p| world.copper.same(p, live)).map(|&p| (s, live, p));
        if !source.ac && source.pins.len() == 2 && bonded(world, h) {
            // The opposite pole is live now. Only permanent copper to earth
            // lets us dismiss the positive itself: a fuse or switch can open.
            let fixed = w.earths.iter().any(|o| o.origin && world.plan.wired.same(o.pin, h));
            reaches(source.pins[1]).or_else(|| if fixed { None } else { reaches(h) })
        } else {
            reaches(h)
        }
    });
    let has = across(world, pins).filter(|v| v.least > 0.0);
    // A tenth of its volts is what a contactor lets go at; under that a trickle through another load is told of no more.
    let wants = working_voltage(world, pins);
    match (hot, has) {
        (Some((s, h, p)), Some(v)) => {
            let way = by(w, &world.copper.way(p, h).unwrap_or_default());
            Some((
                format!("{name} still has power, {} V: {} stands on {} {way}{}", n(v.least), w.name(p), w.name(h), chain(world, s, &mut vec![])),
                "break its supply, or the coil that holds it in, with what is pressed",
            ))
        }
        (Some((_, h, p)), None) => {
            let way = by(w, &world.copper.way(p, h).unwrap_or_default());
            Some((format!("{name} is interrupted, still live: {} stands on {} {way}", w.name(p), w.name(h)), "break every live side of its supply, not only its return"))
        }
        (None, Some(v)) if v.least > 0.1 * wants.min(1e9) || (wants.is_infinite() && v.straight) => Some((
            format!("{name} still has {} V across it, fed back through what else is on its wires, reckoned as resistances", n(v.least)),
            "part it from both sides of every supply",
        )),
        _ => None,
    }
}

/// What holds in the contacts and the source that power comes by, back to where it begins.
fn chain(world: &World, s: usize, seen: &mut Vec<Pin>) -> String {
    let w = world.w;
    let joins = w.joins.iter().enumerate().filter(|(j, o)| world.closed[*j] && !o.when.is_empty()).map(|(_, o)| &o.when);
    let coils = w.sources[s].when.iter().chain(joins.flatten()).filter_map(|c| if let crate::Condition::Powered(pins) = c { Some(pins) } else { None });
    let mut said = String::new();
    for pins in coils {
        if !seen.contains(&pins[0]) {
            seen.push(pins[0]);
            if let Some(volts) = world.volts(pins) {
                said += &format!("; {} has {volts}", w.names(pins));
            }
        }
    }
    said
}

/// The recommendation is about the two nets, not about the driver's maximum
/// voltage. Trace both legs back to each can. No length here defines "close".
pub fn capacitance(world: &World) -> Vec<Fact> {
    use crate::Capacitor::{Electrolytic, Recommendation};
    let w = world.w;
    let copper = &world.copper;
    let fixed = &world.plan.wired;
    let length = |a, b| {
        let mm: Option<f64> = fixed
            .way(a, b)?
            .into_iter()
            .map(|edge| match edge {
                Edge::Core(i) => w.cores[i].length_mm,
                Edge::Join(_) => Some(0.0),
                Edge::Source(..) => None,
            })
            .sum();
        mm.map(|v| format!("{} mm", n(v)))
    };
    let mut found = vec![];
    for want in &w.capacitance {
        let Recommendation { advice } = &want.kind else { continue };
        let [plus, minus] = want.pins;
        let on = w.names(&want.pins);
        let pair = |a, b| copper.same(plus, a) && copper.same(minus, b);
        if copper.same(plus, minus) {
            let nets = lack(Whose::Design, "which two nets {} stands across", &on);
            found.push(lacking("capacitance", on, [nets], "both supply pins are on the same net"));
            continue;
        }
        // The rating must still cover an attached supply when its protection trips.
        // A switched output only supplies its stated voltage in the state that enables it.
        // Several in series are one, of the volts of all.
        let each = (0..w.sources.len() + world.rows.len()).map(|i| (i, world.source(i)));
        let mut sources = each.filter(|(i, s)| (world.gives(*i) || s.when.is_empty()) && matches!(s.pins[..], [a,b] if pair(a,b) || pair(b,a)));
        let first = sources.next();
        let supply = match (first, sources.next()) {
            (Some((i, s)), None) if !s.ac && !world.fights(i) && pair(s.pins[0], s.pins[1]) => s.volts.filter(|v| v.0 > 0.0).map(|v| v.1),
            _ => None,
        };
        let mut total = 0.0;
        let mut notes = vec![];
        let mut unsafe_cap = false;
        for c in &w.capacitance {
            let Electrolytic { volts } = c.kind else { continue };
            let [a, b] = c.pins;
            if !pair(a, b) && !pair(b, a) {
                continue;
            }
            let mut note = format!("{}, {} µF {} V", w.part(a), c.uf, volts);
            if pair(b, a) {
                unsafe_cap = true;
                note.push_str(" is reversed across these pins");
            } else if let Some(v) = supply.filter(|v| *v > volts) {
                unsafe_cap = true;
                note.push_str(&format!(" is rated below the {v} V supply"));
            } else if !fixed.same(plus, a) || !fixed.same(minus, b) {
                note.push_str(" is behind a switch or fuse that can open, so it is excluded");
            } else {
                total += c.uf;
                for other in &w.capacitance {
                    if matches!(other.kind, Recommendation { .. }) && other.pins != want.pins && fixed.same(other.pins[0], a) && fixed.same(other.pins[1], b) {
                        note.push_str(&format!(", shared with {}", w.part(other.pins[0])));
                    }
                }
                let wire = |p, q| length(p, q).unwrap_or_else(|| "unknown".into());
                note.push_str(&format!(", wire to positive {}, return {}", wire(plus, a), wire(minus, b)));
            }
            notes.push(note);
        }
        let (held, message) = if unsafe_cap {
            (Verdict::No, notes.join(". "))
        } else if notes.is_empty() {
            (NOT_SAID, format!("{advice} No electrolytic with a stated rating is connected across both pins."))
        } else if total < want.uf {
            (NOT_SAID, format!("{advice} Only {total} µF permanently connected. {}", notes.join(". ")))
        } else if let Some(pack) = unidentified_source(w, copper, &want.pins) {
            (NOT_SAID, format!("{}. The DC supply voltage or polarity is unknown: {}. {advice}", notes.join(". "), polarity(w, pack[0])))
        } else if first.is_none() {
            // An open supply switch has no rating to compare. Keep this finding
            // without a value so only a powered state can establish the rating.
            found.push(fact("capacitance", on, NO_FAULT, format!("{}. No source is connected across these pins in this state. {advice}", notes.join(". "))));
            continue;
        } else if supply.is_none() {
            (NOT_SAID, format!("{}. The DC supply voltage or polarity is unknown. {advice}", notes.join(". ")))
        } else {
            (NO_FAULT, format!("{}. {advice} This checks the capacitance and rating only. It does not judge whether the capacitor is close enough.", notes.join(". ")))
        };
        let lacks = match held {
            NOT_SAID if notes.is_empty() || total < want.uf => vec![lack(Whose::Design, "the electrolytic capacitor across {}", &on)],
            NOT_SAID => vec![lack(Whose::Maker, "the voltage across {}", &on)],
            _ => vec![],
        };
        let mut f = Fact { lacks, ..fact("capacitance", on, held, message) };
        if held == NO_FAULT {
            f.value = Some(total);
            f.unit = "µF".into();
        }
        found.push(f);
    }
    found
}
