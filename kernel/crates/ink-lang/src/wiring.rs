//! `(wiring NAME ...)` as it was solved (docs/IR.md, Wiring): what is wired to what, of what, how long it came out and
//! what holds it. The bill, the electrical check and the wiring sheet read this, and `ports` for what the pins do.

/// Why where a free wire lies is an estimate.
pub(crate) const RESTS: &str = "the calculated stiffness gives one possible rest for a free wire. It can also fall another way";

/// Why a wire does not lie. The two are not to be mixed up: one is a no, the other leaves it open.
#[derive(Clone)]
pub(crate) enum Unlaid {
    /// Its length does not reach, or not within its bend: shown by the ends and the length that the model gives, and nothing else.
    Never(InkError, ink_route::Never),
    /// It could not be laid.
    NotFound(InkError),
}

impl Unlaid {
    pub(crate) fn why(&self) -> &InkError {
        let (Unlaid::Never(no, _) | Unlaid::NotFound(no)) = self;
        no
    }

    pub(crate) fn why_mut(&mut self) -> &mut InkError {
        let (Unlaid::Never(no, _) | Unlaid::NotFound(no)) = self;
        no
    }
}

/// What the model itself fixes of a stretch of wire. All that is said of a wire to be too short, or to have no curve within its bend,
/// is proven by this and nothing else: no length, lead or place that Ink chose is in it as if it were given.
/// Anything Ink adds for its own comfort (air, a least lead, rounding, a cut or a place it chose) may only make the bound smaller, never
/// larger.
#[derive(Clone, Debug, Default)]
pub(crate) struct Fixed {
    /// How long it is at most, mm: as it is cut, or what is left of the whole wire when all else of it is as short as it can be. None
    /// where nothing says. And whether it is just that.
    pub(crate) most: Option<f64>,
    pub(crate) exact: bool,
    /// How far each end may be from where it is drawn, where Ink chose its place, mm.
    pub(crate) off: [f64; 2],
    /// Where all of that is another place in a chain, and so square to the way it goes there: how far from square, of each mm.
    pub(crate) aside: [Option<f64>; 2],
    /// Whether the wire may lie for all that is fixed if it goes into a chain at the clamp Ink did not choose.
    pub(crate) turns: bool,
    /// How far it is said to go straight there, mm.
    pub(crate) leads: [f64; 2],
}

impl Fixed {
    /// How long it is at most, with what its ends may be nearer.
    pub(crate) fn long(&self) -> Option<f64> {
        self.most.map(|mm| if self.off == [0.; 2] { mm } else { (mm + self.off[0] + self.off[1]).next_up() }).filter(|mm| mm.is_finite())
    }

    /// Whether its length and its ends are just as they are drawn.
    pub(crate) fn exact(&self) -> bool {
        self.exact && self.off == [0.; 2]
    }

    /// The proof that it lies nowhere from `a` to `b`, through what is fixed between (`ink_route::too_short`).
    pub(crate) fn never(&self, a: Port, through: &[(V3, f64)], b: Port, rest: f64, bend: f64) -> Option<ink_route::Never> {
        let (a, b) = (Port { lead: self.leads[0], ..a }, Port { lead: self.leads[1], ..b });
        if self.turns {
            return None;
        }
        let long = self.long()?;
        if self.exact() && through.is_empty() && rest == 0. {
            return ink_route::never(a, b, bend, long);
        }
        ink_route::too_short(a, through, b, rest, long).or_else(|| {
            // Straight from one end to the other, it is as long at least as they are apart along the way it goes at either.
            let far = self.apart(a.point, b.point, [a.exit, b.exit]);
            let on = |x| Port { point: [x, 0., 0.], lead: 0., ..a };
            ink_route::too_short(on(0.), &[], on(far), 0., self.most?)
        })
    }

    /// How far apart its ends are at least, wherever each may be: `z`, the way it goes there, 1 long.
    pub(crate) fn apart(&self, a: V3, b: V3, z: [V3; 2]) -> f64 {
        let way = ink_core::v3::sub(b, a);
        let aside = (0..2).filter_map(|e| Some(ink_core::v3::dot(way, z[e]).abs() - self.aside[e]? * self.off[e] - self.off[1 - e]));
        aside.fold(ink_core::v3::norm(way) - self.off[0] - self.off[1], f64::max).max(0.)
    }
}

