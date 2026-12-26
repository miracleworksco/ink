//! Random small machines, answered twice: by the check, and by brute force another way. Every `no` has to be a fault there.
//!
//! The other way knows no nets, no shares and no cuts. Each pin is a node, each wire its ohms, each closed contact a milliohm, each source
//! has an inner resistance, and the potentials come from one nodal solve. Relays are let move in every order there is.
use crate::build::*;
use crate::safety::{dc, load, wires};
use ink_claims::Verdict;
use ink_wiring::*;
use std::collections::HashSet;

pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }

    pub fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len())]
    }
}

const INNER: f64 = 1e-3;

/// A machine as the oracle sees it, for one set of its switch and its relays.
struct Bare<'a> {
    w: &'a Wiring,
}

impl Bare<'_> {
    fn closed(&self, j: &Join, off: bool, relays: &[bool]) -> bool {
        j.when.iter().all(|c| match c {
            Condition::State { state, .. } => (state == "off") == off,
            Condition::Powered(pins) => relays[self.relay(pins)],
            Condition::Unpowered(pins) => !relays[self.relay(pins)],
            _ => unreachable!("no inputs here"),
        })
    }

    fn relay(&self, pins: &[usize]) -> usize {
        let name = &self.w.pins[pins[0]].part;
        name.strip_prefix('k').expect("a relay's coil").parse().unwrap()
    }

    fn relays(&self) -> usize {
        self.w.loads.iter().filter(|l| self.w.pins[l.pins[0]].part.starts_with('k')).count()
    }

    fn ohms(c: &Core) -> f64 {
        // 20 AWG and 28 AWG copper.
        c.length_mm.unwrap() / 1e3 * if c.size == Some(Size::Awg(20)) { 0.0333 } else { 0.2129 }
    }

    /// The potential of every pin.
    fn volts(&self, off: bool, relays: &[bool]) -> Vec<f64> {
        let n = self.w.pins.len();
        let mut m = vec![vec![0.0; n + 1]; n];
        let mut lets = |a: usize, b: usize, g: f64| {
            m[a][a] += g;
            m[b][b] += g;
            m[a][b] -= g;
            m[b][a] -= g;
        };
        self.w.cores.iter().for_each(|c| lets(c.ends[0].unwrap(), c.ends[1].unwrap(), 1.0 / Self::ohms(c)));
        for j in self.w.joins.iter().filter(|j| self.closed(j, off, relays)) {
            lets(j.a, j.b, if let How::Ohms(r) = j.how { 1.0 / r } else { 1e3 });
        }
        self.w.loads.iter().for_each(|l| lets(l.pins[0], l.pins[1], l.amps.unwrap() / l.volts.unwrap().0));
        self.w.sources.iter().for_each(|s| lets(s.pins[0], s.pins[1], 1.0 / INNER));
        for s in &self.w.sources {
            let amps = s.volts.unwrap().0 / INNER;
            m[s.pins[0]][n] += amps;
            m[s.pins[1]][n] -= amps;
        }
        for i in 0..n {
            // Nothing floats: a gigaohm from every pin to the ground.
            m[i][i] += 1e-9;
        }
        for i in 0..n {
            let p = (i..n).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs())).unwrap();
            m.swap(i, p);
            let top = m[i].clone();
            for r in m.iter_mut().skip(i + 1).filter(|r| r[i] != 0.0) {
                let f = r[i] / top[i];
                (i..=n).for_each(|c| r[c] -= f * top[c]);
            }
        }
        let mut v = vec![0.0; n];
        for i in (0..n).rev() {
            v[i] = (m[i][n] - (i + 1..n).map(|c| m[i][c] * v[c]).sum::<f64>()) / m[i][i];
        }
        v
    }

    /// Whether some supply gives more than it can: then it sags, and nobody knows what a coil on it does.
    fn sags(&self, v: &[f64]) -> bool {
        self.w.sources.iter().any(|s| (s.volts.unwrap().0 - (v[s.pins[0]] - v[s.pins[1]])).abs() / INNER > 30.0)
    }

    /// The rests it comes to from these relays, in any order: those that are sure, or with `may` all that could be. A coil comes in from
    /// 85 % of its volts and is out at 10; what is a little off either, or between them, may do both.
    fn rests(&self, off: bool, from: Vec<bool>, may: bool) -> Vec<Vec<bool>> {
        let (mut seen, mut next, mut rests) = (HashSet::from([from.clone()]), vec![from], vec![]);
        let mut steps: Vec<(Vec<bool>, Vec<bool>)> = vec![];
        while let Some(at) = next.pop() {
            let v = self.volts(off, &at);
            let sags = self.sags(&v);
            if sags && !may {
                continue;
            }
            let mut must = false;
            for l in self.w.loads.iter().filter(|l| self.w.pins[l.pins[0]].part.starts_with('k')) {
                let (k, has) = (self.relay(&l.pins), (v[l.pins[0]] - v[l.pins[1]]).abs() / l.volts.unwrap().0);
                let moves = if at[k] { has <= 0.095 } else { has >= 0.87 };
                must |= moves && !sags;
                if moves || (may && (sags || (0.095..0.87).contains(&has))) {
                    let mut then = at.clone();
                    then[k] = !at[k];
                    steps.push((at.clone(), then.clone()));
                    if seen.insert(then.clone()) {
                        next.push(then);
                    }
                }
            }
            if !must {
                rests.push(at);
            }
        }
        // One that chatters for ever is in some states again and again: those that lead back to themselves.
        let returns = |to: &Vec<bool>| {
            let mut far: Vec<&Vec<bool>> = vec![to];
            let mut i = 0;
            while i < far.len() {
                let on = steps.iter().filter(|s| s.0 == *far[i]).map(|s| &s.1);
                far.extend(on.filter(|s| !far.contains(s)).collect::<Vec<_>>());
                i += 1;
            }
            steps.iter().any(|s| s.1 == *to && far.contains(&&s.0))
        };
        if may {
            let again: Vec<Vec<bool>> = seen.iter().filter(|s| !rests.contains(s) && returns(s)).cloned().collect();
            rests.extend(again);
        }
        rests
    }

    /// Everything it rests in, the switch on or off, thrown as often as anyone likes.
    fn all(&self, may: bool) -> Vec<(bool, Vec<bool>)> {
        let (mut seen, mut next) = (HashSet::new(), vec![(false, vec![false; self.relays()])]);
        while let Some((off, from)) = next.pop() {
            for rest in self.rests(off, from, may) {
                if seen.insert((off, rest.clone())) {
                    next.push((!off, rest));
                }
            }
        }
        seen.into_iter().collect()
    }

    /// Whether a pin hangs on another by wires and contacts, and by resistors or not.
    fn joined(&self, a: usize, b: usize, ohms: bool, off: bool, relays: &[bool]) -> bool {
        let (mut seen, mut next) = (HashSet::from([a]), vec![a]);
        while let Some(p) = next.pop() {
            let cores = self.w.cores.iter().map(|c| (c.ends[0].unwrap(), c.ends[1].unwrap()));
            let joins = self.w.joins.iter().filter(|j| (ohms || !matches!(j.how, How::Ohms(_))) && self.closed(j, off, relays)).map(|j| (j.a, j.b));
            for (x, y) in cores.chain(joins) {
                for (x, y) in [(x, y), (y, x)] {
                    if x == p && seen.insert(y) {
                        next.push(y);
                    }
                }
            }
        }
        seen.contains(&b)
    }

    fn pin(&self, name: &str) -> usize {
        self.w.pins.iter().position(|p| p.name == name).unwrap()
    }

    /// Two live sides together, a source on its own return, or sources in a ring: more amps than all its loads and resistors take.
    fn shorted(&self, s: usize, off: bool, relays: &[bool]) -> bool {
        let [hot, back] = self.w.sources[s].pins[..] else { unreachable!() };
        let v = self.volts(off, relays);
        let amps = (self.w.sources[s].volts.unwrap().0 - (v[hot] - v[back])).abs() / INNER;
        amps > 30.0 || self.w.sources.iter().enumerate().any(|(t, o)| t != s && self.joined(hot, o.pins[0], false, off, relays))
    }
}

