//! A stated draw is what a load takes at work. Where the currents of two run against each other, the wire carries more while one of them is idle.

use crate::current::drawer;
use crate::flow::{Draw, Edge, Flows, Share, Split};
use crate::power::upstream;
use crate::world::World;
use crate::{HANGS, LoadKind, NO_FAULT, amperes, at_most, change};
use ink_claims::Fact;
use std::collections::{BTreeMap, BTreeSet};

/// More ways than this at a contact are bounded one by one, not together: each one more doubles the work.
const TOGETHER: usize = 6;

/// A draw at this place.
struct Draws {
    feed: usize,
    /// What it takes at the least, at work, and at its peak.
    least: f64,
    runs: f64,
    peak: f64,
    /// The share of it that goes each way.
    ways: Vec<f64>,
    /// The input of a board that its power comes in by, and what each ampere of it takes there with nothing lost.
    by: Option<(usize, f64)>,
}

/// The draws that make most of `gain`, each ampere's worth, at no more than `top` of each. What feeds a load through a board draws for it, or
/// all that is stated of it. So either every ampere of the load costs its share there, or all of them the whole of that input.
fn most(all: &[Draws], top: &[f64], gain: &[f64], f: usize, price: f64, amps: &mut [f64]) -> f64 {
    let gain_here = gain[f] - price;
    let fed = |amps: &mut [f64], price: &dyn Fn(f64) -> f64| -> f64 {
        (0..all.len()).filter_map(|g| all[g].by.filter(|by| by.0 == f).map(|by| (g, by.1))).map(|(g, share)| most(all, top, gain, g, price(share), amps)).sum()
    };
    if gain_here >= 0.0 {
        amps[f] = top[f];
        return gain_here * top[f] + fed(amps, &|_| 0.0);
    }
    let (mut full, mut lean) = (amps.to_vec(), amps.to_vec());
    let at_full = gain_here * top[f] + fed(&mut full, &|_| 0.0);
    let at_lean = gain_here * all[f].least + fed(&mut lean, &|share| -gain_here * share);
    if at_full > at_lean {
        full[f] = top[f];
        amps.copy_from_slice(&full);
        return at_full;
    }
    let needs: f64 = (0..all.len()).filter_map(|g| all[g].by.filter(|by| by.0 == f).map(|by| by.1 * lean[g])).sum();
    lean[f] = needs.clamp(all[f].least, top[f]);
    amps.copy_from_slice(&lean);
    at_lean
}

/// The most that goes through a place while some of its draws are idle.
struct Idling {
    amps: f64,
    /// Those that draw less then.
    less: BTreeSet<usize>,
}