/// Why it is open whether a wire that could not be laid can lie.
pub(crate) const NOT_FOUND: &str = "Ink could not lay it, which does not prove that it cannot lie";

ink_core::saved! {
/// A pin, port or frame of a part placed in the assembly, by the path of the very part that says what it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct End {
    /// `cab/psu/case`, in the assembly the wiring is in.
    pub part: String,
    /// `out/v+`, or a plain frame.
    pub at: String,
}
}

impl End {
    /// The name used in the circuit. A port and its one pin can bear the same name.
    pub fn pin_name(&self) -> &str {
        self.at.split_once('/').filter(|(port, pin)| port == pin).map_or(self.at.as_str(), |(port, _)| port)
    }
}

impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.part, self.at)
    }
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Awg(f64),
    Mm2(f64),
}
}

ink_core::saved! {
/// What a wire is made of. What its maker does not say is `None`.
#[derive(Clone, Debug)]
pub struct Make {
    pub radius: f64,
    /// The least radius its middle bends to, lying still and moving, mm.
    pub bend: f64,
    pub moving_bend: Option<f64>,
    /// Grams a metre, and bending stiffness at least and at most, N mm^2.
    pub weight: f64,
    pub ei: [f64; 2],
    /// What it is cut from, for the bill, and who makes it under what number.
    pub stock: String,
    pub part: Option<[String; 2]>,
    pub size: Option<Size>,
    /// What its insulation bears, ac to earth, rms; and between two of its cores, or of its kind.
    pub volts: Option<f64>,
    pub between_volts: Option<f64>,
    pub insulation_c: Option<f64>,
    /// What it carries, and the ambient it says that for.
    pub amps: Option<(f64, f64)>,
    /// Ohms a metre at 20 degC.
    pub ohms: Option<f64>,
    /// Its conductors by name; one of a single wire, with an empty name; none of a tube.
    pub cores: Vec<String>,
    /// Of one that is flat, its cores side by side in their order: its width and thickness, mm.
    pub flat: Option<[f64; 2]>,
}
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Core {
    pub name: String,
    /// `None` is `open`.
    pub ends: [Option<End>; 2],
    /// From end to end, its loose ends past the jacket and all, mm.
    pub length: f64,
    /// What it is alone, where the wire's make says.
    pub make: Option<Make>,
    /// Its colour by name, the first of two; none of a cable whose cores say none.
    pub color: Option<String>,
}
}

impl Crimp {
    /// Where it is in the assembly, brought by the wiring of this name.
    pub(crate) fn path(&self, wiring: &str) -> String {
        if self.placed { self.name.clone() } else { format!("{wiring}/{}", self.name) }
    }
}

impl Core {
    /// What enters a contact, by conductor size and diameter over insulation. A core
    /// without its own make is somewhere between bare copper and the whole jacket.
    pub fn at_contact(&self, wire: &Make) -> (Option<Size>, [f64; 2]) {
        let make = self.make.as_ref().unwrap_or(wire);
        let jacket = self.make.is_none() && !self.name.is_empty();
        let diameter = 2.0 * make.radius;
        (make.size, [make.size.filter(|_| jacket).map_or(diameter, |s| 2.0 * s.radius()), diameter])
    }
}

