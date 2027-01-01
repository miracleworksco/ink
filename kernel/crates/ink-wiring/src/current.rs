//! `current`: a conductor, contact, fuse or supply that carries more than it is good for, with everything running and the one
//! load that adds most at its peak.

use crate::flow::{Draw, Edge, Flows, Peak, Share, Split, driven};
use crate::heat::Heat;
use crate::idle::or_idle;
use crate::world::World;
use crate::{ByHeat, Condition, Contact, HANGS, How, LoadKind, NO_FAULT, NOT_SAID, NotSaid, Pin, Termination, Wiring, amperes, at_most, change, copper, fact, lacking, n};
use ink_claims::{Fact, Lack, Verdict, Whose, lack};
use std::collections::{BTreeMap, BTreeSet};
use std::slice::from_ref;

/// What one thing carries: its shares of every draw, as phasors.
#[derive(Default)]
pub struct Carries {
    /// Everything running, and with the one load that adds most at its peak.
    running: f64,
    pub peak: f64,
    /// The same of the loads whose running amps are said: one that says only its peak adds that to the peak, and is `open` besides.
    said: f64,
    /// Every load at its peak at once.
    all: f64,
    /// What may flow besides or against it, that nothing says how much of.
    besides: f64,
    /// What loads may take over that, by volts nobody says or between two that a maker does.
    more: f64,
    extra_running: f64,
    opposing: f64,
    maybe: BTreeSet<String>,
    /// Loads whose amps nothing says.
    pub open: BTreeSet<NotSaid>,
    against_it: bool,
    /// The least that is sure where a draw nobody said runs against another: with everything running, and while the load of this
    /// number is at its stated peak.
    steady: f64,
    at_peak: BTreeMap<usize, f64>,
    /// The least of it if every typical figure is as said.
    as_said: f64,
    typical: BTreeSet<String>,
    rests: BTreeSet<String>,
    by_ohms: bool,
}

/// What goes through a place by its `ways`: one, of an edge, or half of each of all that meet at a contact.
fn carries(flows: &Flows, ways: &[&[(usize, Share)]]) -> Carries {
    let part = if ways.len() == 1 { 1.0 } else { 0.5 };
    let mut c = Carries::default();
    let mut sums = vec![[0.0f64; 2]; ways.len()];
    let mut peaks = sums.clone();
    let mut raises: BTreeMap<usize, Vec<(usize, [f64; 2])>> = BTreeMap::new();
    let mut extra_peak = BTreeMap::<usize, f64>::new();
    let mut only: BTreeMap<usize, Vec<(usize, [f64; 2])>> = BTreeMap::new();
    let mut unknown = vec![];
    let mut split = false;
    let mut estimates = BTreeMap::<(usize, usize), [f64; 2]>::new();
    let mut uncertain: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    for (k, (f, share)) in ways.iter().enumerate().flat_map(|(k, way)| way.iter().map(move |s| (k, s))) {
        let feed = &flows.feeds[*f];
        c.by_ohms |= share.how == Split::ByOhms;
        c.rests.extend(feed.rests.clone());
        c.typical.extend(feed.typical.clone());
        c.typical.extend(feed.typical_peak.clone());
        let wave = share.wave();
        if let Some(m) = &feed.most {
            c.maybe.insert(m.why.why.clone());
            // A draw can enter and leave a contact. Sum its signed shares on each way first.
            uncertain.entry(*f).or_insert_with(|| vec![0.0; ways.len()])[k] += share.part;
        }
        match feed.least() {
            Err(why) => {
                c.open.extend(why.iter().cloned());
                split |= share.how == Split::Unknown;
                unknown.push((*f, k, wave));
                match feed.peak {
                    Some(p) if share.how == Split::Unknown => {
                        if let Some(top) = p.most {
                            c.besides += part * top;
                        }
                    }
                    Some(Peak { least: peak, most }) => {
                        if let Some(top) = most.filter(|&top| top > peak) {
                            *extra_peak.entry(*f).or_default() += part * share.part.abs() * (top - peak);
                        }
                        (0..2).for_each(|i| peaks[k][i] += wave[i] * peak);
                        only.entry(*f).or_default().push((k, wave.map(|x| x * peak)));
                    }
                    None => {}
                }
            }
            Ok((_, peak)) if share.how == Split::Unknown => c.besides += part * peak,
            Ok((amps, peak)) => {
                (0..2).for_each(|i| (sums[k][i], peaks[k][i]) = (sums[k][i] + wave[i] * amps, peaks[k][i] + wave[i] * peak));
                if feed.typical.is_some() {
                    let net = estimates.entry((k, *f)).or_default();
                    (0..2).for_each(|i| net[i] += wave[i] * amps);
                }
                raises.entry(*f).or_default().push((k, wave.map(|x| x * (peak - amps))));
            }
        }
    }
    let whole = |sums: &[[f64; 2]]| part * sums.iter().map(|s| s[0].hypot(s[1])).sum::<f64>();
    // A typical load may draw less, so its return cannot be relied on to
    // cancel another load. Bound both components of each phasor separately.
    let upper = |s: &[[f64; 2]]| {
        if estimates.is_empty() {
            return whole(s);
        }
        let (mut lo, mut hi) = (s.to_vec(), s.to_vec());
        for (&(k, _), wave) in &estimates {
            for i in 0..2 {
                lo[k][i] -= wave[i].max(0.0);
                hi[k][i] -= wave[i].min(0.0);
            }
        }
        for (a, b) in lo.iter_mut().zip(hi) {
            *a = [a[0].abs().max(b[0].abs()), a[1].abs().max(b[1].abs())];
        }
        whole(&lo)
    };
    let with_peak = |of: &Vec<(usize, [f64; 2])>, bound: bool| {
        let mut sums = sums.clone();
        of.iter().for_each(|(k, r)| (0..2).for_each(|i| sums[*k][i] += r[i]));
        if bound { upper(&sums) } else { whole(&sums) }
    };
    let raised = |of| with_peak(of, false);
    c.running = whole(&sums);
    c.said = raises.values().map(raised).fold(c.running, f64::max);
    c.peak = only.values().map(raised).fold(c.said, f64::max);
    c.all = whole(&peaks);
    // An uncertain draw can increase the length of the sum by at most the length of
    // its increase. Count each load once, even where it enters and leaves a terminal.
    for (f, parts) in uncertain {
        let feed = &flows.feeds[f];
        let m = feed.most.as_ref().expect("uncertain draw");
        let (run, peak) = feed.least().expect("bounded draw");
        let scale = part * parts.iter().map(|x| x.abs()).sum::<f64>();
        // Only the uncertain part can cancel an already counted draw. Check the
        // direction against both the running sum and each single-load peak.
        let opposes = |(k, net): (usize, &f64)| {
            let share = ways[k].iter().find(|s| s.0 == f).expect("the draw goes this way").1;
            let [x, y] = Share { part: *net, ..share }.wave();
            let dot = x * sums[k][0] + y * sums[k][1];
            dot < 0.0 || raises.values().chain(only.values()).flatten().any(|(j, r)| k == *j && dot + x * r[0] + y * r[1] < 0.0)
        };
        if parts.iter().enumerate().filter(|(_, net)| **net != 0.0).any(opposes) {
            c.opposing += scale * (m.running - run).max(m.peak - peak);
        }
        let running = scale * (m.running - run);
        c.extra_running += running;
        extra_peak.insert(f, scale * (m.peak - peak) - running);
    }
    if !extra_peak.is_empty() || !estimates.is_empty() {
        // Raise only one load at a time, including when a different load has a known peak.
        let run = upper(&sums);
        let most = raises.iter().chain(&only).map(|(f, r)| with_peak(r, true) + extra_peak.get(f).copied().unwrap_or_default()).fold(run, f64::max);
        c.more = (most + c.extra_running - c.peak).max(0.0);
        c.extra_running += run - c.running;
        if !estimates.is_empty() && (run > c.running || raises.values().chain(only.values()).any(|r| with_peak(r, true) > raised(r))) {
            c.against_it = true;
            c.maybe.insert("a typical current may be too small to cancel the opposing draw".into());
        }
    }
    // What nobody said the amps of may only add to it, unless it runs against it.
    let against = |a: &[f64; 2], b: &[f64; 2]| a[0] * b[0] + a[1] * b[1] < 0.0;
    let mut unsaid = split || unknown.iter().any(|(_, k, w)| against(w, &sums[*k]) || unknown.iter().any(|(_, j, v)| j == k && against(v, w)));
    // What is sure of `then`, beside every other draw nobody said but that of `but`. One that runs against it, or against another of
    // them, takes away its stated peak at the most, and all where it states none.
    let sure = |then: &[[f64; 2]], but: Option<usize>| {
        let others = || unknown.iter().filter(|u| Some(u.0) != but).map(|(f, k, w)| (flows.feeds[*f].peak.and_then(|p| p.most), *k, w));
        let mut less = c.besides + c.opposing;
        for (most, k, w) in others() {
            if against(w, &then[k]) || others().any(|(other, j, v)| j == k && against(v, w) && (most.is_some() || other.is_none())) {
                less += part * w[0].hypot(w[1]) * most.unwrap_or(f64::INFINITY);
            }
        }
        if split || !estimates.is_empty() { 0.0 } else { (whole(then) - less).max(0.0) }
    };
    let steady = sure(&sums, None);
    let mut at_peak = BTreeMap::new();
    for (&f, of) in only.iter().chain(raises.iter().filter(|(_, of)| of.iter().any(|(_, r)| *r != [0.0; 2]))) {
        let mut then = sums.clone();
        of.iter().for_each(|(k, r)| (0..2).for_each(|i| then[*k][i] += r[i]));
        // (Where the rest cancel, it runs against none of them till one is at its peak.)
        unsaid |= unknown.iter().any(|(g, k, w)| *g != f && against(w, &then[*k]));
        // An unbounded draw can still increase beyond its required peak and cancel another draw.
        let unbounded = flows.feeds[f].peak.is_some_and(|p| p.most.is_none());
        at_peak.insert(f, sure(&then, (!unbounded).then_some(f)));
    }
    (c.steady, c.at_peak) = (steady, at_peak);
    c.against_it |= unsaid;
    c.as_said = if unsaid { 0.0 } else { (c.peak - c.besides - c.opposing).max(0.0) };
    // What is sure of one of its ways goes through a contact, whatever the others take from each other. (Of a split share its own
    // part is not known.)
    if c.against_it && ways.len() > 1 && !split {
        for one in ways.iter().map(|way| carries(flows, &[way])) {
            c.steady = c.steady.max(one.running_min());
            for (f, sure) in &mut c.at_peak {
                *sure = sure.max(one.at_peak.get(f).copied().unwrap_or(one.running_min()));
            }
        }
    }
    c
}