/// One or two supplies, a switch with a contact each way, relays, a resistor and two motors, wired at random between a few terminals.
fn machine(dice: &mut Dice) -> Bench {
    let mut b = Bench::default();
    let nodes = 5 + dice.roll(3);
    b.port("t", "", &(0..nodes).map(|i| i.to_string()).collect::<Vec<_>>().join(" "));
    dc(&mut b, "a", 24.0, 10.0, 12.0);
    // The first supply has the first two terminals to itself; the rest falls where it may, more often on those.
    let mut ends: Vec<(String, Vec<usize>)> = vec![("a/out/+".into(), vec![0]), ("a/out/-".into(), vec![1])];
    let any: Vec<usize> = (0..nodes).collect();
    let (plus, minus): (Vec<usize>, Vec<usize>) = ([0, 0].into_iter().chain(2..nodes).collect(), [1, 1, 1].into_iter().chain(2..nodes).collect());
    if dice.roll(3) == 0 {
        let volts = dice.one(&[24.0, 48.0]);
        dc(&mut b, "b", volts, 10.0, 12.0);
        ends.extend([("b/out/+".into(), (2..nodes).collect()), ("b/out/-".into(), minus.clone())]);
    }
    b.port("s", "", "1 2 3 4");
    b.states("s", &["on", "off"]);
    for (from, to, at) in [("1", "2", "on"), ("3", "4", "off")] {
        b.join(&format!("s/{from}"), &format!("s/{to}"), How::Copper, vec![Condition::State { part: "s".into(), state: at.into() }]);
    }
    ends.extend([("s/1".into(), plus.clone()), ("s/2".into(), (2..nodes).collect())]);
    if dice.roll(2) == 0 {
        ends.extend([("s/3".into(), any.clone()), ("s/4".into(), any.clone())]);
    }
    for k in 0..dice.roll(4) {
        let k = format!("k{k}");
        load(&mut b, &k, 24.0, 0.1, false);
        b.w.loads.last_mut().unwrap().either_way = true;
        let coil = b.pins(&format!("{k}/in/+ -"));
        b.port(&k, "c", "1 2 3 4");
        b.join(&format!("{k}/c/1"), &format!("{k}/c/2"), How::Copper, vec![powered(&coil)]);
        b.join(&format!("{k}/c/3"), &format!("{k}/c/4"), How::Copper, vec![Condition::Unpowered(coil)]);
        ends.extend([(format!("{k}/in/+"), plus.clone()), (format!("{k}/in/-"), minus.clone())]);
        for (one, other) in [("1", "2"), ("3", "4")] {
            if dice.roll(3) > 0 {
                ends.extend([(format!("{k}/c/{one}"), plus.clone()), (format!("{k}/c/{other}"), any.clone())]);
            }
        }
    }
    if dice.roll(3) == 0 {
        b.port("r", "", "a b");
        b.join("r/a", "r/b", How::Ohms(dice.one(&[10.0, 100.0, 1000.0])), vec![]);
        ends.extend([("r/a".into(), any.clone()), ("r/b".into(), any)]);
    }
    for m in ["m", "o"] {
        load(&mut b, m, 24.0, dice.one(&[0.5, 1.0, 3.0]), false);
        b.w.loads.last_mut().unwrap().either_way = true;
        ends.extend([(format!("{m}/in/+"), plus.clone()), (format!("{m}/in/-"), minus.clone())]);
    }
    for (i, (pin, nodes)) in ends.iter().enumerate() {
        let make = awg(dice.one(&[20, 20, 28]), 100.0 * (1 + dice.roll(5)) as f64);
        wires(&mut b, make, &[(&format!("w{i}"), pin, &format!("t/{}", dice.one(nodes)))]);
    }
    b
}

