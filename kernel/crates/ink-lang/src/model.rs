use crate::ext::{FormMetric, Kept, KeptAs, Reads};
use crate::graph::NodeId;
use crate::ports::Ports;
use crate::sexp::Sexp;
use crate::{PrintRegion, Quantity, Rest, Scope, Value};
use ink_core::save::{Loader, Save, Saver};
use std::sync::Arc;

pub use ink_kernel::ranged::Cmp;

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Xf {
    pub r: [[NodeId; 3]; 3],
    pub t: [NodeId; 3],
}
}

ink_core::saved! {
/// What std was given to draw something along a path: all of it, and of that the shape drawn, and how a row of it runs.
#[derive(Clone, Debug, Default)]
pub struct AlongPath {
    pub given: Vec<NodeId>,
    pub shape: Vec<NodeId>,
    pub row: Option<Row>,
    /// For a closed timing belt, its profile, width, pitch path length and any phase at the join.
    pub belt: Option<(crate::Data, NodeId, NodeId, Option<NodeId>)>,
}
}

ink_core::saved! {
/// A row of features along a path: how far on it is, after how far it is the same again, and round a closed path how many
/// times that it is long. Only where that is whole does the row come round to itself.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub phase: NodeId,
    pub period: NodeId,
    pub round: Option<NodeId>,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub shape: NodeId,
    pub at: Xf,
}
}

ink_core::saved! {
/// One bend on a flat pattern. The moving side is where its mark field is
/// positive. Positive angles turn towards the flat's top face.
#[derive(Clone, Copy)]
pub struct FlatBend {
    pub angle_deg: NodeId,
    pub inside_radius: NodeId,
}
}

ink_core::saved! {
/// Native polygons whose straight sides or radii would be lost when
/// split into convex pieces. Rounded outlines retain x, y, bulge and radius.
#[derive(Clone)]
pub(crate) enum SheetOutline {
    Oblique(Arc<[[f64; 2]]>),
    Rounded(Arc<[[f64; 4]]>),
}
}

ink_core::saved! {
#[derive(Clone)]
pub struct Body {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub of: Option<String>,
    pub shape: NodeId,
    pub attrs: Attrs,
    pub frames: Vec<(String, Xf)>,
    pub ports: Arc<Ports>,
    pub marks: Vec<(String, NodeId, NodeId)>,
    /// In bend-mark order, empty unless the flat and marks share a named std sheet.
    pub flat_bends: Vec<FlatBend>,
    /// A folded solid can be known even when its inline sheet has no retained value.
    pub folded: bool,
    /// Evaluated std sheet shared by its flat and folded bodies.
    pub(crate) sheet: Option<Arc<Vec<Value>>>,
    pub(crate) sheet_outline: Option<SheetOutline>,
    pub file: Arc<str>,
    pub(crate) scope: Scope,
}
}

impl Body {
    pub fn scope(&self) -> Scope {
        self.scope
    }
}

pub type Attrs = Arc<Vec<(String, Value)>>;

ink_core::saved! {
#[derive(Clone)]
pub struct Instance {
    pub name: String,
    pub child: String,
    pub at: Xf,
    pub joint: Option<Joint>,
    /// What WHERE rests on: the instances whose placement the frame it gives was made from.
    pub on: Vec<Rest>,
    /// Every instance of this assembly whose placement WHERE read, as a frame or numbers taken from one, used or not.
    pub reads: Vec<String>,
    pub met: Option<String>,
    /// Where WHERE is a frame another part has, `(frame-of PATH FRAME)`: that part's path from here, and the frame or PORT/PIN.
    pub seat: Option<(String, String)>,
    pub facts: Vec<Stated>,
}
}

impl Instance {
    /// One by its name and what it is of, at a place that rests on no other.
    pub(crate) fn of(name: String, child: String, at: Xf) -> Instance {
        Instance { name, child, at, joint: None, on: Vec::new(), reads: Vec::new(), met: None, seat: None, facts: Vec::new() }
    }
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Stated {
    pub what: String,
    pub under: Vec<String>,
    pub frame: Option<String>,
    pub value: NodeId,
    pub unit: Option<&'static str>,
    pub file: Arc<str>,
    pub line: u32,
}
}