ink_core::saved! {
/// A core past the end of its wire's jacket: a body of its own, cut with the wire.
#[derive(Clone, Debug)]
pub struct Loose {
    /// Its body is this instance of the wiring's.
    pub name: String,
    pub core: String,
    pub make: Make,
    pub length: f64,
    pub tightest: f64,
    pub(crate) at: [[[f64; 3]; 2]; 2],
    /// Which end of the wire it is past: 0 FROM, 1 TO.
    pub side: usize,
    /// What its own end goes into.
    pub(crate) into: Vec<Entry>,
    /// How what it rides has moved since the model loaded: none where it stays.
    pub(crate) on: Option<crate::model::Xf>,
}
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Wire {
    /// The design says nothing conductive can reach this wire along its whole length.
    pub guarded: bool,
    /// Its body is this instance of the wiring's.
    pub name: String,
    pub make: Make,
    pub cores: Vec<Core>,
    /// What each end of it is on, whether or not a core is (an air tube has none).
    pub on: [End; 2],
    /// As it was solved, mm, its longest loose cores with it.
    pub length: f64,
    pub loose: Vec<Loose>,
    /// Why it, or a part of it, was not laid, and what to change: its length and where it lies are then a guess, and no answer rests on them.
    pub refused: Option<String>,
    /// The part it came with: it is not bought.
    pub supplied: Option<String>,
    /// Which of the wiring's holds it goes through, in order.
    pub holds: Vec<usize>,
    /// Its tightest bend where it lies free, mm: infinite where it is straight.
    pub tightest: f64,
    /// Where it runs farthest with nothing holding it; none where it only hangs in loops between parts that move apart.
    pub unheld: Option<Unheld>,
    /// The place it was laid through that it came to rest farthest from.
    pub strays: Option<Strays>,
    /// Its bodies from end to end: one, or where cable chains part it one for each stretch, free and in a chain by turns.
    pub stretches: Vec<Stretch>,
    /// What each end goes into: all that it may touch there.
    pub(crate) into: [Vec<Entry>; 2],
    /// How a flat one lies at each end: along its width, its thickness and its way out.
    pub(crate) faces: Option<[[[f64; 3]; 3]; 2]>,
}
}

ink_core::saved! {
/// A body an end goes into, by its path: for as long as it is held straight, or one it only stands on, at that face alone.
#[derive(Clone, Debug, PartialEq, PartialOrd)]
pub(crate) struct Entry {
    pub(crate) body: String,
    pub(crate) face: bool,
}
}

/// Said where what is in a bare wire's way is of the very part it ends on, and what to change: moving that part mends nothing.
/// (No port says what its screw takes: which lug that is, is not said.)
pub(crate) const END_IN_ITS_WAY: (&str, &str) = (
    "What is in the way belongs to the part the wire ends on",
    "check whether that end needs something put on it, (end from|to PART): on a pin a plug that fits it, or a solder sleeve, and at a screw a fork or ring lug that fits it",
);

/// The claim that a wire lies, of one that does not.
pub(crate) fn not_laid(wire: &str, why: &str) -> String {
    format!("wire '{wire}' was not laid: {why}")
}

impl Wire {
    /// What its bodies are called: its stretches', and its loose cores'.
    pub fn bodies(&self) -> impl Iterator<Item = &str> {
        self.stretches.iter().map(|s| s.body.as_str()).chain(self.loose.iter().map(|l| l.name.as_str()))
    }
}

ink_core::saved! {
/// How far a wire runs from one thing that holds it to the next, mm: a pin, a hold or a cable chain.
#[derive(Clone, Debug)]
pub struct Unheld {
    pub mm: f64,
    pub between: [String; 2],
}
}

ink_core::saved! {
/// How far a wire's middle line lies from a place it was laid through and let go, mm, and that place as it is written.
#[derive(Clone, Debug)]
pub struct Strays {
    pub mm: f64,
    pub place: String,
}
}

/// How far a cable may run from one support to the next, mm, where the design says no distance of its own. NFPA 79 (2007)
/// 13.1.5.2: every 305 mm (12 in) in a run that is not vertical. It lets one hang across a gap of 457 mm.
pub const HELD_EVERY: f64 = 305.0;

/// A wire between parts that move apart whose ends come this near to all that is free of it is as good as straight: cut a little short it
/// is pulled tight, and then nothing bounds how hard it drags on what it joins.
pub const SLACK: f64 = 0.9;

/// Such a wire, mm: how far apart its ends come, what is free of it between them, how long its stretch is, and how long that is to be.
#[derive(Clone, Debug)]
pub struct Taut {
    pub wire: String,
    pub apart: f64,
    pub free: f64,
    pub length: f64,
    pub needs: f64,
}

