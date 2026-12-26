//! Sources in series: batteries, panels or supplies that a load across all of them has as one. Its volts are theirs together, and what it draws
//! goes through each of them, held to what that one gives.

use crate::states::Plan;
use crate::world::{Copper, World};
use crate::{How, Load, Pin, Source, Volts, Wiring, change, lacking, same_pins};
use ink_claims::{Fact, Lack, Whose, lack};
use std::collections::HashSet;

/// So many are looked at of one load: of strings side by side there may be more ways than that through them.
const MOST: usize = 32;

/// From the one whose + the row has to the one whose - it has.
#[derive(Clone)]
pub struct Row {
    pub of: Vec<usize>,
    pub as_one: Source,
}

/// Whether the - of one is on the + of the other, straight or through a resistor: a shunt between two batteries parts no string.
fn follows(copper: &Copper, a: &Source, b: &Source) -> bool {
    a.ac == b.ac && copper.spread(a.pins[1], &HashSet::new()).contains(&copper.net(b.pins[0]))
}

/// The rows of sources that give, as the machine stands, each across some load that no source of them is across.
pub fn rows(world: &World) -> Vec<Row> {
    let (w, copper) = (world.w, &world.copper);
    let pairs: Vec<usize> = (0..w.sources.len()).filter(|&s| world.gives(s) && w.sources[s].pins.len() == 2).collect();
    let next = |a: usize| pairs.iter().copied().filter(move |&b| b != a && follows(copper, &w.sources[a], &w.sources[b]));
    if !pairs.iter().any(|&a| next(a).next().is_some()) {
        return vec![];
    }
    let mut all: Vec<Vec<usize>> = vec![];
    for (l, load) in w.loads.iter().enumerate().filter(|(_, load)| load.pins.len() == 2) {
        if w.loads[..l].iter().any(|o| same_pins(&o.pins, &load.pins)) {
            continue;
        }
        let on = world.stands_on(&load.pins);
        for (plus, minus) in [(0, 1), (1, 0)] {
            let is = |at: usize, s: usize, k: usize| on[at].contains(&(s, k));
            let mut ways: Vec<Vec<usize>> = pairs.iter().filter(|&&s| is(plus, s, 0) && !is(minus, s, 1)).map(|&s| vec![s]).collect();
            let mut found = 0;
            while let Some(way) = ways.pop().filter(|_| found < MOST) {
                for b in next(way[way.len() - 1]).filter(|b| !way.contains(b)) {
                    let longer: Vec<usize> = way.iter().copied().chain([b]).collect();
                    if is(minus, b, 1) {
                        found += 1;
                        all.push(longer);
                    } else {
                        ways.push(longer);
                    }
                }
            }
        }
    }
    all.sort();
    all.dedup();
    all.into_iter().map(|of| Row { as_one: as_one(world, &of), of }).collect()
}

fn as_one(world: &World, of: &[usize]) -> Source {
    let each = || of.iter().map(|&s| &world.w.sources[s]);
    let ac = world.w.sources[of[0]].ac;
    let volts = each().map(|s| s.volts.filter(|_| !ac)).collect::<Option<Vec<Volts>>>();
    let nominal = each().next().and_then(|s| s.nominal.as_ref()).filter(|v| !ac && each().all(|s| s.nominal.as_ref() == Some(v))).map(|v| {
        let count = of.len() as f64;
        crate::Nominal { volts: count * v.volts, example: v.example.map(|e| count * e), why: v.why.clone() }
    });
    Source {
        nominal,
        pins: vec![world.w.sources[of[0]].pins[0], world.w.sources[of[of.len() - 1]].pins[1]],
        volts: volts.map(|all| all.iter().fold(Volts(0.0, 0.0), |sum, v| Volts(sum.0 + v.0, sum.1 + v.1))),
        amps: each().map(Source::rated).collect::<Option<Vec<f64>>>().and_then(|all| all.into_iter().reduce(f64::min)),
        trip: each().filter_map(|s| s.trip).reduce(f64::min),
        ac,
        ..Source::default()
    }
}

impl Row {
    pub fn name(&self, world: &World) -> String {
        format!("the string of {}", self.of.iter().map(|&s| world.w.names(&world.w.sources[s].pins)).collect::<Vec<_>>().join(" and "))
    }

