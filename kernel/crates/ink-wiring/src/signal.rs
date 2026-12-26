//! `signal`: a line on which outs fight, or that brings an input what it does not live through, or that cannot move what listens. And
//! what an input reads, for the contacts and drives that follow it.

use crate::flow::{Edge, Flows};
use crate::power::{by, touched};
use crate::states::Silent;
use crate::world::{Copper, Rail, World};
use crate::{Drive, HANGS, Level, NO_FAULT, Pin, Signal, Volts, Way, amperes, at_most, change, fact, lacking, n, worst};
use ink_claims::{Fact, Verdict, Whose, lack};
use std::collections::HashSet;

/// The least part of its own volts any logic family surely reads as high: TTL's 2.0 V of 5 V.
const LEAST_HIGH: f64 = 0.4;
/// TTL accepts at most 0.8 V of 5 V as a low. Between that and high, ask.
const LOW_LIMIT: f64 = 0.8 / 5.0;

/// What an input reads.
pub enum Reads {
    Only(Level),
    /// What this output of another part asks for.
    Asked(Pin),
    Unknown,
}

pub fn reads(world: &World, p: Pin) -> Reads {
    let w = world.w;
    let plain = Signal { pin: p, ..Signal::default() };
    let own = w.signals.iter().find(|s| s.pin == p && s.way != Way::Out).unwrap_or(&plain);
    let part = w.part(p);
    let others: Vec<&Signal> = w.signals.iter().filter(|o| o.pin != p && world.copper.same(o.pin, p)).collect();
    let (outs, ins): (Vec<&Signal>, Vec<&Signal>) = others.into_iter().partition(|o| o.way != Way::In);
    let (rails, pulls) = world.rails(p);
    let backs = world.returns(part);
    if !rails.is_empty() || backs.iter().any(|&r| world.copper.same(r, p)) {
        let level = rails.first().map_or(Level::Low, |r| r.level);
        // On one side of a supply and nothing else: that reads, if the two share a return and it takes the volts.
        let good =
            |r: &Rail| r.level == level && !r.ac && !r.shorted && apart(world, p, &[r.back]).is_none() && (level == Level::Low || volts(w.name(p), "", r.volts, own).is_none());
        return if outs.is_empty() && rails.iter().all(good) { Reads::Only(level) } else { Reads::Unknown };
    }
    if !outs.is_empty() {
        // What another part asks for is its own to say, as long as it is one, has power, and can be read.
        let one = outs.len() == 1 && world.awake(w.part(outs[0].pin)) == Some(true) && heard(world, own, outs[0], None).held == Some(NO_FAULT);
        return if one { Reads::Asked(outs[0].pin) } else { Reads::Unknown };
    }
    // A distant driver can override a pull. Do not infer a fixed level.
    if !behind(world, &world.copper, p).is_empty() {
        return Reads::Unknown;
    }
    // A pin that its part says nothing of may drive it as well as not.
    if world.copper.with(p).any(|q| w.part(q) != part && world.plan.silent[q] == Some(Silent::Out)) {
        return Reads::Unknown;
    }
    // A pull to a varying rail cannot establish a fixed high unless it holds over the whole range.
    if pulls.iter().any(|r| r.level == Level::High && r.volts.is_none_or(|v| v.0 != v.1) && volts(w.name(p), w.name(r.pin), r.volts, own).is_some()) {
        return Reads::Unknown;
    }
    // Nobody drives it: what all that listen rest at, and what pulls it, where each says and they agree.
    let mut at: Vec<Option<Level>> = ins.into_iter().chain([own]).map(|o| o.undriven.or(o.pull)).chain(pulls.iter().map(|r| Some(r.level))).collect();
    at.dedup();
    if let [Some(level)] = at[..] { Reads::Only(level) } else { Reads::Unknown }
}

pub fn signal(world: &World, flows: &Flows) -> Vec<Fact> {
    let w = world.w;
    let on = touched(w);
    // A bare pin is `unwired`'s to say.
    w.signals.iter().filter(|s| world.plan.wired.with(s.pin).any(|q| on[q])).map(|s| line(world, s, flows)).collect()
}

/// Find an output behind a resistor, without walking through a common
/// supply rail to an unrelated signal. Never treat a pull as a hard tie.
fn behind<'a>(world: &World<'a>, c: &Copper, p: Pin) -> Vec<&'a Signal> {
    if c.ohms.is_empty() {
        return vec![];
    }
    let rails = world.w.sources.iter().flat_map(|s| &s.pins).map(|&p| c.net(p)).collect();
    let near = c.spread(p, &rails);
    world.w.signals.iter().filter(|o| o.way != Way::In && !c.same(o.pin, p) && near.contains(&c.net(o.pin))).collect()
}

struct Levels {
    high: Volts,
    low: f64,
    // Conductance seen by the inputs on high, if their current is unknown.
    unloaded: Option<f64>,
}