impl Carries {
    fn most(&self) -> f64 {
        self.peak + self.more + self.besides
    }

    /// Upper bounds running and with one load at its peak.
    pub fn known(&self) -> Option<(f64, f64)> {
        (self.open.is_empty() && self.besides == 0.0).then_some((self.running + self.extra_running, self.most()))
    }

    pub fn running_min(&self) -> f64 {
        if self.against_it { self.steady } else { (self.running - self.besides - self.opposing).max(0.) }
    }

    fn pulse_only(&self, limit: f64) -> bool {
        !at_most(self.surely(), limit) && at_most(self.running_min(), limit)
    }

    // A time belongs to one load at its stated peak. A split, a different
    // drive setting or overlapping pulses need their own timing.
    fn duration(&self, w: &Wiring, flows: &Flows, edge: Edge) -> Option<f64> {
        let [(f, share)] = &flows.on.get(&edge)?[..] else { return None };
        let feed = &flows.feeds[*f];
        let l = &w.loads[feed.load()?];
        if share.how != Split::Whole || share.part.abs() != 1. {
            return None;
        }
        // Changing the heater's running current does not change a separately
        // stated pulse. Do not clear it if continuous duty could also trip.
        if (feed.most.is_some() || feed.rests.is_some())
            && !(l.load == Some(LoadKind::Resistive) && !feed.through_ohms && w.set_of(&l.pins).is_none() && self.known().is_some_and(|(_, peak)| peak == self.peak))
        {
            return None;
        }
        let t = l.duration?;
        (t.is_finite() && t > 0. && l.peak == Some(self.peak) && w.loads.iter().filter(|other| crate::same_pins(&l.pins, &other.pins)).count() == 1).then_some(t)
    }

    fn pulse_fact(&self, name: String, held: Verdict, mut says: String, limit: f64) -> Fact {
        // A short pulse can pass even on a lead or fuse that cannot take
        // the upper continuous draw. Keep a definite pulse failure either way.
        let held = if held == NO_FAULT && !at_most(self.running + self.extra_running, limit) {
            says += &format!(". The continuous draw can still reach {} and exceed the rating", amperes(self.running + self.extra_running));
            HANGS
        } else {
            held
        };
        // Knowing that one start is safe says nothing about an unstated running draw.
        let held = if held == NO_FAULT && !self.open.is_empty() { NOT_SAID } else { held };
        let mut f = fact("current", name, held, says);
        f.value = Some(self.most());
        f.unit = "A".into();
        f.lacks = self.lacks();
        self.name_typical(&mut f);
        f.notes.extend(self.reasons().into_iter().map(str::to_owned).chain(self.maybe.iter().cloned()));
        f
    }

    /// Which of the figures it rests on are typical ones.
    fn name_typical(&self, f: &mut Fact) {
        if !self.typical.is_empty() {
            f.notes[0].push_str(&format!(", based on {}", self.typical.iter().map(String::as_str).collect::<Vec<_>>().join(", ")));
        }
    }

    /// The least of it that is sure.
    pub fn surely(&self) -> f64 {
        if self.against_it { self.at_peak.values().copied().fold(self.steady, f64::max).min(self.peak) } else { (self.peak - self.besides - self.opposing).max(0.0) }
    }

    /// The amps of it that somebody said; none where nobody did.
    fn amount(&self) -> Option<String> {
        if (self.more > 0.0 || self.besides > 0.0) && self.open.is_empty() && amperes(self.surely()) != amperes(self.most()) {
            return Some(format!("{} to {}", amperes(self.surely()), amperes(self.most())));
        }
        (self.open.is_empty() || self.peak > 0.0).then(|| format!("{}{}", if self.open.is_empty() || self.against_it { "" } else { "at least " }, amperes(self.peak)))
    }

    /// Why some of it is not known, and the figures that lacks.
    fn reasons(&self) -> Vec<&str> {
        // NotSaid sorts by reason first. A single reason can need a figure from each load.
        let mut reasons: Vec<_> = self.open.iter().map(|o| o.why.as_str()).collect();
        reasons.dedup();
        reasons
    }

    fn why(&self) -> String {
        self.reasons().join("; ")
    }

    fn lacks(&self) -> Vec<ink_claims::Lack> {
        self.open.iter().map(|o| o.lack.clone()).collect()
    }

    /// Against what it is good for at the best: `limit` amps where nobody said what its neighbours carry, for `from`.
    fn against(&self, on: String, limit: f64, from: &str, to: &str) -> Fact {
        let amps = if self.against_it && !at_most(self.surely(), limit) {
            format!("at least {}{}", amperes(self.surely()), if at_most(self.running_min(), limit) { " with one load at its peak" } else { "" })
        } else if self.peak > self.said {
            format!("at least {} with one load at its peak", amperes(self.peak))
        } else if (self.more > 0.0 || self.besides > 0.0) && amperes(self.surely()) != amperes(self.most()) {
            format!("{} to {}", amperes(self.surely()), amperes(self.most()))
        } else if amperes(self.running) == amperes(self.peak) {
            amperes(self.peak)
        } else {
            format!("{} running, {} with one load at its peak", amperes(self.running), amperes(self.peak))
        };
        let says = format!("as it runs, it carries {amps}, and is good for {}: {from}", amperes(limit));
        let mut f = if !at_most(self.surely(), limit) {
            change(fact("current", on, Verdict::No, says), to)
        } else if !self.open.is_empty() && !at_most(self.as_said, limit) {
            let says = format!("it carries at least {}, and is good for {}: {from}", amperes(self.as_said), amperes(limit));
            change(fact("current", on, HANGS, format!("a fault, unless the actual current is less than typical: {says}")), to)
        } else if !self.open.is_empty() {
            let mut more = if self.said > 0.0 { format!(" beside {} of others", amperes(self.said)) } else { String::new() };
            if self.peak > self.said && self.said > 0.0 {
                more += &format!(", at least {} with one load at its peak", amperes(self.peak));
            }
            lacking("current", on, self.lacks(), format!("{}{more}; it is good for {}: {from}", self.why(), amperes(limit)))
        } else if !at_most(self.most(), limit) {
            change(fact("current", on, HANGS, format!("a fault, unless it is no more than {}: {says}", amperes(limit))), to)
        } else {
            fact("current", on, NO_FAULT, says)
        };
        self.name_typical(&mut f);
        f.notes.extend(self.maybe.iter().cloned());
        if f.held == Some(Verdict::No) && self.peak > self.said {
            f.notes.extend(self.reasons().into_iter().map(str::to_owned));
        }
        if self.all > self.peak * (1.0 + 1e-9) {
            f.notes.push(format!("with every load at its peak at once: {}", amperes(self.all)));
        }
        if self.besides > 0.0 {
            f.left_out.push(format!("how {} divide between ways side by side: nothing says", amperes(self.besides)));
        } else if self.by_ohms {
            f.notes.push("ways side by side divide by the ohms of their wires; their contacts are not counted".into());
        }
        (f.value, f.unit, f.margin) = (Some(self.most()), "A".into(), Some(limit - self.most()));
        f.terms = vec![("limit".into(), limit)];
        f.notes.extend((!self.rests.is_empty()).then(|| format!("it rests on {}", self.rests.iter().cloned().collect::<Vec<_>>().join(", "))));
        f
    }
}

pub fn on_edge(flows: &Flows, e: Edge) -> Carries {
    carries(flows, &[flows.on.get(&e).map_or(&[], |on| on)])
}

/// What goes on at a contact: its wires, its other half and its own part, which takes what they leave.
pub fn ways(flows: &Flows, p: Pin) -> Vec<Vec<(usize, Share)>> {
    let mut ways: Vec<Vec<(usize, Share)>> = flows.at[p].iter().map(|(e, _)| flows.on[e].clone()).collect();
    // (Of a share nobody knows, one that comes in alone goes on into the part.)
    let alone = |f: usize| ways.iter().flatten().filter(|s| s.0 == f).count() == 1;
    let rest = flows.at[p].iter().zip(&ways).flat_map(|((_, comes), way)| way.iter().map(move |(f, s)| (*f, Share { part: s.part * comes, ..*s })));
    // (What a load brings by one wire and takes away by another is no draw of the part.)
    let mut own: Vec<(usize, Share)> = vec![];
    for (f, s) in rest.filter(|(f, s)| s.how != Split::Unknown || alone(*f)) {
        match own.iter_mut().find(|(g, o)| *g == f && o.turn == s.turn) {
            Some((_, o)) => o.part += s.part,
            None => own.push((f, s)),
        }
    }
    own.retain(|(_, s)| s.part.abs() > 1e-9);
    ways.push(own);
    ways
}

/// What goes through a contact: what comes in, which is half of all that goes on at it.
pub fn at_pin(flows: &Flows, p: Pin) -> Carries {
    carries(flows, &ways(flows, p).iter().map(Vec::as_slice).collect::<Vec<_>>())
}

pub fn drawer(w: &Wiring, d: Draw) -> String {
    match d {
        Draw::Load(l) => w.names(&w.loads[l].pins),
        Draw::Line(l) => format!("{} and what is in line with it", w.names(&w.loads[l].pins)),
        Draw::Ohms(s) => format!("the resistors across {}", w.names(&w.sources[s].pins)),
    }
}

/// An overload must hold even with the neighbours at their least. To clear a
/// wire, it must also bear its load when those neighbours run at their most.
pub fn on_wire(world: &World, flows: &Flows, i: usize, check: impl Fn(copper::Iz) -> Fact) -> Result<Fact, String> {
    let w = world.w;
    if let Some([_, warm]) = w.cores[i].ambient_c {
        return on_wire_at(world, flows, i, Some(warm), &check);
    }
    // Where nobody says how warm it is there, its table's own ambient; and as warm as somebody says of another place it may be too, which asks
    // of what is good otherwise, and proves nothing.
    let answer = on_wire_at(world, flows, i, None, &check)?;
    let Some([_, warm]) = w.ambient_c.filter(|_| answer.held == Some(NO_FAULT)) else { return Ok(answer) };
    let there = on_wire_at(world, flows, i, Some(warm), &check)?;
    if there.held == Some(NO_FAULT) {
        return Ok(answer);
    }
    let name = &*answer.about.on;
    let says = format!("nobody says how warm it is there. At {} degC, as it is elsewhere in the design: {}", n(warm), there.notes[0]);
    let open = lacking(&answer.about.what, name, [lack(Whose::Design, "how warm it is around {}", name)], says);
    Ok(change(open, "say how warm it is there, (ambient 25degC) in its wiring"))
}