#[test]
fn every_fault_is_real() {
    // SEED and MACHINES in the environment try others, and more of them.
    let env = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
    let mut dice = Dice(env("SEED", 20));
    // Of each claim: machines with a fault, faults told, and faults brute force has for sure that the check does not tell.
    let (mut real, mut told, mut missed) = ([0; 4], [0; 4], [0; 4]);
    for round in 0..env("MACHINES", 300) {
        let b = machine(&mut dice);
        let bare = Bare { w: &b.w };
        let (all, sure) = (bare.all(true), bare.all(false));
        let said = b.check();
        // (A coil on a supply that is shorted does nobody knows what: such a fault is told, and not as sure.)
        let tells = |f: &ink_claims::Fact| [Some(Verdict::No), Some(HANGS)].contains(&f.held);
        let told_of = |what: &str, on: &str| said.0.iter().find(|f| f.about.what == what && f.about.on == on).filter(|f| tells(f));
        let wires = || b.w.cores.iter().map(|c| format!("{} {:?} {}", c.wire, c.size.unwrap(), c.ends.map(|e| &*b.w.pins[e.unwrap()].name).join(" - "))).collect::<Vec<_>>();
        let lies = |f: &ink_claims::Fact| panic!("machine {round}: no such fault\n{}\n{}", show(f), wires().join("\n"));
        // Whether brute force has it at all, which every `no` needs, and for sure.
        let mut count = |k: usize, fact: Option<&ink_claims::Fact>, may: bool, is: bool| {
            let no = fact.filter(|f| f.held == Some(Verdict::No));
            if let Some(f) = no.filter(|_| !may) {
                lies(f);
            }
            (real[k], told[k], missed[k]) = (real[k] + is as usize, told[k] + no.is_some() as usize, missed[k] + (is && fact.is_none()) as usize);
        };
        // A supply shorted, in a ring or on another.
        for s in 0..b.w.sources.len() {
            let name = format!("{}/out/(+ -)", b.w.pins[b.w.sources[s].pins[0]].part);
            let short = |(off, k): &(bool, Vec<bool>)| bare.shorted(s, *off, k);
            count(0, told_of("power", &name), all.iter().any(short), sure.iter().any(short));
        }
        let clean: Vec<&(bool, Vec<bool>)> = all.iter().filter(|(off, k)| (0..b.w.sources.len()).all(|s| !bare.shorted(s, *off, k))).collect();
        // Volts no motor bears, or a motor nothing can ever feed.
        for m in ["m", "o"] {
            let (p, q) = (bare.pin(&format!("{m}/in/+")), bare.pin(&format!("{m}/in/-")));
            let across = |off: bool, k: &[bool]| {
                let v = bare.volts(off, k);
                (v[p] - v[q]).abs()
            };
            // Whatever the switch and the relays do, it never has volts and stands on both sides of one supply that is not shorted.
            let relays = |k: usize| (0..bare.relays()).map(|i| k >> i & 1 == 1).collect::<Vec<_>>();
            let on = |s: &Source, off: bool, k: &[bool]| {
                [(p, q), (q, p)].iter().any(|&(x, y)| {
                    across(off, k) > 2.4 && !bare.joined(s.pins[0], s.pins[1], false, off, k) && bare.joined(x, s.pins[0], true, off, k) && bare.joined(y, s.pins[1], true, off, k)
                })
            };
            let never = [false, true].iter().all(|&off| (0..1usize << bare.relays()).all(|k| !b.w.sources.iter().any(|s| on(s, off, &relays(k)))));
            let fact = told_of("power", &format!("{m}/in/(+ -)"));
            let wrong = |of: &[(bool, Vec<bool>)]| {
                never || of.iter().any(|(off, k)| across(*off, k) > 1.05 * 24.0) || of.iter().any(|(off, k)| (2.4..0.93 * 24.0).contains(&across(*off, k)))
            };
            count(1, fact, wrong(&all) || fact.is_some_and(|f| f.notes[0].contains(" ohm in its way")), !sure.is_empty() && wrong(&sure));
        }
        // More amps in a wire than it is good for, in a state without a short.
        for (i, c) in b.w.cores.iter().enumerate() {
            let limit = if c.size == Some(Size::Awg(20)) { 5.0 } else { 0.8 };
            let [x, y] = c.ends.map(|e| e.unwrap());
            let most = clean.iter().map(|(off, k)| {
                let v = bare.volts(*off, k);
                (v[x] - v[y]).abs() / Bare::ohms(c)
            });
            let most = most.fold(0.0, f64::max);
            let fact = told_of("current", &format!("w{i}"));
            // The check takes a load's amps as said, brute force by its volts: a few per cent apart.
            if (most / limit - 1.0).abs() > 0.08 && clean.len() == all.len() {
                count(2, fact, most > limit, most > limit);
            }
        }
        // A motor that runs, and still has power or a live side when the switch is thrown.
        for m in ["m", "o"] {
            let pins = [bare.pin(&format!("{m}/in/+")), bare.pin(&format!("{m}/in/-"))];
            let live = |off: bool, k: &[bool]| {
                let v = bare.volts(off, k);
                (v[pins[0]] - v[pins[1]]).abs() > 2.4 || pins.iter().any(|&p| b.w.sources.iter().any(|s| bare.joined(p, s.pins[0], false, off, k)))
            };
            let runs = |(off, k): &&(bool, Vec<bool>)| {
                let v = bare.volts(*off, k);
                (0.88 * 24.0..1.12 * 24.0).contains(&(v[pins[0]] - v[pins[1]]).abs())
            };
            let then = |(_, k): &(bool, Vec<bool>)| bare.rests(true, k.clone(), true).iter().any(|k| live(true, k));
            let f = unpowered(&b.w, m, &state("s", "off"));
            // Where nothing ever feeds it, that is the fault, and `power` tells it.
            let fact = Some(&f).filter(|f| tells(f) && !f.notes[0].contains("so there is nothing for"));
            let surely = |(_, k): &(bool, Vec<bool>)| bare.rests(true, k.clone(), false).iter().any(|k| live(true, k));
            count(3, fact, all.iter().any(then), sure.iter().filter(runs).any(surely));
        }
    }
    println!("sources, loads, wires, stops: real {real:?}, told {told:?}, missed {missed:?}");
    // And it finds them: of the supplies' faults and the stops' that are sure, nine in ten; of the others, most.
    let found = |k: usize, tenths: usize| missed[k] * 10 <= real[k] * (10 - tenths);
    assert!(found(0, 9) && found(1, 8) && found(2, 5) && found(3, 9), "real {real:?}, told {told:?}, missed {missed:?}");
}

