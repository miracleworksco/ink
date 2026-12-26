//! The machine in one state, every contact open or closed: what hangs together by copper then, what gives, and what each thing stands on.
//! Which states there are is said in `states`, which alone makes one.

use crate::flow::{Edge, On, flows};
use crate::row::Row;
use crate::state::State;
use crate::states::Plan;
use crate::volts::across;
use crate::{Condition, HANGS, How, Level, Load, NO_FAULT, Pin, Source, Volts, Wiring, copper, fact, n, same_pins};
use ink_claims::{Fact, Verdict};
use std::collections::{HashMap, HashSet, VecDeque};

/// A wire of an ohm or more is a resistor, whatever it is called.
const RESISTS: f64 = 1.0;

/// What is joined without ohms: a net of each pin, and the edges at it.
#[derive(Clone)]
pub struct Copper {
    ends: Vec<(Edge, Pin, Pin)>,
    at: Vec<Vec<usize>>,
    net: Vec<usize>,
    /// What passes a trickle but is no copper: resistors, with their ohms.
    pub ohms: Vec<(Pin, Pin, f64)>,
}

impl Copper {
    /// The cores, and the joins `closed` says. Fuses are whole.
    pub fn new(w: &Wiring, closed: impl Fn(usize) -> bool) -> Copper {
        let (mut ends, mut ohms) = (vec![], vec![]);
        for (i, c) in w.cores.iter().enumerate() {
            if let [Some(a), Some(b)] = c.ends {
                match copper::ohms(c).map(|r| r.0).filter(|&r| r >= RESISTS) {
                    Some(r) => ohms.push((a, b, r)),
                    None => ends.push((Edge::Core(i), a, b)),
                }
            }
        }
        for (i, j) in w.joins.iter().enumerate().filter(|(i, _)| closed(*i)) {
            match j.how {
                How::Ohms(r) => ohms.push((j.a, j.b, r)),
                _ => ends.push((Edge::Join(i), j.a, j.b)),
            }
        }
        Copper::of(w.pins.len(), ends, ohms)
    }

    pub fn of(pins: usize, ends: Vec<(Edge, Pin, Pin)>, ohms: Vec<(Pin, Pin, f64)>) -> Copper {
        let mut at = vec![vec![]; pins];
        for (e, (_, a, b)) in ends.iter().enumerate() {
            at[*a].push(e);
            at[*b].push(e);
        }
        let mut net = vec![usize::MAX; pins];
        for p in 0..pins {
            let mut next = if net[p] == usize::MAX { vec![p] } else { vec![] };
            while let Some(q) = next.pop() {
                if net[q] == usize::MAX {
                    net[q] = p;
                    next.extend(at[q].iter().map(|&e: &usize| if ends[e].1 == q { ends[e].2 } else { ends[e].1 }));
                }
            }
        }
        Copper { ends, at, net, ohms }
    }

    /// The same without the edges and pins that may not bond metal.
    pub fn without(&self, edge: &dyn Fn(Edge) -> bool, pin: &dyn Fn(Pin) -> bool) -> Copper {
        let ends = self.ends.iter().filter(|e| !edge(e.0) && !pin(e.1) && !pin(e.2)).copied().collect();
        Copper::of(self.net.len(), ends, vec![])
    }

    pub fn same(&self, a: Pin, b: Pin) -> bool {
        self.net[a] == self.net[b]
    }

    pub fn net(&self, p: Pin) -> usize {
        self.net[p]
    }

