//! What a part says its pins are: `(port ...)`, and the facts about them (docs/IR.md, Ports).
use crate::graph::NodeId;
use crate::wiring::Size;
use crate::{Value, Xf};
use std::sync::Arc;

ink_core::saved! {
/// A part's ports and what its pins do. A fact not given is unknown, never assumed.
#[derive(Clone, Default)]
pub struct Ports {
    pub ports: Vec<Port>,
    /// Each `(states A B)`: the first is how the machine runs.
    pub states: Vec<Vec<String>>,
    pub facts: Vec<Fact>,
    pub holds: Vec<Hold>,
}
}

ink_core::saved! {
/// `(hold NAME FRAME ...)`: where a part holds wires, and how, mm. Also a frame of the part.
#[derive(Clone)]
pub struct Hold {
    pub name: String,
    /// z along the wires, y off the face they lie on.
    pub at: Xf,
    /// How much of each wire it holds straight.
    pub grip: NodeId,
    /// How far off the frame the wires begin; else they lie about it.
    pub face: Option<NodeId>,
    /// How wide a row of them may be.
    pub wide: Option<NodeId>,
    pub tie: Option<Tie>,
}
}

ink_core::saved! {
/// A cable tie round what a hold holds, and round what is there of the part.
#[derive(Clone, Default)]
pub struct Tie {
    /// This much under the face, as wide as that is.
    pub under: Option<NodeId>,
    /// These points, in the hold's own x and y: the way through a slot behind it.
    pub round: Vec<[NodeId; 2]>,
}
}

ink_core::saved! {
#[derive(Clone)]
pub struct Port {
    /// Also a frame of the part, at the middle of the row(s).
    pub name: String,
    /// z the way a wire leaves, x along a row.
    pub at: Xf,
    /// In the maker's order. A port with no `(pins ...)` is one pin, by the port's own name.
    pub pins: Vec<PortPin>,
    /// How far a wire is straight and inside the housing, mm.
    pub lead: Option<NodeId>,
    /// How many terminations stand on one contact.
    pub seats: u32,
    pub mates: Option<Mates>,
    pub leads: Option<Leads>,
    /// Bare `(leads)`: the wires are fixed but their make is unknown.
    pub unknown_leads: bool,
    /// `(limit as-wire)` on a solid end, conditional on this fit.
    pub as_wire: bool,
    /// One for each contact that goes in it, of which one must take the wire whole.
    pub takes_wire: Option<Vec<TakesWire>>,
    pub termination: Termination,
    /// Of a housing, the contacts that go in its ways: the wire picks.
    pub crimp: Option<Crimp>,
}
}

ink_core::saved! {
/// Printed terminal dimensions in mm. A routing lead says neither of these.
#[derive(Clone, Default)]
pub struct Termination {
    pub strip: Option<[f64; 2]>,
    pub longest: Option<ink_core::exact::Ratio>,
    pub maximum: bool,
    pub ferrule: Option<Ferrule>,
}
}

ink_core::saved! {
#[derive(Clone)]
pub enum Ferrule {
    Forbidden,
    Discouraged,
}
}

ink_core::saved! {
/// The wire one contact takes, as its maker prints it.
#[derive(Clone, Debug, PartialEq)]
pub struct TakesWire {
    /// The least and the most conductor, all that goes in together: in mm2, and by gauge, thin and thick. More than one where
    /// the sheet gives each kind of conductor (solid, stranded, fine) its own. A least of nothing, 0 mm2 or a gauge past all, is
    /// one the maker does not give: only the thickest is then sure to go in.
    pub mm2: Vec<[f64; 2]>,
    pub awg: Vec<[f64; 2]>,
    /// The least and the most a wire may be over its insulation, mm.
    pub over: Option<[f64; 2]>,
}
}

/// What is in one contact: its conductors together, mm2, and which sizes they are given in; and how thick over the insulation
/// that is, at least and at most: of several, from the thickest alone to all side by side.
#[derive(Clone, Default)]
pub struct Within {
    pub mm2: f64,
    pub gauges: bool,
    pub areas: bool,
    pub over: [f64; 2],
}