/// A straight section and its own placement when the two ends move apart.
pub(crate) type Straight = ([[f64; 3]; 2], Option<Xf>);

ink_core::saved! {
/// What of a wire is one body: all of it, or a stretch on one side of a cable chain, or the one that lies in it.
#[derive(Clone, Debug)]
pub struct Stretch {
    /// Its body is this instance of the wiring's.
    pub body: String,
    pub length: f64,
    /// The chain it lies in, and where: across it, and toward the inside of its bend from its hinges' line.
    pub chain: Option<(String, [f64; 2])>,
    /// Its line there, in the chain's coordinates (`Doc::chain_path`), and how far it is to keep from the links and the
    /// others in them, where the wiring says, mm.
    pub(crate) line: Option<crate::Value>,
    pub(crate) keeps: Option<f64>,
    /// How what it rides has moved since the model loaded: none where it stays.
    pub(crate) on: Option<crate::model::Xf>,
    /// The straight of a free one at its two ends, and in each hold it goes through, by its number in the wiring's: from
    /// where to where in the assembly or the section's own frame.
    pub(crate) ends: Option<[Straight; 2]>,
    pub(crate) clamps: [Option<usize>; 2],
    pub(crate) held: Vec<(usize, [[f64; 3]; 2])>,
}
}

ink_core::saved! {
/// What clamps wires on their way, or the cable chain they lie in, and the most of them that lie together there.
#[derive(Clone, Debug)]
pub struct Hold {
    pub name: String,
    /// The placed part it is of, by its path in the assembly; none for a place that is no part's.
    pub part: Option<String>,
    pub wires: Vec<usize>,
}
}

ink_core::saved! {
/// A tie the wiring brings, an instance of it, and the wires it goes round, by their paths in the assembly.
#[derive(Clone, Debug)]
pub struct Tie {
    pub name: String,
    pub wires: Vec<String>,
}
}

ink_core::saved! {
/// A part put on a port because a wire goes there (`mates`), an instance of the wiring's, and the crimps in it.
#[derive(Clone, Debug)]
pub struct Plug {
    pub name: String,
    pub part: String,
    /// The contacts it is on, each of the very part it is of.
    pub on: Vec<End>,
    /// Of a lug or a ferrule, how many wires go into it. (What a crimp in it takes is told with that.)
    pub ways: Vec<(End, u32)>,
}
}

ink_core::saved! {
/// A crimp on a pin of a plug that a wire goes to, an instance of the wiring's that brings the plug.
#[derive(Clone, Debug)]
pub struct Crimp {
    pub name: String,
    pub on: End,
    /// How many wires it takes.
    pub ways: u32,
    /// The wire picked it from those that go in there: nobody named it.
    pub picked: bool,
    /// It is placed by hand: `name` is its path in the assembly, and no instance of the wiring's.
    pub placed: bool,
}
}

ink_core::saved! {
/// A way of a housing that a wire goes to and whose contact nothing settles, and those there are to pick from.
#[derive(Clone, Debug)]
pub struct Unpicked {
    pub on: End,
    pub from: crate::ports::Crimp,
    /// None of them takes the wires, and its maker has no other: what the nearest takes.
    pub refused: Option<crate::ports::TakesWire>,
    /// A contact that the design places there itself, but not on the pin.
    pub loose: Option<String>,
}
}

ink_core::saved! {
/// What `(require NAME ...)` asks of a placed machine's wiring, all its paths from its root.
#[derive(Clone, Debug)]
pub enum Asked {
    /// `(unpowered PATH (state PART STATE) ...)`: in that state nothing live reaches it.
    Unpowered { path: String, states: Vec<(String, String)> },
    /// `(earthed PATH)`: it has a bond to where the building's earth comes in.
    Earthed { path: String },
    /// Each pair shares a fixed connection. Different pairs must stay on separate nets.
    PinMap(Vec<(String, String)>),
}
}

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Asked::Earthed { path } => write!(f, "(earthed {path})"),
            Asked::PinMap(pairs) => {
                write!(f, "(pin-map")?;
                pairs.iter().try_for_each(|(a, b)| write!(f, " ({a:?} {b:?})"))?;
                write!(f, ")")
            }
            Asked::Unpowered { path, states } => {
                write!(f, "(unpowered {path}")?;
                states.iter().try_for_each(|(part, state)| write!(f, " (state {part} {state})"))?;
                write!(f, ")")
            }
        }
    }
}

