//! Small random panels against a second reckoning, that spells out every state and every way of saying what nobody said: relays that seal, wait
//! for each other or for inputs, inputs that a contact joins, two buttons that are held one while the other is let go, and beside the stop on its
//! part a jumper that the wiring fixes. Each contact closes by what is said of it here, so nothing of volts or of nets is shared with the crate.
use crate::build::*;
use crate::machines::Dice;
use ink_claims::Verdict;
use ink_wiring::*;
use std::collections::{BTreeMap, BTreeSet};

/// What a contact waits for.
#[derive(Clone, Copy, Debug)]
enum Waits {
    Coil(usize, bool),
    High(usize, bool),
    Switch(usize, usize),
}

/// Closed where all of one of these is so.
type Contact = Vec<Vec<Waits>>;

#[derive(Debug)]
struct Panel {
    /// Of each relay, the contact that feeds it, and the volts of its supply, where anybody says. It wants 24.
    coils: Vec<(Contact, Option<f64>)>,
    /// What each input is when nobody drives it; none where nobody says.
    inputs: Vec<Option<bool>>,
    /// Inputs that a contact joins.
    joined: Vec<(usize, usize, Contact)>,
    /// Across a supply; before a load that takes more than its wire bears; before the saw.
    short: Contact,
    heats: Contact,
    saw: Contact,
    /// Where the wiring fixes the last switch.
    fixed: usize,
}

/// Each switch: its part, its states, and whether the wiring fixes it.
const SWITCHES: [(&str, [&str; 2], bool); 3] = [("stop", ["free", "pressed"], false), ("start", ["free", "pressed"], false), ("stop", ["normal", "service"], true)];

impl Panel {
    fn new(dice: &mut Dice) -> Panel {
        let (coils, inputs) = (1 + dice.roll(3), dice.roll(4).saturating_sub(1));
        let waits = |dice: &mut Dice| match dice.roll(6) {
            0..=2 => Waits::Coil(dice.roll(coils), dice.roll(2) == 0),
            3 if inputs > 0 => Waits::High(dice.roll(inputs), dice.roll(2) == 0),
            k => Waits::Switch(if k == 5 && dice.roll(3) == 0 { 2 } else { dice.roll(2) }, dice.roll(2)),
        };
        let contact = |dice: &mut Dice| -> Contact { (0..1 + dice.roll(2)).map(|_| (0..1 + dice.roll(3)).map(|_| waits(dice)).collect()).collect() };
        let coils: Vec<_> = (0..coils).map(|_| (contact(dice), dice.one(&[None, None, Some(1.0), Some(24.0), Some(24.0), Some(24.0)]))).collect();
        let joined = if inputs == 2 && dice.roll(2) == 0 { vec![(0, 1, contact(dice))] } else { vec![] };
        Panel {
            coils,
            inputs: (0..inputs).map(|_| dice.one(&[None, Some(true), Some(false)])).collect(),
            joined,
            short: contact(dice),
            heats: contact(dice),
            saw: contact(dice),
            fixed: dice.roll(2),
        }
    }