/// Fuses between a few terminals, one supply or two that share, and a wire: what can come to it for ever, against every way there is to cut
/// it off. A set of fuses that parts the wire from the supplies lets no more through than they hold together; the least of all sets counts.
#[test]
fn every_fuse_is_counted_once() {
    let mut dice = Dice(7);
    let mut told = 0;
    for round in 0..600 {
        let mut b = Bench::default();
        let nodes = 3 + dice.roll(3);
        b.port("t", "", &(0..nodes).map(|i| i.to_string()).collect::<Vec<_>>().join(" "));
        let thick = awg(8, 100.0);
        let mut from: Vec<(usize, f64)> = vec![];
        for (i, name) in ["a", "b"].iter().enumerate().take(1 + dice.roll(2)) {
            let gives = dice.one(&[4.0, 20.0, 40.0]);
            dc(&mut b, name, 24.0, gives, gives);
            b.w.sources.last_mut().unwrap().shared = true;
            let at = if i == 0 { 0 } else { dice.roll(nodes - 1) };
            b.wire(&format!("{name}+"), &format!("{name}/out/+"), &format!("t/{at}"), &thick);
            from.push((at, gives));
        }
        load(&mut b, "m", 24.0, 0.5, false);
        for name in &["a", "b"][..from.len()] {
            b.wire(&format!("{name}-"), &format!("{name}/out/-"), "m/in/-", &thick);
        }
        let fuses: Vec<(usize, usize, f64)> = (0..2 + dice.roll(5)).map(|_| (dice.roll(nodes), dice.roll(nodes), dice.one(&[1.0, 2.0, 3.0, 5.0]))).collect();
        for (i, (x, y, hold)) in fuses.iter().enumerate() {
            let name = format!("f{i}");
            crate::safety::fuse(&mut b, &name, *hold, 32.0);
            wires(&mut b, thick.clone(), &[(&format!("{name}1"), &format!("t/{x}"), &format!("{name}/a")), (&format!("{name}2"), &format!("{name}/b"), &format!("t/{y}"))]);
        }
        // 22 AWG, good for 3 A, from the last terminal.
        b.wire("w", &format!("t/{}", nodes - 1), "m/in/+", &awg(22, 200.0));
        // Every set of fuses and supplies: what is left when they are out, and whether the wire still hangs on a supply.
        let all = fuses.len() + from.len();
        let least = (0..1usize << all).filter_map(|out| {
            let (mut seen, mut next): (HashSet<usize>, Vec<usize>) =
                (HashSet::new(), from.iter().enumerate().filter(|(i, _)| out >> (fuses.len() + i) & 1 == 0).map(|(_, s)| s.0).collect());
            while let Some(p) = next.pop() {
                if seen.insert(p) {
                    next.extend(fuses.iter().enumerate().filter(|(i, _)| out >> i & 1 == 0).flat_map(|(_, f)| if f.0 == p { Some(f.1) } else { (f.1 == p).then_some(f.0) }));
                }
            }
            let amps = fuses.iter().map(|f| f.2).chain(from.iter().map(|s| s.1)).enumerate().filter(|(i, _)| out >> i & 1 == 1).map(|(_, a)| a).sum::<f64>();
            (!seen.contains(&(nodes - 1))).then_some(amps)
        });
        let least = least.fold(f64::INFINITY, f64::min);
        let said = b.check();
        let tells = said.0.iter().any(|f| f.about.what == "protected" && f.about.on == "w" && f.held == Some(HANGS));
        assert_eq!(
            tells,
            least > 3.0,
            "network {round}: {least} A come to a wire for 3\n{:?}\n{fuses:?} from {from:?}",
            said.0.iter().filter(|f| f.about.on == "w").map(show).collect::<Vec<_>>()
        );
        told += tells as usize;
    }
    assert!((60..540).contains(&told), "{told}");
}