ink_core::saved! {
/// `(set PATH 2A (peak 2.5A) (most 35V))`.
#[derive(Clone, Debug)]
pub struct Set {
    pub path: String,
    pub amps: f64,
    pub peak: Option<f64>,
    /// Upper bound claimed by the design for contact ratings only.
    pub max_volts: Option<f64>,
}
}

ink_core::saved! {
#[derive(Clone, Debug, Default)]
pub struct Wiring {
    pub name: String,
    pub wires: Vec<Wire>,
    /// Pins that are one by two halves being plugged together, a plug on its port among them.
    pub mates: Vec<[End; 2]>,
    pub plugs: Vec<Plug>,
    pub crimps: Vec<Crimp>,
    pub unpicked: Vec<Unpicked>,
    pub holds: Vec<Hold>,
    pub ties: Vec<Tie>,
    /// `(unused PATH/PORT ...)`: pins that stay bare on purpose.
    pub unused: Vec<End>,
    /// `(state PATH STATE)`.
    pub states: Vec<(String, String)>,
    pub sets: Vec<Set>,
    /// Inputs whose pull-ups the program turns on.
    pub pull_ups: Vec<End>,
    /// The coldest and the warmest it is there.
    pub ambient_c: Option<[f64; 2]>,
    /// `(clearance MM)`: how far wires are kept from parts and from each other.
    pub clearance: Option<f64>,
    /// `(held every MM)`: how far no wire is to run with nothing holding it.
    pub held_every: Option<f64>,
    /// Where it is written.
    pub(crate) site: Option<(std::sync::Arc<str>, u32, crate::Scope)>,
}
}

impl Wiring {
    /// What goes along with each part this brings, by its instance: the placed part a plug or a crimp is on, or those at the two
    /// ends of a wire's body, which move apart where it hangs between them. Not of what lies in a cable chain.
    pub fn rides(&self) -> Vec<(&str, Vec<&str>)> {
        let mut out: Vec<(&str, Vec<&str>)> = self.plugs.iter().filter_map(|p| Some((p.name.as_str(), vec![p.on.first()?.part.as_str()]))).collect();
        out.extend(self.crimps.iter().filter(|c| !c.placed).map(|c| (c.name.as_str(), vec![c.on.part.as_str()])));
        let mut wires: HashMap<String, Vec<&str>> = HashMap::new();
        for w in &self.wires {
            for (i, s) in w.stretches.iter().enumerate().filter(|(_, s)| s.chain.is_none()) {
                let outer = [i == 0, i + 1 == w.stretches.len()];
                let at = |k: usize| match s.clamps[k] {
                    Some(hold) => self.holds[hold].part.as_deref(),
                    None => outer[k].then_some(w.on[k].part.as_str()),
                };
                let on: Vec<&str> = [0, 1].into_iter().filter_map(at).collect();
                wires.insert(format!("{}/{}", self.name, s.body), on.clone());
                out.push((&s.body, on));
            }
            out.extend(w.loose.iter().map(|l| (l.name.as_str(), vec![w.on[l.side].part.as_str()])));
        }
        out.extend(self.ties.iter().filter_map(|t| Some((t.name.as_str(), t.wires.iter().find_map(|w| wires.get(w))?.clone()))));
        out
    }
}

use crate::{Doc, InkError, V3, Xf};
use ink_core::graph::NodeId;
use ink_route::{Port, moving};
use std::collections::HashMap;
use std::sync::Arc;

