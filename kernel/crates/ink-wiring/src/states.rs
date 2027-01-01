//! Which states a machine can be in, and how it gets from one to the next. Every question, of a rest, a round, a stop, of always and of never,
//! takes its states from here, and nothing else makes one.
//!
//! **A state** (`State`) is the whole machine at one moment:
//! - each switch is in one of its states, whichever pin of its part is asked; a part may have several, each by itself;
//! - a switch that the wiring says the state of stands as it says, from the start and for good, whatever else its part has;
//! - one that sets the volts its part takes is set before power is on: nobody moves it, and where the wiring does not say how it stands that is a
//!   question of what it takes (`power`);
//! - each output asks for high or low, and every line has one level, for all that listen on it;
//! - each coil is in or out, each input high or low, each supply on or off, and with that each contact is open or closed.
//!
//! **A step** is one thing that can happen next, and `Plan::steps` and `Plan::switches` name them all. Somebody puts one switch in another of its
//! states, or an output asks for another level: these are free, and may be at any time. A coil, an input or a supply follows the wires as they are: it must, and where several must, any may be first.
//! A coil comes in at the volts it needs and falls out without them. Where that hangs on something nobody said, it may move and it may stay, in
//! each state anew: a fault is proven where the machine comes to it whatever is so in each (`game::forced`), and else hangs on that.
//!
//! **It begins** switched on, with every coil out and each part as the machine runs. Nothing is in a state that no such steps lead to.
//!
//! A state where nothing must move is a rest. States that must lead to each other for ever are a round. Where there are more than are looked at,
//! it is said; what was found is still so, since each is a state the machine gets into, but nothing is told of what is always or never. Where
//! not one rest or round is found, nothing is told but of the wires that no contact has a say in.

use crate::game::{self, Counts, Ways};
use crate::state::State;
use crate::world::{Copper, World, open};
use crate::{Condition, HANGS, How, NO_FAULT, NOT_SAID, Pin, Way, Wiring, fact, same_pins};
use ink_claims::{Fact, Unsettled, Verdict};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// What came before a fault, in the words of [`World::facts`].
pub const AFTER: &str = "so it is after: ";
/// States looked at before the search gives up.
const STATES: usize = 2000;
/// Things nobody said that are told by name, the rest by their number.
const SAID: usize = 6;

/// What moves by itself when the wiring makes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Moves {
    /// A coil, or whatever a part runs by: across these pins.
    Coil(Vec<Pin>),
    /// An input, high or not.
    Input(Pin),
    /// What an output asks of its line, high or not: its part's to say, at any time.
    Output(Pin),
    /// A source of a part that takes something and does not say that it stops with it.
    Source(usize),
}

/// What becomes of something that moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Goes {
    To(bool),
    /// It is free: nothing on the wires makes it.
    Free,
    /// Either: nobody said what it turns on.
    Unknown,
}

/// What becomes of what nobody said.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unsaid {
    /// Either, in each state anew.
    Either,
    /// Where that is more than can be looked at: all of it as the machine starts, or all the other way.
    Start,
    Other,
}

/// The machine, and what of it is the same in every state.
pub struct Plan<'a> {
    pub w: &'a Wiring,
    /// Copper with every contact closed, and without any contact or fuse.
    pub ever: Copper,
    pub wired: Copper,
    /// The first without the supplies' own nets: a signal's line ends where one begins.
    pub lines: Copper,
    /// What is to be made of each pin that its part says nothing of; none where it does say. Either lead of an unmarked source may be an output.
    pub silent: Vec<Option<Silent>>,
    pub moves: Vec<Moves>,
    pub switches: Vec<Switch<'a>>,
    /// What lies with each conductor, and which contacts are in one connector with each.
    pub beside: Vec<BTreeMap<usize, bool>>,
    pub contacts: Vec<Vec<Pin>>,
    /// Wire ends and joins at each pin, even when open or carrying no current.
    pub connections: Vec<usize>,
}

/// What of a part is in one of several states, the first being how it runs. One nobody declared runs in none that is known.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub struct Switch<'a> {
    pub part: &'a str,
    pub states: Vec<&'a str>,
    /// The wiring says its state: a jumper's place, a selector's. Nobody moves it.
    pub fixed: bool,
}

impl Switch<'_> {
    /// Whether this is what is put in a state of its part: no two switches of one part have a state of one name.
    pub fn has(&self, part: &str, state: &str) -> bool {
        self.part == part && self.states.contains(&state)
    }
}

/// How much of the machine was looked at, which goes with every answer: that no fault was found is one only where it was all there is.
#[derive(Clone, Copy, Debug)]
pub struct Looked {
    /// How many states, of how many that are known of.
    at: usize,
    of: usize,
    /// There is no other.
    all: bool,
}

impl Looked {
    pub fn and(self, other: Looked) -> Looked {
        Looked { at: self.at + other.at, of: self.of + other.of, all: self.all && other.all }
    }

    /// The same, where more is known to have been left out.
    pub fn not_all(self) -> Looked {
        Looked { all: false, ..self }
    }

    fn says(&self) -> String {
        format!("looked at {} states of {} or more", self.at, self.of.max(self.at + 1))
    }

    /// What was found, as an answer: where there is more to look at, no fault so far settles nothing.
    pub fn answer(&self, mut f: Fact) -> Fact {
        if !self.all && f.held == Some(NO_FAULT) {
            f.held = Some(Verdict::NotSettled(Unsettled::Undecided));
            f.notes.insert(0, format!("no fault so far, {}: the search stopped there", self.says()));
        }
        f
    }

    /// That there is more, by itself.
    pub fn unseen(&self) -> Option<Fact> {
        (!self.all).then(|| fact("rest", "states", NOT_SAID, format!("not every state was looked at, and a fault of another is not told: {}", self.says())))
    }
}

pub struct Tried<'p> {
    pub rests: Vec<World<'p>>,
    /// The rounds it goes without end, where whatever moves first it comes to no rest.
    pub rounds: Vec<Round<'p>>,
    /// Those it goes only if what nobody said is so.
    maybe: Vec<Round<'p>>,
    /// The states besides, each with which it is, that it may come back to for ever by some way to say what is not said.
    back: Vec<(usize, World<'p>)>,
    /// Too many things move at once, and the search was cut off before it came to a rest or found a round. Then its one state is the machine
    /// with nothing closed that moves: what is wrong between the wires that stay is so whatever moves, and nothing else is told as a fault.
    cut: bool,
    plan: &'p Plan<'p>,
    pub by: Unsaid,
    /// What nobody said that something turned on.
    pub unsaid: BTreeSet<usize>,
    /// Every state was looked at that there is.
    whole: bool,
    /// How many switches were never out of the state they run in at once; none where there are not so many.
    never_at_once: Option<usize>,
    /// Which of all states each is that it was run from; none where a contradiction stands in it.
    from: Vec<Option<usize>>,
    /// Which of all states each rest is; and how each goes on, which nobody looked at of the last where there are too many.
    at: Vec<usize>,
    ways: Vec<Option<Ways>>,
    nodes: Vec<State>,
}

