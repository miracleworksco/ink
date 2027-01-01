//! Node ids are topologically ordered: every node's children have smaller ids.

mod build;
mod differentiate;
mod exact;
mod fingerprint;
mod graft;
mod grid;
mod index;
mod motion;
mod node;
mod rewrite;
mod save;
mod scalar;
mod shapes;
mod steps;
mod traverse;

#[cfg(test)]
mod tests;

pub use differentiate::ALONG_PARAM;
pub use fingerprint::{Fingerprint, mix64};
pub use motion::{DriveRead, MotionRead, OffsetRead};
pub use node::{BinOp, Node, NodeId, UnOp, Var};
pub use scalar::{
    atan2_f64, bin_f64, dbin, defined, div_f64, dun, dwave, emax_f64, exact_bin, exact_un, ln_f64, lost, pow_f64, un_f64, undefined_bin, undefined_bin_over, undefined_un,
    undefined_un_over, wild,
};

/// `Graph::flags`.
const EXACT: u8 = 1;
const REAL: u8 = 2;
const OWNED: u8 = 4;
const ALIAS: u8 = 8;
/// A constant, a param, or arithmetic on them alone: known without x, y, z or t.
const FIXED: u8 = 16;
/// While `strict`, a number with an operation that has no result keeps its form,
/// so what reads it can ask (`may_lack_a_result`).
const PARTIAL: u8 = 32;
/// No fold or identity drops a marker: 0 times it and it less itself keep their
/// form.
const MARKED: u8 = 64;
/// An operation read as a number (`Graph::read_as_numbers`): a root of a negative
/// and arithmetic on infinity have no result there, where in a field they are 0.
const NUMBER: u8 = 128;

/// `Graph::var_mask`.
const VAR_X: u8 = 1;
const VAR_Y: u8 = 2;
const VAR_Z: u8 = 4;
const VAR_T: u8 = 8;
const VAR_PARAM: u8 = 16;
/// Not a variable: a constant kept apart from the same float written otherwise (`beside`).
const WRITTEN: u8 = 64;
const VAR_SPATIAL: u8 = VAR_X | VAR_Y | VAR_Z;
/// A node pushed past `intern` (`nodes` is public): what it reads is found by walking.
const VAR_UNKNOWN: u8 = 128;

fn var_bit(v: Var) -> u8 {
    match v {
        Var::X => VAR_X,
        Var::Y => VAR_Y,
        Var::Z => VAR_Z,
        Var::T => VAR_T,
        Var::Param(_) => VAR_PARAM,
    }
}
// These maps index graph-owned keys and traversals sort ids before rebuilding:
// hashing changes neither.
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// Cached `NodeId`s for the hottest leaf nodes (`0.0`, `1.0`, `-1.0`, `X`, `Y`, `Z`, `T`).
#[derive(Clone, Copy)]
pub(super) struct Quick(pub(super) [NodeId; 7]);

impl Default for Quick {
    fn default() -> Self {
        Self([u32::MAX; 7])
    }
}