fn on_wire_at(world: &World, flows: &Flows, i: usize, ambient_c: Option<f64>, check: &impl Fn(copper::Iz) -> Fact) -> Result<Fact, String> {
    let w = world.w;
    let copper::Heating { few, many, hold, uncertain_load } = among(world, flows, i);
    let rate = |group| copper::rating(&w.cores[i], ambient_c, group);
    let best = rate(few)?;
    let amps = best.amps;
    let answer = check(best);
    if answer.held != Some(NO_FAULT) || few == many {
        return Ok(answer);
    }
    let mut hot = match rate(many) {
        Ok(worst) if worst.amps >= amps => return Ok(answer),
        Ok(worst) => check(worst),
        Err(why) => {
            let on = answer.about.on;
            lacking(&answer.about.what, &*on, [lack(Whose::Maker, CONDUCTOR, &on)], why)
        }
    };
    if hot.held == Some(NO_FAULT) {
        return Ok(hot);
    }
    // A failure only at the upper bound is conditional, including for protection.
    if hot.held == Some(Verdict::No) {
        hot.held = Some(HANGS);
        hot.strength = None;
    }
    let c = &w.cores[i];
    let (group, length) = match hold {
        Some(b) => {
            let names = b.cores.iter().map(|&j| w.cores[j].wire.as_str()).collect::<BTreeSet<_>>();
            (format!("loom of {}", names.into_iter().collect::<Vec<_>>().join(", ")), b.length_mm.is_none())
        }
        None => (format!("cable {}", c.wire), c.length_mm.is_none() && !matches!(c.size, Some(crate::Size::Mm2(_)))),
    };
    let question = match (length, uncertain_load) {
        (true, true) => "whether the shared run exceeds 600 mm and which conductors carry load together",
        (true, false) => "whether the shared run exceeds 600 mm",
        (false, _) => "which conductors carry load together",
    };
    hot.notes[0] = format!("if all possible neighbours heat it, {}", hot.notes[0]);
    hot.notes.push(format!("for the {group}, what matters is {question}"));
    hot.used = vec![ink_claims::about("heating", &group)];
    Ok(hot)
}

/// A size of its kind that carries so much there.
pub fn thick_enough(world: &World, flows: &Flows, i: usize, amps: f64) -> Option<String> {
    copper::thick_enough(&world.w.cores[i], world.w.warmest(i), among(world, flows, i).many, amps)
}

fn among<'a>(world: &World<'a>, flows: &Flows, i: usize) -> copper::Heating<'a> {
    copper::among(world.w, i, |j| {
        let c = on_edge(flows, Edge::Core(j));
        let least = c.running_min();
        // Even with no running current stated, a peak may rule out heating.
        let most = c.known().map(|(_, peak)| peak).or_else(|| {
            flows
                .on
                .get(&Edge::Core(j))?
                .iter()
                .map(|(g, share)| {
                    let f = &flows.feeds[*g];
                    let peak = f.most.as_ref().map(|m| m.peak).or_else(|| f.least().ok().map(|a| a.1)).or(f.peak.and_then(|p| p.most))?;
                    Some(if share.how == Split::Unknown { peak } else { share.part.abs() * peak })
                })
                .sum()
        });
        // A shared return can heat its neighbours even when the running currents cancel.
        (least, most.map(|peak| peak.max(crate::idle::on_edge(world, flows, Edge::Core(j)))))
    })
}

/// The wire on this contact, directly or through the matching plug on a board header.
/// Never follow the supply net past the connector, or use a PCB trace as the wire.
fn contact_wire<'a>(world: &'a World, flows: &Flows, p: Pin, table: &'a crate::ContactLoading) -> Option<(Option<&'a crate::Core>, &'a crate::ContactLoading)> {
    let w = world.w;
    let other = |p, i: usize| {
        let j = &w.joins[i];
        if j.a == p { j.b } else { j.a }
    };
    let through = |p| {
        let mut pins = world.copper.edges(p).filter_map(|edge| {
            let Edge::Join(i) = edge else { return None };
            let q = other(p, i);
            (w.part(p) == w.part(q) && w.joins[i].how == How::Copper).then_some(q)
        });
        let q = pins.next()?;
        pins.next().is_none().then_some(q)
    };
    let (back, face) = if w.pins[p].port == table.wire_port { (p, through(p)?) } else { (through(p)?, p) };
    if w.pins[back].port != table.wire_port {
        return None;
    }
    if w.pins[back].fitted {
        // The board mate and the conductor meet at the same pin. Only resolve
        // this simple case. A second contact table needs both halves considered.
        // Flows lists cores before joins, regardless of the order in the design.
        let [(Edge::Core(c), _), (Edge::Join(j), _)] = flows.at[back].as_slice() else { return None };
        let board = other(back, *j);
        if w.pins[board].loading.is_some() {
            return None;
        }
        // Flows omit idle and open branches. Count physical connections too:
        // just the wire, the mate and the copper between the two faces.
        if world.plan.connections[back] != 3 || world.plan.connections[face] != 1 {
            return None;
        }
        return Some((Some(&w.cores[*c]), table));
    }
    let wire = |p: Pin| {
        let [(Edge::Core(i), _)] = flows.at[p].as_slice() else { return None };
        Some(&w.cores[*i])
    };
    // On a header, follow the mating receptacle out to its wire. The trace is irrelevant.
    if let [(Edge::Join(i), _)] = flows.at[back].as_slice() {
        return Some((wire(through(other(back, *i))?), table));
    }
    let own = wire(back);
    if let [(Edge::Join(i), _)] = flows.at[face].as_slice() {
        let q = other(face, *i);
        if let Some(mate) = w.pins[q].loading.as_deref().filter(|t| t.source == table.source) {
            if w.pins[q].port == mate.wire_port {
                return Some((own, mate)); // The header's table covers both halves.
            }
            let own = own?;
            let far = wire(through(q)?)?;
            return Some((Some(if copper::area(far.loose_size.or(far.size)?) < copper::area(own.loose_size.or(own.size)?) { far } else { own }), table));
        }
    }
    Some((own, table))
}

pub fn loaded_contact(world: &World, flows: &Flows, p: Pin, limit: f64, from: &str, judge: impl Fn(f64, &str) -> Fact) -> Fact {
    match contact_limit(world, flows, p, limit, from, &judge) {
        Ok(iz) => judge(iz.amps, &iz.from),
        Err(why) => why,
    }
}

fn contact_limit(world: &World, flows: &Flows, p: Pin, limit: f64, from: &str, judge: &impl Fn(f64, &str) -> Fact) -> Result<copper::Iz, Fact> {
    let w = world.w;
    let pin = &w.pins[p];
    let hard = || copper::Iz { amps: limit, from: from.into() };
    let Some(table) = &pin.loading else { return Ok(hard()) };
    let carries = at_pin(flows, p);
    let loaded = flows.loaded.get(&table.wire_port).copied().unwrap_or(0);
    let single = if table.single.is_empty() {
        format!("{} for one contact alone", amperes(limit))
    } else {
        let ratings = table.single.iter().map(|(name, a)| format!("{name} {}", amperes(*a))).collect::<Vec<_>>().join(", ");
        format!("For one contact alone, {ratings}")
    };
    let highest = table.single.iter().map(|(_, a)| *a).fold(limit, f64::max);
    let (wire, table) = contact_wire(world, flows, p, table).unwrap_or((None, table));
    let size = wire.and_then(|c| c.loose_size.or(c.size));
    if let Some(rating) = &table.at_awg {
        let gauge = rating.gauge;
        let from = format!("{} gives {} on {gauge} AWG", table.source, amperes(limit));
        let Some(size) = size else {
            let best = judge(limit, &from);
            if matches!(best.held, Some(Verdict::No | HANGS)) {
                return Err(best);
            }
            return Err(lacking("current", &pin.name, [lack(Whose::Design, "the size of the wire on {}", &pin.name)], format!("{from}. Check the wire size")));
        };
        if let Some(part) = wire.and_then(|c| c.part.as_ref())
            && let Some((_, _, source)) = rating.leads.iter().find(|(id, awg, _)| id == part && size == crate::Size::Awg(*awg))
        {
            return Ok(copper::Iz { amps: limit, from: format!("{source} rates {} at {}", part[1], amperes(limit)) });
        }
        let area = |awg| copper::area(crate::Size::Awg(awg));
        if copper::area(size) >= area(gauge) && copper::area(size) <= area(rating.thickest).max(rating.max_mm2) {
            return Ok(copper::Iz { amps: limit, from });
        }
        let wire = copper::size_name(size);
        let thinner = copper::area(size) < area(gauge);
        // Fitting a wire too large for the plug cannot waive an overload
        // already found at its port limit before looking up the wire.
        if thinner || pin.fitted {
            let why = if thinner { format!("The thinner {wire} cannot raise that limit") } else { format!("The {wire} is outside the rated range") };
            let best = judge(limit, &format!("{from}. {why}"));
            if matches!(best.held, Some(Verdict::No | HANGS)) {
                return Err(best);
            }
        }
        let of = lack(Whose::Maker, &format!("what one contact of {{}} may carry on {wire}"), &table.source);
        let mut question = lacking("current", &pin.name, [of], format!("{from} only. Check the current rating for {wire}"));
        question.used.push(ink_claims::about("contact wire", &format!("{from}, wired with {wire}")));
        if carries.open.is_empty() {
            question.value = Some(carries.most());
            question.unit = "A".into();
        }
        return Err(question);
    }
    // A graph alone gives no tabulated point to compare against. The name
    // on a contact and a separate agency test are not a derating curve.
    if table.loaded.is_empty() {
        let wire = size.map_or_else(|| "its wire".into(), copper::size_name);
        let other = if table.single.is_empty() { String::new() } else { format!("{single}. ") };
        let of = match size {
            None => lack(Whose::Design, "the size of the wire on {}", &pin.name),
            Some(_) => lack(Whose::Maker, &format!("the current rating of {{}} on {wire} at the working temperature"), &pin.name),
        };
        return Err(lacking("current", &pin.name, [of], format!("{other}Check {wire} at the working temperature against {}", table.source)));
    }
    let reference = size.and_then(|size| {
        let (count, row) = table.loaded.iter().find(|(count, _)| *count >= loaded)?;
        let (gauge, amps) = table.awg.iter().zip(row).find(|(g, _)| at_most(copper::area(crate::Size::Awg(**g)), copper::area(size)))?;
        Some((*amps, format!("{} for {count} loaded on {gauge} AWG ({loaded} loaded here)", table.source)))
    });
    let Some((amps, from)) = reference.filter(|_| loaded > 0) else {
        // Even with no usable row, no choice of wire could carry more than every figure.
        let ceiling = table.loaded.iter().flat_map(|(_, row)| row).copied().fold(highest, f64::max);
        if !table.loaded.is_empty() && !at_most(carries.surely(), ceiling) {
            return Ok(copper::Iz { amps: ceiling, from: format!("{single}. Even the highest figure in {} cannot cover this current", table.source) });
        }
        let of = match size {
            None => lack(Whose::Design, "the size of the wire on {}", &pin.name),
            Some(_) => lack(Whose::Maker, &format!("what one contact of {{}} may carry on its wire with {loaded} of them loaded"), &pin.name),
        };
        return Err(lacking(
            "current",
            &pin.name,
            [of],
            format!("{single}. Check wire size and loading ({loaded} contacts) against {} before relying on overload protection", table.source),
        ));
    };
    // Only a current above every applicable figure proves an overload.
    let highest = highest.max(amps);
    if !at_most(carries.surely(), highest) {
        return Ok(copper::Iz { amps: highest, from: format!("{single}. The {from} gives {}", amperes(amps)) });
    }
    if !at_most(carries.most(), amps.min(limit)) {
        let draw = match carries.known() {
            Some((_, peak)) if peak > carries.running => format!("up to {} with one load at its peak", amperes(peak)),
            Some((running, _)) => amperes(running),
            None => "an unknown share of the load".into(),
        };
        let lacks = if carries.open.is_empty() { vec![lack(Whose::Measured, "how hot the contact {} runs with its load", &pin.name)] } else { carries.lacks() };
        return Err(lacking(
            "current",
            &pin.name,
            lacks,
            format!("{}, {from}. This contact carries {draw}. {single}. Check temperature rise and overload protection", amperes(amps)),
        ));
    }
    Ok(copper::Iz { amps: amps.min(limit), from: if amps > limit { format!("{single}. The {from} gives {}", amperes(amps)) } else { from } })
}

