//! The machines that a wiring is: what nothing ties together moves by itself, whatever stands beside it.

use crate::{Bundle, Condition, Core, Earth, Join, Limit, Load, Pin, Signal, Source, Wiring};
use std::collections::{BTreeMap, BTreeSet};

/// Pins hang together by wires, by the part they are of, and by what one waits for of another. What only lies in one hold or jacket, says that it
/// is earth, or stays within one limit, moves nothing of the other: these are machines `beside` each other.
pub struct Machines<'a> {
    w: &'a Wiring,
    /// Of each pin its machine, and that of each part.
    of: Vec<usize>,
    parts: BTreeMap<&'a str, usize>,
    /// Those that are beside each other, more than one of them.
    beside: Vec<Vec<usize>>,
}

/// Things that hang together, each by the least of them.
struct Ties(Vec<usize>);

impl Ties {
    fn root(&self, mut i: usize) -> usize {
        while self.0[i] != i {
            i = self.0[i];
        }
        i
    }

    fn tie(&mut self, all: &[usize]) {
        for pair in all.windows(2) {
            let (a, b) = (self.root(pair[0]), self.root(pair[1]));
            self.0[a.max(b)] = a.min(b);
        }
    }
}

impl<'a> Machines<'a> {
    pub fn of(w: &'a Wiring) -> Machines<'a> {
        let mut ties = Ties((0..w.pins.len()).collect());
        let mut parts: BTreeMap<&str, usize> = BTreeMap::new();
        let conditions = || w.joins.iter().map(|j| (vec![j.a, j.b], &j.when)).chain(w.sources.iter().map(|s| (s.pins.clone(), &s.when)));
        let waits = conditions().flat_map(|(_, when)| when).filter_map(|c| if let Condition::State { part, .. } = c { Some(&**part) } else { None });
        for part in w.pins.iter().map(|p| &*p.part).chain(w.parts.iter().map(|p| &*p.path)).chain(waits) {
            parts.entry(part).or_insert_with(|| {
                ties.0.push(ties.0.len());
                ties.0.len() - 1
            });
        }
        w.pins.iter().enumerate().for_each(|(p, pin)| ties.tie(&[p, parts[&*pin.part]]));
        w.cores.iter().for_each(|c| ties.tie(&c.ends.iter().flatten().copied().collect::<Vec<_>>()));
        for (mut all, when) in conditions() {
            for c in when {
                match c {
                    Condition::State { part, .. } => all.push(parts[&**part]),
                    Condition::Powered(pins) | Condition::Unpowered(pins) => all.extend(pins),
                    Condition::High(p) | Condition::Low(p) => all.push(*p),
                    Condition::Elsewhere(_) => {}
                }
            }
            ties.tie(&all);
        }
        w.loads.iter().for_each(|l| ties.tie(&l.pins));
        let of: Vec<usize> = (0..w.pins.len()).map(|p| ties.root(p)).collect();
        parts.values_mut().for_each(|n| *n = ties.root(*n));
        let mut all = Machines { w, of, parts, beside: vec![] };

        let mut jackets: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, core) in w.cores.iter().enumerate() {
            jackets.entry(&core.wire).or_default().push(all.core(i));
        }
        jackets.values().for_each(|of| ties.tie(of));
        w.bundles.iter().for_each(|b| ties.tie(&b.cores.iter().map(|&c| all.core(c)).collect::<Vec<_>>()));
        w.limits.iter().for_each(|l| ties.tie(&l.pins));
        // (One lacks the earth that another brings.)
        ties.tie(&w.earths.iter().map(|e| e.pin).collect::<Vec<_>>());
        let mut beside: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        all.with(0..w.pins.len()).into_iter().for_each(|m| beside.entry(ties.root(m)).or_default().push(m));
        all.beside = beside.into_values().filter(|of| of.len() > 1).collect();
        all
    }

    /// The machine a core is of: that of its ends; of one with none, that of its cable, or else the first.
    fn core(&self, i: usize) -> usize {
        let on = |c: &Core| c.ends.iter().flatten().next().map(|&p| self.of[p]);
        let cable = || self.w.cores.iter().filter(|c| c.wire == self.w.cores[i].wire).find_map(on);
        on(&self.w.cores[i]).or_else(cable).unwrap_or(0)
    }

    /// The machines that these pins are of.
    pub fn with(&self, pins: impl Iterator<Item = Pin>) -> BTreeSet<usize> {
        pins.map(|p| self.of[p]).collect()
    }