impl Within {
    /// One more conductor in it, so thick over its insulation.
    pub fn with(&mut self, size: Size, [least, most]: [f64; 2]) {
        self.mm2 += size.mm2();
        *(if matches!(size, Size::Awg(_)) { &mut self.gauges } else { &mut self.areas }) = true;
        self.over = [self.over[0].max(least), self.over[1] + most];
    }
}

/// Which of the contacts that go in a way takes the wires that are to be in it together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    One(usize),
    /// Each of them surely takes them not.
    Refused,
    /// None surely takes them, and one may, or does not say.
    Open,
}

/// The first in the maker's order that surely takes `x`. It is the one place where that is chosen: for the drawing, for whether
/// the wire fits, and for the bill.
pub fn pick<'a>(contacts: impl IntoIterator<Item = Option<&'a TakesWire>>, x: &Within) -> Picked {
    let takes: Vec<Option<bool>> = contacts.into_iter().map(|c| c?.takes(x)).collect();
    match takes.iter().position(|t| *t == Some(true)) {
        Some(k) => Picked::One(k),
        None if !takes.is_empty() && takes.iter().all(|t| *t == Some(false)) => Picked::Refused,
        None => Picked::Open,
    }
}

/// Of the contacts that a way may have, the one that takes `x` best. It alone answers for the way: no wire goes by the copper of one
/// and the insulation of another.
pub(crate) fn nearest<'a>(contacts: &'a [TakesWire], x: &Within) -> Option<&'a TakesWire> {
    let rank = |t: &TakesWire| match t.room(x).0 {
        [_, most] if most < 0.0 => (0, most),
        [least, _] => (1 + i32::from(least >= 0.0), least),
    };
    // (Of two as good, the first in the maker's order.)
    contacts.iter().rev().max_by(|a, b| rank(a).partial_cmp(&rank(b)).expect("numbers"))
}

impl TakesWire {
    /// Does it take that? `None`: not settled.
    pub fn takes(&self, x: &Within) -> Option<bool> {
        match self.room(x).0 {
            [least, _] if least >= 0.0 => Some(true),
            [_, most] if most < 0.0 => Some(false),
            _ => None,
        }
    }

    /// Is what is in it too thick already, whatever else goes in with it?
    pub(crate) fn full(&self, x: &Within) -> bool {
        let from_nothing =
            TakesWire { mm2: self.mm2.iter().map(|r| [0.0, r[1]]).collect(), awg: self.awg.iter().map(|r| [f64::INFINITY, r[1]]).collect(), over: self.over.map(|r| [0.0, r[1]]) };
        from_nothing.takes(x) == Some(false)
    }

    /// The ranges it is held to, each unit's in mm2, and whether they are of another unit than its own. A size is held to what
    /// the maker prints in its own unit; sizes of both, to both; and where nothing is printed in one's own, to what is.
    fn asked(&self, x: &Within) -> (Vec<Vec<[f64; 2]>>, bool) {
        let gauges = self.awg.iter().map(|r| r.map(|n| Size::Awg(n).mm2())).collect();
        let [awg, mm2] = [(gauges, x.gauges), (self.mm2.clone(), x.areas)];
        let other = [&awg, &mm2].iter().any(|(own, has)| *has && own.is_empty());
        (([awg, mm2].into_iter().filter(|(own, has)| (*has || other) && !own.is_empty()).map(|r| r.0)).collect(), other)
    }