/// The current allowed at every possible voltage and the most allowed at any of them.
pub struct Rating {
    /// Supply and printed rating for the same unanswered range question.
    range: Option<(String, String)>,
    /// Which of the contact's limits are for its supplies and what it switches.
    rows: Vec<usize>,
    least: f64,
    most: f64,
    missing: Lacks,
    absent: Option<Lacks>,
    rests: BTreeSet<String>,
    /// Which limit it is, and where its maker gives it by the temperature, at which.
    from: String,
    /// Which the most of it is, where that is what it is rated for at any temperature.
    plain: Option<String>,
    /// What would settle it.
    way: Option<String>,
}

/// Why something is not known, and each figure that lacks.
type Lacks = (String, Vec<Lack>);

impl Rating {
    fn one(amps: f64) -> Rating {
        let none = Lacks::default();
        Rating { range: None, rows: vec![], least: amps, most: amps, missing: none, absent: None, rests: BTreeSet::new(), from: String::new(), plain: None, way: None }
    }

    /// Which limit these amps are, its least or its most.
    pub fn from(&self, amps: f64) -> &str {
        self.plain.as_deref().filter(|_| amps == self.most && amps != self.least).unwrap_or(&self.from)
    }

    /// What `amount` is where it is warmest. Of a warmth that nobody says it may be all it is rated for, and beyond its maker's points too.
    fn by_heat(amount: &ByHeat, heat: impl Fn() -> Heat, what: &str, figure: &str, name: &str) -> Rating {
        if let ByHeat::One(amps) = amount {
            return Rating { from: what.into(), ..Rating::one(*amps) };
        }
        let heat = heat();
        let from = if amount.by_rating(heat.warm, false) { what.into() } else { format!("{what}{}", amount.from(heat.warm, &heat)) };
        let known = amount.at(heat.warm).map(|_| amount.carries(heat.warm));
        let (least, most) = (known.map_or(0.0, |k| k.0), known.filter(|_| !heat.assumed).map_or(amount.rated(), |k| k.1));
        let missing = (unsettled(&from, known, &heat), vec![warmth(&heat, heat.warm, figure, name)]);
        let plain = (most == amount.rated()).then(|| what.to_string());
        Rating { most, missing, from, plain, way: Some(amount.settles(&heat)), ..Rating::one(least) }
    }

    fn or(mut self, way: String) -> Rating {
        self.way = self.way.map(|first| format!("{first}; or {way}"));
        self
    }

    /// It is open, for want of what is missing.
    fn open(&self, what: &str, name: &str) -> Fact {
        let (why, lacks) = self.absent.as_ref().unwrap_or(&self.missing);
        let mut f = lacking(what, name, lacks.iter().cloned(), why);
        if self.absent.is_none()
            && let Some((supply, printed)) = &self.range
        {
            f.used = vec![ink_claims::about("supply range", supply), ink_claims::about("rated", printed)];
        }
        self.way.iter().fold(f, change)
    }

    pub fn judge(&self, what: &str, name: &str, judge: impl Fn(f64) -> Option<Fact>) -> Option<Fact> {
        let (why, lacks) = self.absent.as_ref().unwrap_or(&self.missing);
        let besides = |mut f: Fact| {
            f.notes.push(why.clone());
            if !f.lacks.is_empty() {
                crate::also(&mut f.lacks, lacks.clone());
            }
            f
        };
        // A fault even at the best rating still stands, and so does what hangs on something else: a load that nobody says.
        let at_best = |high: Fact| match high.held {
            Some(Verdict::No) => high,
            Some(HANGS) => besides(high),
            // (Where it wants the volts, what flows hangs on them too, and they are all to ask for.)
            Some(NOT_SAID) if self.way.is_some() => besides(high),
            _ => self.open(what, name),
        };
        // No rating applies at every possible voltage.
        if self.least == 0.0 && !self.missing.0.is_empty() {
            return judge(self.most).map(at_best);
        }
        let mut low = judge(self.least)?;
        if self.absent.is_none() && (self.least == self.most || low.held == Some(NO_FAULT)) {
            if low.held == Some(NO_FAULT) {
                low.notes.extend(self.rests.iter().cloned());
            }
            return Some(low);
        }
        let high = judge(self.most)?;
        // Preserve a fault or an unanswered load question that is independent of the supply voltage.
        if low.held == high.held && !matches!(low.held, Some(NO_FAULT | Verdict::No | HANGS)) {
            return Some(besides(low));
        }
        Some(at_best(high))
    }
}

/// `known`: the least and the most it is there by its maker's points.
fn unsettled(from: &str, known: Option<(f64, f64)>, heat: &Heat) -> String {
    let Some((least, most)) = known else { return format!("nothing says {from}") };
    let amps = if least == most { amperes(least) } else { format!("{} to {}", amperes(least), amperes(most)) };
    format!("{from}, is {amps}{}", if heat.assumed { ", and nobody says how warm it is there" } else { "" })
}

/// One set of pins with alternative ratings. A distinct set is an independent limit.
pub struct Contacts {
    pub pins: Vec<Pin>,
    limits: Vec<Contact>,
}

/// One of a contact's limits, at some temperature.
#[derive(Clone, Copy)]
struct Limited {
    /// Which of them.
    row: usize,
    duty: Option<(LoadKind, bool)>,
    amps: f64,
    volts: Option<f64>,
    ac: Option<bool>,
}