/// All states found so far, by the order they were.
#[derive(Default)]
struct Seen {
    index: HashMap<State, usize>,
    nodes: Vec<State>,
    how: Vec<Vec<String>>,
    ways: Vec<Option<Ways>>,
}

impl Seen {
    /// Its number; in `new` too where it was not there.
    fn put(&mut self, node: State, how: impl FnOnce() -> Vec<String>, new: &mut Vec<usize>) -> usize {
        *self.index.entry(node).or_insert_with_key(|node| {
            self.nodes.push(node.clone());
            self.how.push(how());
            self.ways.push(None);
            new.push(self.nodes.len() - 1);
            self.nodes.len() - 1
        })
    }
}

/// A load harmed by one command, with other commands that have not been ruled out.
struct Asked {
    open: Fact,
    harms: Vec<usize>,
    possible: Vec<usize>,
}

/// A state to go to, and what is told of the way. None where a contradiction stands in it.
type Step = (Option<State>, Option<String>);

/// What must move, what an output may ask, and what may move for want of a word.
struct Steps {
    must: Vec<Step>,
    asks: Vec<Step>,
    may: Vec<(Step, bool)>,
}

/// States that lead to each other and to nothing else, in the order they come by whatever moves first.
pub struct Round<'p> {
    pub states: Vec<World<'p>>,
    /// Which of all states each is.
    at: Vec<usize>,
}

/// The switches that are put in each of their states, one at a time, and the state each is in meanwhile.
struct Switched {
    these: Vec<usize>,
    home: Vec<usize>,
}

/// A pin that its part says nothing of.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Silent {
    /// It may be an output: its part takes power, or does something and has another pin that a source reaches.
    Out,
    /// Its part has a pin that a source reaches, and says nothing but what its contacts carry: a terminal or a plug, where a wire left out is a
    /// wire left out.
    Plug,
    /// No power comes to its part.
    Dead,
}

fn silent(w: &Wiring, ever: &Copper) -> Vec<Option<Silent>> {
    let (acts, takes): (_, BTreeSet<&str>) = (w.acts(), w.loads.iter().map(|l| w.part(l.pins[0])).collect());
    let live: HashSet<usize> = w.sources.iter().flat_map(|s| s.hot()).chain(w.unknown_polarity.iter().flatten()).flat_map(|&h| ever.spread(h, &HashSet::new())).collect();
    let fed: BTreeSet<&str> = (0..w.pins.len()).filter(|&p| live.contains(&ever.net(p))).map(|p| w.part(p)).collect();
    let of = |part: &str| match (acts.contains(part), fed.contains(part)) {
        _ if takes.contains(part) => Silent::Out,
        (true, true) => Silent::Out,
        (false, true) => Silent::Plug,
        _ => Silent::Dead,
    };
    let mut pins: Vec<_> = (0..w.pins.len()).map(|p| (!w.tells(p)).then(|| of(w.part(p)))).collect();
    for &p in w.unknown_polarity.iter().flatten() {
        pins[p] = Some(Silent::Out);
    }
    pins
}

impl<'a> Plan<'a> {
    pub fn new(w: &'a Wiring) -> Plan<'a> {
        let mut moves: Vec<Moves> = vec![];
        let mut switches: Vec<Switch> =
            w.parts.iter().filter(|p| !p.states.is_empty()).map(|p| Switch { part: &p.path, states: p.states.iter().map(|s| &**s).collect(), fixed: false }).collect();
        for (part, state) in &w.states {
            // Said in the wiring, it is how the machine runs.
            if let Some(s) = switches.iter_mut().find(|s| s.has(part, state)) {
                s.states.retain(|s| s != state);
                s.states.insert(0, state);
                s.fixed = true;
            } else {
                switches.push(Switch { part, states: vec![state], fixed: true });
            }
        }
        for c in w.joins.iter().flat_map(|j| &j.when).chain(w.sources.iter().flat_map(|s| &s.when)) {
            let m = match c {
                Condition::State { part, state } => {
                    if !switches.iter().any(|s| s.has(part, state)) {
                        // (Of several switches nobody says whose it is: it is another.)
                        let mut its: Vec<&mut Switch> = switches.iter_mut().filter(|s| s.part == part).collect();
                        match &mut its[..] {
                            [one] => one.states.push(state),
                            _ => switches.push(Switch { part, states: vec!["in no state said", state], fixed: false }),
                        }
                    }
                    continue;
                }
                Condition::Powered(pins) | Condition::Unpowered(pins) => Moves::Coil(pins.clone()),
                Condition::High(p) | Condition::Low(p) => Moves::Input(*p),
                Condition::Elsewhere(_) => continue,
            };
            if !moves.contains(&m) {
                moves.push(m);
            }
        }
        // What sets the volts a part takes is set before power is on, and stays: where nobody says how, `power` asks. (It sets nothing else: the
        // language sees to that, and one that did would be a switch as any.)
        let names = |s: &Switch, all: &[Condition]| all.iter().any(|c| matches!(c, Condition::State { part, state } if s.has(part, state)));
        let stays = |s: &Switch| !w.joins.iter().any(|j| names(s, &j.when)) && !w.sources.iter().any(|o| names(s, &o.when));
        let sets = |s: &Switch| w.loads.iter().chain(&w.otherwise).any(|l| names(s, &l.when));
        // (So is how a part is mounted, which what it gives as it warms up may go by.)
        let mounts = |s: &Switch| w.sources.iter().any(|o| names(s, o.share_when.as_slice()));
        switches.iter_mut().filter(|s| stays(s) && (sets(s) || mounts(s))).for_each(|s| s.states.truncate(1));
        moves.extend(w.signals.iter().filter(|s| s.way != Way::In).map(|s| Moves::Output(s.pin)));
        for (s, source) in w.sources.iter().enumerate() {
            let takes = w.loads.iter().any(|l| l.volts.is_some() && w.part(l.pins[0]) == w.part(source.pins[0]) && !same_pins(&l.pins, &source.pins));
            if takes && !source.when.iter().any(|c| matches!(c, Condition::Powered(_))) {
                moves.push(Moves::Source(s));
            }
        }
        switches.sort();
        let wired = Copper::new(w, |j| w.joins[j].when.is_empty() && w.joins[j].how == How::Copper);
        let ever = Copper::new(w, |_| true);
        let supplies: HashSet<usize> = w.sources.iter().flat_map(|s| &s.pins).map(|&p| wired.net(p)).collect();
        let lines = ever.without(&|_| false, &|p| supplies.contains(&wired.net(p)));
        let mut connections = vec![0; w.pins.len()];
        for p in w.cores.iter().flat_map(|c| c.ends).flatten().chain(w.joins.iter().flat_map(|j| [j.a, j.b])) {
            connections[p] += 1;
        }
        Plan { w, silent: silent(w, &ever), ever, wired, lines, moves, switches, beside: crate::insulated::beside(w), contacts: crate::insulated::contacts(w), connections }
    }

    pub fn world<'p>(&'p self, state: &State, how: Vec<String>) -> World<'p>
    where
        'a: 'p,
    {
        self.world_with(state, how, true, None)
    }