/// Sum conductances on the receiving net. A one-way or bidirectional
/// output can disconnect, leaving only the pulls and input currents.
fn levels(world: &World, s: &Signal, out: &Signal) -> Option<Levels> {
    let (w, c) = (world.w, &world.copper);
    let on = |p| c.same(p, s.pin);
    if w.loads.iter().any(|l| l.pins.iter().any(|&p| on(p))) || !world.rails(out.pin).0.is_empty() {
        return None;
    }
    // When a sink lets go, branches on its side of the resistor matter too.
    // This calculation only covers loads and pulls on the receiving side.
    let at_out = |p| c.same(p, out.pin);
    let releases = out.way == Way::Both || out.drive != Drive::PushPull;
    if releases
        && (out.pull.is_some()
            || out.leakage.is_some()
            || w.signals.iter().any(|i| i.pin != out.pin && at_out(i.pin))
            || w.loads.iter().any(|l| l.pins.iter().any(|&p| at_out(p)))
            || c.ohms.iter().any(|&(a, b, _)| at_out(a) != at_out(b) && !on(a) && !on(b)))
    {
        return None;
    }
    let backs = world.returns(w.part(out.pin));
    let common = |p| backs.iter().any(|&b| c.same(b, p));
    let (mut series, mut pull_g, mut bias, mut leakage) = (0., 0., 0., 0.);
    for &(a, b, r) in &c.ohms {
        if on(a) == on(b) {
            continue;
        }
        let far = if on(a) { b } else { a };
        if c.same(far, out.pin) {
            series += 1. / r;
            continue;
        }
        if !common(far) {
            let rails = world.rails(far).0;
            let [rail] = rails.as_slice() else { return None };
            if rail.ac || rail.shorted || rail.level != Level::High || !common(rail.back) {
                return None;
            }
            let v = rail.volts?;
            if v.0 != v.1 {
                return None;
            }
            bias += v.0 / r;
        }
        pull_g += 1. / r;
    }
    let mut missing = false;
    for input in w.signals.iter().filter(|i| on(i.pin)) {
        if input.way != Way::In || !world.returns(w.part(input.pin)).into_iter().any(common) {
            return None;
        }
        if let Some(pull) = input.pull {
            let r = input.pull_ohms?;
            pull_g += 1. / r;
            if pull == Level::High {
                bias += input.volts?.1 / r;
            }
        }
        if let Some(amps) = input.leakage {
            leakage += amps;
        } else if input.pull.is_none() {
            missing = true;
        }
    }
    let total = series + pull_g;
    if series <= 0. || !total.is_finite() {
        return None;
    }
    let (drive, g) = if releases {
        if pull_g <= 0. {
            return None;
        }
        (Volts::of(0.), pull_g)
    } else {
        (out.volts?, total)
    };
    let high = Volts((drive.0 * series + bias - leakage) / g, (drive.1 * series + bias + leakage) / g);
    Some(Levels { high, low: (bias + leakage) / total, unloaded: missing.then_some(g) })
}

fn resistive(world: &World, s: &Signal, outputs: &[&Signal], flows: &Flows) -> Fact {
    let w = world.w;
    let name = w.name(s.pin);
    let ask = |why: String| lacking("signal", name, [lack(Whose::Measured, "the high and low levels reaching {} through resistance", name)], why);
    let [out] = outputs else {
        return ask("more than one output reaches it through resistance".into());
    };
    let from = w.name(out.pin);
    if let Some(f) = shares(world, name, s.pin, out.pin, &world.returns(w.part(out.pin)), Some(flows)) {
        return f;
    }
    let powered = world.awake(w.part(out.pin)) == Some(true);
    let held = out.way == Way::Out && out.drive == Drive::PushPull;
    if held && !powered {
        return ask(format!("Check what holds the line when {from} may be without power"));
    }
    if out.drive == Drive::Sinks && pulls(world, s.pin, Level::High).is_empty() {
        return ask(format!("{from} only pulls down. What pulls it up when {from} lets go?"));
    }
    let Some(Levels { high, low, unloaded }) = levels(world, s, out) else {
        let missing = w.signals.iter().any(|i| world.copper.same(i.pin, s.pin) && i.pull_ohms.is_none() && (i.pull.is_some() || i.leakage.is_none()));
        if !missing {
            return ask(format!("Check the drive, returns and resistances between {from} and {name}"));
        }
        return lacking(
            "signal",
            name,
            [lack(Whose::Maker, "the input currents and pulls on the line of {}", name)],
            format!("{from} reaches it through resistance. To check the level, give the pull resistance or leakage of each input and check the drive and return"),
        );
    };
    if let Some(g) = unloaded {
        if let Some(limit) = s.stands.filter(|&limit| !at_most(high.0, limit)) {
            let draw = amperes((high.0 - limit) * g);
            let says = format!("a fault, unless the inputs draw at least {draw} more. Without that draw the high is at least {} V and {name} stands {} V", n(high.0), n(limit));
            return fact("signal", name, HANGS, says);
        }
        return lacking(
            "signal",
            name,
            [lack(Whose::Maker, "the input currents on the line of {}", name)],
            format!("{from} reaches it through resistance. Give the pull resistance or leakage of each input to check both levels"),
        );
    }
    let high_source = if held { from } else { "the pull-up" };
    if !held && (out.drive != Drive::Sinks || !powered) {
        if let Some(f) = survives(name, high_source, Some(high), s) {
            return f;
        }
        return ask(format!("Check the levels when {from} drives and when it lets go"));
    }
    if high.0 < 0. {
        return ask(format!("The stated leakage is too large to establish a high from {from}"));
    }
    let v = |x: f64| (1e6 * x).round() / 1e6;
    let says = format!("{from} drives it through resistance. At the stated drive levels the settled high is about {} to {} V and the low up to {} V", v(high.0), v(high.1), v(low));
    if let Some(mut f) = volts(name, high_source, Some(high), s) {
        f.notes.insert(0, says);
        return f;
    }
    if s.stands.is_some_and(|v| !at_most(high.1, v)) || s.volts.map_or(low > 0., |v| low > LOW_LIMIT * v.0) {
        return ask(format!("{says}. Check the input limits"));
    }
    let mut f = fact("signal", name, NO_FAULT, says);
    f.left_out.push("the switching time and the output's ability to supply that current".into());
    f
}

