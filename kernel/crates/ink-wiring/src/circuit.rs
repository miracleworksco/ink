//! The solved circuit as data, for a reader that must not solve one of its own: of each load, the source it is on and what lies on the
//! way there, in order.

use crate::flow::{Edge, Flows, Split, flows, stands};
use crate::machines::Machines;
use crate::states::{Plan, Unsaid};
use crate::world::World;
use crate::{ByHeat, How, Pin, Wiring, current, power};
use std::collections::BTreeMap;

/// A load as a state of the machine feeds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Fed {
    /// Its pins, by name, in its own order.
    pub load: Vec<String>,
    /// The switches out of the state the machine runs in; none in that. And what was done and moved to come there.
    pub set: Vec<String>,
    pub how: Vec<String>,
    /// The pins of the source each of them is on, in the same order.
    pub source: Vec<String>,
    /// The volts of the source that reach it with everything running.
    pub volts: Option<f64>,
    /// Upper bounds on what it draws itself, running and at its peak: each where it is said.
    pub amps: (Option<f64>, Option<f64>),
    /// From the source to each of its pins: what lies on the way, in that order.
    pub ways: Vec<Vec<Step>>,
}

/// One thing a load's current goes through.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub what: What,
    /// The part of the load's own current that goes this way: under 1 where ways lie side by side, none where nothing says how much.
    pub part: Option<f64>,
    /// Upper bounds on all that goes through it: everything running, and the one load that adds most at its peak. None where a load's amps are not
    /// said.
    pub amps: Option<(f64, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// A core of a wire, both by name; the core's is empty in a wire of one.
    Wire {
        wire: String,
        core: String,
    },
    /// A fuse or breaker, between its pins.
    Fuse {
        pins: [String; 2],
        hold: Option<ByHeat>,
        trip: Option<ByHeat>,
        volts: Option<f64>,
    },
    /// A contact that is closed in this state.
    Contact {
        pins: [String; 2],
    },
    Resistor {
        pins: [String; 2],
        ohms: f64,
    },
}

/// Nominal DC supply across each part's load pins. Keep the range over powered
/// switch states. A load's own input rating is never evidence of its supply.
pub fn supplies(w: &Wiring) -> BTreeMap<String, (f64, f64)> {
    let w = w.in_order();
    let mut out = BTreeMap::new();
    for own in Machines::of(&w).each() {
        let plan = Plan::new(&own);
        for world in plan.switched_on(Unsaid::Start).states() {
            for (i, load) in world.w.loads.iter().enumerate() {
                if world.idle[i] || !matches!(load.pins.len(), 2 | 3) {
                    continue;
                }
                let part = &world.w.pins[load.pins[0]].part;
                let v = crate::volts::across(world, &load.pins);
                if v.as_ref().is_some_and(|v| v.most == 0.0) {
                    continue;
                }
                let range = v.filter(|v| v.straight && v.ac == load.ac).map(|v| (v.least, v.most));
                out.entry(part.clone())
                    .and_modify(|old: &mut Option<(f64, f64)>| {
                        *old = old.zip(range).map(|((a, b), (c, d))| (a.min(c), b.max(d)));
                    })
                    .or_insert(range);
            }
        }
    }
    out.into_iter().filter_map(|(part, v)| Some((part, v?))).collect()
}

/// Every load that is fed, in every state the machine was found in; the state it runs in first. A load that is fed the same
/// way in several is told once.
pub fn circuit(w: &Wiring) -> Vec<Fed> {
    let w = w.in_order();
    let mut all: Vec<Fed> = vec![];
    for own in Machines::of(&w).each() {
        let plan = Plan::new(&own);
        for world in plan.switched_on(Unsaid::Start).states() {
            for fed in in_state(world) {
                let same = |o: &Fed| o.load == fed.load && o.source == fed.source && o.ways == fed.ways;
                if !all.iter().any(same) {
                    all.push(fed);
                }
            }
        }
    }
    all
}