    /// Keep the controls where they are and open just this contact to measure the voltage across it.
    pub fn opening<'p>(&'p self, state: &State, join: usize) -> World<'p>
    where
        'a: 'p,
    {
        self.world_with(state, vec![], true, Some(join))
    }

    /// `moving`: with what follows a coil or an input as it stands; else open, and what gives by one off.
    fn world_with<'p>(&'p self, now: &State, how: Vec<String>, moving: bool, open: Option<usize>) -> World<'p>
    where
        'a: 'p,
    {
        let stays = |when: &[Condition]| moving || when.iter().all(|c| matches!(c, Condition::State { .. }));
        let w: &'p Wiring = self.w;
        let holds = |c: &Condition| {
            let is = |m: Moves| self.moves.iter().position(|o| *o == m).is_some_and(|i| now.is()[i]);
            match c {
                Condition::State { part, state } => self.switches.iter().zip(now.set()).any(|(s, &i)| s.part == part && s.states[i] == state),
                Condition::Powered(pins) => is(Moves::Coil(pins.clone())),
                Condition::Unpowered(pins) => !is(Moves::Coil(pins.clone())),
                Condition::High(p) => is(Moves::Input(*p)),
                Condition::Low(p) => !is(Moves::Input(*p)),
                Condition::Elsewhere(_) => false,
            }
        };
        let closed: Vec<bool> = w.joins.iter().enumerate().map(|(k, j)| open != Some(k) && j.when.iter().all(holds) && stays(&j.when)).collect();
        let gives = |s: usize| self.moves.iter().position(|m| *m == Moves::Source(s)).is_none_or(|i| moving && now.is()[i]);
        let on = w.sources.iter().enumerate().map(|(s, o)| o.when.iter().all(holds) && gives(s) && stays(&o.when)).collect();
        let copper = Copper::new(w, |j| closed[j]);
        let mut world = World {
            plan: self,
            w,
            state: now.clone(),
            closed,
            on,
            copper,
            fed_back: vec![false; w.sources.len()],
            idle: vec![false; w.loads.len()],
            fighting: HashSet::new(),
            rows: vec![],
            how,
        };
        world.one_or_the_other();
        world.fighting = crate::power::fighting(&world);
        world.rows = crate::row::rows(&world);
        world
    }

    /// The faults between the wires that no contact has a say in, which are there whatever moves.
    pub fn whatever_moves(&self) -> Vec<Fact> {
        let still = self.state(vec![0; self.switches.len()], vec![false; self.moves.len()], Unsaid::Start).expect("every line is low");
        self.world_with(&still, vec![], false, None).facts().into_iter().filter(|f| f.held == Some(Verdict::No) && stays(f)).collect()
    }

    /// Switched on, and each switch put in each of its states and back. One that the wiring says the state of is in that from the start, and
    /// never moves; what would be were it in another from the start is looked at by itself, and is no fault of this machine (`World::otherwise`).
    pub fn switched_on<'p>(&'p self, by: Unsaid) -> Tried<'p>
    where
        'a: 'p,
    {
        let is: Vec<bool> = (0..self.moves.len()).map(|i| self.starts(i)).collect();
        let home = vec![0; self.switches.len()];
        let mut from = vec![(self.state(home.clone(), is.clone(), by), vec![])];
        for (i, switch) in self.switches.iter().enumerate().filter(|(_, s)| s.fixed) {
            from.extend((1..switch.states.len()).map(|to| {
                let mut set = home.clone();
                set[i] = to;
                (self.state(set, is.clone(), by), vec![self.put(i, to)])
            }));
        }
        let these = (0..home.len()).filter(|&i| !self.switches[i].fixed).collect();
        self.search(from, Switched { these, home }, 1, by)
    }

    /// What somebody does, in words.
    fn put(&self, i: usize, to: usize) -> String {
        format!("{} {}", self.switches[i].part, self.switches[i].states[to])
    }

    /// A supply gives when the machine is switched on; a coil is out, and an input and an output low.
    pub fn starts(&self, i: usize) -> bool {
        matches!(self.moves[i], Moves::Source(_))
    }

    /// From states it was found in, each with the switches as in the others, with `asked` set at once; and where it is to `switch`, then each other
    /// switch in each of its states and back, `asked` held.
    pub fn then<'p>(&'p self, from: &[&World<'p>], asked: &[(String, String)], switch: bool, by: Unsaid) -> Tried<'p>
    where
        'a: 'p,
    {
        let mut set = from[0].state.set().to_vec();
        let mut held = vec![];
        for (part, state) in asked {
            if let Some(i) = self.switches.iter().position(|s| s.has(part, state)) {
                set[i] = self.switches[i].states.iter().position(|s| s == state).expect("it is one of them");
                held.push(i);
            }
        }
        let these = (0..set.len()).filter(|i| switch && !held.contains(i) && !self.switches[*i].fixed).collect();
        let switched = Switched { these, home: set.clone() };
        let pressed = asked.iter().map(|(p, s)| format!("{p} {s}")).collect::<Vec<_>>().join(", ");
        let how = |from: &World| from.how.iter().chain([&pressed]).cloned().collect();
        self.search(from.iter().map(|from| (self.state(set.clone(), from.state.is().to_vec(), by), how(from))).collect(), switched, 1 + held.len(), by)
    }

    /// Every state that may come of these, the nearest first and all that are as near at once, so that what they are called has no say in which
    /// are looked at where there are too many. `at_once` switches are out of the state they run in with one of the switched.
    fn search<'p>(&'p self, from: Vec<(Option<State>, Vec<String>)>, switched: Switched, at_once: usize, by: Unsaid) -> Tried<'p>
    where
        'a: 'p,
    {
        let more = self.switches.iter().filter(|s| s.states.len() > 1).count() > at_once;
        let (mut rests, mut at, mut unsaid, mut whole) = (vec![], vec![], BTreeSet::new(), true);
        let (mut seen, mut near) = (Seen::default(), vec![]);
        let mut start = |(state, how): (Option<State>, Vec<String>)| state.map(|state| seen.put(state, || how, &mut near));
        let from: Vec<Option<usize>> = from.into_iter().map(&mut start).collect();
        whole &= from.iter().all(Option::is_some);
        let mut switched_from: HashSet<usize> = HashSet::new();
        while !near.is_empty() {
            let mut next = vec![];
            for i in near {
                let world = self.world(&seen.nodes[i].clone(), seen.how[i].clone());
                let steps = self.steps(&world, by, &mut unsaid);
                let puts = if steps.must.is_empty() { self.switches(&world.state, &switched, by) } else { vec![] };
                // (Where one of them leads no one knows where, this one was not looked at.)
                if steps.must.iter().chain(&steps.asks).chain(steps.may.iter().map(|m| &m.0)).chain(&puts).any(|step| step.0.is_none()) {
                    whole = false;
                    continue;
                }
                let mut go = |(state, how): Step| seen.put(state.expect("it is one"), || world.how.iter().cloned().chain(how).collect(), &mut next);
                let ways = Ways {
                    must: steps.must.into_iter().map(&mut go).collect(),
                    asks: steps.asks.into_iter().map(&mut go).collect(),
                    may: steps.may.into_iter().map(|(step, leaves)| (go(step), leaves)).collect(),
                    puts: puts.into_iter().map(go).collect(),
                };
                if ways.must.is_empty() {
                    rests.push(world);
                    at.push(i);
                }
                seen.ways[i] = Some(ways);
            }
            // Whoever stands at it does not wait for a machine that never rests, or that may go round.
            let back = if next.is_empty() { game::come_back(&seen.ways) } else { vec![] };
            for i in (0..back.len()).filter(|&i| back[i]) {
                if !switched_from.insert(i) {
                    continue;
                }
                let mut to = vec![];
                for (put, how) in self.switches(&seen.nodes[i].clone(), &switched, by) {
                    let before = seen.how[i].clone();
                    match put {
                        Some(put) => to.push(seen.put(put, || before.into_iter().chain(how).collect(), &mut next)),
                        None => whole = false,
                    }
                }
                seen.ways[i].as_mut().expect("it was looked at").puts = to;
            }
            if seen.nodes.len() > STATES + from.len() && !next.is_empty() {
                whole = false;
                break;
            }
            near = next;
        }
        let rounds = self.rounds(&seen, false);
        // (Those of a round are looked at there.)
        let back = game::come_back(&seen.ways);
        let back = (0..back.len()).filter(|&i| back[i] && !rounds.iter().any(|r| r.at.contains(&i))).map(|i| (i, self.world(&seen.nodes[i], seen.how[i].clone()))).collect();
        let maybe = if unsaid.is_empty() { vec![] } else { self.rounds(&seen, true) };
        let cut = rests.is_empty() && rounds.is_empty();
        if cut {
            rests.push(self.world_with(&seen.nodes[0], vec![], false, None));
            at.push(0);
        }
        Tried { rests, rounds, maybe, back, cut, plan: self, by, unsaid, whole, never_at_once: more.then_some(at_once + 1), from, at, ways: seen.ways, nodes: seen.nodes }
    }

    /// How it may go on from a state, but for what somebody does.
    fn steps(&self, world: &World, by: Unsaid, unsaid: &mut BTreeSet<usize>) -> Steps {
        let is = world.state.is();
        // Each line as one, by the first input on it, and all else by itself.
        let mut goes: Vec<(Vec<usize>, Goes)> = (0..is.len()).filter_map(|i| Some((vec![i], self.goes(world, i)?))).chain(self.lines(world)).collect();
        goes.sort_by_key(|g| g.0[0]);
        let open = || goes.iter().filter(|g| g.1 == Goes::Unknown).map(|g| &g.0);
        unsaid.extend(open().map(|these| these[0]));
        let turned = |these: &mut dyn Iterator<Item = usize>| {
            let mut moved = is.to_vec();
            these.for_each(|i| moved[i] = !is[i]);
            self.state(world.state.set().to_vec(), moved, by)
        };
        // All that is the other way for want of a word is so at once: one by one there is no end of orders.
        let mut start = open().flatten().copied().filter(|&i| is[i] == self.starts(i)).peekable();
        if by == Unsaid::Other && start.peek().is_some() {
            return Steps { must: vec![(turned(&mut start), None)], asks: vec![], may: vec![] };
        }
        let step = |these: &Vec<usize>| (turned(&mut these.iter().copied()), self.contacts(these).then(|| self.moved(these[0], !is[these[0]])));
        // An output is asked of no more than what listens to it.
        let heard = |i: usize| matches!(self.moves[i], Moves::Output(p) if self.moves.iter().any(|m| matches!(m, Moves::Input(q) if world.copper.same(p, *q))));
        let of = |which: &dyn Fn(usize, Goes) -> bool| goes.iter().filter(|(these, goes)| which(these[0], *goes)).map(|g| &g.0).collect::<Vec<_>>();
        Steps {
            must: of(&|i, goes| goes == Goes::To(!is[i])).into_iter().map(step).collect(),
            asks: of(&|i, goes| goes == Goes::Free && heard(i)).into_iter().map(step).collect(),
            may: of(&|_, goes| goes == Goes::Unknown && by == Unsaid::Either).into_iter().map(|these| (step(these), is[these[0]] == self.starts(these[0]))).collect(),
        }
    }

    /// What becomes of all but an input.
    fn goes(&self, world: &World, i: usize) -> Option<Goes> {
        Some(match &self.moves[i] {
            Moves::Coil(pins) => world.pulls(pins).map_or(Goes::Unknown, Goes::To),
            Moves::Input(_) => return None,
            Moves::Output(_) => Goes::Free,
            Moves::Source(s) => {
                let part = self.w.part(self.w.sources[*s].pins[0]);
                if world.awake(part) == Some(true) { Goes::To(true) } else { Goes::Unknown }
            }
        })
    }

    /// All that whoever stands at it may do: put one switch, that the wiring does not fix, out of the state it is at home in, or that one back.
    fn switches(&self, state: &State, switched: &Switched, by: Unsaid) -> Vec<Step> {
        let at_home = (0..state.set().len()).all(|i| state.set()[i] == switched.home[i] || !switched.these.contains(&i) && !self.switches[i].fixed);
        let mut all = vec![];
        for &i in &switched.these {
            for to in (0..self.switches[i].states.len()).filter(|&to| to != state.set()[i] && (at_home || to == switched.home[i])) {
                let mut set = state.set().to_vec();
                set[i] = to;
                all.push((self.state(set, state.is().to_vec(), by), Some(self.put(i, to))));
            }
        }
        all
    }

    /// The states that lead to each other and, whatever moves first, to nothing else. `swayed`: no more than those where something moves for want
    /// of a word, as soon as it may.
    fn rounds<'p>(&'p self, seen: &Seen, swayed: bool) -> Vec<Round<'p>>
    where
        'a: 'p,
    {
        let count = seen.nodes.len();
        let sways = |i: usize| seen.ways[i].iter().flat_map(|w| &w.may).filter(|m| swayed && m.1).map(|m| m.0);
        let on: Vec<Vec<usize>> = (0..count).map(|i| seen.ways[i].iter().flat_map(|w| w.must.iter().copied()).chain(sways(i)).collect()).collect();
        let (of, all) = game::sets(&on);
        let by_steps = |i: &usize| (seen.how[*i].len(), seen.nodes[*i].set(), seen.nodes[*i].is());
        // (Where it rests, or nobody looked further, no way leads on. One may lead to itself: a level that undoes the contact it comes by.)
        let ends = |these: &Vec<usize>| !on[these[0]].is_empty() && these.iter().all(|&i| on[i].iter().all(|&to| of[to] == of[i]));
        let is_swayed = |these: &Vec<usize>| these.iter().any(|&i| sways(i).next().is_some());
        let mut all: Vec<Vec<usize>> = all.into_iter().filter(|these| ends(these) && is_swayed(these) == swayed).collect();
        all.iter_mut().for_each(|these| these.sort_by_key(by_steps));
        all.sort_by(|a, b| by_steps(&a[0]).cmp(&by_steps(&b[0])));
        let round = |these: Vec<usize>| {
            // In the order they come, by whatever moves first.
            let (mut at, mut i) = (vec![], these[0]);
            while !at.contains(&i) {
                at.push(i);
                i = on[i][0];
            }
            let rest: Vec<usize> = these.into_iter().filter(|i| !at.contains(i)).collect();
            at.extend(rest);
            Round { states: at.iter().map(|&i| self.world(&seen.nodes[i], seen.how[i].clone())).collect(), at }
        };
        all.into_iter().map(round).collect()
    }

    /// Whether a contact follows what moves: a supply that comes up with the mains is no step worth telling.
    fn contacts(&self, these: &[usize]) -> bool {
        let follows = |c: &Condition| {
            these.iter().any(|&i| match (c, &self.moves[i]) {
                (Condition::Powered(a) | Condition::Unpowered(a), Moves::Coil(b)) => a == b,
                (Condition::High(a) | Condition::Low(a), Moves::Input(b)) => a == b,
                _ => false,
            })
        };
        self.w.joins.iter().flat_map(|j| &j.when).any(follows)
    }

    pub fn moved(&self, i: usize, to: bool) -> String {
        match (&self.moves[i], to) {
            (Moves::Coil(pins), _) => {
                let action = if to { "comes in" } else { "falls out" };
                let mut says = format!("{} {action}", self.w.names(pins));
                if let Some(pair) = crate::row::unidentified_ever(self, pins, true) {
                    says.push_str(&format!(" ({} can reach it, + and - unidentified)", self.w.names(pair)));
                }
                says
            }
            (Moves::Input(p), true) => format!("{} goes high", self.w.name(*p)),
            (Moves::Input(p), false) => format!("{} goes low", self.w.name(*p)),
            (Moves::Output(p), true) => format!("{} asks for high", self.w.name(*p)),
            (Moves::Output(p), false) => format!("{} asks for low", self.w.name(*p)),
            (Moves::Source(s), true) => format!("{} goes on giving without what its part takes, say (when (powered ...))", self.w.names(&self.w.sources[*s].pins)),
            (Moves::Source(s), false) => format!("{} stops", self.w.names(&self.w.sources[*s].pins)),
        }
    }
}