    /// The least and the most room there may be, as a share of the limit it is nearest to, under none where it does not fit;
    /// and, where it is not settled which, why.
    pub(crate) fn room(&self, x: &Within) -> ([f64; 2], Option<&'static str>) {
        // Within one gauge of the printed limit rounding decides: 0.2 mm2 is AWG 24, of 0.205. A wire 39 gauges thicker is 92 times
        // as wide, and copper goes by the square.
        let gauge = 92f64.powf(2.0 / 39.0);
        let within = |[least, most]: [f64; 2], mm2: f64| (mm2 / least - 1.0).min(1.0 - mm2 / most);
        let (asked, other) = self.asked(x);
        let of = |pick: fn(f64, f64) -> f64, from: f64, past: f64| {
            let each = asked.iter().map(|kinds| kinds.iter().map(|[a, b]| within([a / past, b * past], x.mm2)).fold(from, pick));
            each.fold(f64::INFINITY, f64::min) + 1e-9
        };
        let (open, some) = (of(f64::min, f64::INFINITY, 1.0), of(f64::max, f64::NEG_INFINITY, 1.0));
        let sure = |kinds: &Vec<[f64; 2]>| kinds.iter().map(|&[a, b]| within([if a > 0.0 { a } else { b }, b], x.mm2)).fold(f64::INFINITY, f64::min);
        let every = asked.iter().map(sure).fold(f64::INFINITY, f64::min) + 1e-9;
        let near = if other { of(f64::max, f64::NEG_INFINITY, gauge) } else { some };
        let over = self.over.map_or([f64::INFINITY; 2], |[least, most]| {
            let [alone, all] = x.over;
            [(alone / least - 1.0).min(1.0 - all / most) + 1e-9, (all / least - 1.0).min(1.0 - alone / most) + 1e-9]
        });
        let room = [every.min(over[0]), near.min(over[1])];
        let why = match () {
            _ if room[0] >= 0.0 || room[1] < 0.0 => None,
            _ if some < 0.0 => Some("its maker prints no size in the wire's own unit, and it is within one gauge of the printed limit in the other"),
            _ if open >= 0.0 && every < 0.0 => Some("the maker gives no thinnest"),
            _ if every < 0.0 => Some("this wire fits only some of the printed ranges. Ask the maker which range applies to this wire"),
            _ => Some("how thick that is over its insulation is not known: of several wires, together; of a cable's core, unless its make says (vec \"core\" MAKE)"),
        };
        (room, why)
    }

    /// What it is held to for `x`, to read, and the least and the most of it.
    pub(crate) fn said(&self, x: &Within) -> (String, [f64; 2]) {
        let (asked, other) = self.asked(x);
        let every = asked.iter().flatten().fold([0.0, f64::INFINITY], |[a, b]: [f64; 2], r| [a.max(r[0]), b.min(r[1])]);
        let list = |all: &[[f64; 2]], unit: &str| {
            all.iter().map(|[a, b]| if *a > 0.0 && a.is_finite() { format!("{a} to {b}{unit}") } else { format!("{b}{unit} at most") }).collect::<Vec<_>>().join(" or ")
        };
        let awg = (x.gauges || other).then(|| list(&self.awg, " AWG"));
        let mm2 = (x.areas || other).then(|| list(&self.mm2, " mm2"));
        ([awg, mm2].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" and "), every)
    }
}

ink_core::saved! {
#[derive(Clone)]
pub struct PortPin {
    /// A full contact about the z axis of `at`, in mm. Its frame is at the centre.
    pub ring: Option<NodeId>,
    pub name: String,
    /// In the part's coordinates.
    pub at: Xf,
    /// On an assembly that passes on what a part inside has: that part's path, and its PORT/PIN or frame. The two are
    /// one place, of which that part says all there is to know.
    pub of: Option<(String, String)>,
    /// The part inside that its place is written from, `(frame-of PART ...)`: what a wire there ends on.
    pub on: Option<String>,
}
}

ink_core::saved! {
/// What goes on a port: a body or an assembly, and the crimp each wire gets.
#[derive(Clone)]
pub struct Mates {
    pub part: String,
    pub crimp: Option<Crimp>,
}
}

ink_core::saved! {
/// The contacts a wire may get, the first of which that surely takes it is the one; one that is named is that one.
#[derive(Clone, Debug, PartialEq)]
pub struct Crimp {
    pub parts: Vec<String>,
    /// These are all that go in there, by the maker's sheet: a wire none of them takes does not fit.
    pub all: bool,
    /// How many wires one takes.
    pub ways: u32,
}
}

ink_core::saved! {
/// The wires a part comes with: what `(pvc-wire 22)` or another make gives.
#[derive(Clone)]
pub struct Leads {
    pub make: Value,
    /// How long, mm, where its maker says.
    pub length: Option<NodeId>,
    /// Each pin's own, in their order, where they differ.
    pub colors: Vec<String>,
}
}