fn line(world: &World, s: &Signal, flows: &Flows) -> Fact {
    let w = world.w;
    let (name, part) = (w.name(s.pin), w.part(s.pin));
    let no = |says: String, to: &str| change(fact("signal", name, Verdict::No, says), to);
    let way = |p: Pin| by(w, &world.copper.way(s.pin, p).unwrap_or_default());
    // What stands on this line now, and what may at one time or another. A pin joined inside its own part is the same pin.
    let inside = |o: &Signal| w.part(o.pin) == part && w.joins.iter().any(|j| j.when.is_empty() && (j.a, j.b) == (s.pin.min(o.pin), s.pin.max(o.pin)));
    let now: Vec<&Signal> = w.signals.iter().filter(|o| o.pin != s.pin && world.copper.same(o.pin, s.pin) && world.plan.lines.same(o.pin, s.pin) && !inside(o)).collect();
    let ever: Vec<&Signal> = w.signals.iter().filter(|o| o.pin != s.pin && world.plan.lines.same(o.pin, s.pin) && !inside(o)).collect();
    let (rails, pulls) = world.rails(s.pin);
    let mut found = vec![];
    // Volts stand on a pin against its own return: where that is another's too.
    let against = |back: Pin| world.returns(part).iter().any(|&own| world.copper.same(own, back));
    // Whatever drives it, it has to live through what a supply brings to it: straight, or through a resistor that nothing holds down.
    let driven = now.iter().chain([&s]).any(|o| o.way != Way::In && o.drive == Drive::PushPull);
    let distant = if !driven && rails.is_empty() && s.way == Way::In { behind(world, &world.copper, s.pin) } else { vec![] };
    // For a resistive drive check the divided DC level below. AC and a
    // disconnected pull return are faults irrespective of that divider.
    // Two high rails can bias the same divider. Multiple pins on one net cannot.
    let floating = !driven && rails.is_empty();
    let divider = floating && divided(world, &pulls);
    for r in rails.iter().chain(pulls.iter().filter(|_| floating)).filter(|r| r.level == Level::High) {
        if r.ac {
            found.push(no(format!("the mains of {} come to it {}", w.name(r.pin), way(r.pin)), "take it off that supply"));
        } else if !distant.is_empty() {
            if let Some((a, b)) = apart(world, s.pin, &[r.back]) {
                found.push(no(format!("{} and {} share no return", w.name(a), w.name(b)), "wire their returns together"));
            }
        } else if !divider && !r.shorted && against(r.back) {
            if r.volts.is_none() {
                let from = w.name(r.pin);
                found.push(lacking(
                    "signal",
                    name,
                    [lack(Whose::Maker, "the operating voltage range of {}", from)],
                    format!("The voltage at {from} is unknown. Check the highest voltage it can put on {name}"),
                ));
            } else if s.way == Way::In && world.plan.wired.same(r.pin, s.pin) && r.volts.is_some_and(|v| v.0 != v.1) {
                found.extend(volts(name, w.name(r.pin), r.volts, s));
            } else {
                found.extend(survives(name, w.name(r.pin), r.volts, s));
            }
        }
    }
    // An input can supply the pull-up itself, without a separate resistor in the wiring.
    if s.drive == Drive::Sinks && !driven && rails.is_empty() {
        for input in now.iter().filter(|o| o.pull == Some(Level::High)) {
            if world.returns(w.part(input.pin)).into_iter().any(against) {
                found.extend(survives(name, w.name(input.pin), input.volts, s));
            }
        }
    }
    if let Some(r) = rails.iter().find(|r| world.plan.wired.same(r.pin, s.pin)) {
        let volts = if r.level == Level::Low { "0 V".into() } else { r.volts.map_or("the supply".into(), |v| format!("{} V", n(v.1))) };
        let says = format!("it stands on {volts}, joined to {} {}", w.name(r.pin), way(r.pin));
        found.push(if s.way == Way::In {
            fact("signal", name, NO_FAULT, format!("{says}: it always reads the same"))
        } else if s.way == Way::Out && s.drive == Drive::Sinks && ever.is_empty() && rails.iter().all(|r| !r.ac && !r.shorted && r.level == Level::Low) {
            // A spare sink can only pull toward its return. Every possible reference
            // must be that wire, even on a part with several supplies.
            let pair = |pins: &[Pin], ac: bool| !ac && pins.len() == 2 && w.part(pins[0]) == part;
            let loads = w.loads.iter().filter(|l| pair(&l.pins, l.ac)).map(|l| (l.known && !l.either_way && l.volts.is_some()).then_some(l.pins[1]));
            let sources = w.sources.iter().filter(|o| pair(&o.pins, o.ac)).map(|o| o.volts.map(|_| o.pins[1]));
            let mut backs = loads.chain(sources).peekable();
            if backs.peek().is_some() && backs.all(|back| back.is_some_and(|p| world.plan.wired.same(p, s.pin))) {
                fact("signal", name, NO_FAULT, format!("{says}: it can only pull down to that same return"))
            } else {
                lacking(
                    "signal",
                    name,
                    [lack(Whose::Maker, "which pin of {} its signals return by", part)],
                    format!("joined to {} {}, but its own return is uncertain", w.name(r.pin), way(r.pin)),
                )
            }
        } else {
            no(says, "take it off the supply's wire")
        });
    } else if let Some(r) = rails.iter().find(|r| s.way == Way::Out && s.drive == Drive::PushPull && !r.ac) {
        found.push(no(format!("a contact brings it, which drives both ways, to {} {}", w.name(r.pin), way(r.pin)), "bring the contact to an in"));
    }
    // Two outs that both push and pull, on one line.
    let pushes = |o: &Signal| o.way == Way::Out && o.drive == Drive::PushPull;
    let fights = |a: &Signal, b: &Signal| a.way == Way::Out && b.way == Way::Out && (pushes(a) || pushes(b) || a.drive != b.drive);
    if let Some(o) = now.iter().find(|o| fights(s, o)) {
        found.push(no(format!("it and {} both drive one line, {}", w.name(o.pin), way(o.pin)), "bring each out to an in of its own"));
    }
    if let Some((a, b)) = now.iter().enumerate().find_map(|(i, a)| now[..i].iter().find(|b| s.way != Way::Out && fights(a, b)).map(|b| (a, b))) {
        found.push(no(format!("{} and {} both drive it at once", w.name(b.pin), w.name(a.pin)), "bring each out to an in of its own"));
    }
    // A contact to a supply or to 0 V drives a line as well as an out does; so does what its own part takes its power by, whatever reaches that.
    let own = w.loads.iter().flat_map(|l| &l.pins).filter(|&&q| w.part(q) == part);
    let supplied = w.sources.iter().flat_map(|o| &o.pins).chain(own).any(|&q| world.plan.ever.same(q, s.pin));
    // An input's own bias does not turn a receive-to-receive wiring mistake into a strap.
    // Look for a separate resistor from this line to a rail, not just any resistor nearby.
    let external = |p: Pin| w.part(p) != part && now.iter().all(|o| w.part(o.pin) != w.part(p));
    let strap = !supplied
        && distant.is_empty()
        && !pulls.iter().any(|r| r.ac || r.shorted)
        && s.way == Way::In
        && ever.iter().all(|o| o.way == Way::In)
        && pulls.iter().any(|r| {
            world
                .copper
                .ohms
                .iter()
                .any(|&(a, b, _)| external(a) && external(b) && [(a, b), (b, a)].iter().any(|&(x, y)| world.copper.same(s.pin, x) && world.copper.same(y, r.pin)))
        });
    // A pull sets the idle level. It does not explain an unknown sensor output or a missing wire.
    let strap = strap
        && !world.copper.with(s.pin).any(|q| match world.plan.silent[q] {
            Some(Silent::Out) => w.part(q) != part,
            Some(Silent::Plug) => world.copper.edges(q).count() < 2,
            _ => false,
        });
    if divider {
        found.push(lacking(
            "signal",
            name,
            [lack(Whose::Measured, "the voltage at {} between its pull resistors", name)],
            if pulls.iter().any(|r| r.level != pulls[0].level) {
                "resistors pull this line both high and low. Check the divider voltage at the input"
            } else {
                "resistors connect this line to different rails. Check the divider voltage at the input"
            },
        ));
    } else if strap {
        for r in &pulls {
            if let Some((a, b)) = apart(world, s.pin, &[r.back]) {
                found.push(no(format!("{} and {} share no return", w.name(a), w.name(b)), "wire their returns together"));
            } else if !r.ac && r.level == Level::High {
                found.extend(volts(name, w.name(r.pin), r.volts, s));
            }
        }
    }
    if !distant.is_empty() {
        found.push(resistive(world, s, &distant, flows));
    } else if !strap && !supplied && !ever.is_empty() && ever.iter().chain([&s]).all(|o| o.way == Way::In) && behind(world, &world.plan.ever, s.pin).is_empty() {
        found.push(no(format!("only ins are on its line: {}", ever.iter().map(|o| w.name(o.pin)).collect::<Vec<_>>().join(", ")), "bring it to an out"));
    }
    if s.way != Way::Out {
        // A contact may drive this pin in one position and leave it floating in another.
        // A bidirectional GPIO alone on a switch to a rail is also a listener.
        if (s.way == Way::In || (s.way == Way::Both && ever.is_empty()))
            && (supplied || ever.iter().any(|o| o.way != Way::In))
            && rails.is_empty()
            && distant.is_empty()
            && pulls.is_empty()
            && s.pull.is_none()
            && s.undriven.is_none()
            && !now.iter().any(|o| o.way != Way::In || o.pull.is_some())
            && !world.returns(part).iter().any(|&q| world.copper.same(q, s.pin))
            && let Some((j, contact)) =
                w.joins.iter().enumerate().find(|(j, c)| !world.closed[*j] && !c.when.is_empty() && (world.copper.same(c.a, s.pin) != world.copper.same(c.b, s.pin)))
            && !matches!(listener(world, part), Listener::Off)
        {
            let state = world
                .plan
                .switches
                .iter()
                .zip(world.state.set())
                .find(|(switch, i)| contact.when.iter().any(|c| matches!(c, crate::Condition::State { part, state } if part == switch.part && state != switch.states[**i])));
            let when = state.map_or_else(|| format!("{} open", world.contact(j)), |(switch, &i)| format!("{} {}", switch.part, switch.states[i]));
            let unknown = world.copper.with(s.pin).any(|q| w.part(q) != part && world.plan.silent[q] == Some(Silent::Out));
            let fix = "add a resistor to hold the input at its inactive level when the contact opens";
            found.push(if s.no_pull && now.iter().all(|o| o.no_pull) && !unknown {
                no(format!("with {when}, nothing holds {name} at a level and it has no internal pull"), fix)
            } else {
                let ask = if s.no_pull { "What else holds this line?" } else { "Does your program enable its internal pull?" };
                let pin = name.split_once('/').map_or(name, |(_, pin)| pin);
                let to = if s.can_pull_up { format!("if your program enables the pull-up, say (set {pin} pulled-up) in the root wiring, or {fix}") } else { fix.into() };
                let figure = if s.no_pull { "what holds the line of {} when the contact opens" } else { "whether the program enables the internal pull of {}" };
                change(lacking("signal", name, [lack(Whose::Design, figure, name)], format!("with {when}, no drive or pull is shown for {name}. {ask}")), to)
            });
        }
        if supplied && ever.is_empty() && rails.is_empty() && s.pull == Some(Level::High) && s.can_pull_up {
            found.push(fact("signal", name, NO_FAULT, "the program enables the internal pull-up"));
            return worst(found).expect("the pin has a pull-up");
        }
        found.extend(now.iter().filter(|o| o.way != Way::In).map(|o| heard(world, s, o, Some(flows))));
        found.extend(rails.iter().filter(|r| !r.ac && !world.plan.wired.same(r.pin, s.pin)).map(|r| switched(world, s, r, flows)));
    }
    if !distant.is_empty() {
        return worst(found).expect("the resistive drive was checked");
    }
    found.push(if !strap && ever.is_empty() && !supplied {
        lacking("signal", name, [lack(Whose::Design, "what else is on the line of {}", name)], format!("nothing says what else is on its line: it meets {}", meets(world, s.pin)))
    } else {
        fact(
            "signal",
            name,
            NO_FAULT,
            format!("on its line: {}", ever.iter().map(|o| w.name(o.pin)).chain(rails.iter().chain(&pulls).map(|r| w.name(r.pin))).collect::<Vec<_>>().join(", ")),
        )
    });
    worst(found).expect("something is said")
}

