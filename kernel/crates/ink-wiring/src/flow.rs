//! Which way the current of each load goes, through every conductor, contact, fuse and supply: one network, in which a source
//! is a branch without ohms and a resistor one with its own.

use crate::line::Line;
use crate::world::World;
use crate::{How, Load, NotSaid, Pin, Source, Volts, Wiring, copper, same_pins};
use ink_claims::{Whose, lack};
use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Edge {
    Core(usize),
    Join(usize),
    /// A source between its pins; of three, from its middle to pin k.
    Source(usize, usize),
}

/// Each pin of a load, and the pin of a source that it is on. The pin itself, for another rating of that load may name them in another order.
pub type On = Vec<(Pin, Option<usize>)>;

/// The pin of the source that a load's pin is on. The one way to ask it, whatever order a rating names them in.
pub fn stands(on: &On, pin: Pin) -> Option<usize> {
    on.iter().find(|o| o.0 == pin).and_then(|o| o.1)
}

/// One draw on the supplies, and the share of its current each edge carries.
#[derive(Clone)]
pub struct Feed {
    pub draw: Draw,
    /// The sources that may feed it, and what of each its pins are on.
    pub by: Vec<(usize, On)>,
    /// Only a resistor brings it to its source.
    pub through_ohms: bool,
    /// The amps it draws running and at its peak, no less, or what is missing.
    pub amps: Result<(f64, f64), Vec<NotSaid>>,
    /// Peak when running current is unstated.
    pub peak: Option<Peak>,
    /// Upper bounds when the draw is uncertain.
    pub most: Option<Most>,
    /// The `(set ...)`, or the volts, its amps rest on.
    pub rests: Option<String>,
    /// Planning figures only. A drive setting takes precedence over both.
    pub typical: Option<String>,
    pub typical_peak: Option<String>,
    pub shares: BTreeMap<Edge, Share>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Draw {
    Load(usize),
    /// The loads in line with this one, the first of them: one current goes through all.
    Line(usize),
    /// What a source drives through the resistors across it.
    Ohms(usize),
}

/// A required peak at full charge need not bound the draw at lower voltages.
#[derive(Clone, Copy)]
pub struct Peak {
    pub least: f64,
    pub most: Option<f64>,
}

impl Peak {
    fn exact(amps: f64) -> Self {
        Self { least: amps, most: Some(amps) }
    }
}

#[derive(Clone)]
pub struct Most {
    pub running: f64,
    pub peak: f64,
    pub why: NotSaid,
}

/// The part of a draw's current along an edge, as a phasor: loads between other phases peak at another time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Share {
    pub part: f64,
    pub turn: f64,
    pub how: Split,
}

