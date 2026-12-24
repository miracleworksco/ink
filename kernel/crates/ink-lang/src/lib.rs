use ink_core::{V3, eval, graph, tape};
mod error;
pub use error::{InkError, Open, Refused};
use ink_kernel::{cache, mesh, query};
pub use units::Quantity;

mod grid {
    pub use ink_core::grid::*;
    pub use ink_io::stl::{MeshDistance, read_stl};
}

use crate::eval::{Ctx, eval_point};
use crate::graph::{BinOp, Graph, NodeId, UnOp, Var};
use crate::sexp::{SK, Sexp, parse};
use crate::tape::Tape;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub mod answer;
mod assert;
mod author;
pub mod brake;
mod build;
mod carried;
pub mod check;
pub mod claims;
pub mod command;
pub mod construction;
pub mod cost;
mod estimate;
mod expr;
mod ext;
pub mod family;
pub mod follow;
mod font;
mod frame;
mod inexact;
pub mod interfere;
mod lists;
mod load;
pub mod look;
mod lookup;
pub mod loose;
mod magnitude;
pub use magnitude::Magnitude;
pub mod materials;
mod model;
pub mod motion;
pub mod pairs;
mod params;
mod place;
mod profile;
pub use profile::{PolygonLevel, arc_polygon_level};
pub use services::route::ahead::HoldAhead;
mod drawing;
mod rates;
mod reach;
mod reader;
mod records;
mod results;
mod said;
mod services;
pub mod sexp;
mod targets;
pub mod threads;
mod top;
mod transform;
pub mod units;
mod v2;
pub mod validity;
mod value;
pub mod view;
mod warm;
mod words;
pub use units::Given;
pub use warm::forget_warm;

pub use self::build::FoldedSheet;
pub use self::construction::{
    AssemblyConstruction, Axis, BlendBoolean, BodyConstruction, CablePiece, CableSection, DocConstruction, ExtrudeEndTreatment, FrameConstruction, InstanceConstruction, Mat4,
    MaterialInfo, MetricThreadInfo, PlacedFrameConstruction, PolygonDraft, PolygonVertex, Profile2D, ShapeNode, SweepKind, ThreadAnnotation,
};
pub use self::ext::*;
pub use self::follow::Follow;
pub use self::inexact::*;
use self::load::{canonical, index_read, not_read, sibling};
pub use self::load::{
    catalog_above, catalog_server, catalog_server_asked_for, clean_path, count_ink_files_bounded, default_catalog_dirs, import_dirs, import_dirs_for, import_path, imports_rest_on,
    installed_import_dirs, is_kept_catalog, read_file, search_catalog_server, shown, strip_verbatim_str,
};
pub use self::model::{
    Accuracy, ArgDef, Assembly, AssemblyMass, AssertDef, Attrs, Body, Claim, Cmp, FlatBend, Formula, Instance, Item, Joint, Kind, Link, OwnedClause, Placed, PlacedClause,
    PlacedRelation, Relation, Require, Stated, Target, Xf, Zone,
};
use self::model::{Building, INSTANCE, SWAP, Swap};
pub use self::reach::{Reach, axis_box, plane_reach, reach_in, reach_of};
pub use self::reader::*;
pub use self::results::sampled_result;
use self::value::{Binding, BoundName, ImportValue, SourceFile, TolEnd, rests_both, said, turn_sin_cos, value_carries_depth};
pub use self::value::{BridgeRegion, Callable, Closure, Data, FnDef, Param, PrintRegion, Refusal, RelationValue, Rest, Scope, TextParam, Value, unnamed_range};
use self::words::{
    BUILTINS, BY_NAME, Builtin, CAD_WORDS, COMPARISONS, CONSTANTS, FORM_FUNCTIONS, SPECIAL, builtin, comment_hint, fn_written_as_def, has_point, in_std, is_comparison,
    is_constant, is_reserved, is_special, misread_hint, near, reserved_hint, std_forms, unknown_function_hint,
};

pub use self::words::{builtin_words, choices, closest};
pub(crate) use ink_core::hash::FxMap;

pub const STD_SRC: &str = include_str!("../../../std/std.ink");