impl Contacts {
    /// Between two points on a switching table, the higher voltage proves
    /// what works, the lower one what cannot. Do not interpolate.
    fn between(rows: &[Limited], source: &crate::Source, upper: &Limited) -> Option<(f64, f64, String)> {
        let at = source.volts?.0;
        let (volts, amps) = (upper.volts?, upper.amps);
        if upper.ac != Some(source.ac) || upper.duty.is_some_and(|d| d.1) || at_most(volts, at) {
            return None;
        }
        let rows = rows.iter().filter(|c| c.ac == upper.ac && c.duty == upper.duty);
        let (v, a) = rows.filter_map(|c| Some((c.volts?, c.amps))).filter(|&(v, _)| at_most(v, at)).max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))?;
        if at_most(at, v) || at_most(a, amps) {
            return None;
        }
        let why = format!("the maker gives {} at {} V and nothing at {} V", amperes(amps), n(volts), n(at));
        Some((a, v, why))
    }

    pub fn rating(&self, world: &World, flows: &Flows, closed: bool) -> Result<Rating, Fact> {
        let limited = |of: &dyn Fn(&ByHeat) -> f64| {
            let rows = self.limits.iter().enumerate();
            self.rated(world, flows, closed, rows.filter_map(|(row, c)| Some(Limited { row, duty: c.duty, amps: of(c.amps.as_ref()?), volts: c.volts, ac: c.ac })).collect())
        };
        let whose = if self.pins.len() > 1 { "their limit together" } else { "its contact's limit" };
        if !self.limits.iter().any(|c| matches!(c.amps, Some(ByHeat::Points { .. }))) {
            return Ok(Rating { from: whose.into(), ..limited(&ByHeat::rated)? });
        }
        // Each at the least and at the most it may be there. Of its limits those of another kind of supply, for fewer volts or for another load
        // then fall away.
        let heat = Heat::at(world, &self.pins);
        let least = |amps: &ByHeat| amps.carries(heat.warm).0;
        let most = |amps: &ByHeat| if heat.assumed { amps.rated() } else { amps.carries(heat.warm).1 };
        let (low, high) = (limited(&least), limited(&most)?);
        // (It is told by the limit that it goes by, of those that are left: one with points, where another is as good.)
        let fit: Vec<&ByHeat> = high.rows.iter().filter_map(|&row| self.limits[row].amps.as_ref()).collect();
        let worst = |of: Vec<_>| {
            of.into_iter().min_by(|a: &&ByHeat, b| (matches!(a, ByHeat::One(_)), least(a)).partial_cmp(&(matches!(b, ByHeat::One(_)), least(b))).expect("amps are numbers"))
        };
        let table = |amps: f64, of: &dyn Fn(&ByHeat) -> f64| worst(fit.iter().copied().filter(|t| of(t) == amps).collect());
        let from = |t: Option<&ByHeat>| format!("{whose}{}", t.map_or(String::new(), |t| t.from(heat.warm, &heat)));
        let plain = table(high.most, &most).filter(|t| t.rated() == high.most).map(|_| whose.to_string());
        // (What is a fault only at the least it may be there is none that is proven.)
        let (surely, high_most) = (low.is_ok(), high.most);
        let low = low.unwrap_or(Rating { least: 0.0, missing: Default::default(), ..high });
        let mut both = Rating { most: high_most, from: from(table(low.least, &least).filter(|t| !t.by_rating(heat.warm, false))), plain, ..low };
        let open = table(both.most, &most).filter(|t| matches!(t, ByHeat::Points { .. })).or_else(|| worst(fit.iter().copied().filter(|t| least(t) < most(t)).collect()));
        if both.least < both.most
            && let Some(open) = open
        {
            let known = open.at(heat.warm).map(|_| (if surely { both.least } else { least(open) }, open.carries(heat.warm).1));
            let by_volts = std::mem::take(&mut both.missing);
            both.missing = (unsettled(&from(Some(open)), known, &heat), by_volts.1);
            // (What its volts leave open is said besides.)
            if !by_volts.0.is_empty() && known.is_some() {
                both.missing.0 += &format!("; {}", by_volts.0);
            }
            both.missing.1.push(warmth(&heat, heat.warm, "what one contact of {} may carry", &world.w.names(&self.pins)));
            both.way = Some(open.settles(&heat));
        }
        Ok(both)
    }

    fn rated(&self, world: &World, flows: &Flows, closed: bool, all: Vec<Limited>) -> Result<Rating, Fact> {
        let w = world.w;
        let name = w.names(&self.pins);
        let opens = self.pins.iter().any(|&p| switches(w, p));
        let switching = opens && self.limits.iter().any(|c| c.ac.is_some());
        let mut limits: Vec<Limited> = all.iter().copied().filter(|c| !switching || c.ac.is_some() != closed).collect();
        if limits.is_empty() {
            let says = "nothing says what its contact carries while it is closed, only what it switches";
            return Err(change(
                lacking("protected", &*name, [lack(Whose::Maker, "the most the contact of {} may carry while it is closed", &name)], says),
                "check the maker’s continuous thermal current rating as well as the switching rating. On your own part, add the thermal rating without ac or dc, for example (limit 10A)",
            ));
        }
        let feeds = self.pins.iter().flat_map(|&p| &flows.at[p]).flat_map(|(e, _)| &flows.on[e]);
        // Both the supply and the return may break the load. A thermal figure
        // still applies to overloads, regardless of the switching duty.
        let mut duty = None;
        let mut mixed = false;
        if opens && !closed {
            let loads = feeds.clone().flat_map(|(f, _)| {
                let single = flows.feeds[*f].load();
                let series = flows.lines.iter().filter(move |line| line.feed == *f).flat_map(|line| line.of.iter().map(|o| o.0));
                single.into_iter().chain(series)
            });
            for load in loads.filter_map(|l| w.loads[l].load) {
                duty = Some(match (duty, load) {
                    (None | Some(LoadKind::Resistive), d) => d,
                    (Some(d), LoadKind::Resistive) => d,
                    (Some(d), other) if d == other => d,
                    _ => {
                        mixed = true;
                        load
                    }
                });
            }
        }
        // A switched output tied internally to the board's own rails is
        // still subject to its output limit. Only isolated contacts need a
        // separate switching figure when all we have is bare amps.
        if duty.is_some() && !switching {
            let internal = world.copper.without(&|e| !matches!(e, Edge::Join(i) if w.part(w.joins[i].a) == w.part(w.joins[i].b)), &|_| false);
            let output = |&p: &Pin| {
                let mut rails = w.sources.iter().map(|s| &s.pins).chain(w.loads.iter().filter(|l| l.load.is_none()).map(|l| &l.pins));
                rails.any(|pair| pair.len() == 2 && pair.iter().any(|&q| internal.same(p, q)) && pair.iter().all(|&q| internal.with(q).any(|r| w.pins[r].port == w.pins[p].port)))
            };
            if self.pins.iter().all(output) {
                duty = None;
            }
        }
        let covers = |c: &Limited, source: &crate::Source| {
            if duty.is_some() && c.duty.is_some_and(|(_, exact)| exact) {
                source.volts.is_some_and(|v| c.volts.is_some_and(|at| v.0 <= at && at <= v.1))
            } else {
                source.volts.is_none_or(|v| c.volts.is_none_or(|b| at_most(v.0, b)))
            }
        };
        let sources: BTreeSet<_> = feeds.flat_map(|(f, _)| &flows.feeds[*f].by).map(|(s, _)| *s).collect();
        let mut absent = None;
        let mut warning = None;
        let mut range = None;
        if let Some(d) = duty
            && (d != LoadKind::Resistive || limits.iter().any(|c| c.duty.is_some()))
        {
            let fits = |c: &Limited| !mixed && c.duty.is_some_and(|(kind, _)| kind == d);
            let mut needed = BTreeSet::new();
            for &s in &sources {
                let source = world.source(s);
                if !limits.iter().any(|c| fits(c) && c.ac == Some(source.ac) && covers(c, source)) {
                    let kind = if source.ac { "ac" } else { "dc" };
                    needed.insert(match source.volts {
                        Some(v) if v.0 < v.1 => format!("{} to {} V {kind}", n(v.0), n(v.1)),
                        Some(v) => format!("{} V {kind}", n(v.0)),
                        None => kind.to_string(),
                    });
                }
            }
            if needed.is_empty() && limits.iter().any(&fits) {
                limits.retain(|c| fits(c));
            } else {
                let what = match d {
                    _ if mixed => "motor and coil together",
                    LoadKind::Coil => "coil",
                    LoadKind::Motor => "motor",
                    LoadKind::Resistive => "resistive load",
                };
                let at = if needed.is_empty() { "an unknown supply".into() } else { needed.into_iter().collect::<Vec<_>>().join(" or ") };
                let mut why = format!("nothing says how much current it can switch for a {what} at {at}");
                let lacks = vec![lack(Whose::Maker, &format!("the {what} switching rating of {{}} at {at}"), &name)];
                // Without a matching duty, a resistive rating can rule out a
                // load but cannot approve it. Cover every possible supply.
                let ceiling = |&s: &usize| {
                    let source = world.source(s);
                    let volts = source.volts?;
                    let rows = limits.iter().copied().filter(|c| c.ac == Some(source.ac) && covers(c, source));
                    if rows.clone().any(|c| fits(&c)) {
                        return None;
                    }
                    let resistive = rows.filter(|c| matches!(c.duty, Some((LoadKind::Resistive, _))));
                    if !resistive.clone().any(|c| c.volts.is_some_and(|v| at_most(volts.1, v))) {
                        return None;
                    }
                    let row = resistive.max_by(|a, b| a.amps.total_cmp(&b.amps))?;
                    if let Some((amps, volts, gap)) = Contacts::between(&all, source, &row) {
                        why += &format!(". For a resistive load {gap}");
                        return Some((amps, volts, source.ac));
                    }
                    Some((row.amps, row.volts?, source.ac))
                };
                if d != LoadKind::Resistive
                    && !sources.is_empty()
                    && let Some((max, volts, ac)) = sources.iter().map(ceiling).collect::<Option<Vec<_>>>().and_then(|rows| rows.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)))
                    && let carries = at_pins(flows, &self.pins)
                    && !at_most(carries.most(), max)
                {
                    let kind = if ac { "ac" } else { "dc" };
                    let rating = format!("its resistive rating of {} at {} V {kind}", amperes(max), n(volts));
                    let change = "choose a contact rated for switching this load";
                    if !at_most(carries.surely(), max) {
                        return Err(carries.against(name, max, &format!("over even {rating}. For a {what} it is less"), change));
                    }
                    if carries.open.is_empty() {
                        let from = format!("it may exceed even {rating}. {why}");
                        warning = Some((max, carries.against(name.clone(), max, &from, change)));
                    }
                }
                // Independent limits can still prove a fault. A current below
                // them cannot settle a missing switching rating.
                limits.retain(|c| c.duty.is_none());
                if limits.is_empty() {
                    limits.extend(all.iter().filter(|c| c.ac.is_none()));
                }
                if limits.is_empty() {
                    return Err(warning.map_or_else(|| lacking("current", &*name, lacks, why), |(_, f)| f));
                }
                absent = Some((why, lacks));
            }
        }
        // An unclassified draw gets the general ceiling only. Adding a special
        // motor or coil row must never raise it.
        if opens && !closed && duty.is_none() && limits.iter().any(|c| matches!(c.duty, Some((LoadKind::Resistive, _)))) {
            limits.retain(|c| matches!(c.duty, None | Some((LoadKind::Resistive, _))));
        }
        let kind = |ac| if ac { "ac" } else { "dc" };
        let actual = sources.iter().filter_map(|&s| world.source(s).volts.map(|v| v.1));
        let (show, rating) = crate::voltage_words(actual, limits.iter().filter_map(|c| c.volts));
        let label = |c: &Limited| match (c.volts, c.ac) {
            (Some(v), Some(a)) => format!("{} V {}", rating(v), kind(a)),
            (Some(v), None) => format!("{} V", rating(v)),
            (_, Some(a)) => kind(a).to_string(),
            _ => "any voltage".to_string(),
        };
        let mut most =
            if duty.is_some() { all.iter().filter(|c| c.ac.is_none() && c.volts.is_none()).map(|c| c.amps).reduce(f64::max).unwrap_or(f64::INFINITY) } else { f64::INFINITY };
        let mut least = most;
        let mut missing = String::new();
        let mut lacks: BTreeSet<Lack> = BTreeSet::new();
        let mut rests = BTreeSet::new();
        // The same source pins can offer alternative voltages. A definite overload has to hold at every one.
        let mut offers = BTreeMap::<_, Vec<_>>::new();
        for &s in &sources {
            let source = world.source(s);
            offers.entry(&source.pins).or_default().push(source);
        }
        for (pins, choices) in offers {
            let supply = |s: &crate::Source| s.volts.map_or_else(|| kind(s.ac).to_string(), |v| format!("{} V {}", show(v.1), kind(s.ac)));
            let setting = w.set_of(pins);
            let mut gap = None;
            let mut best = None;
            let mut worst = f64::INFINITY;
            for source in &choices {
                let matches = |c: &Limited| c.ac.is_none_or(|ac| ac == source.ac);
                let applicable: Vec<_> = limits.iter().copied().filter(|c| matches(c)).filter(|c| covers(c, source)).collect();
                let Some(upper) = applicable.iter().max_by(|a, b| a.amps.total_cmp(&b.amps)) else {
                    if !limits.iter().any(matches) {
                        let good = limits.iter().map(&label).collect::<Vec<_>>().join(", ");
                        let at = supply(source);
                        let why = format!("nothing says what its contact carries at {at}, only at {good}. Whether what is before it protects it hangs on that too");
                        absent = Some((why, vec![lack(Whose::Maker, &format!("the most one contact of {{}} may carry at {at}"), &name)]));
                        best = Some(f64::INFINITY);
                    }
                    worst = 0.0;
                    continue;
                };
                let max = upper.amps;
                let ceiling = if switching
                    && !closed
                    && let Some((higher, _, why)) = Contacts::between(&all, source, upper)
                {
                    let at = supply(source);
                    gap = Some((why, lack(Whose::Maker, &format!("the switching rating of {{}} at {at}"), &name)));
                    higher
                } else {
                    max
                };
                best = Some(best.map_or(ceiling, |a| a.max(ceiling)));
                let low = if source.volts.is_none() {
                    // A ceiling can establish a rating over the entire range. It
                    // cannot rule out a better rating at a lower voltage.
                    let allowed =
                        |bound: Option<f64>| applicable.iter().filter(|c| c.volts.is_none_or(|v| bound.is_some_and(|b| at_most(b, v)))).map(|c| c.amps).fold(0.0, f64::max);
                    let unbounded = allowed(None);
                    if let Some(set) = setting
                        && let Some(v) = set.max_volts
                    {
                        let safe = allowed(Some(v));
                        if safe > unbounded {
                            rests.insert(format!("it rests on the design's limit of {v} V at {}", set.path));
                        }
                        safe
                    } else {
                        unbounded
                    }
                } else if let Some(v) = source.volts
                    && v.0 < v.1
                {
                    // The low end bounds a definite refusal. Only a row that
                    // covers the high end can vouch for the whole supply.
                    let safe = applicable.iter().filter(|c| !c.duty.is_some_and(|(_, exact)| exact) && c.volts.is_none_or(|b| at_most(v.1, b))).map(|c| c.amps).fold(0.0, f64::max);
                    if safe < max {
                        let at = format!("{} V {}", n(v.1), kind(source.ac));
                        if sources.len() == 1 {
                            range = Some((format!("{} ({} to {at})", w.names(pins), n(v.0)), format!("{} at {}", amperes(max), label(upper))));
                        }
                        let why = format!("the supply gives {} to {at}. The rating of {} at {} does not cover the whole range", n(v.0), amperes(max), label(upper));
                        gap = Some((why, lack(Whose::Maker, &format!("the contact rating of {{}} at {at}"), &name)));
                    }
                    safe
                } else {
                    max
                };
                worst = worst.min(low);
            }
            let Some(best) = best else {
                let good = limits.iter().map(&label).collect::<Vec<_>>().join(", ");
                return Err(change(fact("current", name, Verdict::No, format!("{} on a contact good for {good}", supply(choices[0]))), "a contact of its volts and kind"));
            };
            most = most.min(best);
            if let Some((why, of)) = gap {
                lacks.insert(of);
                if worst < least {
                    least = worst;
                    missing = why;
                }
                if choices.len() == 1 {
                    continue;
                }
            }
            if worst < best {
                // (Of every supply that nobody says the volts of, not of the one that counts most: else one is asked for after the other.)
                let silent = sources.iter().filter(|&&s| world.source(s).pins == *pins && world.source(s).volts.is_none());
                let before = lacks.len();
                if let Some(set) = w.set_of(pins).filter(|_| choices.iter().any(|s| s.volts.is_none())) {
                    let peak = set.peak.map_or(String::new(), |a| format!(" (peak {a}A)"));
                    let line = format!("the most volts {{}} can reach, in (set {} {}A{peak} (most VOLTS))", w.called(&set.path), set.amps);
                    lacks.insert(lack(Whose::Design, &line, &set.path));
                } else {
                    lacks.extend(silent.flat_map(|&s| world.row(s).map_or_else(|| vec![lack(Whose::Maker, "the voltage {} gives", &world.name_of(s))], |row| row.lacks(world))));
                }
                if choices.iter().all(|s| s.volts.is_some()) && lacks.len() == before {
                    lacks.insert(lack(Whose::Maker, "the voltage {} gives as it stands here", &w.names(pins)));
                }
            }
            if worst < least && worst < best {
                least = worst;
                let ratings = limits.iter().map(|c| format!("{} at {}", amperes(c.amps), label(c))).collect::<Vec<_>>().join(", ");
                let whose = if self.pins.len() > 1 { "the contacts together are" } else { "its contact is" };
                let silent = choices.iter().any(|s| s.volts.is_none());
                let from = if silent {
                    if let Some(set) = setting {
                        let peak = set.peak.map_or(String::new(), |a| format!(" (peak {a}A)"));
                        let path = w.called(&set.path);
                        let why = set.max_volts.map_or_else(|| "nobody says how high the voltage can go".into(), |v| format!("a ceiling of {v} V does not settle the rating"));
                        format!("{why}. Give a verified bound in (set {path} {}A{peak} (most VOLTS))", set.amps)
                    } else {
                        choices.iter().find_map(|s| s.nominal.as_ref()).map_or_else(|| format!("nobody says what volts {} gives", w.names(pins)), |v| v.describe(&w.names(pins)))
                    }
                } else {
                    let options = choices.iter().map(|s| supply(s)).collect::<Vec<_>>().join(" or ");
                    format!("{} offers {options}", w.names(pins))
                };
                missing = format!("{from}, and {whose} good for {ratings}");
                if silent && setting.is_none() {
                    missing.push_str(". Say its volts, by its maker's sheet");
                }
            }
        }
        // A stricter independent rating can still establish a definite fault.
        if let Some((max, fault)) = warning
            && max < most
        {
            return Err(fault);
        }
        if !most.is_finite() {
            if let Some((why, lacks)) = absent {
                return Err(lacking("current", name, lacks, why));
            }
            most = limits.iter().map(|c| c.amps).reduce(f64::max).unwrap();
        }
        let general = all.iter().filter(|c| duty.is_some() && c.ac.is_none() && c.volts.is_none());
        let for_these = limits.iter().filter(|c| sources.iter().any(|&s| c.ac.is_none_or(|ac| ac == world.source(s).ac) && covers(c, world.source(s))));
        let rows = for_these.chain(general).map(|c| c.row).collect();
        Ok(Rating { range, rows, least: least.min(most), most, missing: (missing, lacks.into_iter().collect()), absent, rests, ..Rating::one(most) })
    }
}