#[derive(Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    index: index::NodeIndex,
    quick: Quick,
    /// The exact constants (`exact_number`), by their bits.
    exact_index: HashMap<u64, NodeId>,
    /// The real constants (`intern_real_constant`), by their key.
    inexact_index: HashMap<u64, NodeId>,
    domains: motion::Domains,
    /// A hash of each node's expression (not its place, nor its names), ordering
    /// commutative operands: one form however the graph was built.
    shapes: shapes::Shapes,
    markers: HashSet<u32>,
    /// A zero-length segment's 0 / 0 times its length is discarded: a shape's rule,
    /// kept only while strict.
    pub strict: bool,
    constructions: HashMap<NodeId, Node>,
    pub tag_names: Vec<String>,
    tag_index: HashMap<String, u32>,
    pub param_names: Vec<String>,
    pub opaque: Vec<u32>,
    pub grids: Vec<std::sync::Arc<crate::grid::GridData>>,
    pub paths: Vec<Vec<u8>>,
    path_index: HashMap<Vec<u8>, u32>,
    read_forms: HashMap<(u32, u32), NodeId>,
    pub corners: Vec<(NodeId, NodeId)>,
    corner_index: HashMap<(NodeId, NodeId), u32>,
    wild: std::sync::atomic::AtomicU64,
    /// Times a fold dropped a number that may have no result, as `strict` would not (`hides`).
    dropped: std::sync::atomic::AtomicU64,
    /// Per node: `EXACT` (kept apart from the same number written, so a fold of one
    /// is exact or a band, never a rounding), `REAL` (in `reals`), `OWNED` (`own`),
    /// `ALIAS` (in `domains.original`), and `FIXED`, `PARTIAL`, `MARKED` and `NUMBER`.
    flags: Vec<u8>,
    /// Each such constant is a node of its own, never shared with the same float
    /// made otherwise.
    reals: HashMap<NodeId, exact::RealConstant>,
    /// Of a float in a number that reads t, the number written that it took the place of (`stands_for`).
    stood_for: HashMap<NodeId, crate::exact::Exact>,
    /// Each of those kept apart from the float's own node (`beside`), by its float's bits and what it is (`written_as`).
    written: HashMap<(u64, i128, i128), NodeId>,
    /// Times a node already made was owned (`own`) or first read as a number
    /// (`read_as_numbers`): the only changes to a made node, so with `strict`, the
    /// rules a rewrite folds by (`rules`).
    owned_late: u32,
    /// Per node, the variables its value or bounds read (`depends_on`): `VAR_X`, `VAR_Y`,
    /// `VAR_Z`, `VAR_T`, and `VAR_PARAM` for any param.
    var_mask: Vec<u8>,
    /// Each `subst` done, with the rules it was done under.
    substs: HashMap<(NodeId, Vec<(Var, NodeId)>), (NodeId, (bool, u32))>,
}

// Field by field (it holds atomics), so a field added is a field copied.
impl Clone for Graph {
    fn clone(&self) -> Graph {
        let copy = || Graph {
            nodes: Vec::new(),
            index: Default::default(),
            quick: self.quick,
            exact_index: self.exact_index.clone(),
            inexact_index: self.inexact_index.clone(),
            domains: self.domains.clone(),
            shapes: self.shapes.clone(),
            markers: self.markers.clone(),
            strict: self.strict,
            constructions: self.constructions.clone(),
            tag_names: self.tag_names.clone(),
            tag_index: self.tag_index.clone(),
            param_names: self.param_names.clone(),
            opaque: self.opaque.clone(),
            grids: self.grids.clone(),
            paths: self.paths.clone(),
            path_index: self.path_index.clone(),
            read_forms: self.read_forms.clone(),
            corners: self.corners.clone(),
            corner_index: self.corner_index.clone(),
            wild: std::sync::atomic::AtomicU64::new(self.wild.load(std::sync::atomic::Ordering::Relaxed)),
            dropped: std::sync::atomic::AtomicU64::new(self.dropped()),
            flags: self.flags.clone(),
            reals: self.reals.clone(),
            stood_for: self.stood_for.clone(),
            written: self.written.clone(),
            owned_late: self.owned_late,
            var_mask: self.var_mask.clone(),
            substs: self.substs.clone(),
        };
        if self.nodes.len() < 100_000 {
            return Graph { nodes: self.nodes.clone(), index: self.index.clone(), ..copy() };
        }
        // Copy the two halves of the flat node array beside the index. A copy can
        // hold a warm document lock, so don't borrow a reentrant rayon worker.
        let mut nodes = Box::<[Node]>::new_uninit_slice(self.nodes.len());
        let mut graph = std::thread::scope(|scope| {
            let (a, b) = self.nodes.split_at(self.nodes.len() / 2);
            let (left, right) = nodes.split_at_mut(a.len());
            scope.spawn(move || left.write_copy_of_slice(a));
            scope.spawn(move || right.write_copy_of_slice(b));
            let index = scope.spawn(|| self.index.clone());
            let mut graph = copy();
            graph.index = index.join().unwrap();
            graph
        });
        // SAFETY: both halves were written in full before the scope returned.
        graph.nodes = unsafe { nodes.assume_init() }.into_vec();
        graph
    }
}