    /// Each by itself.
    pub fn each(&self) -> Vec<Wiring> {
        let all = self.with(0..self.of.len());
        if all.len() < 2 { vec![self.w.clone()] } else { all.into_iter().map(|m| self.own(&[m], &[], false)).collect() }
    }

    /// Those that are beside each other, as one.
    pub fn beside(&self) -> Vec<Wiring> {
        self.beside.iter().map(|of| self.own(of, &[], false)).collect()
    }

    /// The wiring of these alone. Of the others no more than that these `parts` have their states, and where the building's earth comes in.
    pub fn own(&self, these: &[usize], parts: &[&str], origins: bool) -> Wiring {
        let w = self.w;
        let is = |p: Pin| these.contains(&self.of[p]);
        let origin = |p: Pin| origins && w.earths.iter().any(|e| e.pin == p && e.origin);
        let pins: Vec<Pin> = (0..w.pins.len()).filter(|&p| is(p) || origin(p)).collect();
        let mut at = vec![usize::MAX; w.pins.len()];
        pins.iter().enumerate().for_each(|(k, &p)| at[p] = k);
        let all = |pins: &[Pin]| pins.iter().map(|&p| at[p]).collect::<Vec<_>>();
        let when = |when: &[Condition]| {
            let one = |c: &Condition| match c {
                Condition::Powered(pins) => Condition::Powered(all(pins)),
                Condition::Unpowered(pins) => Condition::Unpowered(all(pins)),
                Condition::High(p) => Condition::High(at[*p]),
                Condition::Low(p) => Condition::Low(at[*p]),
                state => state.clone(),
            };
            when.iter().map(one).collect::<Vec<_>>()
        };
        let part = |path: &str| parts.contains(&path) || self.parts.get(path).is_some_and(|m| these.contains(m));
        let cores: Vec<usize> = (0..w.cores.len()).filter(|&c| these.contains(&self.core(c))).collect();
        let bundle = |b: &Bundle| Bundle { cores: b.cores.iter().filter_map(|c| cores.iter().position(|o| o == c)).collect(), ..b.clone() };
        let sources = |of: &[Source]| of.iter().filter(|s| is(s.pins[0])).map(|s| Source { pins: all(&s.pins), when: when(&s.when), ..s.clone() }).collect();
        let loads = |of: &[Load]| of.iter().filter(|l| is(l.pins[0])).map(|l| Load { pins: all(&l.pins), ..l.clone() }).collect();
        Wiring {
            pins: pins.iter().map(|&p| w.pins[p].clone()).collect(),
            parts: w.parts.iter().filter(|p| part(&p.path)).cloned().collect(),
            cores: cores.iter().map(|&c| Core { ends: w.cores[c].ends.map(|e| e.map(|p| at[p])), ..w.cores[c].clone() }).collect(),
            joins: w.joins.iter().filter(|j| is(j.a)).map(|j| Join { a: at[j.a], b: at[j.b], when: when(&j.when), ..j.clone() }).collect(),
            sources: sources(&w.sources),
            clamps: w.clamps.iter().filter(|pair| is(pair[0])).map(|pair| pair.map(|p| at[p])).collect(),
            flybacks: w.flybacks.iter().filter(|pair| is(pair[0])).map(|pair| pair.map(|p| at[p])).collect(),
            unknown_polarity: w.unknown_polarity.iter().filter(|pair| is(pair[0])).map(|pair| pair.map(|p| at[p])).collect(),
            capacitance: w.capacitance.iter().filter(|c| is(c.pins[0])).map(|c| crate::Capacitance { pins: c.pins.map(|p| at[p]), ..c.clone() }).collect(),
            loads: loads(&w.loads),
            otherwise: loads(&w.otherwise),
            cells: loads(&w.cells),
            chargers: sources(&w.chargers),
            signals: w.signals.iter().filter(|s| is(s.pin)).map(|s| Signal { pin: at[s.pin], ..s.clone() }).collect(),
            earths: w.earths.iter().filter(|e| is(e.pin) || origin(e.pin)).map(|e| Earth { pin: at[e.pin], ..*e }).collect(),
            limits: w.limits.iter().filter(|l| l.pins.iter().all(|&p| is(p))).map(|l| Limit { pins: all(&l.pins), ..l.clone() }).collect(),
            bundles: w.bundles.iter().map(bundle).filter(|b| !b.cores.is_empty()).collect(),
            states: w.states.iter().filter(|(p, _)| part(p)).cloned().collect(),
            sets: w.sets.clone(),
            rcds: w.rcds.iter().filter(|path| part(path)).cloned().collect(),
            written_in: w.written_in.clone(),
            ambient_c: w.ambient_c,
        }
    }
}