    /// `called`: what the relays and the switches' states are named.
    fn wired(&self, called: &dyn Fn(&str) -> String) -> Bench {
        let mut b = Bench::default();
        for (part, states, fixed) in SWITCHES {
            let states = states.map(called);
            b.states(part, &[&states[0], &states[1]]);
            if fixed {
                b.w.states.push((part.into(), states[self.fixed].clone()));
            }
        }
        for (i, rests) in self.inputs.iter().enumerate() {
            b.port("logic", &format!("in{i}"), "");
            b.signal(&format!("logic/in{i}"), Way::In).undriven = rests.map(|high| if high { Level::High } else { Level::Low });
        }
        for k in 0..self.coils.len() {
            b.port(&called(&format!("k{k}")), "in", "+ -");
        }
        let when = |b: &Bench, all: &[Waits]| -> Vec<Condition> {
            let one = |w: &Waits| match *w {
                Waits::Coil(k, on) => {
                    let pins = b.pins(&format!("{}/in/+ -", called(&format!("k{k}"))));
                    if on { Condition::Powered(pins) } else { Condition::Unpowered(pins) }
                }
                Waits::High(i, high) => {
                    let pin = b.pin(&format!("logic/in{i}"));
                    if high { Condition::High(pin) } else { Condition::Low(pin) }
                }
                Waits::Switch(s, at) => Condition::State { part: SWITCHES[s].0.into(), state: called(SWITCHES[s].1[at]) },
            };
            all.iter().map(one).collect()
        };
        // Each contact between a supply of its own and what it feeds.
        let mut feeds: Vec<(String, &Contact, f64, Option<f64>)> = vec![];
        for (k, (contact, volts)) in self.coils.iter().enumerate() {
            feeds.push((called(&format!("k{k}")), contact, 0.1, *volts));
        }
        feeds.extend([("heats".into(), &self.heats, 4.0, Some(24.0)), ("saw".into(), &self.saw, 0.5, Some(24.0))]);
        for (name, contact, amps, volts) in feeds {
            let (from, by) = (format!("{name}-from"), format!("{name}-by"));
            b.port(&from, "out", "+ -");
            let gives = b.gives(&format!("{from}/out/+ -"), 24.0, 4.0);
            (gives.trip, gives.volts) = (Some(5.0), volts.map(Volts::of));
            if amps > 0.1 {
                b.port(&name, "in", "+ -");
            }
            b.takes(&format!("{name}/in/+ -"), Some(Volts::of(24.0)), Some(amps));
            b.port(&by, "c", "x y");
            for all in contact {
                let when = when(&b, all);
                b.join(&format!("{by}/c/x"), &format!("{by}/c/y"), How::Copper, when);
            }
            let wire = awg(if name == "heats" { 26 } else { 14 }, 200.0);
            b.wire(&format!("{name} x"), &format!("{from}/out/+"), &format!("{by}/c/x"), &awg(14, 200.0));
            b.wire(&format!("{name} y"), &format!("{by}/c/y"), &format!("{name}/in/+"), &awg(14, 200.0));
            b.wire(&format!("{name} back"), &format!("{name}/in/-"), &format!("{from}/out/-"), &wire);
        }
        b.port("test", "out", "+ -");
        b.gives("test/out/+ -", 24.0, 4.0).trip = Some(5.0);
        b.port("test-by", "c", "x y");
        for all in &self.short {
            let when = when(&b, all);
            b.join("test-by/c/x", "test-by/c/y", How::Copper, when);
        }
        b.wire("test x", "test/out/+", "test-by/c/x", &awg(14, 200.0));
        b.wire("test y", "test-by/c/y", "test/out/-", &awg(14, 200.0));
        for (a, z, contact) in &self.joined {
            for all in contact {
                let when = when(&b, all);
                b.join(&format!("logic/in{a}"), &format!("logic/in{z}"), How::Copper, when);
            }
        }
        b
    }
}

/// Where each switch stands, which relays are in, and which inputs high.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Now {
    // (Of an input that nobody hears, low; of a relay, out.)
    set: [usize; 3],
    is: Vec<bool>,
}

fn closed(contact: &Contact, now: &Now, coils: usize) -> bool {
    let so = |w: &Waits| match *w {
        Waits::Coil(k, on) => now.is[k] == on,
        Waits::High(i, high) => now.is[coils + i] == high,
        Waits::Switch(s, at) => now.set[s] == at,
    };
    contact.iter().any(|all| all.iter().all(so))
}