const MAX_CALL_DEPTH: usize = 256;
pub const DEFAULT_DOMAIN: (V3, V3) = ([-500.0; 3], [500.0; 3]);

/// 1/20 000 of the window: 0.05 mm, below what parts are made to.
pub const ACCURACY: f64 = 1.0 / 20_000.0;

/// Which document this is. A copy is another: what the two are made of may part ways.
pub(crate) struct DocId(u64);

impl Default for DocId {
    fn default() -> DocId {
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        DocId(MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Clone for DocId {
    fn clone(&self) -> DocId {
        DocId::default()
    }
}

// Field by field, so every field added to `Doc` is initialized in `Doc::empty` and copied in
// `Doc::clone_with` for the warm-load cache (`warm`).
macro_rules! define_doc {
    ($( $(#[$meta:meta])* $vis:vis $field:ident : $ty:ty ),* $(,)?) => {
        pub struct Doc {
            pub registry: &'static Registry,
            pub g: Graph,
            // Path calls belong to a single evaluation, never to a saved copy of the document.
            path_calls: FxMap<expr::PathCall, Value>,
            pub(crate) route_tapes: FxMap<NodeId, Arc<Tape>>,
            pub(crate) route_fps: (u128, FxMap<NodeId, u128>),
            /// Each wire laid, by the solid it is drawn as: its pieces and its radius.
            pub(crate) route_wires: FxMap<NodeId, (Arc<[ink_route::Piece]>, f64)>,
            expand_forms: usize,
            subst_nodes: usize,
            params_of: std::sync::Mutex<HashMap<Vec<NodeId>, Vec<usize>>>,
            /// Each file's record, shared by the copies the warm cache keeps (`warm`): a file is copied only where one of them changes it (`file_mut`).
            files: Vec<Arc<SourceFile>>,
            $( $(#[$meta])* $vis $field: $ty, )*
        }

        impl Doc {
            fn empty(registry: &'static Registry) -> Doc {
                Doc {
                    registry,
                    g: Graph::new(),
                    path_calls: Default::default(),
                    route_tapes: Default::default(),
                    route_fps: Default::default(),
                    route_wires: Default::default(),
                    expand_forms: 0,
                    subst_nodes: 0,
                    params_of: Default::default(),
                    files: vec![Arc::new(SourceFile::new(Arc::from("std"), "std".into(), None, ".".into()))],
                    $( $field: Default::default(), )*
                }
            }

            /// A copy of this document but its graph, `g` in its place.
            #[allow(clippy::clone_on_copy)]
            fn clone_with(&self, g: Graph) -> Doc {
                Doc {
                    registry: self.registry,
                    g,
                    path_calls: Default::default(),
                    route_tapes: Default::default(),
                    route_fps: Default::default(),
                    route_wires: Default::default(),
                    expand_forms: 0,
                    subst_nodes: 0,
                    params_of: std::sync::Mutex::new(self.params_of.lock().unwrap_or_else(|e| e.into_inner()).clone()),
                    files: self.files.clone(),
                    $( $field: self.$field.clone(), )*
                }
            }
        }
    };
}

define_doc! {
    pub solved: HashMap<u128, Arc<dyn std::any::Any + Send + Sync>>,
    pub params: Vec<Param>,
    pub texts: Vec<TextParam>,
    pub refused: Vec<(TextParam, String, Refusal)>,
    pub cases: Vec<(String, Vec<Given>)>,
    fonts: font::Fonts,
    pub defs: Vec<(String, Value)>,
    // Keyed by binding, since distinct sheets can evaluate to identical fields.
    sheet_defs: FxMap<usize, build::NativeSheet>,
    pub fns: HashMap<String, Arc<FnDef>>,
    pub bodies: Vec<Body>,
    body_index: FxMap<String, usize>,
    pub assemblies: Vec<Assembly>,
    assembly_index: FxMap<String, usize>,
    pub arg_defs: HashMap<String, Arc<ArgDef>>,
    built: FxMap<BuildKey, String>,
    args: Env,
    pub asserts: Vec<AssertDef>,
    pub requires: Vec<Require>,
    claim_declarations: HashMap<String, String>,
    pub ext: Vec<ExtForm>,
    pub solves: Vec<Solve>,
    pub published: Vec<(usize, String)>,
    wanted: HashSet<usize>,
    provided: std::cell::RefCell<HashMap<usize, ext::Provided>>,
    follow: std::cell::RefCell<Option<Arc<follow::Follow>>>,
    pub t_span: Option<(f64, f64)>,
    pub placed: HashMap<NodeId, Placed>,
    /// Candidate local placement by (referenced frame, result). Only a hint: riding checks recomposition.
    frame_offsets: HashMap<(Xf, Xf), Xf>,
    /// Candidate single-step static offset `result -> (parent, local)` for transitive chains.
    frame_steps: HashMap<Xf, (Xf, Xf)>,
    /// Rotation built by axes -> lengths of z and z cross x before normalization.
    axes_lengths: HashMap<[[NodeId; 3]; 3], [NodeId; 2]>,
    pub placed_labels: HashMap<NodeId, String>,
    // Repeated imports in *one* namespace must still diagnose conflicting assignments.
    namespaces: HashMap<(PathBuf, Option<String>), (usize, String)>,
    drawing: Option<drawing::Drawing>,
    std_imported: bool,
    pub set_at: HashMap<usize, (f64, String)>,
    /// Each number param's `(limits lo hi)`, canonical: the values a slider or an override may give it.
    pub param_limits: HashMap<usize, (f64, f64)>,
    /// Where each number param's default is written (`ink check`'s `source`).
    pub param_source: HashMap<usize, ParamSource>,
    /// Each source parsed this load, by its content key (`content_key`).
    parsed: FxMap<u128, Arc<[Sexp]>>,
    load_boxes: FxMap<u128, (Reach, Option<query::Bounds>)>,
    json: HashMap<PathBuf, Data>,
    json_by_loc: HashMap<PathBuf, Data>,
    sources_read: Vec<u128>,
    files_read: Vec<(PathBuf, Option<u128>)>,
    pub solved_params: HashSet<usize>,
    found_from: Vec<(Arc<crate::grid::Source>, Vec<Arc<crate::grid::Source>>)>,
    pub ranged: Vec<(usize, (f64, f64))>,
    pub allowances: Vec<(usize, f64)>,
    pub(crate) id: DocId,
    allowance_next: HashMap<String, usize>,
    typical_seen: std::cell::Cell<(usize, bool)>,
    pub value_bounds: HashMap<(NodeId, u64), NodeId>,
    param_exact: HashMap<usize, Vec<(u64, ink_core::exact::Ratio)>>,
    held: HashMap<(usize, Var), String>,
    rated: Vec<(usize, NodeId, NodeId, NodeId, bool)>,
    unsolved: Option<InkError>,
    unsolved_t: Vec<(usize, InkError)>,
    pub conditions: Vec<Condition>,
    magnitudes: Vec<magnitude::Guard>,
    claim_materials: bool,
    bound: Option<NodeId>,
    pub load_warnings: Vec<String>,
    dropped_limits: HashMap<String, Vec<(String, UncheckedClaim)>>,
    param_said: HashMap<usize, Arc<units::Said>>,
    param_requirements: HashMap<String, units::UnitRequirement>,
    pub checks: Vec<check::Check>,
    checks_seen: HashSet<(u8, Vec<NodeId>)>,
    calls: Vec<(String, Arc<str>, u32)>,
    placed_fields: FxMap<(NodeId, Xf), NodeId>,
    warped: Vec<(NodeId, NodeId)>,
    pub(crate) warps: HashMap<NodeId, (NodeId, [NodeId; 3])>,
    xyz_read: FxMap<NodeId, [bool; 3]>,
    integrand_of: Option<(String, Result<Attrs, &'static str>)>,
    file: Arc<str>,
    scope: Scope,
    running: Vec<u32>,
    origin: FxMap<String, (u32, u32)>,
    depth: usize,
    /// Steps of evaluation until it next asks whether to stop (`spend`).
    until_asked: usize,
    /// What its lists hold, bounded (`counted`).
    lists: lists::Lists,
    inputs: Vec<usize>,
    import_depth: usize,
    overrides: Vec<(String, Given)>,
    baked: std::cell::RefCell<HashSet<usize>>,
    materialized: std::cell::RefCell<HashMap<usize, String>>,
    /// Of the params `materialized`, those only a routed cable's ports and obstacles read: a viewer may sweep one,
    /// as a load that knows it is swept (`Origin::sweep`) has the cable follow it.
    cabled: std::cell::RefCell<HashSet<usize>>,
    covered: Vec<(usize, (f64, f64), String)>,
    load_t: Vec<((f64, f64), String)>,
    undefined_at_load: std::cell::RefCell<Vec<&'static str>>,
    shape_of: FxMap<(Scope, String), NodeId>,
    form_at: String,
    pub(crate) wild_written: Option<(f64, String)>,
    form_name: String,
    building: Option<Building>,
    asm_depth: usize,
    local_assembly: Option<Arc<str>>,
    own_frame: bool,
    source: Option<Origin>,
    coordinates_of: Option<String>,
    states: bool,
    pub state_t: Option<usize>,
    pub coords: Vec<Coord>,
    pub coordinate_params: Vec<(NodeId, usize)>,
    member: Option<family::Member>,
    /// Each flat polygon lowered, by its points, kept while the graph's `rules` hold, and whether it is
    /// exactly the one written (`exact_on_axes`).
    lowered: HashMap<Vec<u64>, (NodeId, (bool, u32), bool)>,
    /// Straight-edged native outlines before profile lowering, for sheet face splitting.
    sheet_polygons: HashMap<NodeId, Arc<[[f64; 2]]>>,
    /// What this load keeps and starts from (`warm`), until its file's forms run.
    warm: Option<warm::Key>,
    /// Names looked up among the loaded file's later definitions (`warm`).
    root_asked: std::cell::RefCell<HashSet<String>>,
    /// The loaded file's top-level forms a kept copy had run (`warm`): 0 for a load from the start.
    resumed: usize,
    /// The loaded file's top-level forms (`warm`).
    root_forms: usize,
    /// A form holds this load's source (`Reader::reloader`): a copy kept would hand it to later loads (`warm`).
    holds_source: bool,
    /// Extra paths the loader consulted when resolving catalog members.
    lookups: Vec<(PathBuf, Option<u128>)>,
    /// Each assembly built where it is defined, by name: the one step a load with coordinates
    /// of one of them (`coordinates_of`) takes otherwise, so a copy kept before it fits that
    /// load too (`warm`).
    defined: Vec<String>,
    /// Opt-in structured shape construction recorder (`None` during ordinary loads for zero overhead).
    pub(crate) construction: Option<Box<construction::Recorder>>,
}

// A large graph is copied on a thread of its own, beside the rest (about half of a large document's copy).
impl Clone for Doc {
    fn clone(&self) -> Doc {
        if self.g.nodes.len() < 100_000 {
            return self.clone_with(self.g.clone());
        }
        let graph = &self.g;
        std::thread::scope(|s| {
            let g = s.spawn(|| graph.clone());
            let mut d = self.clone_with(Graph::new());
            d.g = g.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
            d
        })
    }
}

impl Doc {
    /// File `i`'s record to change: copied first where a kept copy of this load shares it (`files`).
    /// Brings file `i`'s names into the file being read, each under `as_` where it is given,
    /// but where this file names its own.
    fn import_names(&mut self, i: usize, as_: Option<&str>) {
        if let Some(drawing) = &mut self.drawing {
            drawing.imported(self.scope.file, i as u32);
        }
        let named = |n: &String| as_.map_or(n.clone(), |a| format!("{a}.{n}"));
        let (from, me) = (Arc::clone(&self.files[i]), self.scope.file);
        let bindings = &mut self.file_mut(me).bindings;
        bindings.reserve(from.bindings.len());
        for (n, key) in &from.bindings {
            match bindings.entry(named(n)) {
                std::collections::hash_map::Entry::Occupied(own) if own.get().file == me => {}
                std::collections::hash_map::Entry::Occupied(mut o) => _ = o.insert(key.clone()),
                std::collections::hash_map::Entry::Vacant(v) => _ = v.insert(key.clone()),
            }
        }
        for (n, o) in &from.objects {
            let name = named(n);
            if self.files[me as usize].objects.get(&name) != Some(&self.public(&name)) {
                self.file_mut(me).objects.insert(name, o.clone());
            }
        }
    }

    fn file_mut(&mut self, i: u32) -> &mut SourceFile {
        Arc::make_mut(&mut self.files[i as usize])
    }
}

// A document moves between threads: the warm-load cache (`warm`) keeps one for loads on any thread.
const _: fn() = || {
    fn send<T: Send>() {}
    send::<Doc>();
};

/// What a load is for.
#[derive(Clone, Copy, PartialEq)]
enum As {
    Model,
    /// A picture of it (`drawing`).
    Drawing,
    /// A picture until that one is there: wires nobody has settled yet are laid as if nothing were in their way.
    Guess,
}

/// Who is told, and maybe again, that a load has wires to guess: long before it is done.
pub type Guessing = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct Origin {
    src: String,
    name: String,
    path: PathBuf,
    base: PathBuf,
    member: Option<family::Member>,
    import_dirs: Vec<PathBuf>,
    /// The published project it is in, whose files reach only that and the import directories (`load::files`).
    project: Option<Arc<Path>>,
    polygons: Arc<profile::Solved>,
    /// Read from a file (not a string): its loads keep and start from a copy (`warm`).
    from_file: bool,
    read_as: As,
    record_construction: bool,
    /// The param a viewer sweeps with this load.
    sweep: Option<Sweeping>,
    /// Set once nobody waits for this load any more: it stops (`Doc::spend`).
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Told as soon as wires are guessed (`Doc::load_guess`).
    guessing: Option<Guessing>,
    /// The loose wires that settle ahead of the load they are for, while that lasts.
    ahead: Option<Arc<services::route::ahead::Ahead>>,
}

/// A param swept over a range with t held: a load that knows of it has the routed cables the param moves follow
/// it, as they do t, so their shapes read it. They hold over the range alone.
#[derive(Clone, Debug, PartialEq)]
pub struct Sweeping {
    pub name: String,
    pub lo: f64,
    pub hi: f64,
    pub t: f64,
}

#[derive(Clone)]
pub struct Reload {
    registry: &'static Registry,
    origin: Origin,
    pub overrides: Vec<(String, Given)>,
}

impl Reload {
    pub fn with_coordinates(&self, target: &str) -> R<Doc> {
        Doc::load_origin(self.registry, self.origin.clone(), &self.overrides, Some((target.to_string(), false)), false).map_err(|(e, _)| e)
    }

    /// The param swept that it was loaded knowing of.
    pub fn sweep(&self) -> Option<&Sweeping> {
        self.origin.sweep.as_ref()
    }

    /// The same source given `overrides`, knowing the param a viewer sweeps if any.
    pub fn given(&self, overrides: &[(String, Given)], sweep: Option<&Sweeping>) -> R<Doc> {
        let origin = Origin { sweep: sweep.cloned(), read_as: As::Model, ..self.origin.clone() };
        Doc::load_origin(self.registry, origin, overrides, None, false).map_err(|(e, _)| e)
    }

    pub fn with_states(&self, target: &str) -> R<Doc> {
        Doc::load_origin(self.registry, self.origin.clone(), &self.overrides, Some((target.to_string(), true)), false).map_err(|(e, _)| e)
    }
}

#[derive(Clone, Debug)]
pub struct Coord {
    pub name: String,
    pub param: usize,
    pub value: NodeId,
    pub jet: Option<(usize, usize)>,
    pub passed: NodeId,
}

/// Definition, arguments, claim site and resolved replacements.
type BuildKey = (String, u128, Option<(Scope, Option<usize>)>, Vec<(String, String)>);
type Env = Vec<(String, Value)>;
type R<T> = Result<T, InkError>;

#[derive(Clone, Debug)]
pub struct Condition {
    pub len2: NodeId,
    pub what: String,
    pub site: String,
    pub at: InkError,
}

#[cfg(test)]
mod tests;

include!(concat!(env!("OUT_DIR"), "/code.rs"));