/// By its `ways`, whichever of its draws are idle, with one of the others at its peak. None without a shared return.
fn idling(world: &World, flows: &Flows, ways: &[Vec<(usize, Share)>]) -> Option<Idling> {
    let mut at: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    let part = if ways.len() == 1 { 1.0 } else { 0.5 };
    let mut besides = 0.0;
    let mut mixed = vec![];
    let bounds = |f: usize| {
        let feed = &flows.feeds[f];
        let (runs, peak) = feed.least().ok()?;
        Some(feed.most.as_ref().map_or((runs, runs, peak), |m| (runs, m.running, m.peak)))
    };
    for (k, way) in ways.iter().enumerate() {
        // Only the ways with all draws on one axis go into the signed sum.
        let axis = way.iter().find(|(_, s)| s.how != Split::Unknown).map_or(0.0, |(_, s)| s.turn);
        let mut single = true;
        for (f, share) in way {
            if share.how == Split::Unknown {
                besides += part * bounds(*f)?.2;
                continue;
            }
            let [along, across] = Share { turn: share.turn - axis, ..*share }.wave();
            single &= across.abs() < 1e-9;
            at.entry(*f).or_insert_with(|| vec![0.0; ways.len()])[k] += along;
        }
        if !single {
            mixed.push(way);
            at.values_mut().for_each(|a| a[k] = 0.0);
        }
    }
    let against = |k: usize| at.values().any(|a| a[k] > 1e-9) && at.values().any(|a| a[k] < -1e-9);
    if !(0..ways.len()).any(against) {
        return None;
    }
    let mut all = vec![];
    for (feed, ways) in at {
        let (least, runs, peak) = bounds(feed)?;
        // A heater and a coil draw as long as they have power, and so do the resistors across a supply. A typical figure may be less.
        let steady = |l: usize| flows.feeds[feed].typical.is_none() && matches!(world.w.loads[l].load, Some(LoadKind::Resistive | LoadKind::Coil));
        let always = match flows.feeds[feed].draw {
            Draw::Load(l) => steady(l),
            Draw::Line(_) => flows.lines.iter().filter(|line| line.feed == feed).flat_map(|line| &line.of).all(|o| steady(o.0)),
            Draw::Ohms(_) => true,
        };
        all.push(Draws { feed, least: if always { least } else { 0.0 }, runs, peak, ways, by: None });
    }
    // The input that feeds a draw straight is the one of those above it that all the others are above.
    let above: Vec<BTreeSet<usize>> = all.iter().map(|d| upstream(world, flows, &flows.feeds[d.feed])).collect();
    for d in 0..all.len() {
        let first = (0..all.len()).find(|&g| above[d].contains(&all[g].feed) && above[d].iter().filter(|&&u| u != all[g].feed).eq(above[g].iter()));
        let volts = |d: &Draws| flows.feeds[d.feed].by.iter().map(|&(s, _)| world.source(s).volts.filter(|_| !world.source(s).ac)).collect::<Option<Vec<_>>>();
        all[d].by = first.map(|g| {
            let share = volts(&all[d])
                .zip(volts(&all[g]))
                .map_or(0.0, |(gives, takes)| gives.iter().map(|v| v.0).fold(f64::INFINITY, f64::min) / takes.iter().map(|v| v.1).fold(0.0, f64::max));
            (g, if share.is_finite() { share } else { 0.0 })
        });
    }
    // A contact hands what its one wire brings on to its part: the same twice, and not two that may differ.
    let mut apart: Vec<(usize, f64)> = vec![];
    for k in (0..ways.len()).filter(|&k| all.iter().any(|d| d.ways[k].abs() > 1e-9)) {
        let same = |sign: f64, j: usize| all.iter().all(|d| (d.ways[k] - sign * d.ways[j]).abs() < 1e-9);
        match apart.iter_mut().find(|(j, _)| same(1.0, *j) || same(-1.0, *j)) {
            Some((_, times)) => *times += part,
            None => apart.push((k, part)),
        }
    }
    let mut found = Idling { amps: 0.0, less: BTreeSet::new() };
    // Other contacts can feed loads between different pairs of phases. For those ways, square the
    // vector sum and omit any negative cross terms. This bounds them separately without assuming
    // cancellation. It is exact for the two phases of current on a shared line, 60 degrees apart.
    let mixed: Vec<_> = mixed
        .into_iter()
        .map(|way| way.iter().filter(|(_, s)| s.how != Split::Unknown).map(|(f, s)| (all.binary_search_by_key(f, |d| d.feed).unwrap(), s.wave())).collect::<Vec<_>>())
        .collect();
    // The same one is at its peak in every way.
    for one in (0..all.len()).filter(|&d| all[d].peak > all[d].runs).map(Some).chain([None]) {
        let top: Vec<f64> = all.iter().enumerate().map(|(d, of)| if Some(d) == one { of.peak } else { of.runs }).collect();
        let (mut sum, mut idle) = (besides, BTreeSet::new());
        for way in &mixed {
            let mut square = 0.0;
            for &(i, [x, y]) in way {
                for &(j, [u, v]) in way {
                    square += (x * u + y * v).max(0.0) * top[i] * top[j];
                }
            }
            sum += part * square.sqrt();
        }
        for ways in apart.chunks(if apart.len() <= TOGETHER { TOGETHER } else { 1 }) {
            let (mut best, mut less) = (0.0, vec![]);
            // Each way one time to and one time fro.
            for signs in 0..1usize << ways.len() {
                let sign = |k: usize| if signs >> k & 1 == 1 { -1.0 } else { 1.0 };
                let gain: Vec<f64> = all.iter().map(|d| ways.iter().enumerate().map(|(k, (way, times))| sign(k) * times * d.ways[*way]).sum()).collect();
                let mut amps = vec![0.0; all.len()];
                (0..all.len()).filter(|&d| all[d].by.is_none()).for_each(|d| _ = most(&all, &top, &gain, d, 0.0, &mut amps));
                let goes = gain.iter().zip(&amps).map(|(g, a)| g * a).sum::<f64>();
                if goes > best {
                    best = goes;
                    less = (0..all.len()).filter(|&d| !at_most(top[d], amps[d])).collect();
                }
            }
            sum += best;
            idle.extend(less.into_iter().map(|d| all[d].feed));
        }
        if sum > found.amps {
            found = Idling { amps: sum, less: idle };
        }
    }
    Some(found)
}

/// The idle case alone. The caller also checks the running currents and their peaks.
pub fn on_edge(world: &World, flows: &Flows, e: Edge) -> f64 {
    flows.on.get(&e).filter(|way| way.len() > 1).map_or(0.0, |way| through(world, flows, std::slice::from_ref(way)))
}

/// The same through one or more contacts, by all their `ways`.
pub fn through(world: &World, flows: &Flows, ways: &[Vec<(usize, Share)>]) -> f64 {
    idling(world, flows, ways).filter(|i| !i.less.is_empty()).map_or(0.0, |idle| idle.amps)
}

/// A fuse chosen for the net draw may open when one of the opposing loads switches off.
pub fn before_sizing(amps: f64) -> String {
    format!("check for up to {} while a load is idle, including any peak, before choosing a fuse", amperes(amps))
}

/// An answer that found no fault with every draw at work, asked again with some of them idle.
pub fn or_idle(world: &World, flows: &Flows, ways: &[Vec<(usize, Share)>], to: &str, mut f: Fact) -> Fact {
    let Some(limit) = f.terms.iter().find(|t| t.0 == "limit").map(|t| t.1).filter(|_| f.held == Some(NO_FAULT)) else { return f };
    let Some(idling) = idling(world, flows, ways).filter(|i| !at_most(i.amps, limit) && !i.less.is_empty()) else { return f };
    let names = idling.less.iter().map(|&d| drawer(world.w, flows.feeds[d].draw)).collect::<Vec<_>>().join(", ");
    let (draw, their, they) = if idling.less.len() == 1 { ("draws", "its", "it draws") } else { ("draw", "their", "they draw") };
    let says = format!("{names} always {draw} enough: {their} current runs against the rest, and while {they} little up to {} go through here", amperes(idling.amps));
    (f.held, f.value, f.margin) = (Some(HANGS), Some(idling.amps), Some(limit - idling.amps));
    f.notes[0] = format!("a fault, unless {says}. With all at work, {}", f.notes[0].trim_start_matches("as it runs, "));
    change(f, to)
}