/// The wiring around one question: what ties a contact to others is the relays, the inputs and the parts it waits for.
impl Panel {
    /// The same with all that has nothing to do with the contact `of`, the short's, the load's or the saw's, never moving: it is another machine,
    /// which this one waits for as little as it does for this.
    fn around(&self, of: usize) -> Panel {
        // Relays, the part of the inputs, the parts of the switches, and the three contacts.
        let many = self.coils.len();
        let at = |w: &Waits| match *w {
            Waits::Coil(k, _) => k,
            Waits::High(..) => many,
            Waits::Switch(s, _) => many + 1 + (s == 1) as usize,
        };
        let mut ties: Vec<(usize, &Contact)> = self.coils.iter().map(|c| &c.0).enumerate().collect();
        ties.extend(self.joined.iter().map(|j| (many, &j.2)));
        ties.extend([&self.short, &self.heats, &self.saw].into_iter().enumerate().map(|(i, c)| (many + 3 + i, c)));
        let mut with = BTreeSet::from([many + 3 + of]);
        while let Some(more) = ties.iter().flat_map(|(i, c)| c.iter().flatten().map(move |w| (*i, at(w)))).find(|(a, b)| with.contains(a) != with.contains(b)) {
            with.extend([more.0, more.1]);
        }
        let only = |i: usize, c: &Contact| if with.contains(&i) { c.clone() } else { vec![] };
        Panel {
            coils: self.coils.iter().enumerate().map(|(k, c)| (only(k, &c.0), c.1)).collect(),
            inputs: self.inputs.clone(),
            joined: self.joined.iter().map(|j| (j.0, j.1, only(many, &j.2))).collect(),
            short: only(many + 3, &self.short),
            heats: only(many + 4, &self.heats),
            saw: only(many + 5, &self.saw),
            fixed: self.fixed,
        }
    }
}

/// What nobody said, said: of each state and thing whether it is in or high there.
type Said<'a> = &'a dyn Fn(&Now, usize) -> bool;

impl Panel {
    /// Each thing that moves as one, relays and lines, by its places in `is`; and what the wiring makes of it, none where nobody says.
    fn moves(&self, now: &Now) -> Vec<(Vec<usize>, Option<bool>)> {
        let many = self.coils.len();
        let mut all: Vec<(Vec<usize>, Option<bool>)> = vec![];
        for (k, (contact, volts)) in self.coils.iter().enumerate() {
            let fed = closed(contact, now, many);
            all.push((vec![k], if fed { volts.map(|v| v == 24.0) } else { Some(false) }));
        }
        let one = self.joined.iter().any(|j| closed(&j.2, now, many));
        if one {
            all.push((vec![many, many + 1], if self.inputs[0] == self.inputs[1] { self.inputs[0] } else { None }));
        } else {
            all.extend(self.inputs.iter().enumerate().map(|(i, rests)| (vec![many + i], *rests)));
        }
        // (A relay or an input that no contact waits for is none of the panel's.)
        let contacts = self.coils.iter().map(|c| &c.0).chain(self.joined.iter().map(|j| &j.2)).chain([&self.short, &self.heats, &self.saw]);
        let heard = contacts.flatten().flatten().filter_map(|w| match *w {
            Waits::Coil(k, _) => Some(k),
            Waits::High(i, _) => Some(many + i),
            Waits::Switch(..) => None,
        });
        let heard: BTreeSet<usize> = heard.collect();
        all.iter_mut().for_each(|m| m.0.retain(|i| heard.contains(i)));
        all.retain(|m| !m.0.is_empty());
        all
    }

    /// With one level on each line; none where the contacts contradict each that it could have.
    fn one_level(&self, mut now: Now) -> Option<Now> {
        for _ in 0..=self.inputs.len() {
            let torn = self.moves(&now).into_iter().find(|(these, _)| these.iter().any(|&i| now.is[i] != now.is[these[0]]));
            let Some((these, to)) = torn else { return Some(now) };
            these.into_iter().for_each(|i| now.is[i] = to.unwrap_or(false));
        }
        None
    }