ink_core::saved! {
/// The inputs to one joint rest, relative to the assembly that owns it.
/// A repeated assembly gets a separate history at each placement.
#[derive(Clone)]
pub(crate) struct FreeGroup {
    pub wires: Vec<FreeWire>,
    pub parts: Vec<NodeId>,
    /// The condition on the recorded shape, superseded only when
    /// a drawing replaces that shape with this group's live estimate.
    pub guard: NodeId,
    pub gap: f64,
}
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) struct FreeWire {
    pub path: String,
    /// The part each end is on.
    pub on: [String; 2],
    pub ends: [(Xf, f64); 2],
    pub kind: ink_route::loose::Kind,
    pub length: f64,
    /// The sliders that move its two ends against each other, each over its travel; and whether t does.
    pub sliders: Vec<(usize, (f64, f64))>,
    pub timed: bool,
}
}

impl FreeWire {
    pub(crate) fn ports(&self, doc: &Doc) -> [moving::End; 2] {
        self.ends.map(|(x, lead)| moving::End::new(&doc.g, [x.t, x.r.map(|r| r[2]), x.r.map(|r| r[0])], lead))
    }
}

/// One history for the viewer. The paths, what they are on, ends and live radii are in
/// the same order. Its estimates are for drawing only.
pub struct LiveWires {
    pub paths: Vec<String>,
    /// The part each end is on, by its path.
    pub on: Vec<[String; 2]>,
    pub ends: Vec<[moving::End; 2]>,
    pub live: moving::Live,
}

impl Doc {
    pub(crate) fn place_wires(&mut self, mut group: FreeGroup, path: &str, at: &Xf) {
        for w in &mut group.wires {
            w.path = format!("{path}/{}", w.path);
            for on in &mut w.on {
                *on = format!("{path}/{on}");
            }
            for (end, _) in &mut w.ends {
                *end = self.compose(end, at);
            }
        }
        for field in &mut group.parts {
            *field = self.warped(*field, at);
        }
        self.placed_wires.push(group);
    }

    /// What is not looked at of the wires that bend as joints move, each said with its wires. Over sliders they are laid at one
    /// pose alone. Over t only a claim of theirs, or a look at every pair (`pairs`), asks what they touch on the way.
    pub fn wires_unasked(&self, pairs: bool) -> Vec<String> {
        let mut groups: Vec<(Vec<String>, Vec<&str>)> = Vec::new();
        for w in self.placed_wires.iter().flat_map(|g| &g.wires) {
            let asked = pairs || self.asserts.iter().any(|a| a.name.strip_prefix("wiring:").and_then(|n| n.strip_suffix("/clear")) == Some(&w.path));
            let mut over: Vec<String> = w.sliders.iter().map(|&(k, (lo, hi))| format!("'{}' ({lo} to {hi})", self.params[k].name)).collect();
            if w.timed && !asked {
                over.push("t".into());
            }
            match groups.iter_mut().find(|g| g.0 == over) {
                _ if over.is_empty() => {}
                Some(g) => g.1.push(&w.path),
                None => groups.push((over, vec![&w.path])),
            }
        }
        let said = |(over, wires): (Vec<String>, Vec<&str>)| {
            let was = if wires.len() == 1 { "was" } else { "were" };
            let how = if over == ["t"] { "Ask" } else { "Make that a function of t over a (t-span ...) and ask" };
            format!("{} {was} looked at in one pose, not over the travel of {}. {how} `ink interfere`", wires.join(", "), over.join(", "))
        };
        groups.into_iter().map(said).collect()
    }

    /// Fresh histories in world coordinates. No wire is settled here.
    pub fn live_wires(&self) -> Vec<LiveWires> {
        self.live_wires_at(None).0
    }

    /// Only a reload of the same finished drawing can share a timeline. Placement and package completion
    /// run again after that copy, so include their results too: each group in order, gravity, the pose and
    /// the widths and bindings of allowances (all zero at the nominal pose).
    fn timeline(&self, ctx: &ink_core::eval::Ctx) -> Option<ink_core::graph::Fingerprint> {
        use ink_core::save::{Save, Saver};
        let copy = self.drawing_copy?;
        let (start, end) = self.t_span?;
        if end <= start || self.placed_wires.is_empty() || ctx.p_spans.has_derivations() {
            return None;
        }
        let mut w = Saver::new(self.registry);
        ink_core::saved!(to &mut w; copy, start, end, self.placed_wires, self.world_down(), self.allowances, ctx.t, ctx.params, ctx.t_span);
        let data = w.done().ok()?;
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.word(data.len() as u64).raw(&data);
        ctx.fingerprint(&mut fp, &ink_core::tape::Names::of(&[], ctx)).then_some(fp)
    }