fn meets(world: &World, p: Pin) -> String {
    let w = world.w;
    let met: Vec<&str> = world.plan.ever.with(p).filter(|&q| w.part(q) != w.part(p)).map(|q| w.name(q)).take(3).collect();
    if met.is_empty() { "nothing".into() } else { met.join(", ") }
}

/// Two parts whose returns nothing ever joins: a return of each. None where they may be, or where nobody said which they are.
fn apart(world: &World, p: Pin, backs: &[Pin]) -> Option<(Pin, Pin)> {
    let own = world.returns(world.w.part(p));
    let (mine, theirs) = (*own.first()?, *backs.first()?);
    let joined = own.iter().any(|&a| backs.iter().any(|&b| world.plan.ever.same(a, b)));
    (!joined).then_some((mine, theirs))
}

fn shares(world: &World, name: &str, p: Pin, o: Pin, backs: &[Pin], flows: Option<&Flows>) -> Option<Fact> {
    let w = world.w;
    let own = world.returns(w.part(p));
    let (Some(&a), Some(&b)) = (own.first(), backs.first()) else {
        let of = if own.is_empty() { w.part(p) } else { w.part(o) };
        return Some(lacking(
            "signal",
            name,
            [lack(Whose::Maker, "which pin of {} its signals return by", of)],
            format!("with {}, nothing says which pin of {of} its signal returns by", w.name(o)),
        ));
    };
    if own.iter().any(|&a| backs.iter().any(|&b| world.copper.same(a, b))) {
        return None;
    }
    // A shunt still conducts. It shifts the reference, so it cannot by
    // itself establish a logic level, even when the shift is small.
    let path = |c: &Copper| {
        own.iter().find_map(|&a| {
            let near = c.spread(a, &HashSet::new());
            backs.iter().find(|&&b| near.contains(&c.net(b))).map(|&b| [a, b])
        })
    };
    if let Some([a, b]) = path(&world.copper) {
        // The open-circuit voltage solver discards sub-millivolt leakage.
        // Use the running current on the actual shunt instead.
        let shunt = w.joins.iter().enumerate().find_map(|(i, j)| {
            let crate::How::Ohms(r) = j.how else { return None };
            let across = |x, y| world.copper.same(a, x) && world.copper.same(b, y);
            if !world.closed[i] || !(across(j.a, j.b) || across(j.b, j.a)) {
                return None;
            }
            let flows = flows?;
            let edge = Edge::Join(i);
            // A bound from shorting an unknown load is not its stated draw.
            let running = flows
                .on
                .get(&edge)?
                .iter()
                .map(|(f, share)| {
                    let feed = &flows.feeds[*f];
                    let load = &w.loads[feed.load()?];
                    if load.ac || share.how == crate::flow::Split::Unknown || feed.rests.is_some() {
                        return None;
                    }
                    Some(share.part * load.amps?)
                })
                .sum::<Option<f64>>()?;
            Some((running.abs(), r))
        });
        let drop = match shunt {
            Some((amps, r)) => format!("an estimated {} mV apart at {} through {} ohm", n(amps * r * 1000.), amperes(amps), n(r)),
            None => "an unknown voltage apart under load".into(),
        };
        let says = format!("with {}, the return through resistance puts {} and {} {drop}. Check both logic levels against that shift", w.name(o), w.name(a), w.name(b));
        return Some(lacking("signal", name, [lack(Whose::Measured, "the logic levels at {} with the return voltage shift", name)], says));
    }
    if path(&world.plan.ever).is_none() {
        let says = format!("with {}, they share no return: {} and {} are not joined", w.name(o), w.name(a), w.name(b));
        return Some(change(fact("signal", name, Verdict::No, says), "wire their returns together"));
    }
    // Joined at one time and not at this: a plug pulled while both sides still have power.
    let live = |part: &str| {
        let takes = w.loads.iter().filter(|l| !l.ac && w.part(l.pins[0]) == part).map(|l| l.pins[0]);
        let gives = w.sources.iter().enumerate().any(|(s, o)| world.gives(s) && o.when.is_empty() && w.part(o.pins[0]) == part);
        gives || takes.into_iter().any(|q| world.hot().any(|(_, h)| world.copper.same(h, q)))
    };
    if live(w.part(p)) && live(w.part(o)) {
        let when = if world.how.is_empty() { "As it runs".into() } else { format!("With {}", world.how.join(", then ")) };
        let says = format!("{when}, {} has no way back: {} and {} are no longer joined, and both parts still have power", w.name(o), w.name(a), w.name(b));
        return Some(change(fact("signal", name, Verdict::No, says), "join their returns ahead of what opens there, or let that cut the signal and the power too"));
    }
    None
}