#[derive(Clone, Debug)]
pub struct Formula {
    pub what: String,
    pub reads: Vec<(String, usize, &'static str)>,
    pub value: NodeId,
    pub unit: Option<&'static str>,
    pub only: Option<(NodeId, String)>,
    /// Why nothing is proven by it: what chose it has no value.
    pub unfounded: Option<String>,
    pub file: Arc<str>,
    pub line: u32,
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Require {
    pub name: String,
    pub within: Option<String>,
    pub excluding: Vec<String>,
    pub wired: Option<crate::wiring::Asked>,
    pub file: Arc<str>,
    pub line: u32,
}
}

ink_core::saved! {
#[derive(Clone)]
pub struct Joint {
    pub turn: bool,
    pub axis: usize,
    pub anchor: Xf,
    pub below: Xf,
    pub motion: Xf,
    pub drive: NodeId,
    pub text: String,
    pub limits: Option<(NodeId, NodeId)>,
    pub speed_limits: Option<(NodeId, NodeId)>,
    pub clauses: Vec<OwnedClause>,
}
}

impl Joint {
    pub fn clause<T: std::any::Any>(&self, head: &str) -> Option<&T> {
        self.clauses.iter().find(|c| c.head == head).and_then(|c| c.kept.downcast_ref::<T>())
    }
}

ink_core::saved! {
#[derive(Clone)]
pub struct Assembly {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub of: Option<String>,
    pub instances: Vec<Instance>,
    pub(crate) coordinate_inputs: Vec<NodeId>,
    pub frames: Vec<(String, Xf)>,
    pub ports: Arc<Ports>,
    pub wirings: Vec<Arc<crate::wiring::Wiring>>,
    pub(crate) free_wires: Vec<crate::wiring::FreeGroup>,
    /// It has a wiring whose wires were not laid: the design places it nowhere (`Doc::leaves_unlaid`).
    pub unlaid: bool,
    /// Each frame's name, the instances its F read (`Instance::reads`), the frame of the one instance it was read from
    /// where F is just that `frame-of`, and the instances it rests on (`Instance::on`).
    pub frame_on: Vec<(String, Vec<String>, Option<u32>, Arc<[Rest]>)>,
    pub(crate) mixed_frames: Vec<String>,
    /// Instances whose WHERE combines an instance frame with outer coordinates.
    pub mixed_placements: std::collections::HashSet<String>,
    /// A body argument can carry an assembly coordinate even at its zero pose.
    pub variable_bodies: std::collections::HashSet<String>,
    pub file: Arc<str>,
    pub relations: Vec<Relation>,
    pub clauses: Vec<OwnedClause>,
    pub mass: Option<AssemblyMass>,
    pub(crate) scope: Scope,
    /// The cable chain it is, where a `(drive NAME (cable-chain ...) ...)` made it.
    pub chain: Option<Arc<CableChain>>,
}
}

ink_core::saved! {
/// A cable chain as its drive solved it: what a wire laid in it reads. Its path is `Doc::chain_path`'s.
#[derive(Clone, Debug)]
pub struct CableChain {
    /// std's cable-chain-course, told from its last clamp where `from_last`.
    pub(crate) course: Value,
    pub(crate) from_last: bool,
    pub links: usize,
    pub pitch: f64,
    /// The least radius its hinges' line bends to, and the radius it has, mm.
    pub radius: NodeId,
    pub(crate) bend: NodeId,
    /// How far the length of its smooth line is over that of its links, over pi: the radius it bends at as the model
    /// loads, less what its links make of that in straight lines.
    pub(crate) over: f64,
    /// The radii it bends at in the motion, from and to (as the model loads, where the motion gives none), mm.
    pub(crate) bends: [f64; 2],
    /// The hinge at each clamp, in the design's assembly, and the part there that it is on.
    pub(crate) clamps: [Xf; 2],
    pub(crate) parts: [String; 2],
    /// There, for good: the way both ends leave, from the first clamp's run to the last's, and along the pins, the third
    /// square to the two: along it `w` is counted.
    pub(crate) axes: [[f64; 3]; 3],
    /// And those two hinges in the chain's own assembly, turned as the axes are.
    pub(crate) hinges: [Xf; 2],
    /// Where all of it but the end link there ever is, seen from each clamp's hinge: boxes, each from and to along the way it leaves
    /// there, toward the other run, and along the pins. None where the motion gives no bound.
    pub(crate) swept: Option<[Vec<[[f64; 2]; 3]>; 2]>,
    /// Where the end link at each clamp is, seen the same way.
    pub(crate) end_links: [[[f64; 2]; 3]; 2],
    /// Each kind of link, about its middle: x along it, y to the inside of the bend. And where in it that is.
    pub(crate) shapes: Vec<NodeId>,
    pub(crate) middles: Vec<Xf>,
    /// The tightest round its hinges' line goes in the motion, mm: the bend, or the one it starts to climb by. And how far
    /// aside of each other, along its pins, its clamps are at most.
    pub(crate) tightest: f64,
    pub(crate) aside: f64,
    /// The room inside a link, mm, where its maker says: between its sides, and from its hinges' line to the wall toward
    /// the bend's centre and to the one away from it. And the largest cable it takes.
    pub width: Option<f64>,
    pub inside: Option<f64>,
    pub outside: Option<f64>,
    pub cable: Option<f64>,
    /// The rooms every one of its links leaves: one, or those its dividers and shelves part that into.
    pub lanes: Vec<ChainRoom>,
}
}

ink_core::saved! {
/// A room for wires in a chain: across it, to the right as it leaves its first clamp with the inside of its bend up, and from
/// its hinges' line, over 0 toward the inside. A wire is in it at every pose where its place `(h, w)` is its radius off each side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainRoom {
    pub left: f64,
    pub right: f64,
    pub low: f64,
    pub high: f64,
}
}