fn in_state(world: &World) -> Vec<Fed> {
    let w = world.w;
    let mut flows = flows(world);
    flows.without_typical(w);
    let name = |p: Pin| w.name(p).to_string();
    let fed = |(f, feed): (usize, &crate::flow::Feed)| {
        let load = &w.loads[feed.load()?];
        let (s, on) = feed.by.first()?;
        let source = world.source(*s);
        let ends: Vec<(Pin, Pin)> = load.pins.iter().filter_map(|&p| Some((source.pins[stands(on, p)?], p))).collect();
        Some(Fed {
            load: load.pins.iter().map(|&p| name(p)).collect(),
            set: world.switched(),
            how: world.how.clone(),
            source: ends.iter().map(|e| name(e.0)).collect(),
            volts: source.volts.filter(|_| !feed.through_ohms).and_then(|v| power::reaches(world, feed, &flows).map(|lost| v.0 - lost)),
            amps: match &feed.most {
                Some(m) => (feed.amps.is_ok().then_some(m.running), Some(m.peak)),
                None => feed.amps.as_ref().map_or((None, feed.peak.and_then(|p| p.most)), |&(amps, peak)| (Some(amps), Some(peak))),
            },
            ways: ends.iter().map(|&(from, to)| way(world, &flows, f, from, to)).collect(),
        })
    };
    flows.feeds.iter().enumerate().filter_map(fed).collect()
}

/// What draw `f` goes through between two pins, from the first: by how far on it is, so that ways side by side stand together.
fn way(world: &World, flows: &Flows, f: usize, from: Pin, to: Pin) -> Vec<Step> {
    let w = world.w;
    let mut edges: Vec<(Edge, Pin, Pin)> = vec![];
    for &e in flows.feeds[f].shares.keys() {
        match e {
            Edge::Core(i) => edges.extend(w.cores[i].ends[0].zip(w.cores[i].ends[1]).map(|(a, b)| (e, a, b))),
            Edge::Join(i) => edges.push((e, w.joins[i].a, w.joins[i].b)),
            Edge::Source(..) => {}
        }
    }
    edges.sort_unstable();
    let far = |from: Pin| {
        let mut far = BTreeMap::from([(from, 0usize)]);
        let mut next = vec![from];
        while let Some(p) = next.pop() {
            for &(_, a, b) in &edges {
                let on = far[&p] + 1;
                for (x, y) in [(a, b), (b, a)] {
                    if x == p && far.get(&y).is_none_or(|&had| on < had) {
                        far.insert(y, on);
                        next.push(y);
                    }
                }
            }
        }
        far
    };
    let far = far(from);
    if !far.contains_key(&to) {
        return vec![];
    }
    edges.retain(|e| far.contains_key(&e.1));
    edges.sort_by_key(|e| (far[&e.1].min(far[&e.2]), far[&e.1].max(far[&e.2]), e.0));
    edges.into_iter().filter_map(|(e, ..)| step(world, flows, f, e)).collect()
}

fn step(world: &World, flows: &Flows, f: usize, e: Edge) -> Option<Step> {
    let w = world.w;
    let what = match e {
        Edge::Core(i) => What::Wire { wire: w.cores[i].wire.clone(), core: w.cores[i].core.clone() },
        Edge::Join(i) => {
            let j = &w.joins[i];
            let pins = [w.name(j.a).to_string(), w.name(j.b).to_string()];
            match &j.how {
                How::Opens { hold, trip, volts } => {
                    let (source, _) = flows.feeds[f].by.first()?;
                    What::Fuse { pins, hold: hold.clone(), trip: trip.clone(), volts: volts.for_supply(world.source(*source).ac) }
                }
                How::Ohms(ohms) => What::Resistor { pins, ohms: *ohms },
                How::Copper if !j.when.is_empty() => What::Contact { pins },
                // Solid copper is no thing on the way.
                How::Copper => return None,
            }
        }
        Edge::Source(..) => return None,
    };
    let share = flows.feeds[f].shares[&e];
    let all = current::on_edge(flows, e);
    // (To a billionth: what differs by less is the reckoning's.)
    let round = |x: f64| (x * 1e9).round() / 1e9;
    Some(Step { what, part: (share.how != Split::Unknown).then_some(round(share.part.abs())), amps: all.known().map(|(run, peak)| (round(run), round(peak))) })
}