    /// Every state that comes of `start`, each with those it must go on to; and where it stays: at rest, or in states that lead to each other
    /// and to nothing else. Whoever stands there puts one of the switches `free`, and it back.
    #[allow(clippy::type_complexity)]
    fn run(&self, start: Now, free: &[usize], said: Said) -> Option<(BTreeMap<Now, Vec<Now>>, BTreeSet<Now>)> {
        let home = start.set;
        let (mut must, mut stays): (BTreeMap<Now, Vec<Now>>, BTreeSet<Now>) = (BTreeMap::new(), BTreeSet::new());
        let mut next = vec![start];
        while !next.is_empty() {
            while let Some(now) = next.pop() {
                if must.contains_key(&now) {
                    continue;
                }
                let mut to = vec![];
                for (these, is) in self.moves(&now) {
                    if is.unwrap_or_else(|| said(&now, these[0])) != now.is[these[0]] {
                        let mut moved = now.clone();
                        these.iter().for_each(|&i| moved.is[i] = !now.is[i]);
                        to.push(self.one_level(moved)?);
                    }
                }
                next.extend(to.iter().cloned());
                must.insert(now, to);
            }
            for now in must.keys().filter(|now| !stays.contains(now)).cloned().collect::<Vec<_>>() {
                let after = Self::after(&must, &now);
                if !after.iter().all(|to| Self::after(&must, to).contains(&now)) {
                    continue;
                }
                let at_home = free.iter().all(|&s| now.set[s] == home[s]);
                for &s in free {
                    let to = 1 - now.set[s];
                    if at_home || to == home[s] {
                        let mut put = now.clone();
                        put.set[s] = to;
                        next.push(self.one_level(put)?);
                    }
                }
                stays.insert(now);
            }
        }
        Some((must, stays))
    }

    fn after(must: &BTreeMap<Now, Vec<Now>>, from: &Now) -> BTreeSet<Now> {
        let (mut seen, mut next) = (BTreeSet::new(), must[from].clone());
        while let Some(now) = next.pop() {
            if seen.insert(now.clone()) {
                next.extend(must[&now].iter().cloned());
            }
        }
        seen
    }

    /// Whether `fault` is one, by its kind; and whether it is there at all where the machine stays.
    fn judged(&self, start: Now, free: &[usize], said: Said, fault: &dyn Fn(&Now) -> bool, lasting: bool) -> Option<(bool, bool)> {
        let (must, stays) = self.run(start, free, said)?;
        let sure = stays.iter().any(|now| {
            let round = Self::after(&must, now);
            if round.is_empty() {
                return fault(now);
            }
            // Those without it that a way without it leads on from for ever.
            let mut misses: BTreeSet<&Now> = round.iter().filter(|now| !fault(now)).collect();
            while let Some(ends) = misses.iter().find(|now| !must[**now].iter().any(|to| misses.contains(to))).copied() {
                misses.remove(ends);
            }
            if lasting { round.iter().all(fault) } else { misses.is_empty() }
        });
        Some((sure, stays.iter().any(fault)))
    }

    /// The short, the wire that carries too much and the stop that does not hold: of each whether it is sure, and whether it is there.
    fn faults(&self, said: Said) -> Option<[(bool, bool); 3]> {
        let many = self.coils.len();
        let start = Now { set: [0, 0, self.fixed], is: vec![false; many + self.inputs.len()] };
        let of = |contact: &Contact, now: &Now| closed(contact, now, many);
        let short = self.judged(start.clone(), &[0, 1], said, &|now| of(&self.short, now), false)?;
        let heats = self.judged(start.clone(), &[0, 1], said, &|now| of(&self.heats, now), true)?;
        let mut stop = (false, false);
        for now in self.run(start, &[0, 1], said)?.1.into_iter().filter(|now| of(&self.saw, now)) {
            let mut pressed = now;
            pressed.set[0] = 1;
            let found = self.judged(self.one_level(pressed)?, &[1], said, &|now| of(&self.saw, now), false)?;
            stop = (stop.0 || found.0, stop.1 || found.1);
        }
        Some([short, heats, stop])
    }