    /// Why nobody knows its volts.
    pub fn unknown(&self, world: &World) -> String {
        if self.as_one.ac {
            return format!("nothing says how the waves of {} stand to each other: they add up or take away", self.name(world));
        }
        let lacks = self.of.iter().map(|&s| &world.w.sources[s]).filter(|s| s.volts.is_none()).map(|s| world.w.names(&s.pins));
        format!("nothing says what volts {} gives", lacks.collect::<Vec<_>>().join(", nor what "))
    }

    /// The figures nobody states of it, by the source each is missing from.
    pub fn lacks(&self, world: &World) -> Vec<Lack> {
        if self.as_one.ac {
            return vec![lack(Whose::Design, "how the waves of {} stand to each other", &self.name(world))];
        }
        let silent = self.of.iter().map(|&s| &world.w.sources[s]).filter(|s| s.volts.is_none());
        silent.map(|s| lack(Whose::Maker, "the voltage {} gives", &world.w.names(&s.pins))).collect()
    }

    /// A supply in it that takes its own power at another - than it gives at: were the two one inside it, that would short what lies between.
    pub fn joined_inside(&self, world: &World, name: &str) -> Option<Fact> {
        let w = world.w;
        let other = |s: &&usize| {
            let source = &w.sources[**s];
            let takes = |l: &&Load| !l.ac && l.volts.is_some() && l.pins.len() == 2 && w.part(l.pins[0]) == w.part(source.pins[0]);
            let live: HashSet<usize> = self.of.iter().flat_map(|&s| &w.sources[s].pins).map(|&p| world.copper.net(p)).collect();
            w.loads.iter().filter(takes).any(|l| live.contains(&world.copper.net(l.pins[1])) && !world.copper.same(l.pins[1], source.pins[1]))
        };
        let source = w.names(&w.sources[*self.of.iter().find(other)?].pins);
        let says = format!(
            "{} feeds it, and whether what {source} gives is apart from what it takes is not known: were its two - one inside it, they would short the others",
            self.name(world)
        );
        Some(change(
            lacking("power", name, [lack(Whose::Maker, "whether what {} gives is apart from what it takes", &source)], says),
            "look in its maker's sheet whether its output is isolated, and take one that is",
        ))
    }

    /// What only a maker says: whether they may be put in series, and what they give when it is cold.
    pub fn unsaid(&self, world: &World) -> Vec<String> {
        let w = world.w;
        let part = |s: usize| w.part(w.sources[s].pins[0]);
        // (Several outputs of one part are made for it.)
        if self.as_one.ac || self.of.iter().all(|&s| part(s) == part(self.of[0])) {
            return vec![];
        }
        let name = self.name(world);
        vec![
            format!("whether their makers let {name} be put in series, and how many of them: a pack that guards its own cells may not be"),
            format!("whether {name} gives more volts than that: a solar panel says what it gives at 25 °C, and gives more on the coldest day, and by its maker's tolerance"),
        ]
    }
}

/// What lies between the two pins of a load that is on no source and across no row, by what any contact may close: sources that are gone through
/// backwards, or none at all.
pub enum Between {
    /// A row of these, in a state that is not looked at.
    Row(Vec<usize>),
    Backwards(Vec<usize>),
    Nothing,
}

pub fn between(w: &Wiring, ever: &Copper, pins: &[Pin]) -> Between {
    let pairs: Vec<usize> = (0..w.sources.len()).filter(|&s| w.sources[s].pins.len() == 2).collect();
    between_sources(w, ever, pins, pairs)
}