impl CableChain {
    /// The link at each of its clamps, as it is named.
    pub(crate) fn end_link(&self, clamp: usize) -> String {
        format!("link-{}", if clamp == 0 { 0 } else { self.links - 1 })
    }

    /// The rooms for wires in it, by the line of its hinges bent as they bend: less than its links leave, for a link is
    /// straight. None where its maker does not say what they leave.
    ///
    /// Round a bend of radius r a link of pitch p is a chord, `middle` = sqrt(r^2 - p^2 / 4) from the bend's centre. What
    /// lies round it on a radius is in the middle of the link furthest out, r - `middle` further than where it lies on the
    /// straight, and at the hinges furthest in: on radius s it is there `middle` - sqrt(s^2 - p^2 / 4) from the hinges' line.
    /// Then what a link on its way into the bend is drawn off its hinges, and what one length at every pose moves the bend along.
    pub fn rooms(&self) -> Option<Vec<ChainRoom>> {
        let (half, r) = (0.5 * self.pitch, self.tightest);
        let over = |r: f64| r - half / (half / r).asin();
        let middle = (r * r - half * half).max(0.0).sqrt();
        let moved = self.bends.iter().map(|b| (over(*b) - self.over).abs()).fold(0.0, f64::max);
        let off = self.pitch.powi(2) / (180.0 * r) + 0.5 * std::f64::consts::PI * moved;
        let room = |l: &ChainRoom| ChainRoom { low: l.low + r - middle + off, high: r - (middle - l.high).max(0.0).hypot(half) - off, ..*l };
        (!self.lanes.is_empty()).then(|| self.lanes.iter().map(room).collect())
    }
}

impl Assembly {
    pub fn scope(&self) -> Scope {
        self.scope
    }
}

#[derive(Clone, Debug)]
pub struct OwnedClause {
    pub package: &'static str,
    pub head: &'static str,
    pub kept: Arc<dyn std::any::Any + Send + Sync>,
    pub reads: Reads,
    pub file: Arc<str>,
    pub scope: Scope,
    pub line: u32,
}

impl Save for OwnedClause {
    fn save(&self, w: &mut Saver) {
        let OwnedClause { package, head, kept, reads, file, scope, line } = self;
        ink_core::saved!(to w; package, head, reads, file, scope, line);
        w.share(kept, |k, w| Kept::save(k, w));
    }
    fn load(r: &mut Loader) -> Option<OwnedClause> {
        let ((package, head, reads), (file, scope, line)) = Save::load(r)?;
        let kept = r.share(|r| match Kept::load(r)? {
            KeptAs::Clause(kept) => Some(kept),
            KeptAs::Form(_) => None,
        })?;
        Some(OwnedClause { package, head, kept, reads, file, scope, line })
    }
}

pub struct PlacedClause {
    pub path: String,
    pub at: Xf,
    pub clause: OwnedClause,
}

ink_core::saved! {
#[derive(Clone)]
pub struct AssemblyMass {
    pub mass: NodeId,
    pub density: Option<NodeId>,
}
}