    /// The same whatever nobody said is: sure where it always is, and there where it ever is. None where the lines contradict each other.
    fn whatever(&self, dice: &mut Dice) -> Option<([(bool, bool); 3], bool)> {
        // Where nobody says: every state with every such thing there. (More than are reached; of too many, some by chance.)
        let many = self.coils.len();
        let mut open: Vec<(Now, usize)> = vec![];
        for k in 0..8 << (many + self.inputs.len()) {
            let now = Now { set: [k & 1, k >> 1 & 1, k >> 2 & 1], is: (0..many + self.inputs.len()).map(|i| k >> (3 + i) & 1 == 1).collect() };
            if now.set[2] == self.fixed && self.one_level(now.clone()).as_ref() == Some(&now) {
                open.extend(self.moves(&now).into_iter().filter(|m| m.1.is_none()).map(|m| (now.clone(), m.0[0])));
            }
        }
        let every = open.len() <= 10;
        // The same but for the thing itself: what nobody says may be anything there, but nothing goes to and fro for ever by itself alone.
        let turned = |(now, i): &(Now, usize)| {
            let these = &self.moves(now).into_iter().find(|m| m.0[0] == *i).unwrap().0;
            let mut other = now.clone();
            these.iter().for_each(|&i| other.is[i] = !now.is[i]);
            open.iter().position(|o| *o == (other.clone(), *i))
        };
        let turned: Vec<Option<usize>> = open.iter().map(turned).collect();
        let mut all = [(true, false); 3];
        for k in 0..if every { 1usize << open.len() } else { 400 } {
            let mut of: Vec<bool> = (0..open.len())
                .map(|i| {
                    if every {
                        k >> i & 1 == 1
                    } else if k < 2 {
                        k == 1
                    } else {
                        dice.roll(2) == 0
                    }
                })
                .collect();
            let alone = |of: &[bool], i: usize| of[i] != open[i].0.is[open[i].1] && turned[i].is_some_and(|k| of[k] != open[k].0.is[open[k].1]);
            if !every && k % 2 == 0 {
                (0..open.len()).for_each(|i| of[i] ^= alone(&of, i));
            }
            let alone = (0..open.len()).any(|i| alone(&of, i));
            let of: BTreeMap<(&Now, usize), bool> = open.iter().zip(of).map(|((now, i), is)| ((now, *i), is)).collect();
            let found = self.faults(&|now, i| of[&(now, i)])?;
            all.iter_mut().zip(found).for_each(|(all, one)| *all = (all.0 && one.0, all.1 || one.1 && !alone));
        }
        Some((all, every))
    }
}

/// What the crate says of the short, the wire that carries too much and the stop, and what is wrong with that. What it proves is so whatever is
/// said. What is so whatever is said it proves, but for a few that it says hang on something. And of nothing that ever is a fault it says that
/// none was found; nor does it speak of one that never is. None where the panel contradicts itself.
fn compared(panel: &Panel, turn: bool, dice: &mut Dice) -> Option<([Verdict; 3], Vec<String>)> {
    let called = |name: &str| if turn { format!("{}{name}", if name.ends_with(['1', 'd', 'l']) { "a" } else { "z" }) } else { name.to_string() };
    let each = (0..3).map(|of| panel.around(of).whatever(dice).map(|(is, every)| (is[of], every))).collect::<Option<Vec<_>>>()?;
    let found = panel.asked(&called);
    // (All said, there is nothing for it to hang on but the order of moves.)
    let all_said = panel.coils.iter().all(|c| c.1.is_some()) && panel.inputs.iter().all(Option::is_some) && panel.joined.is_empty();
    let mut not = vec![];
    for ((name, ((always, ever), every)), (held, show)) in ["short", "heats", "stop"].into_iter().zip(each).zip(&found) {
        let wrong = match *held {
            Verdict::No => (!always).then_some("it is proven, and may not be"),
            HANGS if !ever && every => Some("it hangs on something, and never is"),
            HANGS => (always && all_said).then_some("it is sure, and is told as if it were not"),
            _ => (ever && !show.contains("whether this is a fault")).then_some("it is not found, and may be"),
        };
        not.extend(wrong.map(|wrong| format!("{name}: {wrong}\n{show}\n{panel:?}")));
    }
    Some((found.map(|f| f.0), not))
}

impl Panel {
    /// What the crate says of the three.
    fn asked(&self, called: &dyn Fn(&str) -> String) -> [(Verdict, String); 3] {
        let (said, stop) = answers(&self.wired(called).w, &[Asked::Unpowered { path: "saw".into(), states: state("stop", &called("pressed")) }]);
        let of = |what: &str, on: &str| said.iter().find(|f| f.about.what == what && f.about.on == on);
        let told = |f: Option<&ink_claims::Fact>| f.map_or((NO_FAULT, "nothing is said".into()), |f| (f.held.unwrap(), show(f)));
        [told(of("power", "test/out/(+ -)")), told(of("current", "heats back")), told(stop.first())]
    }
}