/// Who holds a line up, or down, while nobody drives it, and at what volts: an input's own pull, or a resistor to a supply.
fn pulls<'a>(world: &World<'a>, p: Pin, to: Level) -> Vec<(&'a str, Option<Volts>)> {
    let w = world.w;
    // A pull can be present without fixing a voltage against this input's return.
    let common = |back| world.returns(w.part(p)).into_iter().any(|b| world.copper.same(b, back));
    let own = w
        .signals
        .iter()
        .filter(|s| s.way != Way::Out && s.pull == Some(to) && world.copper.same(s.pin, p))
        .map(|s| (w.name(s.pin), s.volts.filter(|_| world.returns(w.part(s.pin)).into_iter().any(common))));
    let far = world.rails(p).1.into_iter().filter(|r| r.level == to && !r.ac).map(|r| (w.name(r.pin), r.volts.filter(|_| !r.shorted && common(r.back))));
    own.chain(far).collect()
}

enum Listener {
    Off,
    Unknown,
    PossibleFeed(Pin),
}

/// A listener with no stated feed might be powered. Otherwise rule out every path to a possible
/// supply, including a second input nobody described and a trickle through a load or resistor.
fn listener(world: &World, part: &str) -> Listener {
    let w = world.w;
    let loads = || w.loads.iter().enumerate().filter(|(i, _)| !world.idle[*i]).map(|(_, l)| l);
    let feeds = || loads().filter(|l| w.part(l.pins[0]) == part);
    let silent = || (0..w.pins.len()).filter(|&p| world.plan.silent[p] == Some(Silent::Out));
    let mut pins: Vec<_> = feeds().flat_map(|l| l.pins.iter().copied()).collect();
    if pins.is_empty() || feeds().any(|l| crate::volts::across(world, &l.pins).is_none_or(|v| v.most != 0.)) {
        return Listener::Unknown;
    }
    pins.extend(silent().filter(|&p| w.part(p) == part));
    let net = |p| world.copper.net(p);
    let mut reached: std::collections::HashSet<_> = pins.into_iter().map(net).collect();
    loop {
        let before = reached.len();
        for &(a, b, _) in &world.copper.ohms {
            if reached.contains(&net(a)) || reached.contains(&net(b)) {
                reached.extend([net(a), net(b)]);
            }
        }
        for l in loads() {
            if l.pins.iter().any(|&p| reached.contains(&net(p))) {
                reached.extend(l.pins.iter().copied().map(net));
            }
        }
        if reached.len() == before {
            break;
        }
    }
    let other = silent().filter(|&p| w.part(p) != part && reached.contains(&net(p)));
    let live = world.hot().map(|(_, p)| p).filter(|&p| w.part(p) == part || reached.contains(&net(p)));
    other.chain(live).next().map_or(Listener::Off, Listener::PossibleFeed)
}

