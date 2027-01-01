//! What is wrong with a machine's wiring: `power`, `signal`, `unwired`, `colours`, `current`, `protected`, `insulated`, and the `(unpowered ...)`,
//! `(earthed ...)` and `(pin-map ...)` a design asks for.
//!
//! **It finds faults. It never says that a wiring is safe, and it is no safety certificate.** An answer is `no`, with the
//! wire, the pins, the numbers and what to change, where a fault is shown in a state the machine can reach; `not available` where a
//! fact is missing; and else `not settled: no fault found`, with what was looked at and what was not.
//!
//! A pure function of one [`Wiring`], every wiring of the placed machine put together: it knows pins, copper and what the parts say of
//! themselves, and no geometry. It switches the machine on, moves its switches one at a time and its contacts in the
//! orders they may move in (`world`), and looks at every state that comes to rest as a circuit.
//!
//! What nobody said is `None`, never a default. Volts, amps, ohms, millimetres and degrees Celsius throughout.

mod charge;
mod circuit;
mod copper;
mod current;
mod curve;
mod earth;
mod flow;
mod flyback;
mod game;
mod heat;
mod idle;
mod insulated;
mod line;
mod machines;
mod mains;
mod pack;
mod power;
mod protected;
mod row;
mod signal;
mod state;
mod states;
mod unsaid;
mod volts;
mod world;

use ink_claims::{Fact, Lack, Strength, Unavailable, Unsettled, Verdict, about};
use machines::Machines;
use states::{Looked, Unsaid};
use std::collections::{BTreeMap, BTreeSet};

pub use circuit::{Fed, Step, What, circuit, supplies};
pub use copper::{Among, Iz, rating};
pub use curve::Curve;
pub use heat::ByHeat;
pub use unsaid::{Ask, unsaid, wait};

/// A pin's number in [`Wiring::pins`].
pub type Pin = usize;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wiring {
    pub pins: Vec<PinAt>,
    pub parts: Vec<Part>,
    pub cores: Vec<Core>,
    pub joins: Vec<Join>,
    pub capacitance: Vec<Capacitance>,
    /// Diodes, anode to cathode. These can also short a supply.
    pub flybacks: Vec<[Pin; 2]>,
    /// Only conducts at switch-off. Both orders for a bidirectional clamp.
    pub clamps: Vec<[Pin; 2]>,
    pub sources: Vec<Source>,
    /// Two-pin sources with no identified + or -. Neither pin can be assumed live or a return.
    pub unknown_polarity: Vec<[Pin; 2]>,
    pub loads: Vec<Load>,
    pub signals: Vec<Signal>,
    pub earths: Vec<Earth>,
    /// Parts whose two poles must carry the outgoing and returning current together.
    pub rcds: Vec<String>,
    pub limits: Vec<Limit>,
    pub bundles: Vec<Bundle>,
    /// `(state PATH STATE)`: part and state.
    pub states: Vec<(String, String)>,
    pub sets: Vec<Set>,
    /// What a battery may be charged with, and what charges it: loads and sources without volts, on pins that also give or take some.
    pub cells: Vec<Load>,
    pub chargers: Vec<Source>,
    /// What parts take only set otherwise than the wiring says they are: of no weight, but that says how one would have to be set.
    pub otherwise: Vec<Load>,
    /// The assemblies that have a wiring, whose lines name a part from there: a machine's own first.
    pub written_in: Vec<String>,
    /// The coldest and the warmest that any `(ambient ...)` here says. A wire whose own wiring says none stands at the ambient of its own table,
    /// and the answer says so; that it may be as warm as another place here asks of it, and proves nothing.
    pub ambient_c: Option<[f64; 2]>,
}

/// A placed part's record, resolved onto its own pins in positive, negative order.
#[derive(Clone, Debug, PartialEq)]
pub struct Capacitance {
    pub pins: [Pin; 2],
    pub uf: f64,
    pub kind: Capacitor,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Capacitor {
    Electrolytic { volts: f64 },
    Recommendation { advice: String },
}

/// What the maker says about a part on a battery bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PackRole {
    #[default]
    Unknown,
    Lithium,
    BuiltIn,
    OtherCell,
    Power,
    CellSide,
    /// The board interrupts the circuit, but its maker does not say which pole opens.
    UnknownCutoutLine,
}

/// A pin of a placed part: `PATH/PORT/PIN` (`PATH/PORT` where the port has one).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PinAt {
    /// Fixed position in the assembly, for explaining duplicate pads only. Never a connection.
    pub position: Option<[f64; 3]>,
    pub name: String,
    pub port: String,
    pub part: String,
    /// The port's `(limit 3A 250V)`: what one contact carries and stands. Several are alternatives, by kind and volts.
    pub limits: Vec<Contact>,
    /// How neighbouring contacts heat one another in this housing.
    pub loading: Option<std::sync::Arc<ContactLoading>>,
    /// A plug fitted by the wiring records its mate at the wire pin itself.
    pub fitted: bool,
    pub pack_role: PackRole,
    /// Published charge setpoint, separate from both the discharge voltage and the current limit.
    pub charge_volts: Option<f64>,
    /// The charger's stated tolerance on that setpoint, in percent.
    pub charge_tolerance_percent: Option<f64>,
    pub termination: Termination,
    /// `(unused ...)`: may stay unwired.
    pub unused: bool,
}

/// What is said that something bears, of ac and of dc.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Figure {
    pub ac: Option<f64>,
    pub dc: Option<f64>,
}

impl Figure {
    fn for_supply(self, ac: bool) -> Option<f64> {
        if ac { self.ac } else { self.dc }
    }

    pub fn one(volts: f64) -> Figure {
        Figure { ac: Some(volts), dc: Some(volts) }
    }
}

/// One row per number of contacts carrying current together. Columns run from thick to thin.
#[derive(Clone, Debug, PartialEq)]
pub struct ContactLoading {
    pub source: String,
    pub wire_port: String,
    /// Other single-contact ratings may disagree with the port limit.
    pub single: Vec<(String, f64)>,
    pub at_awg: Option<WireRating>,
    pub awg: Vec<u8>,
    pub loaded: Vec<(usize, Vec<f64>)>,
}

/// The conductor used for a rating and any finished leads separately rated at the same current.
#[derive(Clone, Debug, PartialEq)]
pub struct WireRating {
    pub gauge: u8,
    pub thickest: u8,
    pub max_mm2: f64,
    pub leads: Vec<([String; 2], u8, String)>,
}

/// What stands between the part and the wire where no contact amps are given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Termination {
    #[default]
    Contact,
    FixedLead,
    UnknownLead,
    /// A solid end with a wire inside its stated range.
    AsWire,
}