    /// The pins of `p`'s net.
    pub fn with(&self, p: Pin) -> impl Iterator<Item = Pin> + '_ {
        let net = self.net[p];
        (0..self.net.len()).filter(move |&q| self.net[q] == net)
    }

    pub fn edges(&self, p: Pin) -> impl Iterator<Item = Edge> + '_ {
        self.at[p].iter().map(|&e| self.ends[e].0)
    }

    /// The edges of a shortest way from `a` to `b`.
    pub fn way(&self, a: Pin, b: Pin) -> Option<Vec<Edge>> {
        if !self.same(a, b) {
            return None;
        }
        let (mut from, mut next) = (vec![None; self.net.len()], VecDeque::from([a]));
        while let Some(p) = next.pop_front() {
            if p == b {
                let (mut way, mut at) = (vec![], b);
                while let Some((e, q)) = from[at].filter(|_| at != a) {
                    way.push(e);
                    at = q;
                }
                way.reverse();
                return Some(way);
            }
            for &e in &self.at[p] {
                let (edge, x, y) = self.ends[e];
                let q = if x == p { y } else { x };
                if q != a && from[q].is_none() {
                    from[q] = Some((edge, p));
                    next.push_back(q);
                }
            }
        }
        None
    }

    /// The ohms of the easiest way between two pins through copper and resistors: endless where there is none.
    pub fn ohms_between(&self, a: Pin, b: Pin) -> f64 {
        let mut to = vec![f64::INFINITY; self.net.len()];
        to[self.net[a]] = 0.0;
        for _ in 0..=self.ohms.len() {
            let mut moved = false;
            for &(x, y, r) in &self.ohms {
                for (from, on) in [(self.net[x], self.net[y]), (self.net[y], self.net[x])] {
                    if to[from] + r < to[on] {
                        to[on] = to[from] + r;
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        to[self.net[b]]
    }

    /// The nets a trickle from `p` reaches through resistors, stopping at nets `stop` holds: those of them.
    pub fn trickle(&self, p: Pin, stop: &HashSet<usize>) -> HashSet<usize> {
        self.spread(p, stop).into_iter().filter(|n| stop.contains(n)).collect()
    }

    /// All the nets it goes through.
    pub fn spread(&self, p: Pin, stop: &HashSet<usize>) -> HashSet<usize> {
        let (mut seen, mut next) = (HashSet::from([self.net[p]]), vec![self.net[p]]);
        while let Some(net) = next.pop() {
            if stop.contains(&net) {
                continue;
            }
            for (a, b, _) in &self.ohms {
                for (from, to) in [(self.net[*a], self.net[*b]), (self.net[*b], self.net[*a])] {
                    if from == net && seen.insert(to) {
                        next.push(to);
                    }
                }
            }
        }
        seen
    }
}

/// One state of the machine.
pub struct World<'p> {
    pub plan: &'p Plan<'p>,
    pub w: &'p Wiring,
    pub state: State,
    pub closed: Vec<bool>,
    pub on: Vec<bool>,
    pub copper: Copper,
    /// Sources that stand on what another feeds, where they take and do not give; and loads that are sources here.
    pub fed_back: Vec<bool>,
    pub idle: Vec<bool>,
    pub fighting: HashSet<usize>,
    /// Those in series that a load is across: sources to it, numbered on from the last of them.
    pub rows: Vec<Row>,
    /// What was done to come here, and what moved, in order.
    pub how: Vec<String>,
}

/// A fault that is not sure: none, with what is left open.
pub fn open(f: &Fact, why: &str) -> Fact {
    let mut open = fact(&f.about.what, &*f.about.on, NO_FAULT, "none that is sure");
    open.left_out.push(format!("whether this is a fault, since {why}: {}", f.notes[0]));
    open
}

/// Whether a load takes the volts a source gives, as far as both say.
pub fn suits(l: &Load, s: &Source) -> bool {
    match (l.volts, s.volts) {
        (Some(takes), Some(gives)) => l.ac == s.ac && takes.borne().1 >= gives.1 * (1.0 - 1e-9) && takes.borne().0 <= gives.0 * (1.0 + 1e-9),
        _ => true,
    }
}

/// A side of a supply that a line meets.
pub struct Rail {
    pub pin: Pin,
    pub level: Level,
    pub volts: Option<Volts>,
    pub ac: bool,
    /// The return it stands against.
    pub back: Pin,
    /// Its supply is shorted, and nobody knows what it brings.
    pub shorted: bool,
}

impl<'p> World<'p> {
    /// Every claim about it.
    pub fn facts(&self) -> Vec<Fact> {
        let mut flows = flows(self);
        let mut facts = crate::power::power(self, &flows);
        facts.extend(crate::mains::check(self, &flows));
        facts.extend(crate::power::capacitance(self));
        facts.extend(crate::signal::signal(self, &flows));
        let mut current = crate::current::current(self, &flows);
        // A rating exceeded even without typical draws is still a fault. Keep that
        // independent calculation as the evidence, including on shared wires, and
        // where a typical draw that runs against another leaves the first open.
        if flows.without_typical(self.w) && current.iter().any(|f| f.held != Some(NO_FAULT)) {
            let firm = crate::current::current(self, &flows);
            for f in current.iter_mut().filter(|f| f.held != Some(NO_FAULT)) {
                if let Some(proof) = firm.iter().find(|p| p.about == f.about && p.held == Some(Verdict::No)) {
                    *f = proof.clone();
                } else if f.held == Some(Verdict::No) {
                    f.held = Some(HANGS);
                    f.strength = None;
                    f.notes[0] = format!("a fault, unless the actual current is less than typical: {}", f.notes[0]);
                }
            }
        }
        facts.extend(current);
        facts.extend(crate::protected::protected(self, &flows));
        facts.extend(crate::earth::earths(self, &flows));
        facts.extend(crate::insulated::insulated(self));
        facts.extend(crate::charge::charge(self));
        let wrong = |f: &Fact| [Some(Verdict::No), Some(HANGS)].contains(&f.held);
        // (What is in order in another machine says nothing of this one.)
        if let Some(otherwise) = self.otherwise() {
            return facts.iter().filter(|f| wrong(f)).map(|f| open(f, &format!("it takes {otherwise}"))).collect();
        }
        if !self.how.is_empty() {
            facts.iter_mut().filter(|f| wrong(f)).for_each(|f| f.notes.push(format!("{}{}", crate::states::AFTER, self.how.join(", then "))));
        }
        facts
    }

    /// What is not as the wiring says it is.
    pub fn otherwise(&self) -> Option<String> {
        let mut set = self.plan.switches.iter().zip(self.state.set()).filter(|(s, i)| **i != 0 && s.fixed);
        set.next().map(|(s, &i)| format!("{} {}, and the wiring says it is {}", s.part, s.states[i], s.states[0]))
    }

    /// What is set otherwise than as the machine runs.
    pub fn set(&self) -> String {
        let set = self.switched();
        if set.is_empty() { "as it runs".into() } else { set.join(", ") }
    }

    /// The same, one by one.
    pub fn switched(&self) -> Vec<String> {
        let set = self.plan.switches.iter().zip(self.state.set()).filter(|(_, i)| **i != 0).map(|(s, &i)| format!("{} {}", s.part, s.states[i]));
        set.collect()
    }

    /// Whether what lies across `pins` has the volts it runs by. A contactor pulls in from 85 % of its volts, and has let go
    /// at 10 (IEC 60947-4-1, 8.2.1.2); between them, or where a fact is missing, nobody knows.
    pub fn pulls(&self, pins: &[Pin]) -> Option<bool> {
        let loads: Vec<&Load> = self.w.loads.iter().filter(|l| same_pins(&l.pins, pins)).collect();
        let has = across(self, pins)?;
        if has.least <= 0.0 && has.most <= 0.0 {
            return Some(false);
        }
        if loads.is_empty() {
            return has.straight.then_some(true);
        }
        let of = loads.iter().map(|l| {
            let wants = l.volts?;
            let least = if wants.0 == wants.1 { 0.85 * wants.0 } else { wants.0 };
            if has.most <= 0.1 * wants.0 {
                Some(false)
            } else if l.known && has.least >= least && has.ac == l.ac && (l.ac || l.either_way || l.pins.len() != 2 || self.right_way(&l.pins)) {
                Some(true)
            } else {
                None
            }
        });
        let of: Vec<Option<bool>> = of.collect();
        if of.contains(&Some(true)) {
            Some(true)
        } else if of.iter().all(|o| *o == Some(false)) {
            Some(false)
        } else {
            None
        }
    }

    /// Whether the first of two pins is not on the return of what feeds the second.
    fn right_way(&self, pins: &[Pin]) -> bool {
        self.fed(&Load { pins: pins.to_vec(), ..Load::default() }).iter().all(|(_, on)| on[0].1 < on[1].1)
    }

    /// A source and a load on the same pins of a part: a source while nothing else feeds them, else a load.
    pub fn one_or_the_other(&mut self) {
        let w = self.w;
        let load = |s: usize| (0..w.loads.len()).filter(move |&l| same_pins(&w.loads[l].pins, &w.sources[s].pins));
        let both: Vec<usize> = (0..w.sources.len()).filter(|&s| load(s).next().is_some()).collect();
        for &s in &both {
            let meets = |t: usize| self.on[t] && w.sources[t].hot().iter().any(|&q| w.sources[s].hot().iter().any(|&p| self.copper.same(p, q)));
            if (0..w.sources.len()).any(|t| !both.contains(&t) && meets(t)) {
                self.fed_back[s] = true;
            }
        }
        // Several sources may be on those pins, one for each way in: any of them that gives does.
        for &s in &both {
            load(s).for_each(|l| self.idle[l] = both.iter().any(|&t| self.gives(t) && same_pins(&w.sources[t].pins, &w.sources[s].pins)));
        }
        both.iter().filter(|&&s| self.fed_back[s]).for_each(|&s| self.on[s] = false);
    }

    pub fn gives(&self, s: usize) -> bool {
        self.row(s).is_some() || self.on[s] && !self.fed_back[s]
    }

    pub fn row(&self, s: usize) -> Option<&Row> {
        s.checked_sub(self.w.sources.len()).map(|r| &self.rows[r])
    }

    /// What feeds a load by this number, be it one or several in series.
    pub fn source(&self, s: usize) -> &Source {
        self.row(s).map_or_else(|| &self.w.sources[s], |r| &r.as_one)
    }

    pub fn name_of(&self, s: usize) -> String {
        self.row(s).map_or_else(|| self.w.names(&self.w.sources[s].pins), |r| r.name(self))
    }

    /// Whether a source that gives is shorted: what volts and amps come of it then, nobody knows.
    pub fn fights(&self, s: usize) -> bool {
        self.row(s).map_or_else(|| self.fighting.contains(&s), |r| r.of.iter().any(|s| self.fighting.contains(s)))
    }

    /// The live pins of the sources that give.
    pub fn hot(&self) -> impl Iterator<Item = (usize, Pin)> + '_ {
        (0..self.w.sources.len()).filter(|&s| self.gives(s)).flat_map(|s| self.w.sources[s].hot().iter().map(move |&h| (s, h)))
    }

    /// The loads of a part that runs by volts.
    fn loads_of<'s>(&'s self, part: &'s str) -> impl Iterator<Item = &'s Load> {
        self.w.loads.iter().enumerate().filter(move |(l, load)| !self.idle[*l] && load.volts.is_some() && self.w.part(load.pins[0]) == part).map(|(_, l)| l)
    }

    /// Whether a part has all the power it takes.
    pub fn awake(&self, part: &str) -> Option<bool> {
        let all: Vec<Option<bool>> = self.loads_of(part).map(|l| self.pulls(&l.pins)).collect();
        if all.contains(&Some(false)) { Some(false) } else { all.iter().all(Option::is_some).then_some(true) }
    }

    /// The nets that hold a pin of a source that gives, and which pins of which source.
    pub fn fed_nets(&self, copper: &Copper) -> HashMap<usize, Vec<(usize, usize)>> {
        let mut nets: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for (s, source) in self.w.sources.iter().enumerate().filter(|(s, _)| self.gives(*s)) {
            for (k, &p) in source.pins.iter().enumerate() {
                nets.entry(copper.net(p)).or_default().push((s, k));
            }
        }
        nets
    }

    /// The sources each of `pins` stands on, straight, or through resistors where it stands on none.
    pub fn stands_on(&self, pins: &[Pin]) -> Vec<Vec<(usize, usize)>> {
        let nets = self.fed_nets(&self.copper);
        let stop = nets.keys().copied().collect();
        let on = |p: Pin| {
            let mut on: Vec<(usize, usize)> = self.copper.trickle(p, &stop).iter().flat_map(|n| nets[n].clone()).collect();
            on.sort_unstable();
            on
        };
        pins.iter().map(|&p| on(p)).collect()
    }

    /// Every source whose pins the load's pins reach one each, and which of them each is on.
    pub fn fed(&self, load: &Load) -> Vec<(usize, On)> {
        let on = self.stands_on(&load.pins);
        let of = |s: usize| {
            let at: Vec<Vec<usize>> = on.iter().map(|on| on.iter().filter(|o| o.0 == s).map(|o| o.1).collect()).collect();
            let mut each: Vec<Option<usize>> = at.iter().map(|ks| if let [k] = ks[..] { Some(k) } else { None }).collect();
            // A bleeder across a load also leads to the opposite pole. Trace
            // each leg without crossing the other load pin, even if both legs
            // have shunts. Several supplies can share the same return net.
            if load.known && load.pins.len() == 2 && self.w.sources[s].pins.len() == 2 && at.iter().any(|ks| ks.len() == 2) {
                let nets = self.fed_nets(&self.copper);
                for i in 0..2 {
                    let other = self.copper.net(load.pins[1 - i]);
                    let stop = nets.keys().copied().chain([other]).collect();
                    let mut reached = self.copper.trickle(load.pins[i], &stop);
                    reached.remove(&other);
                    let &net = reached.iter().next().filter(|_| reached.len() == 1)?;
                    each[i] = self.w.sources[s].pins.iter().position(|&p| self.copper.net(p) == net);
                }
            }
            let different: HashSet<usize> = each.iter().flatten().copied().collect();
            let whole = if load.known { each.iter().all(Option::is_some) && different.len() == each.len() } else { different.len() == self.w.sources[s].pins.len() };
            (whole && different.len() > 1).then(|| (s, load.pins.iter().copied().zip(each).collect()))
        };
        let alone: Vec<(usize, On)> = (0..self.w.sources.len()).filter_map(of).collect();
        let &[a, b] = &load.pins[..] else { return alone };
        if !alone.is_empty() {
            return alone;
        }
        let row = |(r, row): (usize, &Row)| {
            let ends = |plus: usize, minus: usize| on[plus].contains(&(row.of[0], 0)) && on[minus].contains(&(row.of[row.of.len() - 1], 1));
            let at = if ends(0, 1) { [0, 1] } else { ends(1, 0).then_some([1, 0])? };
            Some((self.w.sources.len() + r, vec![(a, Some(at[0])), (b, Some(at[1]))]))
        };
        self.rows.iter().enumerate().filter_map(row).collect()
    }

    /// Of the loads on the same pins, those that `source` suits: they are one load, of several ratings.
    pub fn suited(&self, pins: &[Pin], source: usize) -> Vec<usize> {
        let s = self.source(source);
        (0..self.w.loads.len()).filter(|&l| same_pins(&self.w.loads[l].pins, pins) && suits(&self.w.loads[l], s)).collect()
    }

    /// The pins `part` returns its signals by: of what it takes, else of what it gives.
    pub fn returns(&self, part: &str) -> Vec<Pin> {
        let dc = |pins: &[Pin], ac: bool, volts: bool| !ac && volts && pins.len() == 2 && self.w.part(pins[0]) == part;
        let takes = || self.w.loads.iter().filter(|l| dc(&l.pins, l.ac, l.volts.is_some()));
        if takes().any(|l| !l.known) {
            return vec![];
        }
        let mut backs: Vec<Pin> = takes().map(|l| l.pins[1]).collect();
        if backs.is_empty() {
            backs = self.w.sources.iter().filter(|s| dc(&s.pins, s.ac, s.voltage_source())).map(|s| s.pins[1]).collect();
        }
        backs.sort_unstable();
        backs.dedup();
        backs
    }

    /// The sides of the supplies on `p`'s line by copper, and those only a resistor brings there.
    pub fn rails(&self, p: Pin) -> (Vec<Rail>, Vec<Rail>) {
        let nets = self.fed_nets(&self.copper);
        let rail = |&(s, k): &(usize, usize)| {
            let shorted = self.fights(s);
            let s = &self.w.sources[s];
            let level = if s.hot().contains(&s.pins[k]) { Level::High } else { Level::Low };
            Rail { pin: s.pins[k], level, volts: s.volts, ac: s.ac, back: *s.pins.last().expect("a source has pins"), shorted }
        };
        let all = |n: &usize| nets.get(n).into_iter().flatten().map(rail).collect::<Vec<_>>();
        let here = self.copper.net(p);
        let mut far: Vec<usize> = self.copper.trickle(p, &nets.keys().copied().filter(|n| *n != here).collect()).into_iter().collect();
        far.sort_unstable();
        (all(&here), far.iter().flat_map(all).collect())
    }

    /// `k1/main/(1 2) (power on k1/coil/(a1 a2))`: a contact and what closes it.
    pub fn contact(&self, j: usize) -> String {
        let w = self.w;
        let said = w.joins[j].when.iter().map(|c| match c {
            Condition::State { part, state } => format!("{part} {state}"),
            Condition::Powered(pins) => format!("power on {}", w.names(pins)),
            Condition::Unpowered(pins) => format!("no power on {}", w.names(pins)),
            Condition::High(p) => format!("{} high", w.name(*p)),
            Condition::Low(p) => format!("{} low", w.name(*p)),
            Condition::Elsewhere(said) => said.clone(),
        });
        format!("{} ({})", w.join_name(j), said.collect::<Vec<_>>().join(", "))
    }

    /// The volts across `pins`, for a sentence.
    pub fn volts(&self, pins: &[Pin]) -> Option<String> {
        across(self, pins).filter(|v| v.least > 0.0).map(|v| format!("{} V", n(v.least)))
    }
}