fn divided(world: &World, pulls: &[Rail]) -> bool {
    pulls.iter().any(|r| !world.copper.same(r.pin, pulls[0].pin))
}

/// An in, or the listening side of a both, that another's out is on the line of now.
fn heard(world: &World, s: &Signal, o: &Signal, flows: Option<&Flows>) -> Fact {
    let w = world.w;
    let (name, from) = (w.name(s.pin), w.name(o.pin));
    let mut found: Vec<Fact> = shares(world, name, s.pin, o.pin, &world.returns(w.part(o.pin)), flows).into_iter().collect();
    if o.drive != Drive::PushPull {
        let (needs, against, does) = if o.drive == Drive::Sinks { (Level::High, Level::Low, "only pulls to 0 V") } else { (Level::Low, Level::High, "only pushes to its supply") };
        let up = |l: Level| if l == Level::High { "up" } else { "down" };
        // Skipping a check while off must never let reads() infer a logic level.
        if pulls(world, s.pin, needs).is_empty()
            && let power = if flows.is_none() { Listener::Unknown } else { listener(world, w.part(s.pin)) }
            && !matches!(power, Listener::Off)
        {
            found.push(if pulls(world, s.pin, against).is_empty() {
                let mut why = format!("{from} {does}, and nothing says that the line is pulled {}", up(needs));
                if let Listener::PossibleFeed(pin) = power {
                    let via = (0..w.pins.len()).find(|&p| w.part(p) == w.part(s.pin) && world.plan.silent[p] == Some(Silent::Out) && world.copper.same(p, pin));
                    let at = via.map(|p| format!(" at {}", w.name(p))).unwrap_or_default();
                    why.push_str(&format!(" in this state. The listener may still have power. Check the connection{at} to {}", w.name(pin)));
                }
                lacking("signal", name, [lack(Whose::Measured, &format!("whether the line of {{}} is pulled {}", up(needs)), name)], why)
            } else {
                let says = format!("{from} {does}, and the line is pulled {}: it reads the same whether {from} is on or off", up(against));
                change(fact("signal", name, Verdict::No, says), format!("an out of the other kind, or a line pulled {}", up(needs)))
            });
        }
    }
    // (Against another return than its own nobody knows what stands on it.)
    let against = world.returns(w.part(o.pin)).iter().any(|&b| world.returns(w.part(s.pin)).iter().any(|&own| world.copper.same(own, b)));
    // Nor of a line that stands on a supply's side.
    let (rails, bias) = world.rails(s.pin);
    if against && rails.is_empty() {
        if o.drive != Drive::Sinks {
            found.extend(volts(name, from, o.volts, s));
        } else if divided(world, &bias) {
            found.push(lacking("signal", name, [lack(Whose::Measured, "the voltage at {} between its pull resistors", name)], "Check the divider voltage when the output lets go"));
        } else {
            // A sinking output relies on the pull-up for its high. Use the input's
            // working voltage when it has no separate logic thresholds.
            for (pull, level) in pulls(world, s.pin, Level::High) {
                if level.is_none() {
                    found.push(lacking(
                        "signal",
                        name,
                        [lack(Whose::Measured, "the pull-up voltage at {}", name)],
                        format!("nothing says what volts {pull} establishes against {name}'s return"),
                    ));
                } else {
                    found.extend(volts(name, pull, level, s));
                }
            }
        }
    }
    let mut good = fact("signal", name, NO_FAULT, format!("{from} drives it, {}", by(w, &world.copper.way(s.pin, o.pin).unwrap_or_default())));
    match (&s.name, &o.name) {
        (Some(a), Some(b)) if agree(a, b) => {}
        (Some(a), Some(b)) => {
            // Names are each maker's own. It is a swap where the line that is called for is there, and goes elsewhere.
            let better = w.signals.iter().find(|x| w.part(x.pin) == w.part(s.pin) && x.pin != s.pin && x.way != Way::Out && x.name.as_ref().is_some_and(|x| agree(x, b)));
            match better {
                Some(x) => found.push(change(fact("signal", name, Verdict::No, format!("{from} is {b}, and {name} is {a}")), format!("bring {from} to {}", w.name(x.pin)))),
                None => good.left_out.push(format!("whether {b} of {from} and {a} are one line")),
            }
        }
        _ => {
            let nameless: Vec<&str> = [(s, name), (o, from)].iter().filter(|(s, _)| s.name.is_none()).map(|(_, n)| *n).collect();
            good.left_out.push(format!("whether it is the right line: no signal name on {}", nameless.join(", ")));
        }
    }
    found.push(good);
    worst(found).expect("something is said")
}