/// `(limit 3A 125V ac)`. `ac` is none where it does not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contact {
    /// Load class and whether the voltage is an exact test point.
    pub duty: Option<(LoadKind, bool)>,
    pub amps: Option<ByHeat>,
    pub volts: Option<f64>,
    pub ac: Option<bool>,
}

/// `(states released pressed)`: the first is how the machine runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub path: String,
    pub states: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Awg(u8),
    Mm2(f64),
}

/// One conductor of a wire, from pin to pin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Core {
    /// Manufacturer and order code of a bought wire or finished lead.
    pub part: Option<[String; 2]>,
    /// The design says nothing conductive can reach this wire along its whole length.
    pub guarded: bool,
    pub wire: String,
    /// The core's name in a cable (`2`, `shield`), empty in a wire of one core.
    pub core: String,
    /// `None` is `open`.
    pub ends: [Option<Pin>; 2],
    pub size: Option<Size>,
    /// The core at a contact outside the jacket, if it has its own make.
    pub loose_size: Option<Size>,
    /// What the make says it carries alone, and the ambient it says that for.
    pub amps: Option<(f64, f64)>,
    pub insulation_c: Option<f64>,
    /// What its insulation bears, as its make says it: ac volts to earth, rms. Of a core in a jacket, what the cable does; between two of its
    /// cores, where that is said too; and what the core does by itself, where its jacket is off.
    pub volts: Option<f64>,
    pub between_volts: Option<f64>,
    pub loose_volts: Option<f64>,
    /// At 20 degC. Unsaid, it is copper of its size.
    pub ohm_per_m: Option<f64>,
    pub length_mm: Option<f64>,
    pub color: Option<String>,
    /// The coldest and the warmest it is around it, `(ambient ...)` of its wiring or of an assembly round that.
    pub ambient_c: Option<[f64; 2]>,
}

/// Two pins that are one inside a part, or across a `(mate ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Join {
    pub a: Pin,
    pub b: Pin,
    pub how: How,
    /// Fuse test current in A and the earliest and latest opening times in s.
    pub opening: Option<[f64; 3]>,
    /// All must hold for it to be closed.
    pub when: Vec<Condition>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum How {
    #[default]
    Copper,
    Ohms(f64),
    /// A fuse or breaker: what it holds for ever, what it surely opens at, and the volts it can break.
    Opens {
        hold: Option<ByHeat>,
        trip: Option<ByHeat>,
        volts: Figure,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Condition {
    State {
        part: String,
        state: String,
    },
    /// `(powered a1 a2)`: the load across these pins has power.
    Powered(Vec<Pin>),
    /// `(unpowered a1 a2)`: it surely has none; a relay's break contact.
    Unpowered(Vec<Pin>),
    High(Pin),
    Low(Pin),
    /// One on pins that the part has and does not show, as it is said there: nobody says whether it holds.
    Elsewhere(String),
}

/// Volts as a range. One number is a range of no width, and means what IEC 60204-1, 4.3 asks equipment to
/// bear of a nominal voltage: 90 to 110 % of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volts(pub f64, pub f64);

impl Volts {
    pub fn of(v: f64) -> Volts {
        Volts(v, v)
    }

    fn borne(self) -> Volts {
        if self.0 == self.1 { Volts(0.9 * self.0, 1.1 * self.1) } else { self }
    }
}

/// A nameplate voltage is not an operating range. The example explains the risk but never enters a calculation.
#[derive(Clone, Debug, PartialEq)]
pub struct Nominal {
    pub volts: f64,
    pub why: String,
    pub example: Option<f64>,
}

impl Nominal {
    fn describe(&self, from: &str) -> String {
        let example = self.example.map_or(String::new(), |v| format!(" {} V", n(v)));
        format!("{from} is {} V nominal. {}{example}. Its operating range is unknown", n(self.volts), self.why)
    }
}

/// `(gives (v+ v-) 24V 8.8A)`, + before -. The last pin of a pair is its return; three phases have none. On the pins of
/// a load of its part it is one or the other: a source until something else feeds them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub nominal: Option<Nominal>,
    pub pins: Vec<Pin>,
    pub volts: Option<Volts>,
    pub amps: Option<f64>,
    /// In place of its amps: those it gives by the volts on the load that its `when` says it is on by.
    pub curve: Curve,
    /// `(ambient -25degC 1 50degC 1 70degC 0.6)`: the share of its amps it gives by how warm it is there.
    pub share: Option<ByHeat>,
    /// The state of its part that its maker tells that share for, `(when horizontal)`. It is how the part is mounted, and never moves.
    pub share_when: Option<Condition>,
    pub ac: bool,
    pub when: Vec<Condition>,
    /// `(trip 10A)`: what it surely stops at. The amps it is rated for are no trip.
    pub trip: Option<f64>,
    /// `(most 12A)`: what it goes on feeding into an overload or a short, for good, in place of a trip.
    pub most: Option<f64>,
    pub shared: bool,
}

/// The load directly on this pair of pins, never inferred from a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadKind {
    Resistive,
    Coil,
    Motor,
}

/// `(takes (1 2) 24V 0.2A (peak 1A))`. No volts: driven by current. Several on the same pins are alternatives.
#[derive(Clone, Debug, PartialEq)]
pub struct Load {
    pub load: Option<LoadKind>,
    pub pins: Vec<Pin>,
    /// False where nobody publishes which of `pins` is which.
    pub known: bool,
    pub volts: Option<Volts>,
    pub amps: Option<f64>,
    /// In place of its amps: those it takes by its volts.
    pub curve: Curve,
    pub peak: Option<f64>,
    /// A typical running current, with maker and test voltage when supplied.
    pub typical: Option<(String, Option<f64>)>,
    pub typical_peak: bool,
    /// How long this load draws its peak, in seconds.
    pub duration: Option<f64>,
    pub ac: bool,
    /// `either-way`: a heater, a coil without a diode.
    pub either_way: bool,
    /// `alone`: one of the ways into its part of which one may be fed at a time.
    pub alone: bool,
    /// `(when "115V")`: how a switch of its part is set for it to take this, one `Condition::State`.
    pub when: Vec<Condition>,
}