#[test]
fn as_every_state_spelled_out() {
    let env = |name: &str, or: u64| std::env::var(name).map_or(or, |s| s.parse().unwrap());
    let mut dice = Dice(env("SEED", 61));
    let (mut many, mut not) = ([0; 3], vec![]);
    for round in 0..env("MACHINES", 100) {
        let panel = Panel::new(&mut dice);
        let Some((found, wrong)) = compared(&panel, dice.roll(2) == 0, &mut dice) else { continue };
        found.into_iter().for_each(|held| many[if held == Verdict::No { 0 } else { (held != HANGS) as usize + 1 }] += 1);
        not.extend(wrong.into_iter().map(|w| format!("panel {round}, {w}")));
    }
    println!("sure {}, hang {}, none {}; wrong {}", many[0], many[1], many[2], not.len());
    assert!(not.is_empty(), "{} of them, such as {}", not.len(), not.iter().take(12).cloned().collect::<Vec<_>>().join("\n\n"));
}

/// Panels made to be hard, each with the answer that whoever goes through its states by hand comes to: of the short, the load on the thin wire and
/// the stop.
#[test]
fn as_by_hand() {
    use Waits::*;
    let (no, none) = (Verdict::No, NO_FAULT);
    let (free, pressed, idle, held) = (Switch(0, 0), Switch(0, 1), Switch(1, 0), Switch(1, 1));
    let never = || vec![];
    let bare = || Panel { coils: vec![], inputs: vec![], joined: vec![], short: never(), heats: never(), saw: vec![vec![free]], fixed: 0 };
    let mut all: Vec<(String, Panel, [Verdict; 3])> = vec![];
    for (volts, is) in [(Some(24.0), HANGS), (None, HANGS), (Some(1.0), no)] {
        // Two relays each fed while both are out. The first may come in and fall out for ever, without the second; at 1 V it cannot come in.
        let neither = || vec![vec![Coil(0, false), Coil(1, false)]];
        let coils = || vec![(neither(), volts), (neither(), Some(24.0))];
        all.push((format!("a round that may miss it, {volts:?}"), Panel { coils: coils(), short: vec![vec![Coil(1, true)]], ..bare() }, [is, none, none]));
        let saw = vec![vec![free], vec![pressed, Coil(1, true)]];
        all.push((format!("a stop that a round may miss, {volts:?}"), Panel { coils: coils(), saw, ..bare() }, [none, none, is]));
        // The second follows the first and opens the load's way: 4, 4, 0 and 0 A.
        let coils = vec![(neither(), volts), (vec![vec![Coil(0, true)]], Some(24.0))];
        all.push((format!("4 A for a part of each round, {volts:?}"), Panel { coils, heats: vec![vec![Coil(1, false)]], ..bare() }, [none, is, none]));
    }
    // Start holds a relay in, stop is pressed and seals it, start is let go and feeds the saw through it.
    let seals = || vec![(vec![vec![free, held], vec![pressed, Coil(0, true)]], Some(24.0))];
    let through = || vec![idle, Coil(0, true)];
    all.push(("start let go while stop is held".into(), Panel { coils: seals(), saw: vec![vec![free], through()], ..bare() }, [none, none, no]));
    all.push(("the same, fed by start alone".into(), Panel { coils: seals(), saw: vec![vec![free, held], through()], ..bare() }, [none, none, no]));
    all.push(("past the stop at once".into(), Panel { coils: seals(), saw: vec![vec![free], vec![held, Coil(0, true)]], ..bare() }, [none, none, no]));
    let coils = vec![(vec![vec![free, held]], Some(24.0))];
    all.push(("a relay that nothing seals".into(), Panel { coils, saw: vec![vec![free], through()], ..bare() }, [none, none, none]));
    // A jumper past the stop, on its part.
    for (fixed, is) in [(0, none), (1, no)] {
        all.push((format!("a jumper fixed in {fixed}"), Panel { saw: vec![vec![free], vec![Switch(2, 1)]], fixed, ..bare() }, [none, none, is]));
    }
    // Two inputs on one line are never one high and one low, whatever each would be by itself.
    for (name, by, rests) in [("joined by a button", vec![vec![pressed]], true), ("joined for good", vec![vec![]], true), ("both low", vec![vec![pressed]], false)] {
        let short = vec![vec![by[0].first().copied().unwrap_or(free), High(0, true), High(1, false)]];
        all.push((name.into(), Panel { inputs: vec![Some(rests), Some(false)], joined: vec![(0, 1, by)], short, ..bare() }, [none, none, none]));
    }
    let mut dice = Dice(5);
    for (name, panel, is) in all {
        for turn in [false, true] {
            let (found, wrong) = compared(&panel, turn, &mut dice).expect("it is one");
            assert_eq!(found, is, "{name}: {:#?}", panel.asked(&|name| name.to_string()).map(|f| f.1));
            assert!(wrong.is_empty(), "{name}: {}", wrong.join("\n\n"));
        }
    }
}