    /// As `live_wires`, with a process-local key for the viewer's estimates along the file's timeline.
    pub fn live_wires_at(&self, pose: Option<&ink_core::eval::Ctx>) -> (Vec<LiveWires>, Option<u128>) {
        use ink_core::tape::{Names, Tape};
        let mut key = pose.and_then(|ctx| self.timeline(ctx));
        let groups = self
            .placed_wires
            .iter()
            .map(|group| {
                let paths = group.wires.iter().map(|w| w.path.clone()).collect();
                let on = group.wires.iter().map(|w| w.on.clone()).collect();
                let ends: Vec<_> = group.wires.iter().map(|w| w.ports(self)).collect();
                let runs: Vec<_> = group.wires.iter().zip(&ends).map(|(w, e)| moving::Run { ends: e.each_ref(), kind: w.kind, length: w.length }).collect();
                let fields: Vec<_> = group.parts.iter().map(|&n| Arc::new(Tape::new(&self.g, n))).collect();
                // A moving part can reach the wire only later. Compare the programs themselves, including
                // the raw parameter numbers. The node numbers saved in a group alone cannot tell that.
                if let (Some(fp), Some(ctx)) = (&mut key, pose) {
                    let ports = ends.iter().flatten().flat_map(|e| e.nodes.into_iter().flatten()).map(|n| Tape::new(&self.g, n)).collect::<Vec<_>>();
                    let tapes: Vec<_> = fields.iter().map(AsRef::as_ref).chain(&ports).collect();
                    let names = Names::of(&tapes, ctx);
                    names.raw(fp);
                    for tape in tapes {
                        tape.fingerprint(fp, &names);
                    }
                }
                let live = moving::live_runs(&runs, fields, self.world_down(), group.gap);
                LiveWires { paths, on, ends, live }
            })
            .collect();
        (groups, key.map(|fp| fp.value()))
    }
}

/// A refusal from this group's live estimate, with its placed wire names.
pub fn wire_trouble(paths: &[String], trouble: ink_route::loose::Trouble) -> String {
    use ink_route::loose::Trouble;
    match trouble {
        Trouble::Tie(..) | Trouble::Beyond(..) => "a tie has no room here".into(),
        _ => Doc::tangled(trouble, paths, None, &|_| None, &|_| "a part".into(), &[]).0.replace("loose wire", "wire"),
    }
}

/// Where a body of a wire is in another by what it is for, and only there: along this straight of it. All by their paths in
/// the assembly.
pub(crate) struct Met {
    /// The wire, or one of its loose cores.
    pub(crate) body: String,
    pub(crate) radius: f64,
    pub(crate) part: String,
    /// Where the model loads, and how that has moved since: none where it stays.
    pub(crate) at: [[f64; 3]; 2],
    pub(crate) on: Option<crate::model::Xf>,
    /// The radius of what it is with no insulation, which is what it is in what it ends in: none where it only goes through, a
    /// hold or into a cable chain.
    pub(crate) copper: Option<f64>,
    /// Of a flat cable's end: how it lies there, and its width and thickness.
    pub(crate) flat: Option<([[f64; 3]; 3], [f64; 2])>,
}

impl Size {
    /// Its conductor's area.
    pub(crate) fn mm2(self) -> f64 {
        match self {
            Size::Awg(n) => std::f64::consts::PI * (0.0635 * 92f64.powf((36.0 - n) / 39.0)).powi(2),
            Size::Mm2(area) => area,
        }
    }

    /// Its radius, drawn as one round conductor.
    pub(crate) fn radius(self) -> f64 {
        (self.mm2() / std::f64::consts::PI).sqrt()
    }
}