impl Default for Load {
    fn default() -> Self {
        Load {
            load: None,
            pins: vec![],
            known: true,
            volts: None,
            amps: None,
            curve: vec![],
            peak: None,
            typical: None,
            typical_peak: false,
            duration: None,
            ac: false,
            either_way: false,
            alone: false,
            when: vec![],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Way {
    #[default]
    In,
    Out,
    Both,
}

/// How an out moves its line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Drive {
    #[default]
    PushPull,
    /// NPN, open collector: to its return only.
    Sinks,
    /// PNP: to its supply only.
    Sources,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    High,
    Low,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signal {
    pub pin: Pin,
    pub way: Way,
    /// Printed input high limits. These say nothing about the output or a pull-up.
    pub high: Option<Volts>,
    pub volts: Option<Volts>,
    pub name: Option<String>,
    pub drive: Drive,
    /// `(pulled-up)`, `(pulled-down)`.
    pub pull: Option<Level>,
    /// Stated resistance of an internal pull, in ohms.
    pub pull_ohms: Option<f64>,
    /// Bound on the magnitude of the remaining input current, in amperes.
    pub leakage: Option<f64>,
    /// The input has no internal pull resistor.
    pub no_pull: bool,
    /// Firmware can turn on a pull-up. This alone does not enable it.
    pub can_pull_up: bool,
    pub stands: Option<f64>,
    pub undriven: Option<Level>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Earth {
    pub pin: Pin,
    pub origin: bool,
}

/// `(limit (h3/v h5/v) 6A)`: what these pins carry together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limit {
    /// Load class and whether the voltage is an exact test point.
    pub duty: Option<(LoadKind, bool)>,
    pub pins: Vec<Pin>,
    pub amps: f64,
    pub volts: Option<f64>,
    pub ac: Option<bool>,
}

/// Conductors that lie together (a hold, a chain, a sleeve), and for how long. A cable's own cores need no entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bundle {
    pub cores: Vec<usize>,
    pub length_mm: Option<f64>,
}

/// `(set PATH 2.0A (peak 2.5A) (most 35V))`: PATH is a part, or one port of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Set {
    pub path: String,
    pub amps: f64,
    pub peak: Option<f64>,
    /// Upper bound claimed by the design for contact ratings only.
    pub max_volts: Option<f64>,
}

/// What a design asks of its wiring by name.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    /// `(unpowered PATH (state PART STATE) ...)`: what PATH takes has power, and with the states asked something live is still on it.
    Unpowered { path: String, states: Vec<(String, String)> },
    /// `(earthed PATH)`: PATH has no protective bond to where the building's earth comes in, or something live is on it.
    Earthed { path: String },
    /// Each pair shares a fixed connection. Different pairs must stay on separate nets.
    PinMap(Vec<(String, String)>),
}

/// `answers` for a reader: what one fuse or supply lets burn is one finding, not one for each wire behind it.
pub fn findings(w: &Wiring, asked: &[Asked]) -> (Vec<Fact>, Vec<Fact>) {
    let (mut facts, answers) = answers(w, asked);
    // Only the measured amount on these pins is affirmative. A fault search
    // (including a partial one) never establishes the safety of the wiring.
    for f in &mut facts {
        if f.about.what == "capacitance" && f.held == Some(NO_FAULT) && f.value.is_some() && f.left_out.is_empty() {
            f.held = Some(Verdict::Yes);
        }
    }
    (protected::by_limit(facts), answers)
}

/// Every electrical claim of the machine, its faults in every state tried and what was found in order; and an answer to each thing
/// asked.
///
/// What nobody said may be so and may be otherwise in each state anew. A fault is one where the machine comes to it all the same. Where that
/// makes more states than are looked at, the machine is run as it starts and with all of it the other way, and no fault that turns on anything
/// is certain.
///
/// What nothing ties together are machines of their own (`Machines`), each looked at by itself: one that never rests, or of which much is not
/// said, leaves what is told of another as it is. A question is asked by itself too, and changes no answer but its own.
pub fn answers(w: &Wiring, asked: &[Asked]) -> (Vec<Fact>, Vec<Fact>) {
    let contrary = w.contrary();
    let w = w.in_order();
    let machines = Machines::of(&w);
    let mut found: BTreeMap<(String, String), Vec<Fact>> = BTreeMap::new();
    let mut add = |f: Fact| found.entry((f.about.what.clone(), f.about.on.clone())).or_default().push(f);
    machines.each().iter().flat_map(|own| one(own, None).0).for_each(&mut add);
    // What lies in one hold or jacket, is on one earth or within one limit, is looked at together for that: beside what each is alone.
    let earths: BTreeSet<&str> = w.earths.iter().map(|e| w.name(e.pin)).collect();
    let together = |f: &Fact| ["insulated", "current", "protected"].contains(&&*f.about.what) || earths.contains(&*f.about.on);
    machines.beside().iter().flat_map(|own| one(own, None).0).filter(together).for_each(&mut add);
    let mut facts: Vec<Fact> = contrary.into_iter().chain(power::colours(&w)).chain(found.into_values().filter_map(worst)).collect();
    // (What is bare first: it is the plainest.)
    facts.sort_by_key(|f| f.about.what != "unwired");
    (facts, asked.iter().map(|a| answer(&w, &machines, a)).collect())
}

/// What is asked, of every machine it names.
fn answer(w: &Wiring, machines: &Machines, asked: &Asked) -> Fact {
    let of = |own: Wiring| one(&own, Some(asked)).1.expect("it was asked");
    match asked {
        Asked::PinMap(pairs) => return pin_map(w, pairs),
        Asked::Unpowered { path, states } => {
            let loads = w.loads.iter().filter(|l| l.pins.iter().all(|&p| under(w.name(p), path)));
            let parts: Vec<&str> = states.iter().map(|s| &*s.0).collect();
            let found = machines.with(loads.map(|l| l.pins[0])).into_iter().map(|m| of(machines.own(&[m], &parts, false)));
            worst(found.collect())
        }
        Asked::Earthed { path } => {
            let pins: Vec<Pin> = (0..w.pins.len()).filter(|&p| under(w.name(p), path)).collect();
            let bonds = power::bonds(w, &pins);
            let found = machines.with(if bonds.is_empty() { pins } else { bonds }.into_iter()).into_iter().map(|m| of(machines.own(&[m], &[], true)));
            // One bond does for all of it, unless something live is on another.
            let found: Vec<Fact> = found.collect();
            let is = |held: Verdict, live: bool| found.iter().find(|f| f.held == Some(held) && (!live || power::is_live(f))).cloned();
            is(Verdict::No, true).or_else(|| is(NO_FAULT, false)).or_else(|| worst(found.clone()))
        }
    }
    .unwrap_or_else(|| of(Wiring::default()))
}