/// Who says how many amps the contacts carry that something goes through: each for itself, several together, or nobody. `current` and `protected`
/// both ask by this, so neither can pass over what the other looks at.
pub struct Rated {
    pub alone: Vec<Contacts>,
    pub together: Vec<Contacts>,
    pub nobody: Vec<Pin>,
}

pub fn rated(w: &Wiring, flows: &Flows) -> Rated {
    let used = |p: &Pin| !flows.at[*p].is_empty();
    let (alone, others): (Vec<Pin>, Vec<Pin>) = (0..w.pins.len()).filter(used).partition(|&p| w.pins[p].limits.iter().any(|c| c.amps.is_some()));
    // (What several may carry together, each of them may.)
    let nobody = others.into_iter().filter(|p| !w.limits.iter().any(|l| l.pins.contains(p))).collect();

    let alone = alone.into_iter().map(|p| Contacts { pins: vec![p], limits: w.pins[p].limits.iter().filter(|c| c.amps.is_some()).cloned().collect() }).collect();
    let mut groups = BTreeMap::<_, Vec<Contact>>::new();
    for l in w.limits.iter().filter(|l| l.pins.iter().any(used)) {
        let mut pins = l.pins.clone();
        pins.sort_unstable();
        groups.entry(pins).or_default().push(Contact { duty: l.duty, amps: Some(l.amps.into()), volts: l.volts, ac: l.ac });
    }
    let together = groups.into_iter().map(|(pins, limits)| Contacts { pins, limits }).collect();
    Rated { alone, together, nobody }
}

/// What goes through several contacts together.
pub fn at_pins(flows: &Flows, pins: &[Pin]) -> Carries {
    let mut all = Carries::default();
    for c in pins.iter().map(|&p| at_pin(flows, p)) {
        // One of them alone has a load at its peak.
        let most = (all.most() + c.running + c.extra_running).max(all.running + all.extra_running + c.most());
        let (steady, more) = (all.running_min(), c.running_min());
        let loads: BTreeSet<usize> = all.at_peak.keys().chain(c.at_peak.keys()).copied().collect();
        all.at_peak = loads.into_iter().map(|f| (f, all.at_peak.get(&f).unwrap_or(&steady) + c.at_peak.get(&f).unwrap_or(&more))).collect();
        all.steady = steady + more;
        all.as_said = all.as_said.max(c.as_said);
        all.extra_running += c.extra_running;
        all.opposing += c.opposing;
        all.said = (all.said + c.running).max(all.running + c.said);
        (all.peak, all.running) = ((all.peak + c.running).max(all.running + c.peak), all.running + c.running);
        (all.all, all.besides, all.more) = (all.all + c.all, all.besides + c.besides, (most - all.peak - all.besides - c.besides).max(0.0));
        all.maybe.extend(c.maybe);
        all.against_it |= c.against_it;
        all.open.extend(c.open);
        all.rests.extend(c.rests);
        all.typical.extend(c.typical);
    }
    all
}

/// How often one draw goes through these contacts, as `at_pins` counts it: out by one and back by another is twice, side by side by two is once.
pub fn times(world: &World, flows: &Flows, pins: &[Pin]) -> f64 {
    let mut known: BTreeMap<usize, f64> = BTreeMap::new();
    let mut unknown: BTreeSet<(usize, usize)> = BTreeSet::new();
    for &p in pins {
        // By each wire there, and what goes on into the part is what they leave.
        let mut ways: BTreeMap<usize, (f64, [f64; 2])> = BTreeMap::new();
        for ((f, share), comes) in flows.at[p].iter().flat_map(|(e, comes)| flows.on[e].iter().map(move |s| (s, comes))) {
            if share.how == Split::Unknown {
                unknown.insert((*f, world.copper.net(p)));
                continue;
            }
            let (wave, way) = (share.wave(), ways.entry(*f).or_default());
            way.0 += wave[0].hypot(wave[1]);
            (0..2).for_each(|i| way.1[i] += comes * wave[i]);
        }
        ways.into_iter().for_each(|(f, (by, rest))| *known.entry(f).or_default() += 0.5 * (by + rest[0].hypot(rest[1])));
    }
    unknown.iter().for_each(|(f, _)| *known.entry(*f).or_default() += 1.0);
    known.into_values().fold(1.0, f64::max)
}

/// What a contact that opens says it switches, which a sheet gives of ac or of dc, and what it carries while it is closed, which may be more:
/// of a pin that nothing opens they are one.
pub fn limits(w: &Wiring, p: Pin) -> (Vec<&Contact>, Vec<&Contact>) {
    let opens = switches(w, p);
    w.pins[p].limits.iter().partition(|c| opens && c.ac.is_some())
}

fn switches(w: &Wiring, p: Pin) -> bool {
    w.joins.iter().any(|j| !j.when.is_empty() && (j.a == p || j.b == p) && w.part(j.a) == w.part(j.b))
}