/// Search only the given two-pin sources. In particular a current-only charger cannot be one of the cells of a series pack.
pub fn between_sources(w: &Wiring, ever: &Copper, pins: &[Pin], pairs: Vec<usize>) -> Between {
    let nets = |p: Pin| ever.spread(p, &HashSet::new());
    // Of all ways the one through the fewest backwards: from the net of its - on, each source either way.
    let least = |from: Pin, to: Pin| -> Option<(Vec<usize>, Vec<usize>)> {
        let to = nets(to);
        let mut seen: HashSet<usize> = HashSet::new();
        // A net, the sources gone through backwards to it, and all of them.
        let mut next: Vec<(usize, Vec<usize>, Vec<usize>)> = nets(from).into_iter().map(|net| (net, vec![], vec![])).collect();
        while let Some(k) = (0..next.len()).min_by_key(|&k| (next[k].1.len(), next[k].2.len(), next[k].0)) {
            let (net, back, on) = next.swap_remove(k);
            if !seen.insert(net) {
                continue;
            }
            if to.contains(&net) {
                return Some((back, on));
            }
            let with = |of: &[usize], s: usize| of.iter().copied().chain([s]).collect::<Vec<_>>();
            for &s in &pairs {
                let [plus, minus] = [0, 1].map(|k| ever.net(w.sources[s].pins[k]));
                if minus == net {
                    next.push((plus, back.clone(), with(&on, s)));
                }
                if plus == net {
                    next.push((minus, with(&back, s), with(&on, s)));
                }
            }
            let ohms = ever.ohms.iter().map(|&(a, b, _)| (ever.net(a), ever.net(b)));
            next.extend(ohms.filter_map(|(a, b)| if a == net { Some(b) } else { (b == net).then_some(a) }).map(|n| (n, back.clone(), on.clone())));
        }
        None
    };
    let ways = [least(pins[1], pins[0]), least(pins[0], pins[1])].into_iter().flatten();
    match ways.min_by_key(|(back, _)| back.len()) {
        None => Between::Nothing,
        Some((back, on)) if back.is_empty() => Between::Row(on),
        Some((back, _)) => Between::Backwards(back),
    }
}

/// A source whose + and - are not identified, that these two pins are across: straight, or in a row with others, whichever way round each is.
pub fn unidentified_source<'a>(w: &'a Wiring, copper: &Copper, pins: &[Pin]) -> Option<&'a [Pin; 2]> {
    unidentified_way(w, copper, pins, &[])
}

/// The same whatever moves, by any contact that some state closes: each is a way of its own, for all of them at once would join the two leads
/// behind a switch that turns them round. `loads`: by way of a load too.
pub fn unidentified_ever<'a>(plan: &Plan<'a>, pins: &[Pin], loads: bool) -> Option<&'a [Pin; 2]> {
    let (w, wired) = (plan.w, &plan.wired);
    let contacts = w.joins.iter().filter(|j| !(j.when.is_empty() && j.how == How::Copper)).map(|j| [j.a, j.b]);
    let others = w.loads.iter().filter(|l| loads && !same_pins(&l.pins, pins)).flat_map(|l| l.pins.windows(2).map(|p| [p[0], p[1]]));
    unidentified_way(w, wired, pins, &contacts.chain(others).map(|pair| (wired.net(pair[0]), wired.net(pair[1]))).collect::<Vec<_>>())
}

/// The same where a way may lead by these links from net to net too. One loose lead leads nowhere: a way goes by each net once, in by one lead
/// of it and out by the other.
pub fn unidentified_way<'a>(w: &'a Wiring, copper: &Copper, pins: &[Pin], by: &[(usize, usize)]) -> Option<&'a [Pin; 2]> {
    let (&[a, b], false) = (pins, w.unknown_polarity.is_empty()) else { return None };
    let net = |p: Pin| copper.net(p);
    let sources = w.sources.iter().map(|s| &s.pins[..]).chain(w.unknown_polarity.iter().map(|p| &p[..]));
    let mut links: Vec<(usize, usize)> = sources.flat_map(|pins| pins.windows(2).map(|p| (net(p[0]), net(p[1])))).collect();
    links.extend(copper.ohms.iter().map(|&(a, b, _)| (net(a), net(b))).chain(by.iter().copied()));
    w.unknown_polarity.iter().find(|pair| two_ways(&links, [net(a), net(b)], pair.map(net)))
}

/// Whether two ways lead by these links from two nets to two others, one to each, that share no net: one is there where no single net parts them
/// (Menger).
pub fn two_ways(links: &[(usize, usize)], from: [usize; 2], to: [usize; 2]) -> bool {
    let nets: HashSet<usize> = links.iter().flat_map(|l| [l.0, l.1]).collect();
    let reaches = |without: usize| {
        let mut next: Vec<usize> = from.into_iter().filter(|&n| n != without).collect();
        let mut seen: HashSet<usize> = next.iter().copied().collect();
        while let Some(at) = next.pop() {
            if to.contains(&at) && at != without {
                return true;
            }
            let on = links.iter().filter_map(|&(a, b)| if a == at { Some(b) } else { (b == at).then_some(a) });
            next.extend(on.filter(|&n| n != without && seen.insert(n)).collect::<Vec<_>>());
        }
        false
    };
    from[0] != from[1] && to[0] != to[1] && from.iter().chain(&nets).all(|&n| reaches(n))
}