/// Only declared wiring, independent of power and switch state. Include even a long resistive wire,
/// but never infer a connection through a load, a resistor, a switch or a fuse.
fn pin_map(w: &Wiring, pairs: &[(String, String)]) -> Fact {
    use flow::Edge;
    let cores = w.cores.iter().enumerate().filter_map(|(i, c)| Some((Edge::Core(i), c.ends[0]?, c.ends[1]?)));
    let joins = w.joins.iter().enumerate().filter(|(_, j)| j.when.is_empty() && j.how == How::Copper).map(|(i, j)| (Edge::Join(i), j.a, j.b));
    let fixed = world::Copper::of(w.pins.len(), cores.chain(joins).collect(), vec![]);
    let mut seen = BTreeMap::new();
    let pin = |path: &str| w.pins.iter().position(|p| p.name == path);
    let answer = |held, says: String| fact("pin-map", "fixed connections", held, says);
    if pairs.is_empty() {
        return answer(NOT_SAID, "no pin pairs specified".into());
    }
    for (a, b) in pairs {
        // Even a valid pin on a part definition can be absent from the assembled circuit.
        let (Some(i), Some(j)) = (pin(a), pin(b)) else {
            let path = if pin(a).is_none() { a } else { b };
            return answer(Verdict::No, format!("{path} is not a pin of this machine"));
        };
        if i == j {
            return answer(Verdict::No, format!("{a} names the same pin twice"));
        }
        if !fixed.same(i, j) {
            let other = pairs.iter().find(|(_, name)| pin(name).is_some_and(|p| fixed.same(i, p)));
            let instead = other.map_or(String::new(), |(_, name)| format!(". It reaches {name} instead"));
            return answer(Verdict::No, format!("{a} has no fixed connection to {b}{instead}"));
        }
        if let Some(first) = seen.insert(fixed.net(i), a) {
            return answer(Verdict::No, format!("{first} and {a} share a net but belong to different pairs"));
        }
    }
    answer(NO_FAULT, "the listed pairs match on distinct nets in the drawing. Check contact and isolation on the real harness".into())
}

/// Of one machine, said in its order: all that is claimed, or what is asked alone.
fn one(w: &Wiring, asked: Option<&Asked>) -> (Vec<Fact>, Option<Fact>) {
    let plan = states::Plan::new(w);
    let seen = run(&plan, asked, Unsaid::Either);
    if !seen.short {
        return seen.answers(&plan);
    }
    let [starts, other] = [Unsaid::Start, Unsaid::Other].map(|by| run(&plan, asked, by));
    let mut names: BTreeMap<(String, String), [Option<Fact>; 2]> = BTreeMap::new();
    let so = [&starts, &other].map(|run| run.so.clone());
    let looked = seen.looked.and(starts.looked).and(other.looked).not_all();
    let fixed: Vec<Fact> = starts.fixed.iter().cloned().chain(plan.whatever_moves().into_iter().filter(|_| asked.is_none())).collect();
    for (k, run) in [starts, other].into_iter().enumerate() {
        for f in run.found {
            let name = (f.about.what.clone(), f.about.on.clone());
            names.entry(name).or_default()[k] = Some(f);
        }
    }
    // (What was found before there were too many is a fault for as long as what nobody said is so.)
    let mut met: BTreeMap<(String, String), Fact> = seen.found.into_iter().map(|f| ((f.about.what.clone(), f.about.on.clone()), f)).collect();
    let mut found: Vec<Fact> = names.into_values().filter_map(|of| either(of, &so)).collect();
    for f in found.iter_mut().filter(|f| f.held != Some(HANGS)) {
        if let Some(met) = met.remove(&(f.about.what.clone(), f.about.on.clone())) {
            *f = met;
        }
    }
    found.retain(|f| !fixed.iter().any(|o| o.about == f.about));
    Run { fixed, found, looked, so: String::new(), asked: asked.is_some(), short: false }.answers(&plan)
}

/// The machine from its start.
struct Run {
    /// Each claim; those that no state changes, first.
    fixed: Vec<Fact>,
    found: Vec<Fact>,
    looked: Looked,
    /// What nobody said and how it was, where that is one way.
    so: String,
    asked: bool,
    /// What nobody said makes more states than are looked at: then no more was found than what may be a fault.
    short: bool,
}

impl Run {
    /// All answers leave by here, each with what was looked at.
    fn answers(self, plan: &states::Plan) -> (Vec<Fact>, Option<Fact>) {
        let mut found = self.found.into_iter().map(|f| self.looked.answer(f));
        if self.asked {
            return (vec![], found.next());
        }
        // What is bare is so in every state.
        (power::unwired(plan).into_iter().chain(self.fixed).chain(self.looked.unseen()).chain(found).collect(), None)
    }
}

fn run(plan: &states::Plan, asked: Option<&Asked>, by: Unsaid) -> Run {
    let tried = plan.switched_on(by);
    let so = said(plan, &tried.unsaid, by);
    let short = |either: bool| !either && by == Unsaid::Either;
    if let Some(asked) = asked {
        let (mut looked, mut either) = (tried.looked(), tried.either());
        if short(either) {
            return Run { fixed: vec![], found: vec![], looked, so, asked: true, short: true };
        }
        let f = match asked {
            Asked::PinMap(_) => unreachable!("pin maps concern fixed connections across the whole design"),
            Asked::Unpowered { path, states } => power::unpowered(plan, &tried, path, states, &mut |then| {
                either &= then.either();
                looked = looked.and(then.looked());
            }),
            Asked::Earthed { path } => tried.told(worst(tried.found(|world| vec![power::earthed(world, path)], |_| game::Counts::Lasting)).expect("the machine has a state")),
        };
        return Run { fixed: vec![], found: vec![f], looked, so, asked: true, short: short(either) };
    }
    let all = || {
        let mut facts = tried.found(|world| world.facts(), states::counts);
        tried.not_after(&mut facts);
        facts
    };
    if short(tried.either()) {
        let may_be = |mut f: Fact| {
            if f.held == Some(Verdict::No) {
                (f.held, f.strength) = (Some(HANGS), None);
                f.notes[0] = format!("a fault, unless something not said is otherwise: {}", f.notes[0]);
            }
            (f.held == Some(HANGS)).then_some(f)
        };
        let found = all().into_iter().filter_map(may_be).collect();
        return Run { fixed: vec![], found, looked: tried.looked(), so, asked: false, short: true };
    }
    let mut found: BTreeMap<(String, String), Vec<Fact>> = BTreeMap::new();
    let mut add = |f: Fact| found.entry((f.about.what.clone(), f.about.on.clone())).or_default().push(f);
    charge::unreached(plan.w, &tried).into_iter().for_each(&mut add);
    tried.restless().into_iter().for_each(&mut add);
    flyback::missing(plan, &tried).into_iter().for_each(&mut add);
    all().into_iter().for_each(&mut add);
    // A load that no source reaches with every contact closed has none in any state.
    let (fixed, never): (Vec<Fact>, Vec<Fact>) = power::never(plan, &tried).into_iter().partition(|f| f.held == Some(Verdict::No));
    never.into_iter().for_each(&mut add);
    let found = found.into_values().filter_map(worst).filter(|f| !fixed.iter().any(|o| o.about == f.about)).map(|f| tried.told(f)).collect();
    Run { fixed, found, looked: tried.looked(), so, asked: false, short: false }
}