/// Whether a fault harms the moment it is there, a short, volts it does not bear, or only by lasting.
pub fn counts(f: &Fact) -> Counts {
    let lasts = heats(f) || f.about.what == "signal" || f.about.what == "power" && crate::power::too_little(f);
    if lasts { Counts::Lasting } else { Counts::AtAMoment }
}

/// Of those that harm by lasting, one that needs its time.
fn heats(f: &Fact) -> bool {
    ["current", "protected"].contains(&&*f.about.what)
}

/// Whether a fault stays one whatever contact closes: too few volts, a line and what a piece stands at are another thing then.
fn stays(f: &Fact) -> bool {
    ["power", "unpowered", "earthed"].contains(&&*f.about.what) && !crate::power::too_little(f)
}

const PASSING: &str = "it is one on the way from one state to the next, which it may come back to for as long as something not said is so";
const CUT: &str = "too many things move at once, and the search stopped before it came to a rest";

impl<'p> Tried<'p> {
    pub fn looked(&self) -> Looked {
        let at = self.ways.iter().flatten().count();
        // (Taken one way, what nobody said may still be another.)
        Looked { at, of: self.nodes.len(), all: self.whole && !self.cut && (self.by == Unsaid::Either || self.unsaid.is_empty()) }
    }

    /// Whether what nobody said may be taken either way in each state: there are not too many.
    pub fn either(&self) -> bool {
        self.whole || self.unsaid.is_empty()
    }