impl Share {
    pub fn wave(&self) -> [f64; 2] {
        [self.part * (TAU * self.turn).cos(), self.part * (TAU * self.turn).sin()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Split {
    /// There is one way only.
    Whole,
    /// By the ohms of the wires that go side by side; what their contacts add is not known.
    ByOhms,
    /// Side by side, and nothing says how it divides: any part of it.
    Unknown,
}

/// Every draw, and by edge and by pin where it goes.
pub struct Flows {
    pub feeds: Vec<Feed>,
    pub lines: Vec<Line>,
    /// Voltage across a resistive load behind its own series resistor.
    pub divided: BTreeMap<usize, Volts>,
    pub on: BTreeMap<Edge, Vec<(usize, Share)>>,
    /// The wires and the other halves at each pin that carry something, and whether each comes in there (1) or goes out (-1). What
    /// goes on inside its own part is no load on its contact.
    pub at: Vec<Vec<(Edge, f64)>>,
    /// Count each loaded way on just one face, including both supply and return.
    pub loaded: BTreeMap<String, usize>,
}

/// The network: a node for each pin, and one for the middle of each three-phase source.
struct Net {
    edges: Vec<(Edge, usize, usize)>,
    at: Vec<Vec<usize>>,
    /// The biconnected block of each edge, and the edges of each block.
    block: Vec<usize>,
    of_block: Vec<Vec<usize>>,
    middle: Vec<usize>,
}

impl Net {
    fn new(world: &World) -> Net {
        let w = world.w;
        let mut edges: Vec<(Edge, usize, usize)> = vec![];
        edges.extend(w.cores.iter().enumerate().filter_map(|(i, c)| Some((Edge::Core(i), c.ends[0]?, c.ends[1]?))));
        edges.extend(w.joins.iter().enumerate().filter(|(i, _)| world.closed[*i]).map(|(i, j)| (Edge::Join(i), j.a, j.b)));
        let mut middle = vec![usize::MAX; w.sources.len()];
        let mut nodes = w.pins.len();
        for (s, source) in w.sources.iter().enumerate().filter(|(s, _)| world.gives(*s)) {
            if let [hot, back] = source.pins[..] {
                edges.push((Edge::Source(s, 0), back, hot));
            } else {
                middle[s] = nodes;
                nodes += 1;
                edges.extend(source.pins.iter().enumerate().map(|(k, &p)| (Edge::Source(s, k), middle[s], p)));
            }
        }
        Net::of(edges, nodes, middle)
    }

    fn of(mut edges: Vec<(Edge, usize, usize)>, nodes: usize, middle: Vec<usize>) -> Net {
        edges.retain(|e| e.1 != e.2);
        let mut at = vec![vec![]; nodes];
        for (i, e) in edges.iter().enumerate() {
            at[e.1].push(i);
            at[e.2].push(i);
        }
        let block = blocks(&edges, &at);
        let mut of_block = vec![vec![]; edges.len()];
        block.iter().enumerate().for_each(|(e, &b)| of_block[b].push(e));
        Net { edges, at, block, of_block, middle }
    }

    fn far(&self, e: usize, p: usize) -> usize {
        if self.edges[e].1 == p { self.edges[e].2 } else { self.edges[e].1 }
    }

    /// The edges of a shortest way from `s` to `t` that goes by none that is `barred`, each with whether it is walked from its first end.
    fn way(&self, s: usize, t: usize, barred: &dyn Fn(&Edge) -> bool) -> Option<Vec<(usize, bool)>> {
        let (mut from, mut next) = (vec![usize::MAX; self.at.len()], VecDeque::from([s]));
        while let Some(p) = next.pop_front() {
            if p == t {
                let (mut way, mut p) = (vec![], t);
                while p != s {
                    let e = from[p];
                    p = self.far(e, p);
                    way.push((e, self.edges[e].1 == p));
                }
                return Some(way);
            }
            for &e in self.at[p].iter().filter(|&&e| !barred(&self.edges[e].0)) {
                let q = self.far(e, p);
                if q != s && from[q] == usize::MAX {
                    from[q] = e;
                    next.push_back(q);
                }
            }
        }
        None
    }
}

/// The phase between pins `i` and `k` of a source of three, in turns; 0 of any other.
fn turn(pins: usize, i: usize, k: Option<usize>) -> f64 {
    let at = |k: usize| [(TAU * k as f64 / 3.0).cos(), -(TAU * k as f64 / 3.0).sin()];
    let from = k.map_or([0.0, 0.0], at);
    if pins == 3 { (at(i)[1] - from[1]).atan2(at(i)[0] - from[0]) / TAU } else { 0.0 }
}

/// Every load on what feeds it, and what the resistors across a supply draw.
pub fn flows(world: &World) -> Flows {
    let w = world.w;
    let net = Net::new(world);
    let mut all = Flows { divided: BTreeMap::new(), loaded: BTreeMap::new(), lines: crate::line::lines(world), feeds: vec![], on: BTreeMap::new(), at: vec![vec![]; w.pins.len()] };
    for (l, load) in w.loads.iter().enumerate() {
        // Loads on the same pins are one, of several ratings.
        if world.idle[l] || w.loads[..l].iter().any(|o| same_pins(&o.pins, &load.pins)) {
            continue;
        }
        let by = world.fed(load);
        // Of a supply that is shorted, that it is so is all there is to tell.
        if by.iter().any(|(s, _)| world.fights(*s)) {
            continue;
        }
        let Some((source, on)) = by.first().map(|(s, on)| (*s, on.clone())) else {
            // On no one source, but perhaps between two: then some current goes round, and nobody knows how much, or which way.
            let apart = load.pins[1..].iter().filter(|&&q| !world.copper.same(q, load.pins[0]));
            let round: Vec<_> = apart.flat_map(|&q| flow(world, &net, q, load.pins[0])).map(|(e, part, _)| (e, part, Split::Unknown)).collect();
            if round.iter().any(|(e, _, _)| matches!(e, Edge::Source(..))) {
                let of = w.names(&load.pins);
                let why =
                    NotSaid { why: format!("what {of} draws between two supplies is not known"), lack: lack(Whose::Measured, "the current {} draws between two supplies", &of) };
                let mut feed = Feed {
                    draw: Draw::Load(l),
                    by,
                    through_ohms: false,
                    amps: Err(vec![why]),
                    peak: None,
                    most: None,
                    rests: None,
                    typical: None,
                    typical_peak: None,
                    shares: BTreeMap::new(),
                };
                feed.carry(round, 0.0);
                all.feeds.push(feed);
            }
            continue;
        };
        let pins = &world.source(source).pins;
        let on: Vec<(Pin, usize)> = on.into_iter().filter_map(|(p, k)| Some((p, k?))).collect();

        let mut feed = Feed {
            draw: Draw::Load(l),
            by,
            through_ohms: false,
            amps: Ok((0.0, 0.0)),
            peak: None,
            most: None,
            rests: None,
            typical: None,
            typical_peak: None,
            shares: BTreeMap::new(),
        };
        if let ([(p, i), (q, j)], true) = (&on[..], load.pins.len() == 2) {
            // Round: out of its return, through the source, back in at its other end.
            let (from, to, i, k) = if i < j { (*q, *p, *i, *j) } else { (*p, *q, *j, *i) };
            let turn = turn(pins.len(), i, Some(k));
            feed.carry(flow(world, &net, from, to), turn);
        } else {
            for &(p, k) in &on {
                let from = net.middle.get(source).copied().filter(|&m| m != usize::MAX).unwrap_or(pins[k]);
                feed.carry(flow(world, &net, from, p), turn(pins.len(), k, None));
            }
        }
        // What is beside its way, across the supply, takes next to nothing of its current.
        let resistor = |e: &Edge| matches!(e, Edge::Join(i) if matches!(w.joins[*i].how, How::Ohms(_)));
        // A divider can split the draw equally. If no copper goes round the resistors,
        // they are in its way even when none carries a majority.
        let around = || on.iter().all(|&(p, k)| net.way(p, pins[k], &|e| resistor(e) || matches!(e, Edge::Source(..))).is_some());
        let in_its_way = |(e, s): (&Edge, &Share)| {
            resistor(e)
                && match s.how {
                    Split::Whole => true,
                    Split::ByOhms => s.part.abs() > 0.5,
                    Split::Unknown => false,
                }
        };
        feed.through_ohms = feed.shares.iter().any(in_its_way) || (feed.shares.keys().any(resistor) && !around());
        all.feeds.push(feed);
    }
    for line in &mut all.lines {
        let (first, last) = (line.of[0], line.of[line.of.len() - 1]);
        let by = vec![(line.source, vec![(first.1, Some(0)), (last.2, Some(1))])];
        let mut feed = Feed {
            draw: Draw::Line(first.0),
            by,
            through_ohms: false,
            amps: Ok((0.0, 0.0)),
            peak: None,
            most: None,
            rests: None,
            typical: None,
            typical_peak: None,
            shares: BTreeMap::new(),
        };
        line.pieces().into_iter().for_each(|(from, to)| feed.carry(flow(world, &net, from, to), 0.0));
        if let Some((_, [low, high])) = line.resistive(world) {
            feed.amps = Ok((low, low));
            if high > low {
                let name = world.name_of(line.source);
                feed.most = Some(Most {
                    running: high,
                    peak: high,
                    why: NotSaid { why: format!("the series current depends on the voltage of {name}"), lack: lack(Whose::Measured, "the voltage {} gives under load", &name) },
                });
            }
        } else {
            match line.most(world) {
                Ok(most) => feed.most = Some(most),
                Err(why) => feed.amps = Err(why),
            }
        }
        // (Amps by its loads' own typical figures are typical too.)
        feed.typical = feed.amps.as_ref().ok().and_then(|_| line.typical(w));
        line.feed = all.feeds.len();
        all.feeds.push(feed);
    }
    for s in 0..w.sources.len() {
        all.feeds.extend(across(world, &net, s));
    }
    for (f, feed) in all.feeds.iter().enumerate() {
        for (&e, &share) in &feed.shares {
            all.on.entry(e).or_default().push((f, share));
        }
    }
    for feed in &mut all.feeds {
        let Some(l) = feed.load().filter(|_| !feed.by.is_empty()) else { continue };
        let ratings = rated(world, l, &feed.by);
        let (&(first, _), others) = ratings.split_first().expect("at least the load itself");
        let shared = feed.through_ohms && feed.shares.keys().any(|e| matches!(e, Edge::Join(i) if matches!(w.joins[*i].how, How::Ohms(_))) && all.on[e].len() > 1);
        // One current path. Evaluate each rating on it, including its own
        // voltage drop across series resistors, before combining the bounds.
        let mut evaluate = |f: &mut Feed, i: usize| {
            f.draw = Draw::Load(i);
            draws(world, f);
            if f.through_ohms {
                if let Some(volts) = f.divider(world, i, &all.on) {
                    all.divided.insert(i, volts);
                } else {
                    f.behind_resistor(world, &w.loads[i], shared);
                }
            }
        };
        let path = (!others.is_empty()).then(|| feed.clone());
        evaluate(feed, first);
        if let Some(path) = path {
            let name = w.names(&w.loads[first].pins);
            for &(i, at_top) in others {
                let mut other = path.clone();
                evaluate(&mut other, i);
                feed.include(other, &name, w, at_top || feed.through_ohms);
            }
        }
    }
    let mut used: Vec<Edge> = all.on.keys().copied().collect();
    used.sort_unstable();
    for e in used {
        let ends = match e {
            Edge::Core(i) => w.cores[i].ends,
            Edge::Join(i) if w.part(w.joins[i].a) != w.part(w.joins[i].b) => [Some(w.joins[i].a), Some(w.joins[i].b)],
            _ => continue,
        };
        ends.into_iter().zip([-1.0, 1.0]).for_each(|(p, comes)| all.at[p.expect("what carries has both its ends")].push((e, comes)));
    }
    for (p, pin) in w.pins.iter().enumerate() {
        if let Some(table) = &pin.loading
            && pin.port == table.wire_port
            && !all.at[p].is_empty()
            // Equal loads can cancel here until one of them is idle.
            && (crate::current::at_pin(&all, p).known() != Some((0., 0.)) || crate::idle::through(world, &all, &crate::current::ways(&all, p)) > 0.)
        {
            *all.loaded.entry(pin.port.clone()).or_default() += 1;
        }
    }
    all
}

/// Above the rating under both load models, its normal draw no longer bounds the current.
pub fn overdriven(volts: f64, wants: Volts, amps: f64, ohms: f64) -> bool {
    let mid = 0.5 * (wants.0 + wants.1);
    volts * (mid / amps) / (mid / amps + ohms) > wants.borne().1 && (volts - mid) / ohms > 1.1 * amps
}

impl Flows {
    /// Keep the same paths but remove estimates before using them for a proof.
    /// An independently specified peak still counts when the running current is typical.
    pub fn without_typical(&mut self, w: &Wiring) -> bool {
        let mut changed = false;
        for f in &mut self.feeds {
            if let Some(why) = f.typical.take() {
                f.peak = f.independent_peak(w);
                f.most = None;
                let name = match f.draw {
                    Draw::Load(l) | Draw::Line(l) => w.names(&w.loads[l].pins),
                    Draw::Ohms(_) => String::new(),
                };
                f.amps = Err(vec![NotSaid { why: format!("only {why} is stated"), lack: lack(Whose::Measured, "the current {} draws", &name) }]);
                changed = true;
            }
            if f.typical_peak.take().is_some() {
                f.peak = None;
                if let Ok((runs, peak)) = &mut f.amps {
                    *peak = *runs;
                }
                changed = true;
            }
        }
        changed
    }
}

impl Feed {
    pub fn load(&self) -> Option<usize> {
        if let Draw::Load(l) = self.draw { Some(l) } else { None }
    }

    /// Whether it is said how much of it goes through each resistor.
    pub fn ohms_known(&self, w: &Wiring) -> bool {
        !self.shares.iter().any(|(e, s)| s.how == Split::Unknown && matches!(e, Edge::Join(i) if matches!(w.joins[*i].how, How::Ohms(_))))
    }

    /// One ohmic load in series with resistors and wire. A current given for
    /// a voltage range may be at either end. Keep both possibilities.
    fn divider(&mut self, world: &World, l: usize, on: &BTreeMap<Edge, Vec<(usize, Share)>>) -> Option<Volts> {
        let w = world.w;
        let load = &w.loads[l];
        let [(s, _)] = &self.by[..] else { return None };
        let source = world.source(*s);
        let volts = source.volts?;
        let rated = load.volts?;
        let amps = load.amps?;
        if load.load != Some(crate::LoadKind::Resistive)
            || load.pins.len() != 2
            || source.pins.len() != 2
            || load.ac != source.ac
            || amps <= 0.
            || rated.0 <= 0.
            || !load.curve.is_empty()
            || load.peak.is_some_and(|p| p > amps)
            || w.set_of(&load.pins).is_some()
            || w.loads.iter().filter(|o| same_pins(&o.pins, &load.pins)).count() != 1
        {
            return None;
        }
        let (mut cold, mut hot) = (0., 0.);
        for (&edge, share) in &self.shares {
            if share.how != Split::Whole {
                return None;
            }
            let (a, b) = match edge {
                Edge::Core(i) => copper::ohms(&w.cores[i])?,
                Edge::Join(i) => match w.joins[i].how {
                    How::Ohms(r) => (r, r),
                    _ => continue,
                },
                _ => continue,
            };
            if on[&edge].len() > 1 {
                return None;
            }
            cold += a;
            hot += b;
        }
        let (small, large) = (rated.0 / amps, rated.1 / amps);
        let (low, high) = (volts.0 / (hot + large), volts.1 / (cold + small));
        self.amps = Ok((low, low));
        self.peak = None;
        self.most = (high > low).then(|| Most {
            running: high,
            peak: high,
            why: NotSaid {
                why: format!("the current through {} depends on the voltage and resistance in series", w.names(&load.pins)),
                lack: lack(Whose::Measured, "the current {} draws through its resistor", &w.names(&load.pins)),
            },
        });
        Some(Volts(volts.0 * small / (hot + small), volts.1 * large / (cold + large)))
    }

    /// A load may hold its volts or act as a resistance. The smaller draw is a lower
    /// bound only. Even with the load shorted the source can drive at most V/R.
    fn behind_resistor(&mut self, world: &World, load: &Load, shared: bool) {
        let w = world.w;
        let name = w.names(&load.pins);
        let source = world.source(self.by[0].0);
        // A current-regulated drive holds its setting through a sense resistor,
        // unless the resistor alone can use up the available voltage.
        let resistance = self.resistance(world);
        let available = source.volts.map(|v| self.at_tap(world, v));
        if (load.volts.is_none() || driven(load, source))
            && let Some(set) = w.set_of(&load.pins).or_else(|| w.set_of(&source.pins))
            && available.is_none_or(|v| !shared && self.ohms_known(w) && set.peak.unwrap_or(set.amps).max(set.amps) * resistance < v.0)
        {
            return;
        }
        let Some(gives) = available.filter(|_| self.by.len() == 1 && self.ohms_known(w)) else {
            let why = format!("the current through the resistors feeding {name} is not known");
            self.amps = Err(vec![NotSaid { why, lack: lack(Whose::Measured, "the current through the resistors that feed {}", &name) }]);
            self.peak = None;
            self.most = None;
            return;
        };
        let short = gives.1 / resistance;
        let (running, peak) = match (&self.most, &self.amps) {
            (Some(m), _) => (m.running, m.peak),
            (_, Ok(pair)) => *pair,
            _ => self.peak.and_then(|p| p.most).map_or((short, short), |top| (top, top)),
        };
        let excessive = load.volts.zip(load.amps).is_some_and(|(v, a)| overdriven(gives.1, v, a, resistance));
        let (running, peak) = if excessive { (short, short) } else { (running.min(short), peak.min(short)) };
        if let (Some(wants), Ok((amps, _))) = (load.volts.filter(|_| !shared), &mut self.amps) {
            let mid = 0.5 * (wants.0 + wants.1);
            let least = (gives.0 / (resistance + mid / *amps)).min((gives.0 - mid) / resistance).max(0.0).min(*amps);
            self.amps = Ok((least, least));
        } else if let Ok((run, peak)) = &mut self.amps {
            // Even a current setting may be out of reach behind the resistor.
            (*run, *peak) = (0.0, 0.0);
        }
        self.peak = self.peak.map(|_| Peak::exact(peak));
        self.most = (self.amps.as_ref().ok() != Some(&(running, peak))).then(|| Most {
            running,
            peak,
            why: NotSaid {
                why: format!("what {name} draws depends on the volts across {} ohm in its way", crate::n(resistance)),
                lack: lack(Whose::Measured, "the current {} draws through its resistor", &name),
            },
        });
    }

    /// With a bleeder across a load the supply sees only part of its draw.
    /// By reciprocity the same fraction of the supply voltage reaches the
    /// unloaded tap. The resistance seen by the load already includes both paths.
    pub fn at_tap(&self, world: &World, volts: Volts) -> Volts {
        if let [(s, _)] = &self.by[..]
            && world.source(*s).pins.len() == 2
            && let Some(share) = self.shares.get(&Edge::Source(*s, 0))
            && share.how == Split::ByOhms
        {
            return Volts(volts.0 * share.part.abs(), volts.1 * share.part.abs());
        }
        volts
    }

    pub fn resistance(&self, world: &World) -> f64 {
        self.shares.iter().map(|(e, s)| ohms(world, *e).unwrap_or(0.0) * s.part * s.part).sum()
    }

    fn independent_peak(&self, w: &Wiring) -> Option<Peak> {
        let stated = w.loads[self.load()?].peak?;
        // A typical draw scaled by the supply is not an independent peak.
        // Neither can the nameplate peak override a drive's lower limit.
        let peak = self.amps.as_ref().ok()?.1.min(stated);
        (self.typical_peak.is_none() && !self.through_ohms).then_some(Peak::exact(peak))
    }

    /// Alternative ratings are one draw. Running and peak extrema need not
    /// belong to the same rating. A missing rating cannot be bounded by another.
    fn include(&mut self, other: Feed, name: &str, w: &Wiring, at_top: bool) {
        // A rating that ends early can raise the peak, but cannot lower the peak
        // required by every rating still applicable at the highest usable voltage.
        let least_peak = |a: f64, b: f64| if at_top { a.min(b) } else { a };
        if self.rests != other.rests {
            self.rests = None;
        }
        let bounds = |f: &Feed| {
            if f.typical.is_some() {
                return None;
            }
            let (run, peak) = f.least().ok()?;
            let high = f.most.as_ref().map_or((run, peak), |m| (m.running, m.peak));
            // A typical peak may flag a possible overload, but cannot prove one.
            Some(((run, if f.typical_peak.is_some() { run } else { peak }), high))
        };
        let mut why =
            NotSaid { why: format!("several current ratings fit {name} and nothing says which applies"), lack: lack(Whose::Design, "which current rating applies to {}", name) };
        let a = bounds(self);
        let b = bounds(&other);
        if let (Some((lo, hi)), Some((low, high))) = (a, b) {
            let least = (lo.0.min(low.0), least_peak(lo.1, low.1));
            let (running, peak) = (hi.0.max(high.0), hi.1.max(high.1));
            self.amps = Ok(least);
            self.most = (least != (running, peak)).then_some(Most { running, peak, why });
            self.peak = None;
        } else {
            let only = |f: &Feed| if f.typical.is_some() { f.independent_peak(w) } else { f.peak.filter(|_| f.typical_peak.is_none()) };
            let left = a.map(|(lo, hi)| Peak { least: lo.1, most: Some(hi.1) }).or_else(|| only(self));
            let right = b.map(|(lo, hi)| Peak { least: lo.1, most: Some(hi.1) }).or_else(|| only(&other));
            self.peak = match (left, right) {
                (Some(l), Some(r)) => Some(Peak { least: least_peak(l.least, r.least), most: l.most.zip(r.most).map(|(a, b)| a.max(b)) }),
                (Some(l), None) if !at_top => Some(Peak { least: l.least, most: None }),
                _ => None,
            };
            if let Some(Peak { least, most }) = self.peak {
                let least = crate::amperes(least);
                why.why += &match most {
                    Some(top) => format!(". Its peak is {least} to {}", crate::amperes(top)),
                    None => format!(". Its peak is at least {least}"),
                };
            }
            self.amps = Err(vec![why]);
            self.most = None;
        }
        self.typical = None;
        self.typical_peak = None;
    }

    /// A missing draw bounded by a series resistor can be anywhere from zero to its bound.
    pub fn least(&self) -> Result<(f64, f64), &[NotSaid]> {
        self.amps.as_ref().copied().or_else(|why| self.most.as_ref().map(|_| (0.0, 0.0)).ok_or(why.as_slice()))
    }

    fn carry(&mut self, flow: Vec<(Edge, f64, Split)>, turn: f64) {
        self.shares.extend(flow.into_iter().map(|(e, part, how)| (e, Share { part, turn, how })));
    }
}

/// Applicable ratings and whether each reaches the top of the usable supply range.
/// The voltage check uses the first rating, so one covering the full range comes first.
fn rated(world: &World, l: usize, by: &[(usize, On)]) -> Vec<(usize, bool)> {
    let amps = |l: &usize| world.w.loads[*l].least().map_or((f64::INFINITY, world.w.loads[*l].peak.unwrap_or(0.0)), |a| (a, world.w.loads[*l].peak.unwrap_or(a)));
    let pins = &world.w.loads[l].pins;
    if let [(s, _)] = by
        && let source = world.source(*s)
        && let Some(v) = source.volts.filter(|v| v.0 < v.1)
    {
        // Keep every rating the battery traverses, even if a cut-off or an
        // overvoltage prevents operation over part of its range.
        let mut spans = vec![];
        for (i, load) in world.w.loads.iter().enumerate().filter(|(_, load)| same_pins(&load.pins, pins) && load.ac == source.ac) {
            let b = load.volts.map_or(v, Volts::borne);
            let (lo, hi) = (b.0.max(v.0), b.1.min(v.1));
            if crate::at_most(lo, hi) {
                spans.push((i, lo, hi));
            }
        }
        spans.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.1.total_cmp(&b.1)).then_with(|| amps(&a.0).partial_cmp(&amps(&b.0)).expect("amps are numbers")));
        if let Some(&(_, _, top)) = spans.first() {
            return spans.into_iter().map(|(i, _, hi)| (i, crate::at_most(top, hi))).collect();
        }
    }
    // A choice of supply (e.g. 115 V or 230 V) still permits the least
    // demanding option. Keep every rating on that supply, including ties.
    let mut of = vec![];
    let mut best = None;
    for &(source, _) in by {
        let suited = world.suited(pins, source);
        let Some(low) = suited.iter().map(amps).reduce(|a, b| if a < b { a } else { b }) else { continue };
        if best.is_none_or(|old| low < old) {
            of.clear();
            best = Some(low);
        }
        if best == Some(low) {
            of.extend(suited);
        }
    }
    if of.is_empty() {
        of = (0..world.w.loads.len()).filter(|&o| same_pins(&world.w.loads[o].pins, pins)).collect();
    }
    of.sort_by(|a, b| amps(a).partial_cmp(&amps(b)).expect("amps are numbers").then(a.cmp(b)));
    of.dedup();
    // With no match at all, the voltage check already reports the fault.
    if best.is_none() {
        of.truncate(1);
    }
    of.into_iter().map(|i| (i, true)).collect()
}

/// What a source drives through the resistors between its own pins, with every other source a branch without ohms.
fn across(world: &World, net: &Net, s: usize) -> Vec<Feed> {
    let source = &world.w.sources[s];
    let resists = |e: &Edge| matches!(e, Edge::Join(i) if matches!(world.w.joins[*i].how, How::Ohms(r) if r > 0.0));
    let own = |e: &Edge| matches!(e, Edge::Source(t, _) if *t == s);
    // Only what is in one block with the source can take a current from it with every load off.
    let ring = net.edges.iter().zip(&net.block).filter(|(e, _)| own(&e.0)).flat_map(|(_, &b)| &net.of_block[b]);
    if !world.gives(s) || world.fights(s) || !ring.into_iter().any(|&e| resists(&net.edges[e].0)) {
        return vec![];
    }
    let net = Net::of(net.edges.iter().filter(|e| !own(&e.0)).copied().collect(), net.at.len(), vec![]);
    let mut feeds = vec![];
    for (k, &hot) in source.pins.iter().enumerate() {
        for (m, &back) in source.pins.iter().enumerate().skip(k + 1) {
            let flow = flow(world, &net, hot, back);
            // The ohms it sees are its flow's losses for one ampere.
            let sees: f64 = flow.iter().map(|(e, part, _)| ohms(world, *e).unwrap_or(0.0) * part.powi(2)).sum();
            if !flow.iter().any(|f| resists(&f.0)) {
                continue;
            }
            let amps = match source.volts {
                Some(v) if sees > 0.0 && flow.iter().all(|f| f.2 != Split::Unknown) => Ok((v.0 / sees, v.0 / sees)),
                _ => {
                    let of = world.w.names(&source.pins);
                    Err(vec![NotSaid {
                        why: format!("nothing says what {of} drives through the resistors across it"),
                        lack: lack(Whose::Measured, "the current {} drives through the resistors across it", &of),
                    }])
                }
            };
            let mut feed = Feed {
                draw: Draw::Ohms(s),
                by: vec![(s, vec![(hot, Some(k)), (back, Some(m))])],
                through_ohms: true,
                amps,
                peak: None,
                most: None,
                rests: None,
                typical: None,
                typical_peak: None,
                shares: BTreeMap::new(),
            };
            if let (Some(v), Ok(_)) = (source.volts, &feed.amps)
                && v.1 > v.0
            {
                let why = format!("the source gives {} to {} V", crate::n(v.0), crate::n(v.1));
                let why = NotSaid { why, lack: lack(Whose::Maker, "the voltage {} gives as it stands here", &world.w.names(&source.pins)) };
                feed.most = Some(Most { running: v.1 / sees, peak: v.1 / sees, why });
            }
            let turn = turn(source.pins.len(), k, Some(m));
            feed.carry(flow, turn);
            let mine = if source.pins.len() == 2 { vec![(Edge::Source(s, 0), 1.0)] } else { vec![(Edge::Source(s, k), 1.0), (Edge::Source(s, m), -1.0)] };
            mine.into_iter().for_each(|(e, part)| _ = feed.shares.insert(e, Share { part, turn, how: Split::Whole }));
            feeds.push(feed);
        }
    }
    feeds
}

/// Whether a drive holds the amps of this load: it gives a winding no volts of its own, and nothing else makes three phases of dc.
pub fn driven(load: &Load, source: &Source) -> bool {
    let phases = |pins: &[Pin], ac: bool| pins.len() > 2 && !ac;
    (!source.voltage_source() || phases(&source.pins, source.ac)) && (load.volts.is_none() || phases(&load.pins, load.ac))
}

/// Whether what comes to a load that takes `peak` goes by what its drive is set to: one that can give no more than that need not say it.
pub fn unset(load: &Load, source: &Source, peak: f64) -> bool {
    load.volts.is_none() && source.rated().is_none_or(|most| !crate::at_most(most, peak))
}

pub fn to_set(w: &Wiring, source: &Source, amps: &str) -> String {
    let most = source.rated().map_or(String::new(), |a| format!(": it can give {}", crate::amperes(a)));
    format!("nothing says what {} is set to{most}, say (set {} {amps}A)", w.names(&source.pins), w.called(&w.pins[source.pins[0]].port))
}

/// What a load draws: its own amps, those it is set to, or, driven by a drive, those the drive is set to, and no more than it can give: a drive
/// holds its own amps down, and on a smaller one a motor makes less torque.
fn draws(world: &World, f: &mut Feed) {
    let w = world.w;
    let (load, source) = (&w.loads[f.load().expect("a load draws")], world.source(f.by[0].0));
    let driven = driven(load, source);
    let set = w.set_of(&load.pins).or_else(|| w.set_of(&source.pins).filter(|_| driven || load.volts.is_none()));
    if let Some(set) = set {
        (f.amps, f.rests) = (Ok((set.amps, set.peak.unwrap_or(set.amps).max(set.amps))), Some(format!("(set {} {}A)", set.path, set.amps)));
        return;
    }
    let name = w.names(&load.pins);
    if let Some(a) = load.peak.filter(|_| load.typical_peak) {
        f.typical_peak = Some(format!("{name}'s typical peak of {}", crate::amperes(a)));
    }
    let of = w.names(&source.pins);
    let (to_set, unset) = (|amps: &str| to_set(w, source, amps), |peak: f64| unset(load, source, peak));
    let Some(mut takes) = crate::curve::takes(world, load, &f.by, f.through_ohms) else {
        f.peak = load.peak.filter(|&peak| !driven && !unset(peak)).map(Peak::exact);
        let draws = lack(Whose::Measured, "the current {} draws", &name);
        let (why, lack) = match (load.peak, f.peak) {
            (Some(peak), None) => (format!("{}; {name} peaks at {}", to_set("..."), crate::amperes(peak)), lack(Whose::Design, "the current {} is set to", &of)),
            (Some(peak), _) => (format!("nothing says what {name} draws as it runs, only that it peaks at {}", crate::amperes(peak)), draws),
            _ => (format!("nothing says what {name} draws"), draws),
        };
        f.amps = Err(vec![NotSaid { why, lack }]);
        return;
    };
    // A direct heater's amps are stated at its rated voltage. Match each
    // supply to its own rating before combining the results. Keep the
    // separate divider calculation, maker curves and explicit settings.
    if load.load == Some(crate::LoadKind::Resistive)
        && !f.through_ohms
        && load.curve.is_empty()
        && let Some(Volts(v, top)) = load.volts
        && v > 0.
        && v == top
    {
        let sources = || f.by.iter().map(|(s, _)| world.source(*s)).filter(|s| s.ac == load.ac);
        let any_match = sources().any(|s| s.volts.is_some() && crate::world::suits(load, s));
        let volts = sources().filter(|s| !any_match || crate::world::suits(load, s)).filter_map(|s| s.volts).reduce(|a, b| Volts(a.0.min(b.0), a.1.max(b.1)));
        if let Some(s) = sources().find(|s| s.volts.is_none()) {
            let at = volts.map_or(String::new(), |u| format!("; at {} V it would take {} at nominal resistance", crate::n(u.1), crate::amperes(takes.least * (u.1 / v))));
            let of = w.names(&s.pins);
            let why = format!("what {name} draws depends on the unknown voltage of {of}{at}");
            f.amps = Err(vec![NotSaid { why, lack: lack(Whose::Maker, "the voltage {} gives", &of) }]);
            f.peak = load.peak.filter(|_| !load.typical_peak).map(Peak::exact);
            return;
        }
        if let Some(Volts(lo, hi)) = volts
            && (lo != v || hi != v)
        {
            let at = if lo == hi { format!("{} V", crate::n(lo)) } else { format!("{} to {} V", crate::n(lo), crate::n(hi)) };
            takes.least *= lo / v;
            takes.most *= hi / v;
            takes.by = Some(format!("at nominal resistance with {at} on the supply"));
        }
    }
    let amps = takes.least;
    if let Some((maker, at)) = &load.typical {
        let whose = if maker.is_empty() { &name } else { maker };
        let range = if takes.most > amps { format!(" to {}", crate::amperes(takes.most)) } else { String::new() };
        let at = match at {
            Some(v) => format!(" at {} V", crate::n(*v)),
            None => takes.by.as_ref().map_or(String::new(), |by| format!(" {by}")),
        };
        f.typical = Some(format!("{whose}'s typical {}{range}{at}", crate::amperes(amps)));
    }
    if unset(load.peak.unwrap_or(amps)) {
        f.amps = Err(vec![NotSaid { why: to_set(&amps.to_string()), lack: lack(Whose::Design, "the current {} is set to", &of) }]);
        return;
    }
    let peak = load.peak.unwrap_or(amps).max(amps);
    if driven {
        // (How far over its running amps the drive goes is the drive's to say.)
        let [amps, peak] = [amps, peak].map(|a| source.rated().map_or(a, |most| a.min(most)));
        f.amps = Ok((amps, amps));
        f.most = (peak > amps).then(|| Most { running: amps, peak, why: NotSaid { why: to_set(&amps.to_string()), lack: lack(Whose::Design, "the current {} is set to", &of) } });
        return;
    }
    f.amps = Ok((amps, peak));
    if let Some(by) = takes.by {
        if takes.most > amps {
            let why = format!("{name} takes {} to {} {by}", crate::amperes(amps), crate::amperes(takes.most));
            let why = NotSaid { why, lack: lack(Whose::Measured, "the current {} draws at the voltage it is fed", &name) };
            f.most = Some(Most { running: takes.most, peak: peak.max(takes.most), why });
        } else if load.typical.is_none() {
            f.rests = Some(format!("{name} taking {} {by}", crate::amperes(amps)));
        }
    }
}

/// An edge's ohms, cold; none where they are not known.
fn ohms(world: &World, e: Edge) -> Option<f64> {
    match e {
        Edge::Core(i) => copper::ohms(&world.w.cores[i]).map(|r| r.0),
        Edge::Join(i) => match world.w.joins[i].how {
            How::Ohms(r) => Some(r),
            _ => Some(0.0),
        },
        Edge::Source(..) => Some(0.0),
    }
}

/// One ampere in at `s` and out at `t`: what each edge carries of it.
fn flow(world: &World, net: &Net, s: usize, t: usize) -> Vec<(Edge, f64, Split)> {
    let Some(way) = net.way(s, t, &|_| false) else { return vec![] };
    // Any way goes through the same blocks, and only what is in them carries anything. A block of one edge is the only way
    // on; the others divide.
    let mut shares = vec![];
    let mut rings: Vec<usize> = vec![];
    for &(e, forth) in &way {
        if net.of_block[net.block[e]].len() == 1 {
            shares.push((net.edges[e].0, if forth { 1.0 } else { -1.0 }, Split::Whole));
        } else if !rings.contains(&net.block[e]) {
            rings.push(net.block[e]);
        }
    }
    for b in rings {
        let edges: Vec<(Edge, usize, usize)> = net.of_block[b].iter().map(|&e| net.edges[e]).collect();
        // The way comes into a block at one node and leaves it at another.
        let mut at: Vec<usize> = way.iter().filter(|(e, _)| net.block[*e] == b).flat_map(|&(e, _)| [net.edges[e].1, net.edges[e].2]).collect();
        at.sort_unstable();
        let ends: Vec<usize> = at.iter().copied().filter(|p| at.iter().filter(|q| *q == p).count() == 1).collect();
        let first = way.iter().rev().find_map(|&(e, forth)| (net.block[e] == b).then(|| if forth { net.edges[e].1 } else { net.edges[e].2 })).expect("the way goes through it");
        let last = *ends.iter().find(|&&p| p != first).expect("it leaves where it did not come in");
        let divided = divide(world, &edges, first, last);
        for (i, e) in edges.iter().enumerate() {
            let (part, how) = divided.as_ref().and_then(|d| d[i]).map_or((1.0, Split::Unknown), |part| (part, Split::ByOhms));
            shares.push((e.0, part, how));
        }
    }
    shares.retain(|s| s.1.abs() > 1e-9);
    shares
}

/// How many edges from `from` each node it reaches is.
fn depths(edges: &[(Edge, usize, usize)], from: usize) -> BTreeMap<usize, usize> {
    let mut at: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for e in edges {
        at.entry(e.1).or_default().push(e.2);
        at.entry(e.2).or_default().push(e.1);
    }
    let (mut depth, mut next) = (BTreeMap::from([(from, 0)]), VecDeque::from([from]));
    while let Some(p) = next.pop_front() {
        let on = depth[&p] + 1;
        for &q in at.get(&p).into_iter().flatten() {
            depth.entry(q).or_insert_with(|| {
                next.push_back(q);
                on
            });
        }
    }
    depth
}

/// The biconnected blocks of a graph (Hopcroft and Tarjan): two edges are in one where a ring goes through both. A block's
/// number is less than the count of edges.
fn blocks(edges: &[(Edge, usize, usize)], at: &[Vec<usize>]) -> Vec<usize> {
    let (mut block, mut blocks) = (vec![usize::MAX; edges.len()], 0);
    let (mut seen, mut low, mut clock) = (vec![0; at.len()], vec![0; at.len()], 0);
    let mut walked = vec![false; edges.len()];
    for root in 0..at.len() {
        if seen[root] > 0 {
            continue;
        }
        clock += 1;
        (seen[root], low[root]) = (clock, clock);
        // Each step: the pin, how far through its edges, and the edge that led to it.
        let (mut path, mut pile): (Vec<(usize, usize, usize)>, Vec<usize>) = (vec![(root, 0, usize::MAX)], vec![]);
        while let Some((v, i, by)) = path.last_mut() {
            let v = *v;
            if let Some(&e) = at[v].get(*i) {
                *i += 1;
                if std::mem::replace(&mut walked[e], true) {
                    continue;
                }
                pile.push(e);
                let u = if edges[e].1 == v { edges[e].2 } else { edges[e].1 };
                if seen[u] > 0 {
                    low[v] = low[v].min(seen[u]);
                } else {
                    clock += 1;
                    (seen[u], low[u]) = (clock, clock);
                    path.push((u, 0, e));
                }
                continue;
            }
            let by = *by;
            path.pop();
            let Some(&(parent, ..)) = path.last() else { continue };
            low[parent] = low[parent].min(low[v]);
            if low[v] >= seen[parent] {
                while let Some(e) = pile.pop() {
                    block[e] = blocks;
                    if e == by {
                        break;
                    }
                }
                blocks += 1;
            }
        }
    }
    block
}

/// Kirchhoff's laws over the edges: each edge's part, or none where nothing decides it (a ring without ohms, or ohms that
/// are not known).
fn divide(world: &World, edges: &[(Edge, usize, usize)], s: usize, t: usize) -> Option<Vec<Option<f64>>> {
    let r: Vec<f64> = edges.iter().map(|e| ohms(world, e.0)).collect::<Option<_>>()?;
    // What is joined without ohms is one node.
    let free: Vec<(Edge, usize, usize)> = edges.iter().zip(&r).filter(|(_, r)| **r <= 0.0).map(|(e, _)| *e).collect();
    let mut node: BTreeMap<usize, usize> = BTreeMap::new();
    let mut nodes = 0;
    for p in edges.iter().flat_map(|e| [e.1, e.2]) {
        if !node.contains_key(&p) {
            node.extend(depths(&free, p).into_keys().map(|q| (q, nodes)));
            nodes += 1;
        }
    }
    let ground = node[&t];
    let mut m = vec![vec![0.0; nodes + 1]; nodes];
    for (e, r) in edges.iter().zip(&r).filter(|(_, r)| **r > 0.0) {
        let (a, b) = (node[&e.1], node[&e.2]);
        if a != b {
            for (i, j) in [(a, b), (b, a)] {
                m[i][i] += 1.0 / r;
                m[i][j] -= 1.0 / r;
            }
        }
    }
    m[node[&s]][nodes] += 1.0;
    m[ground] = vec![0.0; nodes + 1];
    m[ground][ground] = 1.0;
    let v = solve(m)?;
    let mut parts: Vec<Option<f64>> = edges.iter().zip(&r).map(|(e, r)| (*r > 0.0).then(|| (v[node[&e.1]] - v[node[&e.2]]) / r)).collect();
    // The joins, from their ends inward: what comes to a node goes on through the one join left at it.
    let mut comes: BTreeMap<usize, f64> = BTreeMap::from([(s, 1.0)]);
    *comes.entry(t).or_default() -= 1.0;
    let mut open: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, e) in edges.iter().enumerate() {
        match parts[i] {
            Some(part) => {
                *comes.entry(e.1).or_default() -= part;
                *comes.entry(e.2).or_default() += part;
            }
            None => [e.1, e.2].into_iter().for_each(|p| open.entry(p).or_default().push(i)),
        }
    }
    let mut ends: Vec<usize> = open.iter().filter(|(_, at)| at.len() == 1).map(|(p, _)| *p).collect();
    while let Some(p) = ends.pop() {
        let Some(&i) = open[&p].iter().find(|&&i| parts[i].is_none()) else { continue };
        let q = if edges[i].1 == p { edges[i].2 } else { edges[i].1 };
        let amps = comes.insert(p, 0.0).unwrap_or(0.0);
        parts[i] = Some(if edges[i].1 == p { amps } else { -amps });
        *comes.entry(q).or_default() += amps;
        if open[&q].iter().filter(|&&i| parts[i].is_none()).count() == 1 {
            ends.push(q);
        }
    }
    Some(parts)
}

fn solve(mut m: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let n = m.len();
    for i in 0..n {
        let pivot = (i..n).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs()))?;
        m.swap(i, pivot);
        if m[i][i].abs() < 1e-30 {
            return None;
        }
        for r in 0..n {
            if r != i && m[r][i] != 0.0 {
                let f = m[r][i] / m[i][i];
                for c in i..=n {
                    let x = m[i][c];
                    m[r][c] -= f * x;
                }
            }
        }
    }
    Some((0..n).map(|i| m[i][n] / m[i][i]).collect())
}