/// Whether a pin lives through volts that come to it: more than it says it stands is a fault, more than it works at a question.
fn survives(name: &str, from: &str, comes: Option<Volts>, s: &Signal) -> Option<Fact> {
    let comes = comes?;
    let to = "a level shifter, a divider, or an out of its volts";
    match (s.stands, s.volts) {
        (Some(stands), _) if !at_most(comes.1, stands) => {
            Some(change(fact("signal", name, Verdict::No, format!("{from} brings it {} V, and it stands {} V", n(comes.1), n(stands))), to))
        }
        (None, Some(own)) if !at_most(comes.1, own.borne().1) => {
            let says = format!("{from} brings it {} V, it works at {} V, and nothing says that it stands more", n(comes.1), n(own.1));
            Some(change(lacking("signal", name, [lack(Whose::Maker, "the most voltage {} stands", name)], says), format!("say (stands ...), or {to}")))
        }
        _ => None,
    }
}

/// Whether the high of an out is a high to an in, and does not harm it: what is wrong, or not known.
fn volts(name: &str, from: &str, gives: Option<Volts>, s: &Signal) -> Option<Fact> {
    if let Some(wrong) = survives(name, from, gives, s) {
        return Some(wrong);
    }
    let input = s.high.or(s.volts);
    let (Some(gives), Some(takes)) = (gives, input) else {
        let who = if input.is_none() { name } else { from };
        let silent = [(name, input), (from, gives)].into_iter().filter(|(_, volts)| volts.is_none());
        return Some(lacking("signal", name, silent.map(|(of, _)| lack(Whose::Maker, "the voltage {} works at", of)), format!("nothing says what volts {who} works at")));
    };
    if let Some(Volts(lo, hi)) = s.high {
        let to = "a level shifter, or an out within the input's range";
        if gives.1 < lo || gives.0 > hi {
            let v = if gives.1 < lo { gives.1 } else { gives.0 };
            let exact = n(v) == n(lo) || n(v) == n(hi);
            let show = |x: f64| if exact { x.to_string() } else { n(x) };
            let says = format!("{from} gives {} V, outside the {} to {} V it reads as high", show(v), show(lo), show(hi));
            return Some(change(fact("signal", name, Verdict::No, says), to));
        }
        return (gives.0 < lo || gives.1 > hi)
            .then(|| lacking("signal", name, [lack(Whose::Measured, "the high voltage at {}", name)], format!("{from}'s high may fall outside {lo} to {hi} V")));
    }
    if gives.0 < LEAST_HIGH * takes.0 {
        let says = format!("{from} gives {} V, too little to be a high to a {} V in", n(gives.0), n(takes.0));
        let held = if gives.1 < LEAST_HIGH * takes.0 { Verdict::No } else { crate::HANGS };
        return Some(change(fact("signal", name, held, says), "a level shifter, or an out of its volts"));
    }
    (gives.0 < takes.borne().0).then(|| {
        lacking(
            "signal",
            name,
            [lack(Whose::Maker, "the least voltage that is a high to {}", name)],
            format!("nothing says that {from}'s {} V is a high to a {} V in", n(gives.0), n(takes.0)),
        )
    })
}

