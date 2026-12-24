use crate::ext::{FormMetric, Reads};
use crate::graph::NodeId;
use crate::sexp::Sexp;
use crate::{PrintRegion, Quantity, Rest, Scope, Value};
use std::sync::Arc;

pub use ink_kernel::ranged::Cmp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Xf {
    pub r: [[NodeId; 3]; 3],
    pub t: [NodeId; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub shape: NodeId,
    pub at: Xf,
}

/// One bend on a flat pattern. The moving side is where its mark field is
/// positive. Positive angles turn towards the flat's top face.
#[derive(Clone, Copy)]
pub struct FlatBend {
    pub angle_deg: NodeId,
    pub inside_radius: NodeId,
}

#[derive(Clone)]
pub struct Body {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub of: Option<String>,
    pub shape: NodeId,
    pub attrs: Attrs,
    pub frames: Vec<(String, Xf)>,
    pub marks: Vec<(String, NodeId, NodeId)>,
    /// In bend-mark order, empty unless the flat and marks share a named std sheet.
    pub flat_bends: Vec<FlatBend>,
    /// A folded solid can be known even when its inline sheet has no retained value.
    pub folded: bool,
    /// Evaluated std sheet shared by its flat and folded bodies.
    pub(crate) sheet: Option<Arc<Vec<Value>>>,
    pub(crate) sheet_outline: Option<Arc<[[f64; 2]]>>,
    pub file: Arc<str>,
    pub(crate) scope: Scope,
}

impl Body {
    pub fn scope(&self) -> Scope {
        self.scope
    }
}

pub type Attrs = Arc<Vec<(String, Value)>>;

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
    pub facts: Vec<Stated>,
}

impl Instance {
    /// One by its name and what it is of, at a place that rests on no other.
    pub(crate) fn of(name: String, child: String, at: Xf) -> Instance {
        Instance { name, child, at, joint: None, on: Vec::new(), reads: Vec::new(), met: None, facts: Vec::new() }
    }
}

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

#[derive(Clone, Debug)]
pub struct Formula {
    pub what: String,
    pub reads: Vec<(String, usize, &'static str)>,
    pub value: NodeId,
    pub unit: Option<&'static str>,
    pub only: Option<(NodeId, String)>,
    pub file: Arc<str>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Require {
    pub name: String,
    pub within: Option<String>,
    pub excluding: Vec<String>,
    pub file: Arc<str>,
    pub line: u32,
}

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

impl Joint {
    pub fn clause<T: std::any::Any>(&self, head: &str) -> Option<&T> {
        self.clauses.iter().find(|c| c.head == head).and_then(|c| c.kept.downcast_ref::<T>())
    }
}

#[derive(Clone)]
pub struct Assembly {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub of: Option<String>,
    pub instances: Vec<Instance>,
    pub(crate) coordinate_inputs: Vec<NodeId>,
    pub frames: Vec<(String, Xf)>,
    /// Each frame's name, the instances its F read (`Instance::reads`), the frame of the one instance it was read from
    /// where F is just that `frame-of`, and the instances it rests on (`Instance::on`).
    pub frame_on: Vec<(String, Vec<String>, Option<u32>, Arc<[Rest]>)>,
    pub(crate) mixed_frames: Vec<String>,
    /// Instances whose WHERE combines an instance frame with outer coordinates.
    pub mixed_placements: std::collections::HashSet<String>,
    pub file: Arc<str>,
    pub relations: Vec<Relation>,
    pub clauses: Vec<OwnedClause>,
    pub mass: Option<AssemblyMass>,
    pub(crate) scope: Scope,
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

pub struct PlacedClause {
    pub path: String,
    pub at: Xf,
    pub clause: OwnedClause,
}

#[derive(Clone)]
pub struct AssemblyMass {
    pub mass: NodeId,
    pub density: Option<NodeId>,
}

#[derive(Clone)]
pub struct Relation {
    pub a: String,
    pub b: String,
    pub zone: Option<Zone>,
    pub kind: Option<Arc<Kind>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub a: NodeId,
    pub b: Option<NodeId>,
}

pub struct Kind {
    pub name: String,
    pub skipped: Option<String>,
    pub claims: Vec<String>,
    pub data: Vec<(String, Value)>,
    pub clauses: Vec<OwnedClause>,
    pub site: String,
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
    pub(crate) later: Vec<String>,
    pub(crate) passed: Option<(Arc<str>, u32, Scope)>,
    pub(crate) mass: Vec<(String, Value, Sexp)>,
    pub(crate) read: Vec<String>,
    /// The instances of this build its placement swaps for another child, each taken as it is placed.
    pub(crate) swaps: Vec<Swap>,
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

pub struct ArgDef {
    pub params: Vec<(String, Sexp)>,
    pub clauses: Vec<Sexp>,
    pub file: Arc<str>,
    pub scope: Scope,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accuracy {
    Length,
    Value,
    Exact,
}

impl Claim {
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