ink_core::saved! {
#[derive(Clone)]
pub struct Relation {
    pub a: String,
    pub b: String,
    pub zone: Option<Zone>,
    pub kind: Option<Arc<Kind>>,
}
}

ink_core::saved! {
#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub a: NodeId,
    pub b: Option<NodeId>,
}
}

ink_core::saved! {
pub struct Kind {
    pub name: String,
    pub skipped: Option<String>,
    /// Of two that clash all the same, what to change, where that is known.
    pub mend: Option<String>,
    pub claims: Vec<String>,
    pub data: Vec<(String, Value)>,
    pub clauses: Vec<OwnedClause>,
    pub site: String,
    /// Whether two parts lie in each other's way under it is not asked: `skipped` says what is not, and why. The kernel
    /// alone says so, of what it made and places itself (a cable chain's links).
    pub(crate) unasked: bool,
    /// A wiring made it, of a wire and what that goes into or on as. An author's own, on a wire too, is said on purpose.
    pub wiring: bool,
}
}

pub struct PlacedRelation {
    pub a: String,
    pub b: String,
    pub zone: Option<NodeId>,
    pub local: Option<Zone>,
    pub kind: Option<Arc<Kind>>,
    pub at: Xf,
}

pub struct Target {
    pub path: String,
    pub def: String,
    pub file: Arc<str>,
    pub at: Xf,
    pub above: Vec<(String, String, Xf)>,
}

pub(crate) const INSTANCE: &str = "(instance NAME CHILD WHERE [CFRAME] [MOTION] [(limits LO HI [(accuracy x)])] [(speed-limits LO HI [(accuracy x)])] \
    [(swap INSTANCE CHILD) ...] [CLAUSE ...]): CHILD a body or assembly, or (CHILD ARG ...) to pass its arguments; WHERE a frame in this assembly's \
    coordinates, e.g. (at (move 0 0 5)) or (frame-of b top); CFRAME the name of a frame CHILD declares, met face to face with \
    WHERE; MOTION (turn AXIS deg) or (slide AXIS mm), AXIS x, y or z of WHERE; limits bound the motion's value, speed limits \
    its rate (deg/s or mm/s, t in seconds); (accuracy x), how far past them the claim allows, in their units; (swap INSTANCE CHILD) \
    places the assembly with its instance INSTANCE made CHILD instead; CLAUSE a package's joint clause";

#[derive(Clone)]
pub(crate) struct Building {
    pub(crate) asm: Assembly,
    /// A written name starts with no index. Placing it (or a generated instance)
    /// records its slot in this assembly, in the order the clauses ran.
    pub(crate) instance_names: std::collections::HashMap<String, Option<usize>>,
    pub(crate) passed: Option<(Arc<str>, u32, Scope)>,
    pub(crate) mass: Vec<(String, Value, Sexp)>,
    pub(crate) read: Vec<String>,
    /// The instances of this build its placement swaps for another child, each taken as it is placed.
    pub(crate) swaps: Vec<Swap>,
    /// `(part NAME PATH)` of the wiring being read.
    pub(crate) short: Vec<(String, String)>,
    /// What the drive being made reads of an allowance, by which nothing it makes or claims is settled (`Doc::drive_unsettled`).
    pub(crate) unsettled: Option<NodeId>,
}

/// `(swap INSTANCE CHILD)` on an instance of an assembly: its instance `which` is `child` instead.
#[derive(Clone)]
pub(crate) struct Swap {
    pub(crate) which: String,
    pub(crate) child: String,
    pub(crate) at: Sexp,
}

pub(crate) const SWAP: &str = "(swap INSTANCE CHILD): on an instance of an assembly, its instance INSTANCE is CHILD instead (a body or assembly, or \
    (CHILD ARG ...)), placed and moving as INSTANCE is, its frames read from CHILD";

ink_core::saved! {
pub struct ArgDef {
    pub params: Vec<(String, Sexp)>,
    pub clauses: Vec<Sexp>,
    pub file: Arc<str>,
    pub scope: Scope,
}
}