/// Of one thing, what it is as the machine starts and with all that nobody said the other way: no fault of the two is sure.
fn either(of: [Option<Fact>; 2], so: &[String; 2]) -> Option<Fact> {
    let no = |f: &Option<Fact>| f.as_ref().is_some_and(|f| f.held == Some(Verdict::No));
    let nos = of.each_ref().map(no);
    if nos == [false, false] {
        // (What has no power one way has it the other.)
        let never = |f: &Fact| f.held == Some(HANGS) && f.about.what == "power";
        let all = of.iter().all(|f| f.as_ref().is_none_or(never));
        return worst(of.into_iter().flatten().filter(|f| all || !never(f)).collect());
    }
    let worst = worst(of.iter().filter(|f| no(f)).flatten().cloned().collect())?;
    let there = of.iter().position(|f| f.as_ref().is_some_and(|f| f.held == Some(Verdict::No) && f.notes == worst.notes)).expect("it is one of them");
    let mut open = Fact { held: Some(HANGS), strength: None, ..worst };
    open.notes[0] = format!("a fault, unless something not said is otherwise: {}", open.notes[0]);
    let start = |k: usize| if k == 0 { "as the machine starts" } else { "the other way than the machine starts" };
    open.notes.push(format!("found with all {}", so[there]));
    open.notes.extend(nos.iter().position(|no| !no).map(|k| format!("it is none with all of them {}", start(k))));
    Some(open)
}

/// All that nobody said and how it is with that, for a sentence: a few by name.
fn said(plan: &states::Plan, unsaid: &BTreeSet<usize>, by: Unsaid) -> String {
    let start = if by == Unsaid::Other { "the other way than the machine starts" } else { "as the machine starts" };
    let mut all: Vec<String> = unsaid.iter().take(3).map(|&i| plan.moved(i, plan.starts(i) == (by != Unsaid::Other))).collect();
    all.extend((unsaid.len() > 3).then(|| format!("and {} more", unsaid.len() - 3)));
    format!("{} things that nobody said {start}: {}", unsaid.len(), all.join(", "))
}

/// `of` each, in their order, by as many threads as there are.
fn at_once<T: Sync, U: Send>(all: &[T], of: impl Fn(&T) -> U + Sync) -> Vec<U> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8);
    let some = all.len().div_ceil(threads).max(4);
    std::thread::scope(|s| {
        let parts: Vec<_> = all.chunks(some).skip(1).map(|part| s.spawn(|| part.iter().map(&of).collect::<Vec<_>>())).collect();
        let mut done: Vec<U> = all.iter().take(some).map(&of).collect();
        parts.into_iter().for_each(|t| done.extend(t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))));
        done
    })
}

pub fn check(w: &Wiring) -> Vec<Fact> {
    answers(w, &[]).0
}

pub fn unpowered(w: &Wiring, path: &str, states: &[(String, String)]) -> Fact {
    asked(w, Asked::Unpowered { path: path.into(), states: states.to_vec() })
}

pub fn earthed(w: &Wiring, path: &str) -> Fact {
    asked(w, Asked::Earthed { path: path.into() })
}

/// One thing asked alone.
fn asked(w: &Wiring, asked: Asked) -> Fact {
    let w = w.in_order();
    answer(&w, &Machines::of(&w), &asked)
}

const NOT_SAID: Verdict = Verdict::NotAvailable(Unavailable::NoSource);
const NO_FAULT: Verdict = Verdict::NotSettled(Unsettled::NoFault);
/// A fault, unless something nobody said is otherwise; or unless it is meant, which nobody said either.
const HANGS: Verdict = Verdict::NotSettled(Unsettled::Hangs);

fn fact(what: &str, on: impl Into<String>, held: Verdict, says: impl Into<String>) -> Fact {
    Fact {
        about: about(what, &on.into()),
        held: Some(held),
        strength: (held == Verdict::No).then_some(Strength::Proven),
        from: "the wiring".into(),
        notes: vec![says.into()],
        ..Fact::default()
    }
}

/// An answer that waits for figures nobody states: which they are, and why it wants them.
fn lacking(what: &str, on: impl Into<String>, lacks: impl IntoIterator<Item = Lack>, says: impl Into<String>) -> Fact {
    Fact { lacks: lacks.into_iter().collect(), ..fact(what, on, NOT_SAID, says) }
}

/// Why something is not known, and the figure it lacks.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NotSaid {
    pub why: String,
    pub lack: Lack,
}

fn change(mut f: Fact, to: impl Into<String>) -> Fact {
    f.notes.push(format!("change: {}", to.into()));
    f
}

/// Of what was found about one thing, the worst: a fault, then a fact that is missing, then nothing. Of several faults the one
/// that is furthest past its limit, and what the others leave out besides.
fn worst(mut found: Vec<Fact>) -> Option<Fact> {
    found.sort_by(worse);
    let mut found = found.into_iter();
    Some(with_others(found.next()?, found))
}

/// The worst, with what the others leave out besides.
fn with_others(mut first: Fact, others: impl Iterator<Item = Fact>) -> Fact {
    // (What another state leaves open of a fault is no question where this one shows it.)
    for other in others.filter(|f| first.held != Some(Verdict::No) || f.held == Some(Verdict::No)) {
        let more: Vec<String> = other.left_out.into_iter().filter(|left| !first.left_out.contains(left)).collect();
        first.left_out.extend(more);
        if first.held == other.held {
            first.safety_critical |= other.safety_critical;
            also(&mut first.lacks, other.lacks);
            also(&mut first.after, other.after);
        }
    }
    first
}

/// More figures an answer waits for, each once.
fn also<T: PartialEq>(lacks: &mut Vec<T>, more: Vec<T>) {
    more.into_iter().for_each(|l| {
        if !lacks.contains(&l) {
            lacks.push(l)
        }
    });
}

/// The worse first: a fault, one unless something is otherwise, what lacks a fact.
fn worse(a: &Fact, b: &Fact) -> std::cmp::Ordering {
    let rank = |f: &Fact| match f.held {
        Some(Verdict::No) => 0,
        Some(HANGS) => 1,
        Some(NO_FAULT) => 3,
        _ => 2,
    };
    let size = |f: &Fact| f.value.map_or(0.0, f64::abs);
    // (Of one fault, the shortest way to it.)
    let long = |f: &Fact| f.notes.iter().map(String::len).sum::<usize>();
    rank(a).cmp(&rank(b)).then(size(b).total_cmp(&size(a))).then_with(|| (long(a), &a.notes, &a.left_out).cmp(&(long(b), &b.notes, &b.left_out)))
}

fn same_pins(a: &[Pin], b: &[Pin]) -> bool {
    a.len() == b.len() && a.iter().all(|p| b.contains(p))
}