/// The share of its amps a supply gives where it gives the least, from the coldest to the warmest it is there. Its maker may tell it for one
/// way to mount it: of another, and of one that nobody says, it may be any.
fn share_of(world: &World, source: &crate::Source, share: &ByHeat, amps: f64, name: &str) -> Rating {
    if let Some(Condition::State { part, state }) = &source.share_when {
        let ways = world.w.parts.iter().find(|p| p.path == *part && p.states.contains(state));
        let stands = world.w.states.iter().find(|(p, s)| p == part && (s == state || ways.is_some_and(|w| w.states.contains(s)))).map(|s| &s.1);
        if stands != Some(state) {
            let (says, lacks, way) = match stands {
                Some(other) => (
                    format!("its maker says what it gives as it warms up of one that is {state}, and this one is {other}"),
                    lack(Whose::Maker, &format!("what {{}} gives as it warms up, {other}"), name),
                    format!("ask the maker for it, or mount it {state} and say so, (state {} {state})", world.w.called(part)),
                ),
                None => (
                    format!("its maker says what it gives as it warms up of one that is {state}, and nobody says how this one is mounted"),
                    lack(Whose::Design, &format!("whether {{}} is mounted {state}"), name),
                    format!("say how it is mounted, (state {} {state}) if it is", world.w.called(part)),
                ),
            };
            return Rating { most: 1.0, missing: (says, vec![lacks]), way: Some(way), ..Rating::one(0.0) };
        }
    }
    let heat = Heat::at(world, &source.pins);
    let (of, says, lacks) = match share.least(&heat) {
        Ok(((1.0, _), _)) => return Rating::one(1.0),
        Ok(((least, most), c)) => {
            // (Of a warmth that nobody says it may give all it can.)
            let most = if heat.assumed { 1.0 } else { most };
            let from = format!("what it gives{}, of its {}", share.from(c, &heat), amperes(amps));
            let says = format!("{from}, is {} to {}", amperes(least * amps), amperes(most * amps));
            (Rating { from, most, ..Rating::one(least) }, says, warmth(&heat, c, "what {} gives", name))
        }
        Err(c) => (Rating { most: 1.0, ..Rating::one(0.0) }, format!("nothing says what it gives{}", share.from(c, &heat)), warmth(&heat, c, "what {} gives", name)),
    };
    Rating { missing: (says, vec![lacks]), way: Some(share.settles(&heat)), ..of }
}

/// Who is to say what `figure` of a thing is at `c` degC: the design how warm it is there, or its maker what it is then.
pub(crate) fn warmth(heat: &Heat, c: f64, figure: &str, name: &str) -> Lack {
    if heat.assumed { lack(Whose::Design, "how warm it is around {}", name) } else { lack(Whose::Maker, &format!("{figure} at {} degC", n(c)), name) }
}

/// On each pole, only a single wired terminal can inherit the output. Follow permanent
/// links inside this part, never a jumper, a switch or the other half of a plug.
pub(crate) fn outputs(world: &World, flows: &Flows) -> BTreeMap<Pin, (Edge, f64)> {
    let w = world.w;
    let internal = w.inner();
    let mut wired = vec![false; w.pins.len()];
    for p in w.cores.iter().flat_map(|c| c.ends).flatten() {
        wired[p] = true;
    }
    for j in w.joins.iter().filter(|j| w.part(j.a) != w.part(j.b)) {
        wired[j.a] = true;
        wired[j.b] = true;
    }
    let mut outputs = BTreeMap::new();
    for (s, source) in w.sources.iter().enumerate().filter(|(s, _)| world.gives(*s)) {
        let Some(gives) = crate::curve::gives(world, s) else { continue };
        if gives.least != gives.most || source.shared {
            continue;
        }
        for (k, &pole) in source.pins.iter().enumerate() {
            let mut used = internal.with(pole).filter(|&p| wired[p]);
            let Some(p) = used.next() else { continue };
            if used.next().is_some() || flows.at[p].is_empty() || w.pins[p].termination != Termination::Contact {
                continue;
            }
            // A through connection can also carry another supply's current. The output
            // only tells us about the current this supply delivers.
            let edge = Edge::Source(s, if source.pins.len() == 2 { 0 } else { k });
            let Some(phase) = flows.on.get(&edge) else { continue };
            let through: BTreeSet<_> = flows.at[p].iter().flat_map(|(e, _)| flows.on[e].iter().map(|&(f, _)| f)).collect();
            // The terminal must carry the whole phase and nothing else. An internal
            // load, for example, can draw from the source without using this terminal.
            if phase.len() == through.len()
                && phase.iter().all(|(f, share)| through.contains(f) && share.how != Split::Unknown && matches!(&*flows.feeds[*f].by, [(only, _)] if *only == s))
            {
                outputs.insert(p, (edge, gives.most));
            }
        }
    }
    outputs
}

pub const CONTACT: &str = "the most one contact of {} may carry";

/// Follow the load back to its supply on both line and neutral. Only known
/// extra-low AC can be left in the routine list of contact questions.
fn on_mains(world: &World, flows: &Flows, p: Pin) -> bool {
    flows.at[p].iter().flat_map(|(e, _)| &flows.on[e]).flat_map(|(f, _)| &flows.feeds[*f].by).any(|&(s, _)| {
        let source = world.source(s);
        source.ac && source.volts.is_none_or(|v| !crate::insulated::is_low(v.1, true))
    })
}

/// What it lacks of its own is asked for once these loads are known. (What feeds it is asked at once: more than it waits for that.)
fn after(mut f: Fact, loads: &BTreeSet<NotSaid>) -> Fact {
    f.after = f.lacks.iter().filter(|l| l.of == f.about.on).flat_map(|l| loads.iter().map(|load| (l.clone(), load.lack.clone()))).collect();
    f
}
/// The amps a conductor stands, by its make, size and insulation.
pub const CONDUCTOR: &str = "the current {} is good for";

fn timing(s: f64) -> String {
    if s < 1.0 { format!("{} ms", s * 1000.) } else { format!("{s} s") }
}

/// A hold rating is continuous. A pulse tests a different claim, at a point on
/// the fuse's opening curve. Do not interpolate it or add the times of loads.
fn fuse(w: &Wiring, flows: &Flows, i: usize, hold: f64, from: &str, carries: &Carries, idle: f64) -> Fact {
    let name = w.join_name(i);
    if !carries.pulse_only(hold) {
        let mut to = "a bigger fuse if the wires after it allow, or less on it".to_string();
        if !at_most(idle, carries.running) {
            to = format!("{}, or reduce the load", crate::idle::before_sizing(idle));
        } else if let Some((run, _)) = carries.known().filter(|(run, _)| *run > 0.) {
            let wire = crate::protected::RESETS / crate::protected::OVER * run;
            // A rounded-down minimum can still leave the wire unprotected.
            let (value, unit) = crate::amp_units(wire);
            let minimum = (value * 100.).ceil() / 100.;
            to += &format!(
                ". A resettable one opens at about twice what it holds, and wants wires after it that are good for {minimum} {unit} or more. Check the actual trip current against 1.45 times the wire rating"
            );
        }
        return carries.against(name, hold, from, &to);
    }

    let mut says = format!("it holds {} continuously ({from}). The peak is {}", amperes(hold), amperes(carries.most()));
    let mut held = HANGS;
    let mut why = "the duration of that peak at the fuse is unknown".to_string();
    let duration = carries.duration(w, flows, Edge::Join(i));
    if let Some(t) = duration {
        says += &format!(" for {}", timing(t));
        why = "no opening time is stated at this current".into();
    }
    if let Some([amps, lo, hi]) = w.joins[i].opening {
        let multiple = if hold > 0. { format!(" ({} % of hold)", n(100. * amps / hold)) } else { String::new() };
        says += &format!(". At {}{multiple} it opens no sooner than {} and no later than {}", amperes(amps), timing(lo), timing(hi));
        if let Some(t) = duration.filter(|_| amps == carries.peak && lo > 0. && lo <= hi && hi.is_finite()) {
            if t >= hi {
                held = Verdict::No;
            } else if t < lo {
                held = NO_FAULT;
                says += ". This checks one pulse from cold. Repeated starts remain open";
            } else {
                why = "the pulse ends within the opening window".into();
            }
        }
    }
    if held == HANGS {
        says += &format!(". Whether it opens is unsettled because {why}");
    }
    carries.pulse_fact(name, held, says, hold)
}