/// A stop that is asked to be pressed and free at once is no question, whichever is said first.
#[test]
fn a_question_that_contradicts_itself() {
    let free = vec![vec![Waits::Switch(0, 0)]];
    let b = Panel { coils: vec![], inputs: vec![], joined: vec![], short: vec![], heats: vec![], saw: free, fixed: 0 }.wired(&|name| name.to_string());
    for (a, z) in [("pressed", "free"), ("free", "pressed")] {
        let said = show(&unpowered(&b.w, "saw", &[state("stop", a), state("stop", z)].concat()));
        assert!(said.contains("not available") && said.contains(&format!("it asks for stop {a} and {z} at once")), "{said}");
    }
}

/// A short with the first of many inputs high and all others low, which nobody says. It is found where there are more states than are looked at,
/// too, and then that is said.
#[test]
fn many_inputs() {
    for many in [2, 10, 11, 12] {
        let when = (0..many).map(|i| Waits::High(i, i == 0)).collect();
        let panel = Panel { coils: vec![], inputs: vec![None; many], joined: vec![], short: vec![when], heats: vec![], saw: vec![], fixed: 0 };
        let b = panel.wired(&|name| name.to_string());
        let said = b.check();
        let (short, rest) = (said.of("power", "test/out/(+ -)").held, said.0.iter().find(|f| f.about.what == "rest"));
        assert_eq!((short, rest.is_some()), (Some(HANGS), many > 10), "{many}: {rest:?}");
    }
}

/// Two relays by every pair of the four-bit tables that could feed them, and the short, the stop's way round and the load by every other: with
/// the volts of the first left out, nothing is proven that was not.
#[test]
fn without_its_volts_nothing_more_is_proven() {
    let by = |mask: usize| -> Contact { (0..4).filter(|i| mask >> i & 1 == 1).map(|i| vec![Waits::Coil(0, i & 1 == 1), Waits::Coil(1, i & 2 == 2)]).collect() };
    let all: Vec<[usize; 3]> = (0..16 * 16 * 14).map(|i| [i & 15, i >> 4 & 15, 1 + (i >> 8)]).collect();
    let step = std::env::var("STEP").map_or(7, |s| s.parse().unwrap());
    for [a, b, of] in all.into_iter().step_by(step) {
        let proven = |volts: Option<f64>| {
            let mut saw: Contact = by(of).into_iter().map(|all| [vec![Waits::Switch(0, 1)], all].concat()).collect();
            saw.push(vec![Waits::Switch(0, 0)]);
            let panel = Panel { coils: vec![(by(a), volts), (by(b), Some(24.0))], inputs: vec![], joined: vec![], short: by(of), heats: by(of), saw, fixed: 0 };
            panel.asked(&|name| name.to_string()).map(|f| f.0 == Verdict::No)
        };
        let (said, less) = (proven(Some(24.0)), proven(None));
        assert!((0..3).all(|i| said[i] || !less[i]), "{a:04b} {b:04b} {of:04b}: {said:?}, and with less said {less:?}");
    }
}