ink_core::saved! {
#[derive(Clone)]
pub enum Claim {
    Empty(NodeId),
    Print(PrintRegion),
    Disjoint(NodeId, NodeId),
    Subset(NodeId, NodeId),
    Range(NodeId, NodeId),
    Overlaps(NodeId, NodeId),
    Touches(NodeId, NodeId),
    Point { f: NodeId, at: [NodeId; 3], inside: bool },
    Clearance(NodeId, NodeId, f64),
    Metric { metric: FormMetric, cmp: Cmp, value: f64, excluding: Vec<&'static str> },
    Value(NodeId, Cmp, f64),
    Integral { parts: Vec<(NodeId, Vec<NodeId>)>, frames: Vec<Option<Placed>>, cmp: Cmp, bound: f64 },
    Mean { parts: Vec<(NodeId, NodeId, Vec<NodeId>)>, frames: Vec<Option<Placed>>, cmp: Cmp, bound: f64 },
}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accuracy {
    Length,
    Value,
    Exact,
}

impl Claim {
    /// The number it is compared with, of a claim that is.
    pub(crate) fn limit_mut(&mut self) -> Option<&mut f64> {
        match self {
            Claim::Clearance(_, _, x) | Claim::Metric { value: x, .. } | Claim::Value(_, _, x) | Claim::Integral { bound: x, .. } | Claim::Mean { bound: x, .. } => Some(x),
            _ => None,
        }
    }

    pub fn accuracy(&self) -> Accuracy {
        match self {
            Claim::Empty(_) | Claim::Print(_) | Claim::Disjoint(..) | Claim::Subset(..) | Claim::Clearance(..) | Claim::Overlaps(..) | Claim::Touches(..) => Accuracy::Length,
            Claim::Value(..) | Claim::Integral { .. } | Claim::Mean { .. } | Claim::Metric { .. } => Accuracy::Value,
            Claim::Point { .. } | Claim::Range(..) => Accuracy::Exact,
        }
    }

    pub fn accuracy_is_length(&self) -> bool {
        self.accuracy() == Accuracy::Length
    }

    pub fn fields(&self) -> Vec<NodeId> {
        match self {
            Claim::Empty(f) | Claim::Range(f, _) | Claim::Value(f, ..) => vec![*f],
            Claim::Print(p) => p.nodes(),
            Claim::Clearance(p, q, _) | Claim::Disjoint(p, q) | Claim::Subset(p, q) | Claim::Overlaps(p, q) | Claim::Touches(p, q) => vec![*p, *q],
            Claim::Point { f, at, .. } => std::iter::once(*f).chain(at.iter().copied()).collect(),
            Claim::Integral { parts, frames, .. } => parts.iter().flat_map(|(s, gs)| std::iter::once(*s).chain(gs.iter().copied())).chain(placed_fields(frames)).collect(),
            Claim::Mean { parts, frames, .. } => parts.iter().flat_map(|(s, w, hs)| [*s, *w].into_iter().chain(hs.iter().copied())).chain(placed_fields(frames)).collect(),
            Claim::Metric { metric, .. } => metric.shape.into_iter().collect(),
        }
    }
}

fn placed_fields(frames: &[Option<Placed>]) -> impl Iterator<Item = NodeId> + '_ {
    frames.iter().flatten().flat_map(|f| std::iter::once(f.shape).chain(f.at.r.into_iter().flatten()).chain(f.at.t))
}

ink_core::saved! {
#[derive(Clone)]
pub struct AssertDef {
    pub name: String,
    pub claim: Claim,
    pub text: String,
    pub bound: Option<NodeId>,
    pub res: Option<f64>,
    pub accuracy: Option<f64>,
    pub quantity: Option<Quantity>,
    pub file: Arc<str>,
    pub scope: Scope,
    pub line: u32,
    pub terms: Vec<(String, NodeId)>,
    pub fixed: Vec<usize>,
}
}

#[derive(Clone)]
pub struct Item {
    pub label: String,
    pub shape: NodeId,
    pub attrs: Attrs,
    pub instance: Option<(String, Xf)>,
    pub links: Vec<Link>,
}

/// ```
/// fn placed(at: ink_lang::Xf) -> ink_lang::Link {
///     ink_lang::Link { path: "root/part".into(), at, joint: None, on: Vec::new(), reads: Vec::new() }
/// }
/// fn path(l: ink_lang::Link) -> String {
///     let ink_lang::Link { path, at: _, joint: _, on: _, reads: _ } = l;
///     path
/// }
/// let _ = (placed, path);
/// ```
#[derive(Clone)]
pub struct Link {
    pub path: String,
    pub at: Xf,
    pub joint: Option<Joint>,
    /// `Instance::on`: what it rests on, relative to the instance's own assembly.
    pub on: Vec<Rest>,
    /// `Instance::reads`: what its placement depends on.
    pub reads: Vec<String>,
}