pub fn current(world: &World, flows: &Flows) -> Vec<Fact> {
    let w = world.w;
    let mut facts = vec![];
    let used = |e: Edge| flows.on.contains_key(&e);
    for i in (0..w.cores.len()).filter(|&i| used(Edge::Core(i))) {
        let name = w.core_name(i);
        let carries = on_edge(flows, Edge::Core(i));
        let check = |iz: copper::Iz| {
            if !carries.pulse_only(iz.amps) {
                return carries.against(name.clone(), iz.amps, &iz.from, "a thicker wire, or less on it");
            }
            let mut says = format!("it carries {} with one load at its peak. Its continuous rating is {}: {}", amperes(carries.peak), amperes(iz.amps), iz.from);
            let mut held = HANGS;
            if let Some(t) = carries.duration(w, flows, Edge::Core(i)) {
                says += &format!(". For one {} start from cold", timing(t));
                if let Some((start, rise, limit)) = copper::pulse(&w.cores[i], w.warmest(i), carries.peak, t) {
                    let up = (rise * 1000.).ceil() / 1000.;
                    says += &format!(", copper alone taking the heat gives a rise of at most {up} degC from {start} degC against {limit} degC insulation");
                    if start + rise < limit {
                        held = NO_FAULT;
                    } else {
                        says += ". That bound cannot settle whether it overheats";
                    }
                } else {
                    says += ", give the copper size and insulation temperature to check the heat";
                }
                says += ". Repeated starts need their own heating check";
            } else {
                says += ". The duration of that peak on the wire is unknown";
            }
            carries.pulse_fact(name.clone(), held, says, iz.amps)
        };
        // At each warmth and with each number of neighbours that it may have.
        let check = |iz| or_idle(world, flows, from_ref(&flows.on[&Edge::Core(i)]), "a thicker wire, or less on it", check(iz));
        facts.push(match on_wire(world, flows, i, check) {
            Ok(mut f) => {
                f.notes.insert(1, w.core_said(i));
                f
            }
            Err(why) => {
                let idle = crate::idle::on_edge(world, flows, Edge::Core(i));
                let mut amount = carries.amount().map_or_else(|| carries.why(), |amps| format!("it carries {amps}"));
                if !at_most(idle, carries.most()) {
                    amount += &format!(" with all at work, up to {} while a load is idle", amperes(idle));
                }
                let mut f = lacking("current", &*name, [lack(Whose::Maker, CONDUCTOR, &name)], format!("{amount}, and what it is good for is not known: {why}"));
                if w.cores[i].amps.is_none()
                    && carries.more == 0.
                    && carries.extra_running == 0.
                    && let Some((running, _)) = carries.known()
                    && let Some(heat) = copper::heat(&w.cores[i], running)
                {
                    f.notes.push(heat);
                }
                f
            }
        });
    }
    let rated = rated(w, flows);
    for contact in rated.alone {
        let p = contact.pins[0];
        let to = "share it over more contacts, or a bigger one";
        let carries = at_pin(flows, p);
        let against = |r: &Rating, limit| Some(loaded_contact(world, flows, p, limit, r.from(limit), |amps, from| carries.against(w.pins[p].name.clone(), amps, from, to)));
        let found = contact.rating(world, flows, false).map_or_else(Some, |r| r.judge("current", w.name(p), |limit| against(&r, limit)));
        facts.extend(found.map(|f| {
            let mut f = or_idle(world, flows, &ways(flows, p), to, f);
            f.safety_critical = f.held == Some(NOT_SAID) && on_mains(world, flows, p);
            after(f, &carries.open)
        }));
    }
    let outputs = outputs(world, flows);
    let mut leads = BTreeMap::new();
    let mut direct = BTreeSet::new();
    for (p, pin) in w.pins.iter().enumerate().filter(|(p, _)| !flows.at[*p].is_empty()) {
        // A direct mate can bypass the supplied wire altogether. There is then
        // no core above to check, even if the part names the wire it comes with.
        match pin.termination {
            Termination::FixedLead if flows.at[p].iter().any(|(e, _)| matches!(e, Edge::Join(_))) => {
                leads.insert(&pin.port, "the fixed lead is mated directly, so its wire was not checked. Draw it from this port with (supplied)");
                direct.insert(&pin.port);
            }
            Termination::UnknownLead => {
                leads.insert(&pin.port, "what wire is this fixed lead? Say (leads MAKE ...) with its conductor size and insulation");
            }
            _ => {}
        }
    }
    for (port, why) in leads {
        let of = if direct.contains(port) {
            lack(Whose::Design, "the wire of the fixed lead {}", port)
        } else {
            lack(Whose::Maker, "the conductor size and insulation of the fixed lead {}", port)
        };
        facts.push(lacking("current", port, [of], why));
    }
    let mut unlimited: BTreeMap<&str, (Option<f64>, BTreeSet<NotSaid>, bool)> = BTreeMap::new();
    for p in rated.nobody {
        let pin = &w.pins[p];
        match pin.termination {
            Termination::FixedLead | Termination::UnknownLead => continue,
            Termination::AsWire => {
                facts.push(fact("current", &pin.name, NO_FAULT, "the wire fits this solid crimp, so the wire's own ampacity governs (limit as-wire)"));
                continue;
            }
            Termination::Contact => {}
        }
        if let Some(&(edge, amps)) = outputs.get(&p) {
            // Add the currents as they meet inside the source. Loads between
            // different pairs of phases do not peak at the same instant.
            let to = "a bigger source, or less on it";
            let f = on_edge(flows, edge).against(pin.name.clone(), amps, "what the source gives through this terminal", to);
            facts.push(or_idle(world, flows, flows.on.get(&edge).map_or(&[], from_ref), to, f));
            continue;
        }
        let (carries, (most, open, mains)) = (at_pin(flows, p), unlimited.entry(&pin.port).or_default());
        *mains |= on_mains(world, flows, p);
        let idle = crate::idle::through(world, flows, &ways(flows, p));
        *most = [*most, carries.amount().map(|_| carries.most().max(idle))].into_iter().flatten().reduce(f64::max);
        open.extend(carries.open);
    }
    for (port, (most, open, safety_critical)) in unlimited {
        let most = most.map_or(", nor what goes through them".into(), |most| format!("; up to {} that somebody said go through one", amperes(most)));
        let says = format!(
            "nothing says what its contacts carry{most}. Check the maker’s current rating per contact for {port} before choosing protection. On your own part, put the documented rating in the port, for example (limit 6A)"
        );
        let f = lacking("current", port, [lack(Whose::Maker, CONTACT, port)], says);
        facts.push(after(Fact { safety_critical, ..f }, &open));
    }
    for (i, j) in w.joins.iter().enumerate().filter(|(i, _)| used(Edge::Join(*i))) {
        if let How::Opens { hold, .. } = &j.how {
            let carries = on_edge(flows, Edge::Join(i));
            facts.extend(match hold {
                Some(hold) => {
                    let name = w.join_name(i);
                    let idle = crate::idle::on_edge(world, flows, Edge::Join(i));
                    let bigger = format!("a fuse that holds {} or more there, if every wire it protects allows that", amperes(carries.most().max(idle)));
                    let rating = Rating::by_heat(hold, || Heat::at(world, &[j.a, j.b]), "what it holds without opening", "what {} holds", &name).or(bigger);
                    let f = rating.judge("current", &name, |amps| Some(fuse(w, flows, i, amps, rating.from(amps), &carries, idle)));
                    f.map(|f| or_idle(world, flows, from_ref(&flows.on[&Edge::Join(i)]), "a bigger fuse if the wires after it allow, or less on it", f))
                }
                None => Some(lacking(
                    "current",
                    w.join_name(i),
                    [lack(Whose::Maker, "the current {} holds without opening", &w.join_name(i))],
                    "nothing says what it holds without opening",
                )),
            });
        }
    }
    for limit in rated.together {
        let all = at_pins(flows, &limit.pins);
        let ways: Vec<_> = limit.pins.iter().flat_map(|&p| ways(flows, p)).collect();
        // Equal loads can cancel here until one of them is idle.
        if all.most() > 0.0 || !all.open.is_empty() || crate::idle::through(world, flows, &ways) > 0.0 {
            let name = w.names(&limit.pins);
            let found = limit
                .rating(world, flows, false)
                .map_or_else(Some, |r| r.judge("current", &name, |amps| Some(all.against(name.clone(), amps, r.from(amps), "less on them together"))));
            if let Some(f) = found {
                let mut f = or_idle(world, flows, &ways, "less on them together", f);
                f.safety_critical = f.held == Some(NOT_SAID) && limit.pins.iter().any(|&p| on_mains(world, flows, p));
                facts.push(f);
            }
        }
    }
    // Driven by current, a load gets what its drive is set to, whatever it was made for.
    for f in &flows.feeds {
        if let (Some(load), Ok((amps, peak))) = (f.load().map(|l| &w.loads[l]), &f.amps)
            && let (true, Some(takes)) = (load.volts.is_none() || driven(load, world.source(f.by[0].0)), load.amps.or(load.peak))
        {
            let over = |run, high| {
                if !at_most(run, takes) {
                    Some((run, takes))
                } else {
                    let limit = load.peak.unwrap_or(takes);
                    (!at_most(high, limit)).then_some((high, limit))
                }
            };
            let drive = world.name_of(f.by[0].0);
            // A typical figure is no limit: only one that is not proves it, and is what it is told by.
            let running = if load.amps.is_some() { load.amps.filter(|_| load.typical.is_none()) } else { load.peak.filter(|_| !load.typical_peak) };
            let highest = if load.peak.is_some() { load.peak.filter(|_| !load.typical_peak) } else { running };
            let beyond = |a: f64, limit: Option<f64>| limit.filter(|&most| !at_most(a, most)).map(|most| (a, most));
            let certain = beyond(*amps, running).or(beyond(*peak, highest));
            let (held, says) = if let Some((a, limit)) = certain.or(over(*amps, *peak)) {
                let says = format!("{drive} drives {} through it, and it takes {}", amperes(a), amperes(limit));
                if certain.is_some() { (Verdict::No, says) } else { (HANGS, format!("a fault, unless it takes more than its typical current: {says}")) }
            } else if let Some(m) = &f.most
                && let Some((a, limit)) = over(m.running, m.peak)
            {
                (HANGS, format!("a fault, unless the current stays within {}: {drive} may drive {} through it. {}", amperes(limit), amperes(a), m.why.why))
            } else {
                continue;
            };
            facts.push(change(fact("current", drawer(w, f.draw), held, says), format!("set the drive to {}", amperes(takes))));
        }
    }
    for (s, source) in w.sources.iter().enumerate() {
        if world.gives(s)
            && let Some(set) = w.set_of(&source.pins)
            && let (Some(bound), Some(volts)) = (set.max_volts, source.volts)
            && !at_most(volts.1, bound)
        {
            facts.push(fact(
                "current",
                format!("{} voltage setting", w.names(&source.pins)),
                Verdict::No,
                format!("the design says at most {bound} V but this output gives {} V", volts.1),
            ));
        }
        let phases = (0..source.pins.len()).map(|k| Edge::Source(s, k)).filter(|e| used(*e));
        let name = w.names(&source.pins);
        let set = w.set_of(&source.pins).map(|s| s.peak.unwrap_or(s.amps).max(s.amps));
        let gives = crate::curve::gives(world, s);
        let by = gives.as_ref().and_then(|g| g.by.as_ref());
        let from = by.map_or("what it gives".into(), |by| format!("what it gives {by}, and {} at the best", amperes(source.rated().unwrap_or(0.0))));
        // (Warm, it is not to give all its amps: a share of them.)
        let share = match (&source.share, &gives) {
            (Some(share), Some(gives)) => share_of(world, source, share, gives.most, &name),
            _ => Rating::one(1.0),
        };
        let by_phase = phases.filter_map(|e| {
            let carries = on_edge(flows, e);
            let f = match gives.as_ref().map(|g| g.most).into_iter().chain(set).reduce(f64::min) {
                Some(_) => share.judge("current", &name, |of| {
                    let amps = gives.as_ref().map(|g| of * g.most).into_iter().chain(set).reduce(f64::min)?;
                    let (peak, least) = (carries.most(), gives.as_ref().map_or(amps, |g| of * g.least));
                    let from = if of == 1.0 { &from } else { share.from(of) };
                    let mut f = carries.against(name.clone(), amps, from, "a bigger source, or less on it");
                    if f.held == Some(NO_FAULT) && !at_most(peak, least) {
                        f.held = Some(HANGS);
                        f.notes[0] = format!("a fault, unless it gives as much {}: {}, but {} at the worst", by.expect("it has a curve"), f.notes[0], amperes(least));
                    }
                    Some(f)
                }),
                None => Some(lacking(
                    "current",
                    &*name,
                    [lack(Whose::Maker, "the most current {} is rated to give", &name)],
                    format!("nothing says what it gives{}", carries.amount().map_or(", nor what is taken".into(), |amps| format!("; {amps} are taken"))),
                )),
            };
            f.map(|f| or_idle(world, flows, from_ref(&flows.on[&e]), "a bigger source, or less on it", f))
        });
        facts.extend(crate::worst(by_phase.collect()));
    }
    facts
}