    /// Every state that it was looked at in.
    pub fn states(&self) -> impl Iterator<Item = &World<'p>> {
        self.rests.iter().chain(self.rounds.iter().flat_map(|r| &r.states))
    }

    pub fn not_at_once(&self) -> Option<String> {
        self.never_at_once.map(|n| format!("{} switches out of the state they run in at once", ["no", "one", "two", "three"].get(n).map_or(n.to_string(), |n| n.to_string())))
    }

    pub fn is_cut(&self) -> bool {
        self.cut
    }

    /// The same, each with which it is, and those that it may come back to for want of a word.
    pub fn each(&self) -> impl Iterator<Item = (usize, &World<'p>)> {
        let round = self.rounds.iter().flat_map(|r| r.at.iter().copied().zip(&r.states));
        self.at.iter().copied().zip(&self.rests).chain(round).chain(self.back.iter().map(|b| (b.0, &b.1)))
    }

    /// `at`, as a set of all states.
    fn those(&self, at: impl IntoIterator<Item = usize>) -> Vec<bool> {
        let mut these = vec![false; self.ways.len()];
        at.into_iter().for_each(|i| these[i] = true);
        these
    }

    /// How what nobody said is in a state, for a sentence.
    fn so(&self, i: usize) -> String {
        let all: Vec<String> = self.unsaid.iter().map(|&m| self.plan.moved(m, self.nodes[i].is()[m])).collect();
        let more = if all.len() > SAID { format!(", and {} more", all.len() - SAID) } else { String::new() };
        format!("{}{more}", all[..all.len().min(SAID)].join(", "))
    }

    /// From each state it was run from, whether it comes to one where something `is` a fault at the moment it is so: whatever is so of what nobody
    /// said, or only for some of it, or not at all.
    pub fn comes(&self, is: impl Fn(&World) -> bool + Sync) -> Vec<Verdict> {
        if self.cut {
            return vec![if is(&self.rests[0]) { Verdict::No } else { NO_FAULT }; self.from.len()];
        }
        let stays: Vec<(usize, &World)> = self.each().collect();
        let passing: Vec<(usize, World)> = self.passing();
        let has = |all: &[(usize, &World)]| self.those(crate::at_once(all, |(_, world)| is(world)).into_iter().zip(all).filter(|(has, _)| *has).map(|(_, (i, _))| *i));
        let there = has(&stays);
        let these: Vec<bool> = has(&passing.iter().map(|(i, world)| (*i, world)).collect::<Vec<_>>()).iter().zip(&there).map(|(a, b)| *a || *b).collect();
        let from: Vec<usize> = self.from.iter().flatten().copied().collect();
        let (sure, may) = (game::forced(&self.ways, &from, &these, Counts::AtAMoment), game::before(&self.ways, there));
        let one = |&i: &Option<usize>| match i {
            Some(i) if sure[i] => Verdict::No,
            Some(i) if may[i] => HANGS,
            _ => NO_FAULT,
        };
        self.from.iter().map(one).collect()
    }

    /// The states that something must move in.
    fn passing(&self) -> Vec<(usize, World<'p>)> {
        let moves = |i: &usize| self.ways[*i].iter().any(|w| !w.must.is_empty());
        (0..self.ways.len()).filter(moves).map(|i| (i, self.plan.world(&self.nodes[i], vec![]))).collect()
    }

    /// Of all that was found of one thing, each in which states, the worst first: which to tell, and whether it is a fault whatever is so of what
    /// nobody said. `passing`: the states it is a fault in on the way from one to the next.
    pub fn decide(&self, found: &mut [(Vec<usize>, Fact)], counts: Counts, passing: &[usize]) -> (usize, bool) {
        found.sort_by(|a, b| crate::worse(&a.1, &b.1));
        let nos = found.iter().filter(|f| f.1.held == Some(Verdict::No)).count();
        if self.by != Unsaid::Either || self.unsaid.is_empty() || nos == 0 {
            return (0, true);
        }
        let forced = |k: usize| game::forced(&self.ways, &[0], &self.those(found[..k].iter().flat_map(|f| &f.0).chain(passing).copied()), counts)[0];
        if !forced(nos) {
            return (0, false);
        }
        // The least that it comes to whatever is so: the others are more than anyone can be sure of.
        let (mut least, mut most) = (1, nos);
        while least < most {
            let half = (least + most) / 2;
            if forced(half) { most = half } else { least = half + 1 }
        }
        (least - 1, true)
    }

    /// One answer of all that was found of one thing, by what was decided of it.
    pub fn conclude(&self, found: &[(Vec<usize>, Fact)], (told, sure): (usize, bool)) -> Fact {
        let nos = found.iter().filter(|f| f.1.held == Some(Verdict::No)).count();
        let hangs = self.by == Unsaid::Either && !self.unsaid.is_empty() && nos > 0;
        let mut f = crate::with_others(found[told].1.clone(), found[told + 1..if hangs { nos } else { found.len() }].iter().map(|f| f.1.clone()));
        if !hangs {
            return f;
        }
        let there = found[told].0[0];
        if sure {
            // (Where it is one in every state there is nothing to tell apart.)
            if self.at.iter().all(|i| found[..nos].iter().any(|f| f.0.contains(i))) {
                return f;
            }
            f.notes.push(format!("as it is where {}, and it is a fault whatever else is so of that, which nobody said", self.so(there)));
            return f;
        }
        (f.held, f.strength) = (Some(HANGS), None);
        f.notes[0] = format!("a fault, unless something not said is otherwise: {}", f.notes[0]);
        f.notes.push(format!("found where {}", self.so(there)));
        let not = |i: &usize| !found[..nos].iter().any(|f| f.0.contains(i));
        let same = |i: &usize| self.nodes[*i].set() == self.nodes[there].set();
        let none = self.at.iter().copied().filter(not);
        let none = none.clone().find(same).or(none.clone().next()).map(|i| self.so(i)).filter(|so| *so != self.so(there));
        // Of a load, where it has its power as it takes it, beside where there is no fault for it may have none: both are what whoever sets the inputs has to know.
        let fed = found.iter().filter(|(at, o)| o.about.what == "power" && o.held == Some(NO_FAULT) && o.value.is_some() && !at.is_empty());
        let fed = fed.map(|(at, o)| (at.iter().copied().find(same).unwrap_or(at[0]), o)).next();
        f.notes.extend(none.map(|so| format!("it is none where {so}")));
        f.notes.extend(fed.map(|(at, right)| format!("it is right where {}: {}", self.so(at), right.notes[0])));
        f
    }

    /// The outputs that ask for another level in one state than in the other, where nothing else was switched.
    fn asks(&self, a: usize, b: usize) -> Vec<usize> {
        let (a, b) = (&self.nodes[a], &self.nodes[b]);
        let differs = |&i: &usize| matches!(self.plan.moves[i], Moves::Output(_)) && a.is()[i] != b.is()[i];
        if a.set() == b.set() { (0..a.is().len()).filter(differs).collect() } else { vec![] }
    }

    /// A driver can reverse a load in one commanded state and feed it in another.
    /// An unknown voltage drop cannot prove that the other command also fails.
    fn asked_for(&self, f: &Fact, found: &[(Vec<usize>, Fact)], passing: &[usize]) -> Option<Asked> {
        if f.held != Some(Verdict::No) || f.about.what != "power" {
            return None;
        }
        // A pack can give and take on the same pins. World::one_or_the_other
        // marks the load idle exactly where the pins act as a source. A short
        // there is a wiring fault, and a clear source is no evidence of charging.
        let w = self.plan.w;
        let load = w.loads.iter().position(|l| w.names(&l.pins) == f.about.on)?;
        let giving: BTreeSet<usize> = self.each().filter_map(|(i, world)| world.idle[load].then_some(i)).collect();
        let those = |is: &dyn Fn(&Fact) -> bool| -> Vec<usize> { found.iter().filter(|(_, o)| is(o)).flat_map(|(at, _)| at.iter().copied()).collect() };
        let harms = those(&|o| o.held == Some(Verdict::No));
        // A clear charging state cannot excuse a fault that only occurs as a source.
        let (bad, load_fault) = found.iter().filter(|(_, o)| o.held == Some(Verdict::No)).find_map(|(at, o)| at.iter().copied().find(|i| !giving.contains(i)).map(|i| (i, o)))?;
        let mut short = harms.iter().copied().filter(|i| giving.contains(i));
        if self.by == Unsaid::Either && !self.unsaid.is_empty() {
            // Unknown EN can alternate between a reversed input and a shorted output.
            // Only a source fault forced on its own rules out choosing another direction.
            let transient = passing.iter().copied().filter(|&i| self.plan.world(&self.nodes[i], vec![]).idle[load]);
            let faults = self.those(short.chain(transient));
            if faults.iter().any(|&f| f) && game::forced(&self.ways, &[0], &faults, Counts::AtAMoment)[0] {
                return None;
            }
        } else if short.next().is_some() {
            return None;
        }
        let mut possible = those(&|o| o.held != Some(Verdict::No));
        possible.retain(|i| !giving.contains(i));
        let alternative = |i: &usize| !giving.contains(i) && harms.iter().all(|&h| !self.asks(h, *i).is_empty());
        let (is, fed) = found
            .iter()
            .filter(|(_, o)| o.held != Some(Verdict::No))
            .filter_map(|(at, o)| at.iter().copied().find(alternative).map(|i| (i, o)))
            .max_by_key(|(_, o)| (o.value.is_some(), o.held == Some(NO_FAULT)))?;
        let so = |i: usize, other: usize| self.asks(i, other).into_iter().map(|m| self.plan.moved(m, self.nodes[i].is()[m])).collect::<Vec<_>>().join(", ");
        let status = if fed.held == Some(NO_FAULT) && fed.value.is_some() { "right" } else { "unsettled" };
        let mut open = Fact { held: Some(HANGS), strength: None, ..load_fault.clone() };
        open.notes[0] = format!("a fault, unless nothing asks for it: {}", load_fault.notes[0]);
        if let Some((_, source)) = found.iter().find(|(at, o)| o.held == Some(Verdict::No) && at.iter().any(|i| giving.contains(i))) {
            open.notes.push(format!("when the same pins give power there can also be a fault: {}", source.notes[0]));
        }
        open.notes.push(format!("it is one where {}", so(bad, is)));
        open.notes.push(format!("it is {status} where {}: {}", so(is, bad), fed.notes[0]));
        Some(Asked { open, harms, possible })
    }

    /// A command required in every remaining state, where changing that output alone can cause a fault.
    fn needs(&self, of: &Asked) -> Vec<(usize, bool)> {
        let is = |i: usize, m: usize| self.nodes[i].is()[m];
        let alone = |m: usize| of.possible.iter().any(|&r| self.at.iter().any(|&o| !of.possible.contains(&o) && self.asks(r, o) == [m]));
        let one = |m: usize| of.possible.iter().all(|&r| is(r, m) == is(of.possible[0], m)).then(|| (m, is(of.possible[0], m)));
        (0..self.plan.moves.len()).filter(|&m| matches!(self.plan.moves[m], Moves::Output(_))).filter_map(one).filter(|n| alone(n.0)).collect()
    }

    /// Two loads need opposite commands, each harmed wherever the other might work.
    fn opposed(&self, asked: &[Option<Asked>]) -> Vec<Option<(usize, String)>> {
        let needs: Vec<Vec<(usize, bool)>> = asked.iter().map(|a| a.as_ref().map_or(vec![], |a| self.needs(a))).collect();
        let harmed = |a: &Asked, b: &Asked| a.possible.iter().all(|i| b.harms.contains(i));
        let with = |k: usize| {
            let this = asked[k].as_ref()?;
            asked.iter().enumerate().find_map(|(o, other)| {
                other.as_ref().filter(|other| harmed(this, other) && harmed(other, this))?;
                let (m, to) = needs[k].iter().find(|(m, to)| needs[o].contains(&(*m, !to)))?;
                Some((o, self.plan.moved(*m, *to)))
            })
        };
        (0..asked.len()).map(with).collect()
    }

    /// What `of` finds in each state, one answer of each thing. A fault that `counts` at a moment is one of a round that never ends where no way
    /// round misses it; one by lasting, where it is there all the way round.
    pub fn found(&self, of: impl Fn(&World) -> Vec<Fact> + Sync, counts: impl Fn(&Fact) -> Counts) -> Vec<Fact> {
        let no = |f: &Fact| f.held == Some(Verdict::No);
        let rests = crate::at_once(&self.rests, &of);
        if self.cut {
            return rests.into_iter().flatten().map(|f| if no(&f) && !stays(&f) { open(&f, CUT) } else { f }).collect();
        }
        let mut all: Vec<(Vec<usize>, Fact)> = rests.into_iter().zip(&self.at).flat_map(|(facts, &i)| facts.into_iter().map(move |f| (vec![i], f))).collect();
        let none = vec![false; self.ways.len()];
        for (k, round) in self.rounds.iter().chain(&self.maybe).enumerate() {
            let found = crate::at_once(&round.states, &of);
            let has = |f: &Fact| -> Vec<usize> { found.iter().zip(&round.at).filter(|(state, _)| state.iter().any(|g| no(g) && g.about == f.about)).map(|s| *s.1).collect() };
            let mut judged: BTreeMap<(&str, &str), bool> = BTreeMap::new();
            for f in found.iter().flatten().filter(|f| no(f)) {
                let always = || game::stays(&self.ways, &none, &self.those(has(f)), counts(f), k >= self.rounds.len())[round.at[0]];
                judged.entry((&f.about.what, &f.about.on)).or_insert_with(always);
            }
            let told = |f: &Fact| {
                if !no(f) || judged[&(&*f.about.what, &*f.about.on)] {
                    return f.clone();
                }
                let unless = match counts(f) {
                    Counts::Lasting if !heats(f) => return open(f, "it is one only while the contacts go round"),
                    Counts::Lasting => "each round leaves it long enough without, for the machine never comes to rest, and how long each part of a round lasts decides it",
                    _ => "the contacts, which never come to rest, move in an order that misses it",
                };
                let mut f = Fact { held: Some(HANGS), strength: None, ..f.clone() };
                f.notes[0] = format!("a fault, unless {unless}: {}", f.notes[0]);
                f
            };
            let mut told: Vec<Fact> = found.iter().flatten().map(told).collect();
            if k >= self.rounds.len() {
                for f in told.iter_mut().filter(|f| no(f)) {
                    (f.held, f.strength) = (Some(HANGS), None);
                    f.notes[0] = format!("a fault, unless something not said is otherwise: {}", f.notes[0]);
                    f.notes.push(self.where_it_sways(round));
                }
            }
            all.extend(told.into_iter().map(|f| (if no(&f) { has(&f) } else { round.at.clone() }, f)));
        }
        let mut each: BTreeMap<(String, String), Vec<(Vec<usize>, Fact)>> = BTreeMap::new();
        all.into_iter().for_each(|f| each.entry((f.1.about.what.clone(), f.1.about.on.clone())).or_default().push(f));
        each.values_mut().for_each(crate::power::but_trickles);
        // Where the machine may go round for want of a word, what is a fault on the way counts too.
        let mut passing: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
        if self.by == Unsaid::Either && !self.unsaid.is_empty() {
            let moving = self.passing();
            for (facts, (i, _)) in crate::at_once(&moving, |(_, world)| of(world)).into_iter().zip(&moving) {
                for f in facts.into_iter().filter(no) {
                    let about = (f.about.what.clone(), f.about.on.clone());
                    // One that nothing else shows is no more than a question.
                    let told = each.entry(about.clone()).or_default();
                    let known = told.iter().any(|(_, o)| [Some(Verdict::No), Some(HANGS)].contains(&o.held) || o.left_out.iter().any(|l| l.contains(PASSING)));
                    if !known && self.back.iter().any(|b| b.0 == *i) {
                        told.push((vec![*i], open(&f, PASSING)));
                    }
                    passing.entry(about).or_default().push(*i);
                }
            }
        }
        each.retain(|_, found| !found.is_empty());
        let one = |(about, mut found): ((String, String), Vec<(Vec<usize>, Fact)>)| {
            let counts = counts(&found.iter().find(|f| no(&f.1)).unwrap_or(&found[0]).1);
            let passing = passing.get(&about).map_or(&[][..], Vec::as_slice);
            let decided = self.decide(&mut found, counts, passing);
            let f = self.conclude(&found, decided);
            let asked = self.asked_for(&f, &found, passing);
            (f, asked)
        };
        let (mut facts, asked): (Vec<Fact>, Vec<Option<Asked>>) = each.into_iter().map(one).unzip();
        let opposed = self.opposed(&asked);
        let names: Vec<String> = facts.iter().map(|f| f.about.on.clone()).collect();
        for (k, asked) in asked.into_iter().enumerate() {
            match (asked, &opposed[k]) {
                (Some(_), Some((o, needs))) => facts[k].notes.push(format!("it needs {needs}, and that harms {}, which needs the opposite", names[*o])),
                (Some(asked), None) => facts[k] = asked.open,
                _ => (),
            }
        }
        facts
    }

    /// A fault that is there as soon as the machine is switched on comes of nothing that moves after.
    pub fn not_after(&self, facts: &mut [Fact]) {
        let after = |f: &Fact| f.notes.iter().any(|n| n.starts_with(AFTER));
        let Some(start) = self.from.first().copied().flatten().filter(|_| facts.iter().any(after)) else { return };
        let there = self.plan.world(&self.nodes[start], vec![]).facts();
        for f in facts.iter_mut().filter(|f| after(f)) {
            if there.iter().any(|o| o.about == f.about && o.held == f.held && o.notes.first() == f.notes.first()) {
                f.notes.retain(|n| !n.starts_with(AFTER));
            }
        }
    }

    /// What has to be so for a round that only may be.
    fn where_it_sways(&self, round: &Round) -> String {
        let moves = |i: usize| self.unsaid.iter().filter(move |&&m| round.at.iter().any(|&j| self.nodes[i].is()[m] != self.nodes[j].is()[m]));
        let of: Vec<String> = moves(round.at[0]).map(|&m| self.plan.moved(m, !self.plan.starts(m))).collect();
        format!("so it is where {} as soon as it may, which nobody said", of.join(", "))
    }

    /// The machine, with something held as it is, that never comes to rest: told by what moves, and in what order.
    pub fn restless(&self) -> Vec<Fact> {
        let mut facts = vec![];
        for (k, whole) in self.rounds.iter().chain(&self.maybe).enumerate() {
            let round = &whole.states;
            let turns: Vec<(usize, bool)> = round
                .iter()
                .zip(round.iter().cycle().skip(1))
                .flat_map(|(a, b)| (0..a.state.is().len()).filter(|&i| a.state.is()[i] != b.state.is()[i]).map(|i| (i, b.state.is()[i])))
                .collect();
            let Some(&(first, _)) = turns.iter().find(|t| self.plan.contacts(&[t.0])).or(turns.first()) else { continue };
            let set = round[0].switched();
            let with = if set.is_empty() { "switched on".to_string() } else { format!("with {}", set.join(", ")) };
            let mut order: Vec<String> = vec![];
            for (i, to) in turns {
                let says = self.plan.moved(i, to);
                if !order.contains(&says) {
                    order.push(says);
                }
            }
            let more = if order.len() > 6 { ", ..." } else { "" };
            let says =
                format!("a fault, unless it is meant: {with} the machine never comes to rest: {}{more}, and round again without end", order[..order.len().min(6)].join(", "));
            let on = match &self.plan.moves[first] {
                Moves::Coil(pins) => self.plan.w.names(pins),
                Moves::Input(p) | Moves::Output(p) => self.plan.w.name(*p).to_string(),
                Moves::Source(s) => self.plan.w.names(&self.plan.w.sources[*s].pins),
            };
            let mut f = fact("rest", on, HANGS, says);
            if k >= self.rounds.len() {
                f.notes.push(self.where_it_sways(whole));
            } else if self.by == Unsaid::Either && !game::forced(&self.ways, &[0], &self.those(whole.at.iter().copied()), Counts::Lasting)[0] {
                f.notes.push(format!("so it is where {}, which nobody said", self.so(whole.at[0])));
            }
            facts.push(match round[0].otherwise() {
                Some(otherwise) => open(&f, &format!("it takes {otherwise}")),
                None => crate::change(f, "let what it opens not feed what holds it in"),
            });
        }
        facts
    }

    /// An answer with what it rests on: of a search that found nothing, what was looked at and what was not.
    pub fn told(&self, mut f: Fact) -> Fact {
        if f.held != Some(NO_FAULT) {
            return f;
        }
        let mut set: Vec<String> = self.rests.iter().map(World::set).collect();
        set.sort();
        set.dedup();
        let states = if self.cut {
            "no state that it comes to rest in, only with all open that moves".into()
        } else if self.rests.is_empty() {
            "no state, for it comes to rest in none".into()
        } else if self.rests.len() == 1 {
            "the one state it comes to rest in".into()
        } else {
            format!("{} states it comes to rest in", self.rests.len())
        };
        f.notes.push(format!("looked at in {states}{}{}{}", if set.is_empty() { "" } else { ": " }, set[..set.len().min(8)].join("; "), if set.len() > 8 { "; ..." } else { "" }));
        let mut not: Vec<String> = vec![];
        if self.cut {
            not.push(CUT.into());
        }
        if let Some(skipped) = self.not_at_once() {
            let switches: Vec<_> = self.plan.switches.iter().filter(|s| !s.fixed).map(|s| s.part).collect();
            not.push(format!("{skipped} (among {})", switches.join(", ")));
        }
        not.extend(self.unsaid.iter().map(|&i| format!("whether {}: that is not known", self.plan.moved(i, true))));
        let mut round: Vec<String> = self.rounds.iter().map(|r| r.states[0].set()).collect();
        round.dedup();
        not.extend(round.iter().take(8).map(|set| format!("{set}: the machine never comes to rest there, and but for a short only a fault of all it goes through is told")));
        f.left_out.extend(not);
        f
    }
}