/// A pin of its part, by its place in `Ports::ports` and in `Port::pins`.
pub type Pin = (usize, usize);

ink_core::saved! {
#[derive(Clone)]
pub struct Fact {
    pub says: Says,
    pub file: Arc<str>,
    pub line: u32,
}
}

ink_core::saved! {
/// Volts, amps and ohms, of constants and params. Two facts of one kind on the same pins are alternatives.
#[derive(Clone, Debug, PartialEq)]
pub enum Says {
    /// A source. Of a dc one, + before -. Overloaded it stays off above `trip`, or goes on feeding up to `most`.
    Gives {
        pins: Vec<Pin>,
        volts: Option<[NodeId; 2]>,
        nominal: Option<(String, Option<NodeId>)>,
        amps: Option<NodeId>,
        /// In place of its amps: volts on the load it is on by, rising, each with the amps it gives there.
        curve: Vec<[NodeId; 2]>,
        /// The share of its amps it gives by the temperature around it.
        share: Vec<[NodeId; 2]>,
        /// How the part is mounted that its maker tells that for, a state of it.
        share_when: Vec<When>,
        trip: Option<NodeId>,
        most: Option<NodeId>,
        ac: bool,
        shared: bool,
        /// All of them hold.
        when: Vec<When>,
    },
    /// A load. Without volts it is driven by current. Where nobody publishes which pin is which it is not `known`,
    /// and they are all of its port's. `either_way`: which way round does not matter.
    /// `alone`: one of the ways into its part of which one may be fed at a time.
    Takes {
        pins: Vec<Pin>,
        known: bool,
        either_way: bool,
        alone: bool,
        volts: Option<[NodeId; 2]>,
        amps: Option<NodeId>,
        /// In place of its amps: volts, rising, each with the amps it takes there.
        curve: Vec<[NodeId; 2]>,
        peak: Option<NodeId>,
        /// The running current is typical, optionally naming the maker and test voltage.
        typical: Option<(String, Option<NodeId>)>,
        typical_peak: bool,
        duration: Option<NodeId>,
        load: Option<LoadKind>,
        ac: bool,
        /// The place of a switch it takes this at, one `When::State`; none where no switch sets it.
        when: Vec<When>,
    },
    Signal(Signal),
    /// Bonded metal. `origin`: where the building's earth comes in.
    Earth {
        pin: Pin,
        origin: bool,
    },
    /// What the pins may carry together, or `each` contact of a port.
    Limit {
        pins: Vec<Pin>,
        each: bool,
        duty: Option<(LoadKind, bool)>,
        amps: Option<ByHeat>,
        volts: Option<NodeId>,
        /// Of ac or dc alone, where it says.
        of: Option<Current>,
    },
    /// One piece of copper, or the two ends of what `by` says. Port to port is one of these for each pin.
    Joins {
        pins: Vec<Pin>,
        by: By,
        /// All of them hold.
        when: Vec<When>,
    },
    /// May stay unwired.
    Unused {
        pins: Vec<Pin>,
    },
    /// Winding current returns from the first pin to the second at switch-off.
    Flyback([Pin; 2]),
    /// Transient suppression, without an ordinary forward-current path.
    Clamp { pins: [Pin; 2], either_way: bool },
    /// A two-pin source whose + and - are not identified.
    UnknownPolarity([Pin; 2]),
}
}

ink_core::saved! {
/// The load directly on this pair of pins, never inferred from a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadKind {
    Resistive,
    Coil,
    Motor,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Current {
    Ac,
    Dc,
}
}