fn under(name: &str, path: &str) -> bool {
    name == path || name.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'))
}

/// A number as it is read: three figures or so, no trailing zeros.
fn n(x: f64) -> String {
    rounded(x).to_string()
}

fn rounded(x: f64) -> f64 {
    let places = if x.abs() >= 100.0 {
        1.0
    } else if x.abs() >= 1.0 {
        100.0
    } else {
        1000.0
    };
    let result = (x * places).round() / places;
    if result == 0.0 { x } else { result }
}

fn approx_volts(v: f64) -> String {
    if v.abs() < 0.05 { n(v) } else { n((v * 10.0).round() / 10.0) }
}

fn amp_units(a: f64) -> (f64, &'static str) {
    if a == 0.0 || a.abs() >= 0.1 {
        (a, "A")
    } else if a.abs() >= 0.0001 {
        (a * 1e3, "mA")
    } else {
        (a * 1e6, "µA")
    }
}

fn amperes(a: f64) -> String {
    let (value, unit) = amp_units(a);
    format!("{} {unit}", n(value))
}

#[test]
fn small_readings_keep_their_value_and_unit() {
    assert_eq!(amperes(0.0), "0 A");
    assert_eq!(amperes(0.1), "0.1 A");
    assert_eq!(amperes(3.3 / 10_000.0), "0.33 mA");
    assert_eq!(amperes(0.0001), "0.1 mA");
    assert_eq!(amperes(-0.000025), "-25 µA");
    assert_eq!(amperes(1e-12), "0.000001 µA");
    assert_eq!(approx_volts(0.012), "0.012");
    assert_eq!(n(0.00033), "0.00033");
}

/// Choose precision together, including when several supplies meet several ratings.
/// "Just under" describes the number, without inferring an exclusive limit.
fn voltage_words(mut actual: impl Iterator<Item = f64>, limits: impl Iterator<Item = f64> + Clone) -> (impl Fn(f64) -> String, impl Fn(f64) -> String) {
    let exact = actual.any(|v| limits.clone().any(|limit| !at_most(v, limit) && rounded(v) == rounded(limit)));
    let show = move |v: f64| if exact { v.to_string() } else { n(v) };
    let rating = move |v: f64| {
        let round = rounded(v);
        if v < round && round - v < round * 1e-6 { format!("just under {round}") } else { show(v) }
    };
    (show, rating)
}

fn at_most(a: f64, b: f64) -> bool {
    a <= b * (1.0 + 1e-9) + 1e-12
}

impl Load {
    /// The least amps it takes at any of its volts.
    fn least(&self) -> Option<f64> {
        self.curve.iter().map(|p| p.1).chain(self.amps).reduce(f64::min)
    }
}

impl Source {
    /// Distinguish a voltage supply with missing bounds from a current driver.
    fn voltage_source(&self) -> bool {
        self.volts.is_some() || self.nominal.is_some()
    }

    /// No more than this comes of it, as far as is said.
    fn at_most(&self) -> f64 {
        [self.trip, self.most, self.rated()].into_iter().flatten().reduce(f64::max).unwrap_or(f64::INFINITY)
    }

    /// The amps it gives, at the volts on its input that suit it best.
    fn rated(&self) -> Option<f64> {
        self.curve.iter().map(|p| p.1).chain(self.amps).reduce(f64::max)
    }

    /// The pins that are live: all but the return of a pair.
    fn hot(&self) -> &[Pin] {
        if self.pins.len() == 2 { &self.pins[..1] } else { &self.pins }
    }
}

impl Wiring {
    /// The warmest it is around a core, where anybody says, be it of another place. For advice, and never for a verdict.
    fn warmest(&self, i: usize) -> Option<f64> {
        self.cores[i].ambient_c.or(self.ambient_c).map(|c| c[1])
    }