impl Make {
    /// The radius of its conductor, drawn as one round one of its size. Of a cable, or where that is not said, or of what has
    /// none, half its own stands for it.
    pub(crate) fn copper(&self) -> f64 {
        let solid = self.size.filter(|_| self.cores.len() == 1).map(Size::radius);
        solid.unwrap_or(0.5 * self.radius).min(self.radius)
    }
}

impl Entry {
    /// How much of an end's straight `[from, to]` it may go into this with.
    pub(crate) fn reach(&self, [from, to]: [[f64; 3]; 2]) -> [[f64; 3]; 2] {
        let way = ink_core::v3::direction(ink_core::v3::sub(to, from)).filter(|_| self.face);
        [from, way.map_or(to, |way| ink_core::v3::add(from, ink_core::v3::scale(way, 1e-3)))]
    }
}

pub(crate) enum MetIn {
    Wire,
    Assembly,
}

impl Wiring {
    /// All that its wires go into or through. The crimp on an end is one of any of `all` the wirings of the assembly.
    pub(crate) fn met(&self, all: &[&Wiring], frame: MetIn) -> Vec<Met> {
        // A relation's zone is in the wire body's frame. Its instance already
        // carries it. Only a loop that changes shape moves an end within it.
        let rides = |on| match frame {
            MetIn::Wire => None,
            MetIn::Assembly => on,
        };
        let crimps = |end: &End| all.iter().flat_map(|w| w.crimps.iter().filter(|c| c.on == *end).map(|c| c.path(&w.name))).collect::<Vec<_>>();
        let mut out = Vec::new();
        for x in &self.wires {
            let mut meets = |body: &str, make: &Make, part: String, at: [[f64; 3]; 2], on: Option<crate::model::Xf>, end: Option<usize>| {
                out.push(Met {
                    body: format!("{}/{body}", self.name),
                    radius: make.radius,
                    part,
                    at,
                    on,
                    copper: end.map(|_| make.copper()),
                    flat: end.and_then(|side| Some((x.faces?[side], make.flat?))),
                })
            };
            let ends = |core: &str, side: usize| x.cores.iter().filter(|c| c.name == core).filter_map(|c| c.ends[side].as_ref()).flat_map(crimps).collect::<Vec<_>>();
            for (k, s) in x.stretches.iter().enumerate() {
                for (h, at) in &s.held {
                    if let Some(part) = &self.holds[*h].part {
                        meets(&s.body, &x.make, part.clone(), *at, rides(s.on), None);
                    }
                }
                for (side, (at, moving)) in s.ends.into_iter().flatten().enumerate() {
                    let there = moving.or(rides(s.on));
                    if let Some(h) = s.clamps[side] {
                        if let Some(part) = &self.holds[h].part {
                            meets(&s.body, &x.make, part.clone(), at, there, None);
                        }
                        continue;
                    }
                    let beside = if side == 0 { k.checked_sub(1) } else { Some(k + 1) };
                    if let Some((chain, _)) = beside.and_then(|b| x.stretches.get(b)).and_then(|b| b.chain.as_ref()) {
                        meets(&s.body, &x.make, chain.clone(), at, there, None);
                        continue;
                    }
                    let loose: Vec<String> = x.loose.iter().filter(|c| c.side == side).map(|c| format!("{}/{}", self.name, c.name)).collect();
                    if loose.is_empty() {
                        x.into[side].iter().for_each(|i| meets(&s.body, &x.make, i.body.clone(), i.reach(at), there, Some(side)));
                        x.cores.iter().flat_map(|c| ends(&c.name, side)).for_each(|part| meets(&s.body, &x.make, part, at, there, Some(side)));
                    }
                    loose.into_iter().for_each(|part| meets(&s.body, &x.make, part, at, there, Some(side)));
                }
            }
            for c in &x.loose {
                c.into.iter().for_each(|i| meets(&c.name, &c.make, i.body.clone(), i.reach(c.at[1]), rides(c.on), Some(c.side)));
                ends(&c.core, c.side).into_iter().for_each(|part| meets(&c.name, &c.make, part, c.at[1], rides(c.on), Some(c.side)));
            }
        }
        out
    }
}