ink_core::saved! {
#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    pub pin: Pin,
    pub way: Way,
    /// Printed input high limits. These say nothing about the output or a pull-up.
    pub high: Option<[NodeId; 2]>,
    pub volts: Option<NodeId>,
    pub name: Option<String>,
    /// How an out drives: none is push-pull, or not said.
    pub drives: Option<Drives>,
    /// An in that is pulled, up or down.
    pub pulled: Option<Level>,
    /// Stated resistance of an internal pull, in ohms.
    pub pull_ohms: Option<NodeId>,
    /// Bound on the magnitude of the remaining input current, in amperes.
    pub leakage: Option<NodeId>,
    /// The input has no internal pull resistor.
    pub no_pull: bool,
    /// Firmware can turn on a pull-up. This alone does not enable it.
    pub can_pull_up: bool,
    /// What an in reads when nothing drives it.
    pub undriven: Option<Level>,
    /// The most volts an input or sinking output survives.
    pub stands: Option<NodeId>,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    In,
    Out,
    Both,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drives {
    /// NPN, open collector.
    Sinks,
    /// PNP.
    Sources,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Low,
    High,
}
}

ink_core::saved! {
/// Amps; or those it is rated for, and by rising degC the points its maker gives.
#[derive(Clone, Debug, PartialEq)]
pub enum ByHeat {
    One(NodeId),
    Points { rated: NodeId, at: Vec<[NodeId; 2]> },
}
}

ink_core::saved! {
#[derive(Clone, Debug, PartialEq)]
pub enum By {
    Copper,
    /// A fuse or breaker: what it holds, what it trips at, the most volts it breaks.
    Opens {
        hold: Option<ByHeat>,
        trip: Option<ByHeat>,
        /// Printed opening window: test current, earliest and latest time.
        opening: Option<[NodeId; 3]>,
        ac: Option<NodeId>,
        dc: Option<NodeId>,
    },
    Ohms(NodeId),
}
}

ink_core::saved! {
#[derive(Clone, Debug, PartialEq)]
pub enum When {
    /// One of the part's `states`.
    State(String),
    /// The load on these pins, a `takes` of the part, is powered.
    Powered(Vec<Pin>),
    /// That load is not: a relay's break contact, by its coil.
    Unpowered(Vec<Pin>),
    /// This input of the part is at that level.
    Input(Pin, Level),
    /// One of these of a part this one is drawn over, on pins this one has not, as that part says it.
    Elsewhere(String),
}
}

pub(crate) const NONE: &Ports = &Ports { ports: Vec::new(), states: Vec::new(), facts: Vec::new(), holds: Vec::new() };

impl Ports {
    pub fn is_empty(&self) -> bool {
        self.ports.is_empty() && self.states.is_empty() && self.facts.is_empty() && self.holds.is_empty()
    }

    pub fn port(&self, name: &str) -> Option<&Port> {
        self.ports.iter().find(|p| p.name == name)
    }

    /// `pin` as it is written on the part: PORT/PIN, or PORT where that is all of it.
    pub fn name(&self, (port, pin): Pin) -> String {
        let port = &self.ports[port];
        match &port.pins[..] {
            [_] => port.name.clone(),
            pins => format!("{}/{}", port.name, pins[pin].name),
        }
    }

    /// The pin that `name` is, written so.
    pub fn pin(&self, name: &str) -> Option<Pin> {
        let all = self.ports.iter().enumerate().flat_map(|(k, p)| (0..p.pins.len()).map(move |i| (k, i)));
        all.into_iter().find(|&(k, i)| self.name((k, i)) == name || format!("{}/{}", self.ports[k].name, self.ports[k].pins[i].name) == name)
    }

    pub(crate) fn list(&self, pins: &[Pin]) -> String {
        pins.iter().map(|p| self.name(*p)).collect::<Vec<_>>().join(" ")
    }

    /// `when` as it would be written on the part.
    pub(crate) fn condition(&self, when: &When) -> String {
        match when {
            When::State(s) | When::Elsewhere(s) => s.clone(),
            When::Powered(pins) => format!("(powered {})", self.list(pins)),
            When::Unpowered(pins) => format!("(unpowered {})", self.list(pins)),
            When::Input(pin, l) => format!("({} {})", if *l == Level::Low { "low" } else { "high" }, self.name(*pin)),
        }
    }