    /// A part, a port or a pin as a line of the wiring it is in names it, from the assembly that wiring is written in.
    fn called<'a>(&self, path: &'a str) -> &'a str {
        let from = |home: &String| path.strip_prefix(&**home)?.strip_prefix('/');
        self.written_in.iter().filter_map(from).next().unwrap_or(path)
    }

    /// Permanent copper links within each part.
    fn inner(&self) -> world::Copper {
        let joins = self.joins.iter().enumerate().filter(|(_, j)| j.when.is_empty() && j.how == How::Copper && self.part(j.a) == self.part(j.b));
        world::Copper::of(self.pins.len(), joins.map(|(i, j)| (flow::Edge::Join(i), j.a, j.b)).collect(), vec![])
    }

    /// The same wiring with every list in one order, by names: so no answer can depend on the order it was said in.
    fn in_order(&self) -> Wiring {
        let mut w = self.clone();
        let mut order: Vec<Pin> = (0..w.pins.len()).collect();
        order.sort_by(|&a, &b| self.pins[a].name.cmp(&self.pins[b].name));
        let mut at = vec![0; order.len()];
        order.iter().enumerate().for_each(|(new, &old)| at[old] = new);
        let all = |pins: &mut Vec<Pin>| pins.iter_mut().for_each(|p| *p = at[*p]);
        let conditions = |when: &mut Vec<Condition>| {
            for c in when.iter_mut() {
                match c {
                    Condition::Powered(pins) | Condition::Unpowered(pins) => {
                        all(pins);
                        pins.sort_unstable();
                    }
                    Condition::High(p) | Condition::Low(p) => *p = at[*p],
                    Condition::State { .. } | Condition::Elsewhere(_) => {}
                }
            }
            when.sort_by_key(|c| format!("{c:?}"));
        };
        w.pins = order.iter().map(|&p| self.pins[p].clone()).collect();
        for pair in w.flybacks.iter_mut().chain(&mut w.clamps) {
            *pair = pair.map(|p| at[p]);
        }
        w.flybacks.sort_unstable();
        w.clamps.sort_unstable();
        for pair in &mut w.unknown_polarity {
            *pair = pair.map(|p| at[p]);
            pair.sort_unstable();
        }
        w.unknown_polarity.sort_unstable();
        for c in &mut w.cores {
            c.ends = c.ends.map(|e| e.map(|p| at[p]));
            c.ends.sort_unstable();
        }
        for j in &mut w.joins {
            (j.a, j.b) = (at[j.a].min(at[j.b]), at[j.a].max(at[j.b]));
            conditions(&mut j.when);
        }
        for c in &mut w.capacitance {
            c.pins = c.pins.map(|p| at[p]);
        }
        for s in &mut w.sources {
            all(&mut s.pins);
            conditions(&mut s.when);
        }
        w.loads.iter_mut().for_each(|l| all(&mut l.pins));
        // What a contact waits for is the coil, whichever of the pins that are one inside the part it is named by.
        let inner = w.inner();
        let loads: Vec<Vec<Pin>> = w.loads.iter().map(|l| l.pins.clone()).collect();
        let is = |a: &[Pin], b: &[Pin]| a.len() == b.len() && a.iter().all(|&p| b.iter().any(|&q| inner.same(p, q)));
        for c in w.joins.iter_mut().flat_map(|j| &mut j.when).chain(w.sources.iter_mut().flat_map(|s| &mut s.when)) {
            if let Condition::Powered(pins) | Condition::Unpowered(pins) = c
                && !loads.iter().any(|l| same_pins(l, pins))
                && let Some(load) = loads.iter().find(|l| is(l, pins) && is(pins, l))
            {
                *pins = load.clone();
                pins.sort_unstable();
            }
        }
        w.signals.iter_mut().for_each(|s| s.pin = at[s.pin]);
        w.earths.iter_mut().for_each(|e| e.pin = at[e.pin]);
        w.limits.iter_mut().for_each(|l| {
            all(&mut l.pins);
            l.pins.sort_unstable();
        });
        let mut cores: Vec<usize> = (0..w.cores.len()).collect();
        cores.sort_by_cached_key(|&i| format!("{:?}", w.cores[i]));
        w.bundles.iter_mut().for_each(|b| {
            b.cores.iter_mut().for_each(|c| *c = cores.iter().position(|o| o == c).expect("every core has a place"));
            b.cores.sort_unstable();
        });
        w.cores = cores.iter().map(|&i| w.cores[i].clone()).collect();
        fn sort<T: std::fmt::Debug>(list: &mut [T]) {
            list.sort_by_cached_key(|x| format!("{x:?}"));
        }
        sort(&mut w.parts);
        sort(&mut w.joins);
        sort(&mut w.capacitance);
        sort(&mut w.sources);
        sort(&mut w.loads);
        sort(&mut w.signals);
        sort(&mut w.earths);
        w.rcds.sort();
        sort(&mut w.limits);
        sort(&mut w.bundles);
        sort(&mut w.sets);
        // A switch that is said to be in two of its states is in neither that anyone can go by (`contrary`).
        w.states.sort();
        w.states.dedup();
        let one = |s: &(String, String)| !w.states.iter().any(|o| o != s && w.one_switch(s, o));
        w.states = w.states.iter().filter(|s| one(s)).cloned().collect();
        // What a part takes otherwise set than the wiring says it is, it does not take.
        let not = |c: &Condition| w.says_set(c) == Some(false);
        let (otherwise, loads): (Vec<Load>, _) = w.loads.iter().cloned().partition(|l| l.when.iter().any(not));
        // What charges a battery, and what that bears, is no part of the circuit it feeds.
        let there = |a: &[Pin], b: &[Pin]| a.len() == 2 && b.len() == 2 && w.part(a[0]) == w.part(b[0]) && (0..2).all(|k| inner.same(a[k], b[k]));
        let battery = |l: &Load| l.volts.is_none() && !l.ac && l.known && w.sources.iter().any(|s| s.voltage_source() && !s.ac && there(&s.pins, &l.pins));
        let charger = |s: &Source| !s.voltage_source() && !s.ac && w.loads.iter().any(|l| l.volts.is_some() && !l.ac && l.known && there(&s.pins, &l.pins));
        let (cells, loads) = Vec::into_iter(loads).partition(battery);
        let (mut chargers, sources): (Vec<Source>, Vec<Source>) = w.sources.iter().cloned().partition(charger);
        let mut w = Wiring { loads, otherwise, cells, sources, ..w };
        // One that takes nothing there is a charger by itself, where a battery that says what it may be charged with is on it. Past a contact
        // it is a source as well: with that open it alone may be on what the battery fed.
        let fixed = world::Copper::new(&w, |j| w.joins[j].when.is_empty() && !matches!(w.joins[j].how, How::Ohms(_)));
        let ever = world::Copper::new(&w, |_| true);
        let on = |copper: &world::Copper, s: &Source| w.sources.iter().any(|b| w.charges(s, b, copper, &ever));
        let by_itself: Vec<bool> = w.sources.iter().map(|s| on(&ever, s)).collect();
        let gone: Vec<bool> = w.sources.iter().map(|s| on(&fixed, s)).collect();
        chargers.extend(w.sources.iter().zip(&by_itself).filter(|s| *s.1).map(|s| s.0.clone()));
        chargers.sort_by_cached_key(|s| format!("{s:?}"));
        let mut gone = gone.into_iter();
        w.sources.retain(|_| !gone.next().unwrap_or(false));
        Wiring { chargers, ..w }
    }

    /// A rechargeable battery may have a known charge voltage but no single current limit.
    fn is_cell(&self, b: &Source) -> bool {
        b.voltage_source()
            && !b.ac
            && b.pins.len() == 2
            && (matches!(self.pins[b.pins[0]].pack_role, PackRole::Lithium | PackRole::BuiltIn)
                || self.pins[b.pins[0]].charge_volts.is_some()
                || self.cells.iter().any(|l| self.part(l.pins[0]) == self.part(b.pins[0])))
    }

    /// Whether `s` is said as what charges a battery is, amps without volts, and is on `b` by this copper, + on + and - on -. What the battery itself
    /// feeds, with every contact closed that is in `ever`, does not charge it: that is a drive, whose outputs are on its own supply. A shunt on the way feeds
    /// it as well; a resistor that would keep all of the battery's volts at what it draws does not.
    fn may_charge(&self, s: &Source, b: &Source, copper: &world::Copper, ever: &world::Copper) -> bool {
        let dc = |s: &Source| !s.ac && s.pins.len() == 2;
        let shunted = |l: &Load| {
            let (Some(amps), Some(volts)) = (l.amps.or(s.amps), b.volts) else { return false };
            ever.ohms_between(l.pins[0], b.pins[0]) * amps < volts.0
        };
        !s.voltage_source()
            && (s.amps.is_some() || self.pins[s.pins[0]].charge_volts.is_some())
            && b.voltage_source()
            && dc(s)
            && dc(b)
            && self.part(s.pins[0]) != self.part(b.pins[0])
            && copper.same(s.pins[0], b.pins[0])
            && (copper.same(s.pins[1], b.pins[1]) || self.charge_string(copper, &s.pins).is_some_and(|row| row[0].pins == b.pins))
            && !copper.same(s.pins[0], s.pins[1])
            && !self
                .loads
                .iter()
                .any(|l| self.part(l.pins[0]) == self.part(s.pins[0]) && (l.pins.iter().any(|&p| ever.same(p, b.pins[0])) || shunted(l)) && !self.senses(s, l, copper))
    }

    // A mains charger may measure the pack on another port. Across the very same two
    // nets, an input rated below the output current cannot power that output by itself.
    fn senses(&self, s: &Source, l: &Load, copper: &world::Copper) -> bool {
        let own = |o: &&Load| self.part(o.pins[0]) == self.part(s.pins[0]);
        !l.ac
            && l.known
            && l.volts.is_some()
            && l.pins.len() == 2
            && l.typical.is_none()
            && l.curve.is_empty()
            && (0..2).all(|k| copper.same(s.pins[k], l.pins[k]))
            && l.amps.zip(s.amps).is_some_and(|(a, b)| l.peak.unwrap_or(a).max(a) < b)
            && self.loads.iter().filter(own).any(|o| o.ac && o.volts.is_some())
            && self.loads.iter().chain(&self.otherwise).filter(own).filter(|o| !o.ac).count() == 1
    }

    /// Whether `s` charges the battery `b`, and is nothing else. A drive's output is said in the same words, so a part that has signals, more outputs
    /// or a dc input may be either.
    fn charges(&self, s: &Source, b: &Source, copper: &world::Copper, ever: &world::Copper) -> bool {
        let own = |p: Pin| self.part(p) == self.part(s.pins[0]);
        self.is_cell(b)
            && self.may_charge(s, b, copper, ever)
            && !self.signals.iter().any(|o| own(o.pin))
            && !self.sources.iter().any(|o| own(o.pins[0]) && !same_pins(&o.pins, &s.pins))
            && !self.loads.iter().chain(&self.otherwise).any(|l| own(l.pins[0]) && !l.ac && !self.senses(s, l, copper))
    }

    /// Whether two states, each of its part, are of one switch.
    fn one_switch(&self, (part, a): &(String, String), (other, b): &(String, String)) -> bool {
        part == other && self.parts.iter().any(|p| p.path == *part && [a, b].iter().all(|s| p.states.contains(s)))
    }

    /// Whether the wiring says that a part is set so. None where it says nothing of that switch.
    fn says_set(&self, set: &Condition) -> Option<bool> {
        let Condition::State { part, state } = set else { return None };
        let set = (part.clone(), state.clone());
        self.states.iter().find(|said| **said == set || self.one_switch(said, &set)).map(|said| *said == set)
    }

    /// Switches that are said to stand in more than one place, by whatever wirings of the machine.
    fn contrary(&self) -> Vec<Fact> {
        let of = |p: &Part| -> Option<Fact> {
            let said: Vec<String> = p.states.iter().filter(|s| self.states.iter().any(|(part, o)| *part == p.path && o == *s)).map(|s| format!("\"{s}\"")).collect();
            let says = format!("it is said to stand at {}, and one switch stands at one of them", said.join(" and at "));
            (said.len() > 1).then(|| change(fact("state", &*p.path, Verdict::No, says), "say in one wiring where it stands, and once"))
        };
        self.parts.iter().filter_map(of).collect()
    }

    /// Whether anything is said of what a pin does: it gives, takes, signals, is switched, or is to stay bare. That its part joins it to another of
    /// its pins says no more than what is said of that one.
    fn tells(&self, p: Pin) -> bool {
        let within = |j: &&Join| self.part(j.a) == self.part(j.b);
        let plain = |j: &Join| j.when.is_empty() && j.how == How::Copper;
        let does = |p: Pin| {
            self.sources.iter().any(|s| s.pins.contains(&p))
                || self.loads.iter().chain(&self.otherwise).any(|l| l.pins.contains(&p))
                || self.flybacks.iter().chain(&self.clamps).any(|pair| pair.contains(&p))
                || self.signals.iter().any(|s| s.pin == p)
                || self.earths.iter().any(|e| e.pin == p)
                || self.joins.iter().filter(within).any(|j| (j.a == p || j.b == p) && !plain(j))
        };
        let mut one = vec![p];
        let mut k = 0;
        while let Some(&q) = one.get(k) {
            let next = self.joins.iter().filter(within).filter(|j| plain(j)).filter_map(|j| if j.a == q { Some(j.b) } else { (j.b == q).then_some(j.a) });
            let next: Vec<Pin> = next.filter(|n| !one.contains(n)).collect();
            one.extend(next);
            k += 1;
        }
        self.pins[p].unused || one.iter().any(|&q| does(q))
    }

    /// The parts that do more than carry: they take, give, switch, or have signals. A terminal or a plug says what its contacts carry, and which are one.
    fn acts(&self) -> BTreeSet<&str> {
        let loads = self.loads.iter().chain(&self.otherwise).chain(&self.cells).map(|l| l.pins[0]);
        let sources = self.sources.iter().chain(&self.chargers).map(|s| s.pins[0]);
        let joins = self.joins.iter().filter(|j| !(j.when.is_empty() && j.how == How::Copper)).map(|j| j.a);
        loads.chain(sources).chain(joins).chain(self.signals.iter().map(|s| s.pin)).map(|p| self.part(p)).collect()
    }

    fn name(&self, p: Pin) -> &str {
        &self.pins[p].name
    }

    /// `psu/dc/(v+ v-)`, `fuse/(a b)`.
    fn names(&self, pins: &[Pin]) -> String {
        let first = &self.pins[pins[0]];
        let after = |path: &str| pins.iter().map(|&p| self.name(p).strip_prefix(path)?.strip_prefix('/')).collect::<Option<Vec<&str>>>();
        match [&first.port, &first.part].into_iter().find_map(|path| Some((path, after(path)?))) {
            Some((path, last)) if pins.len() > 1 => format!("{path}/({})", last.join(" ")),
            _ => pins.iter().map(|&p| self.name(p)).collect::<Vec<_>>().join(" and "),
        }
    }

    fn core_name(&self, i: usize) -> String {
        let c = &self.cores[i];
        if c.core.is_empty() { c.wire.clone() } else { format!("{}/{}", c.wire, c.core) }
    }

    fn join_name(&self, i: usize) -> String {
        self.names(&[self.joins[i].a, self.joins[i].b])
    }

    fn part(&self, p: Pin) -> &str {
        &self.pins[p].part
    }

    /// `wire live from qf1/2 to k1/main/1`.
    fn core_said(&self, i: usize) -> String {
        let end = |e: Option<Pin>| e.map_or("open", |p| self.name(p));
        let [a, b] = self.cores[i].ends;
        format!("wire {} from {} to {}", self.core_name(i), end(a), end(b))
    }

    fn set_of(&self, pins: &[Pin]) -> Option<&Set> {
        // The nearest to the pins counts, in whatever order they are said.
        let over = self.sets.iter().filter(|s| pins.iter().all(|&p| under(self.name(p), &s.path)) && !self.is_charged_at(pins, s));
        over.max_by(|a, b| a.path.len().cmp(&b.path.len()).then(a.amps.total_cmp(&b.amps)))
    }
}