/// An in that a contact brings to a supply or to 0 V.
fn switched(world: &World, s: &Signal, r: &Rail, flows: &Flows) -> Fact {
    let w = world.w;
    let (name, from) = (w.name(s.pin), w.name(r.pin));
    let mut found: Vec<Fact> = shares(world, name, s.pin, r.pin, &[r.back], Some(flows)).into_iter().collect();
    let (needs, same) = if r.level == Level::Low { (Level::High, "0 V") } else { (Level::Low, "the supply") };
    // A changeover contact goes to the other side when it leaves this one.
    let both = w.sources.iter().any(|o| o.pins.len() == 2 && !o.ac && world.plan.ever.same(o.pins[if needs == Level::High { 0 } else { 1 }], s.pin));
    // (What another input on the line pulls it to may be no high to this one.)
    let pulled = s.pull == Some(r.level);
    // Nor where an out or a load on the line moves it.
    let outs = w.signals.iter().any(|o| o.way != Way::In && o.pin != s.pin && world.plan.ever.same(o.pin, s.pin));
    let loads = w.loads.iter().flat_map(|l| &l.pins).any(|&p| world.plan.lines.same(p, s.pin));
    if !both && !outs && !loads && pulled && !w.signals.iter().any(|o| o.pull == Some(needs) && world.copper.same(o.pin, s.pin)) && world.rails(s.pin).1.is_empty() {
        let says = format!("the contact brings it to {same}, where it is pulled anyway: it reads the same open or closed");
        found.push(change(fact("signal", name, Verdict::No, says), "take the contact to the other side of the supply"));
    }
    if r.level == Level::High {
        let against = world.returns(w.part(s.pin)).iter().any(|&own| world.copper.same(own, r.back));
        found.extend(volts(name, from, r.volts, s).filter(|_| !r.shorted && against));
    }
    found.push(fact("signal", name, NO_FAULT, format!("a contact brings it to {from}, {}", by(w, &world.copper.way(s.pin, r.pin).unwrap_or_default()))));
    worst(found).expect("something is said")
}

/// Names of one line. What one side sends the other receives: tx meets rx.
fn agree(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let crossed = |a: &str, b: &str| a.strip_suffix("tx").is_some_and(|a| Some(a) == b.strip_suffix("rx"));
    a == b || crossed(&a, &b) || crossed(&b, &a)
}