    /// `fact` as it would be written on the part, each number as `value` reads it.
    pub fn text(&self, fact: &Fact, value: &dyn Fn(NodeId) -> f64) -> String {
        let [head, rest] = self.written(fact, value);
        let text = if rest.is_empty() { format!("({head})") } else { format!("({head} {rest})") };
        match &fact.says {
            // These are said inside their port alone.
            Says::Takes { pins, known: false, .. } | Says::Limit { pins, each: true, .. } => format!("(port {} {text})", self.ports[pins[0].0].name),
            Says::UnknownPolarity(pins) => format!("(port {} {text})", self.ports[pins[0].0].name),
            _ => text,
        }
    }

    /// What `fact` says of `pin` alone, in a few words: `takes 24V 0.1A as +, with lead/-`. None where it is of other pins.
    pub fn of_pin(&self, pin: Pin, fact: &Fact, value: &dyn Fn(NodeId) -> f64) -> Option<String> {
        let (word, pins) = match &fact.says {
            Says::Gives { pins, .. } => ("gives", &pins[..]),
            Says::Takes { pins, .. } => ("takes", &pins[..]),
            Says::Limit { pins, .. } => ("limit", &pins[..]),
            Says::Joins { pins, .. } => ("joins", &pins[..]),
            Says::Unused { pins } => ("may stay bare", &pins[..]),
            Says::Signal(s) => ("signal", std::slice::from_ref(&s.pin)),
            Says::Earth { pin, .. } => ("earth", std::slice::from_ref(pin)),
            Says::Flyback(pins) => ("flyback diode", &pins[..]),
            Says::Clamp { pins, .. } => ("flyback clamp", &pins[..]),
            Says::UnknownPolarity(pins) => ("gives power", &pins[..]),
        };
        let place = pins.iter().position(|p| *p == pin)?;
        let others: Vec<Pin> = pins.iter().copied().filter(|p| *p != pin).collect();
        let named = if others.len() > 3 { format!("{} other pins", others.len()) } else { self.list(&others) };
        let [_, rest] = self.written(fact, value);
        let sign = if place == 0 { "+" } else { "-" };
        let tail = match &fact.says {
            Says::Gives { ac: false, .. } | Says::Takes { ac: false, known: true, either_way: false, .. } if pins.len() == 2 => format!("as {sign}, with {named}"),
            Says::Takes { known: false, .. } => "on this port, and nobody publishes which pin is which".into(),
            Says::UnknownPolarity(_) => format!("with {named}, polarity unknown"),
            Says::Clamp { either_way: true, .. } => format!("either way with {named}"),
            Says::Flyback(_) | Says::Clamp { .. } => format!("{} {named}", if place == 0 { "to" } else { "from" }),
            Says::Gives { .. } | Says::Takes { .. } => format!("with {named}"),
            Says::Limit { each: false, .. } if !others.is_empty() => format!("together with {named}"),
            _ => String::new(),
        };
        let middle = if word == "joins" { format!("{named} {rest}") } else { rest };
        Some([word, middle.trim(), &tail].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "))
    }

    /// The two halves of [`Ports::text`]: what is said and of which pins, and all else about it.
    fn written(&self, fact: &Fact, value: &dyn Fn(NodeId) -> f64) -> [String; 2] {
        let number = |n: &Option<NodeId>, unit: &str| n.map(|n| format!("{}{unit}", value(n)));
        let range = |curve: &[[NodeId; 2]]| {
            let points = curve.iter().map(|[v, a]| format!(" {}V {}A", value(*v), value(*a))).collect::<String>();
            (!curve.is_empty()).then(|| format!("(range{points})"))
        };
        let heat = |points: &[[NodeId; 2]], unit: &str| points.iter().map(|[c, a]| format!(" {}degC {}{unit}", value(*c), value(*a))).collect::<String>();
        let by_heat = |amps: &Option<ByHeat>| match amps.as_ref()? {
            ByHeat::One(a) => number(&Some(*a), "A"),
            ByHeat::Points { rated, at } => Some(format!("{}A (range{})", value(*rated), heat(at, "A"))),
        };
        let word = |on: bool, w: &str| on.then(|| w.to_string());
        let level = |l: Level| if l == Level::Low { "low" } else { "high" };
        let when = |all: &[When]| {
            let each = all.iter().map(|w| self.condition(w));
            (!all.is_empty()).then(|| format!("(when {})", each.collect::<Vec<_>>().join(" ")))
        };
        let voltage = |[lo, hi]: [NodeId; 2]| if lo == hi { format!("{}V", value(lo)) } else { format!("(range {}V {}V)", value(lo), value(hi)) };
        let parts = match &fact.says {
            Says::Gives { pins, volts, nominal, amps, curve, share, share_when, trip, most, ac, shared, when: w } => vec![
                Some(format!("gives ({})", self.list(pins))),
                volts.map(voltage),
                nominal.as_ref().map(|(why, v)| format!("(nominal {why:?}{})", v.map_or(String::new(), |v| format!(" {}V", value(v))))),
                number(amps, "A"),
                range(curve),
                (!share.is_empty()).then(|| format!("(ambient{}{})", heat(share, ""), when(share_when).map_or(String::new(), |w| format!(" {w}")))),
                word(*ac, "ac"),
                number(trip, "A").map(|t| format!("(trip {t})")),
                number(most, "A").map(|m| format!("(most {m})")),
                word(*shared, "(shared)"),
                when(w),
            ],
            Says::Takes { pins, known, either_way, alone, volts, amps, curve, peak, typical, typical_peak, duration, load, ac, when: w } => vec![
                Some(if *known { format!("takes ({})", self.list(pins)) } else { "takes ?".into() }),
                range(curve).or(volts.map(voltage)),
                number(amps, "A"),
                typical.as_ref().map(|(maker, v)| match v {
                    Some(v) => format!("(typical {maker:?} {}V)", value(*v)),
                    None if maker.is_empty() => "typical".into(),
                    None => format!("(typical {maker:?})"),
                }),
                number(peak, "A").map(|p| {
                    let lasts = number(duration, "s").map_or(String::new(), |t| format!(" {t}"));
                    format!("(peak {p}{lasts}{})", if *typical_peak { " typical" } else { "" })
                }),
                word(*ac, "ac"),
                load.map(|kind| match kind {
                    LoadKind::Coil => "(load coil)".into(),
                    LoadKind::Resistive => "(load resistive)".into(),
                    LoadKind::Motor => "(load motor)".into(),
                }),
                word(*either_way, "either-way"),
                word(*alone, "alone"),
                when(w),
            ],
            Says::Signal(s) => vec![
                Some(format!("signal {}", self.name(s.pin))),
                Some(["in", "out", "both"][s.way as usize].into()),
                number(&s.volts, "V"),
                s.high.map(|[lo, hi]| format!("(range {}V {}V)", value(lo), value(hi))),
                s.name.clone(),
                s.drives.map(|d| if d == Drives::Sinks { "(sinks)" } else { "(sources)" }.to_string()),
                s.pulled.map(|l| {
                    let way = if l == Level::High { "pulled-up" } else { "pulled-down" };
                    let ohms = number(&s.pull_ohms, "ohm").map_or(String::new(), |r| format!(" {r}"));
                    format!("({way}{ohms})")
                }),
                number(&s.leakage, "A").map(|i| format!("(leakage {i})")),
                word(s.no_pull, "(no-pull)"),
                word(s.can_pull_up, "(can-pull-up)"),
                s.undriven.map(|l| format!("(undriven {})", level(l))),
                number(&s.stands, "V").map(|v| format!("(stands {v})")),
            ],
            Says::Earth { pin, origin } => vec![Some(format!("earth {}", self.name(*pin))), word(*origin, "origin")],
            Says::Limit { pins, each, amps, volts, of, duty } => {
                vec![
                    Some(if *each { "limit".into() } else { format!("limit ({})", self.list(pins)) }),
                    by_heat(amps),
                    number(volts, "V"),
                    of.map(|c| if c == Current::Ac { "ac" } else { "dc" }.to_string()),
                    duty.map(|(d, exact)| {
                        let word = match (d, of) {
                            (LoadKind::Motor, _) => "motor",
                            (LoadKind::Resistive, Some(Current::Ac)) => "AC1",
                            (LoadKind::Resistive, _) => "DC1",
                            (LoadKind::Coil, Some(Current::Ac)) => "AC15",
                            (LoadKind::Coil, _) => "DC13",
                        };
                        format!("(duty {word}{})", if exact { " exact" } else { "" })
                    }),
                ]
            }
            Says::Joins { pins, by, when: w } => vec![
                Some(format!("joins {}", self.list(pins))),
                match by {
                    By::Copper => None,
                    By::Ohms(r) => Some(format!("(ohms {})", value(*r))),
                    By::Opens { hold, trip, opening, ac, dc } => {
                        let timing = opening.map(|[a, lo, hi]| format!("(at {}A {}s {}s)", value(a), value(lo), value(hi)));
                        let volts = if ac == dc { number(ac, "V") } else { Some([number(ac, "V ac"), number(dc, "V dc")].into_iter().flatten().collect::<Vec<_>>().join(" ")) };
                        let said = [by_heat(hold).map(|a| format!("(hold {a})")), by_heat(trip).map(|a| format!("(trip {a})")), timing, volts];
                        Some(format!("(opens {})", said.into_iter().flatten().collect::<Vec<_>>().join(" ")))
                    }
                },
                when(w),
            ],
            Says::Clamp { pins: [a, b], either_way } => vec![Some(format!("flyback {} {} {}", self.name(*a), self.name(*b), if *either_way { "either-way" } else { "clamp" }))],
            Says::Flyback([a, k]) => vec![Some(format!("flyback {} {}", self.name(*a), self.name(*k)))],
            Says::UnknownPolarity(_) => vec![Some("gives ?".into())],
            Says::Unused { pins } => vec![Some(format!("unused {}", self.list(pins)))],
        };
        let mut parts = parts.into_iter().flatten();
        [parts.next().expect("every fact has a word"), parts.collect::<Vec<_>>().join(" ")]
    }
}

impl Says {
    /// The same said of a part that has these pins, each `at` a place of its own there or none, and these states: nothing where
    /// it takes a pin that is not there. What is said of each pin alone still holds of the others.
    pub(crate) fn on(&self, at: &impl Fn(&Pin) -> Option<Pin>, state: &impl Fn(&String) -> String, there: &Ports) -> Option<Says> {
        let all = |pins: &[Pin]| pins.iter().map(at).collect::<Option<Vec<_>>>();
        let some = |pins: &[Pin], least: usize| Some(pins.iter().filter_map(at).collect::<Vec<_>>()).filter(|p| p.len() >= least);
        let when = |all_of: &[When]| -> Option<Vec<When>> {
            let each = all_of.iter().map(|w| {
                Some(match w {
                    When::State(s) => When::State(state(s)),
                    When::Powered(pins) => When::Powered(all(pins)?),
                    When::Unpowered(pins) => When::Unpowered(all(pins)?),
                    When::Input(pin, l) => When::Input(at(pin)?, *l),
                    When::Elsewhere(s) => When::Elsewhere(s.clone()),
                })
            });
            each.collect()
        };
        // (What a supply gives it gives though what it waits for is not shown.)
        let shown = |all: &[When]| all.iter().map(|w| when(std::slice::from_ref(w)).map_or_else(|| When::Elsewhere(there.condition(w)), |mut one| one.remove(0))).collect();
        let mut said = self.clone();
        match &mut said {
            Says::Flyback(pins) | Says::Clamp { pins, .. } | Says::UnknownPolarity(pins) => *pins = [at(&pins[0])?, at(&pins[1])?],
            Says::Gives { pins, when: w, .. } => (*pins, *w) = (all(pins)?, shown(w)),
            Says::Joins { pins, by, when: w } => (*pins, *w) = (if *by == By::Copper { some(pins, 2)? } else { all(pins)? }, when(w)?),
            Says::Limit { pins, each: true, .. } | Says::Unused { pins } => *pins = some(pins, 1)?,
            Says::Takes { pins, when: w, .. } => (*pins, *w) = (all(pins)?, when(w)?),
            Says::Limit { pins, .. } => *pins = all(pins)?,
            Says::Signal(Signal { pin, .. }) | Says::Earth { pin, .. } => *pin = at(pin)?,
        }
        Some(said)
    }
}
