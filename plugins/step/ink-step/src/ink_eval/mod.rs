//! Pure-Rust Class-1 `.ink` S-expression evaluator & SolidCore B-rep replay engine.
//!
//! Evaluates Class-1 analytic Ink constructions directly into SolidCore B-rep bodies and
//! named multi-part assembly trees, plus the exact Class 2 cases (`shell`, offsets, concentric
//! `loft-z`, polyline `sweep`, `tube`; see `class2`) and std's folded sheet metal
//! (`sheet-folded`: planes and cylinders, see `sheet`), honestly refusing the rest and Class 3
//! field-only operations (`gyroid`, `smooth-union`, nonlinear `warp`, `thread-iso` unless
//! `--threads tap-drill|nominal` is set) with structured refusal errors.
//!
//! Offset mode: Ink's `(- f d)`, `offset-shape` and `shell` read `f` at another level, which
//! distributes through min / max / neg. `LEVEL` holds that level while a shape is re-evaluated:
//! leaves build their own level set (`level_leaf`), `subtract` / `neg` read their tools at the
//! negated level, and a named shape is re-derived from the expression it was bound to.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

fn next_solid_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, AtomicOrdering::Relaxed)
}

use cad_values::Region2;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonVal;
use solidcore_ops::Body;
use solidcore_ops::blend::Blend;
use solidcore_ops::boolean::{self, BooleanOp};

use crate::brep_ops::{self as ops, IDENTITY, Mat4};
use crate::class2::{self, Radial};
use crate::kept::{self, KeptBody};
use crate::math::{cross3, dot3, norm3, scale3};
use crate::region::{Field, Outline, Region};
use crate::rounding;
use crate::step_io::{DatumPmi, ProductPmi, ThreadPmi};
use crate::timing;

mod angular;
mod arith;
mod bounds;
mod freeform;
mod involute;
mod sections;
mod skin;
use freeform::Scalar;
mod assembly;
mod author;
mod builtins;
mod catalog;
mod cells;
mod construction;
mod expr;
mod identity;
mod lazy;
mod minmax;
mod module;
mod offset;
mod paths;
mod prebuild;
mod primitives;
mod reads;
mod refusal;
mod ribs;
mod sexpr;
mod shape;
mod shared_walls;
mod sheet;
mod subtract;
mod wire;

pub use self::cells::Stepped;
use self::cells::axis_extent;
pub use self::lazy::Thunk;
pub(crate) use self::minmax::{eval_max, merge_prisms};
pub use self::module::implicit_target;

pub use self::primitives::{NAMED_THREADS, TRAPEZOID};
pub use self::refusal::{Refusal, Site};
pub(crate) use self::sexpr::{SExpr, parse_sexp};
pub(crate) use self::shape::{extrude_profile, profile_2d_bounds};
pub(crate) use self::subtract::{apply_clip_2d, apply_clip_3d};
use self::{arith::*, assembly::*, catalog::*, expr::*, minmax::*, offset::*, shape::*, subtract::*};

/// Refusal category of a definition that failed to evaluate: an error (not a refusal) when an
/// exported shape reads it, and harmless when nothing does.
pub const EVAL_ERROR: &str = "eval-error";

/// A definition that failed, kept as a value so only what reads it fails: a model's unrelated
/// defs, or an imported part's, must not stop the export of another target.
fn poisoned(name: &str, e: EvalError) -> Val {
    match e {
        EvalError::Refused(r) => Val::Opaque(r),
        EvalError::Runtime(msg) => Val::Opaque(Refusal::new(name, EVAL_ERROR, format!("`{name}`: {msg}"), "Fix the definition, or export a --target that does not read it.")),
    }
}

/// The error for exporting an opaque value: a failed definition stays an error.
fn opaque_error(r: Refusal) -> EvalError {
    if r.category == EVAL_ERROR { EvalError::Runtime(r.message) } else { EvalError::Refused(r) }
}

// ============================================================ Ink's std, for helpers not built in

/// Ink's standard library source. A std helper this evaluator does not implement natively
/// (`sync-belt-center-distance`, `acos`, ...) runs from its own Ink definition.
const STD_SRC: &str = include_str!("../../../../../kernel/std/std.ink");

struct StdLib {
    fns: HashMap<String, Rc<Closure>>,
    defs: HashMap<String, SExpr>,
    env: Rc<Env>,
}

thread_local! {
    static STD: Rc<StdLib> = Rc::new(StdLib::load());
}

impl StdLib {
    fn load() -> Self {
        let env = Rc::new(default_env().unwrap_or_default());
        let mut lib = StdLib { fns: HashMap::new(), defs: HashMap::new(), env: Rc::clone(&env) };
        let Ok(forms) = parse_sexp(STD_SRC) else { return lib };
        for f in forms {
            let SExpr::List(items) = f else { continue };
            match items.as_slice() {
                [SExpr::Sym(h), SExpr::Sym(name), SExpr::List(ps), body @ ..] if h == "fn" && !body.is_empty() => {
                    let cl = Closure { name: name.clone(), params: param_names(ps), body: body.to_vec(), env: Rc::clone(&env), source_file: PathBuf::from("std.ink") };
                    lib.fns.insert(name.clone(), Rc::new(cl));
                }
                [SExpr::Sym(h), SExpr::Sym(name), expr] if h == "def" => {
                    lib.defs.insert(name.clone(), expr.clone());
                }
                _ => {}
            }
        }
        lib
    }
}

fn std_lib() -> Rc<StdLib> {
    STD.with(Rc::clone)
}

/// A `fn` / `lambda` parameter list (a trailing `name ...` collects the remaining arguments).
fn param_names(ps: &[SExpr]) -> Vec<String> {
    ps.iter()
        .filter_map(|p| match p {
            SExpr::Sym(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

#[derive(Clone, Debug)]
pub enum EvalError {
    Refused(Refusal),
    Runtime(String),
}

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(r) => write!(f, "{} ({}): {}", r.op, r.category, r.message),
            Self::Runtime(s) => f.write_str(s),
        }
    }
}

// ============================================================ Offset mode (Class 2 adapters)

thread_local! {
    /// The level the shape being evaluated is read at, `f <= LEVEL` (0 outside offset mode).
    static LEVEL: Cell<f64> = const { Cell::new(0.0) };
    /// Inside `offset-shape` / `shell`, where Ink reads maxes of independent-axis terms as emax.
    static EXACT_CTX: Cell<Distance> = const { Cell::new(Skip) };
    /// Evaluating `revolve-z`'s profile: Ink drops a polygon term that bounds only at x < 0.
    static OFF_AXIS: Cell<Rewrite<()>> = const { Cell::new(Skip) };
    /// The builtin just evaluated ran a std helper from its Ink definition (whose own builtins
    /// each answered for the level), not native code.
    static RAN_STD: Cell<bool> = const { Cell::new(false) };
}

/// The level shapes are being read at (`ink_eval`'s offset mode): 0 outside it.
pub fn level() -> f64 {
    LEVEL.with(Cell::get)
}

const OFFSET_ROUTE: &str = "Offset exact-distance leaves only (box, rounded-box, box-bounds, sphere, cylinder-x/y/z, cone-z, torus-z, capsule-z, slab-x/y/z, half-space, tube, and extrusions/revolves of circle-2d, rect-2d, rounded-rect-2d, ring-2d, hexagon-2d and straight-edged polygon profiles, combined by min/max/subtract and rigid placements), or export mesh via `ink mesh`.";

/// A raw polygon level needs a check against the original Ink model before publication.
pub(crate) const POLYGON_LEVEL: &str = "raw-polygon-level";
/// The refusal category of a leaf an offset consumed: empty, which a union and a subtraction's
/// tools do without (a rail's grooves cut from a channel grown past their radius); anything
/// else reading it (a sum, an intersection, a body) refuses.
pub(crate) const OFFSET_GONE: &str = "class-2-offset-gone";
/// Before the path of a `(wiring ...)` in the provenance: its wires are not in the STEP.
pub(crate) const LEFT_OUT: &str = "left-out: ";

/// Whether `v` is a leaf an offset consumed (see `OFFSET_GONE`).
fn is_gone(v: &Val) -> bool {
    matches!(v, Val::Opaque(r) if r.category == OFFSET_GONE)
}

fn offset_refusal(op: &str, why: impl Into<String>) -> Val {
    Val::Opaque(Refusal::new(op, "class-2-offset", why, OFFSET_ROUTE))
}

/// A field that is empty or has no replay at one level can still have a
/// surface at another. Re-read its expression before accepting the refusal.
fn level_dependent(v: &Val) -> bool {
    is_geometry(v)
        || matches!(v, Val::DistPolyline2D { .. } | Val::Full)
        || matches!(v, Val::Opaque(r) if matches!(r.category.as_str(), OFFSET_GONE | "class-2-offset" | "class-2-manual-shell"))
}

/// Whether `v` is geometry whose region depends on the level it is read at.
fn is_geometry(v: &Val) -> bool {
    match v {
        Val::Solid(_) | Val::Profile(_) | Val::PlacedProfile { .. } | Val::Slab(_) | Val::HalfSpace(_) | Val::Clip(_) | Val::Neg(_) | Val::Region(_) => true,
        Val::Vec(vs) => vs.iter().any(is_geometry),
        _ => false,
    }
}

/// Builtins that act on shapes already read at the level (min and max distribute over it, and
/// rigid placements move it); any other builtin making a shape in offset mode is refused.
const LEVEL_DISTRIBUTIVE: &[&str] = &[
    "min",
    "max",
    "emax",
    "subtract",
    "move",
    "rotate-x",
    "rotate-y",
    "rotate-z",
    "mirror-x",
    "mirror-y",
    "mirror-z",
    "symmetric-x",
    "symmetric-y",
    "symmetric-z",
    "scale",
    "place",
    "at-frames",
    "repeat-linear",
    "pattern-linear",
    "repeat-polar",
    "pattern-polar",
    "component",
    "timing-tooth-2d",
    "paint-shape",
    "vec",
    "nth",
    "get",
    "flatten",
    "map",
    "reduce",
    "neg",
    "-",
    "+",
];

// ============================================================ Runtime Values

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ThreadRecord {
    pub op: String,
    pub nominal_diameter_mm: f64,
    pub pitch_mm: f64,
    pub mode: String,
    pub radial_offset_mm: f64,
    pub exported_diameter_mm: f64,
    /// Travel a turn of a multistart thread (a Tr8x8 lead screw's 8 mm at a 2 mm pitch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_mm: Option<f64>,
    #[serde(default, skip_serializing)]
    pub source_file: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinearExpr {
    pub a: [f64; 3],
    pub c: f64,
}

impl LinearExpr {
    fn eval_at(&self, p: [f64; 3]) -> f64 {
        self.a[0] * p[0] + self.a[1] * p[1] + self.a[2] * p[2] + self.c
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConvexLinearExpr {
    /// Positive-weighted terms: `sum(w_i * |a_i . p + c_i|) + linear . p + offset <= 0`
    pub abs_terms: Vec<(f64, LinearExpr)>,
    pub linear: LinearExpr,
}

impl ConvexLinearExpr {
    /// Expand into the 2^k half-space planes `n . p <= offset`.
    pub fn halfspaces(&self) -> Vec<([f64; 3], f64)> {
        let k = self.abs_terms.len();
        if k > 6 {
            return vec![];
        }
        let mut out = Vec::with_capacity(1 << k);
        for mask in 0..(1usize << k) {
            let mut a = self.linear.a;
            let mut c = self.linear.c;
            for (bit, (w, term)) in self.abs_terms.iter().enumerate() {
                let sgn = if (mask >> bit) & 1 == 0 { 1.0 } else { -1.0 };
                a[0] += sgn * w * term.a[0];
                a[1] += sgn * w * term.a[1];
                a[2] += sgn * w * term.a[2];
                c += sgn * w * term.c;
            }
            let norm = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            if norm > 1e-12 {
                out.push(([a[0] / norm, a[1] / norm, a[2] / norm], -c / norm));
            }
        }
        out
    }

    pub fn eval_at(&self, p: [f64; 3]) -> f64 {
        let mut s = self.linear.eval_at(p);
        for (w, t) in &self.abs_terms {
            s += w * t.eval_at(p).abs();
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlabVal {
    pub axis: usize,
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HalfSpaceVal {
    /// Region where `normal . p <= offset`
    pub normal: [f64; 3],
    pub offset: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClipItem {
    Slab(SlabVal),
    HalfSpace(HalfSpaceVal),
    Convex(ConvexLinearExpr),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile2D {
    pub regions: Vec<Region2>,
    pub provenance: Vec<String>,
    pub threads: Vec<ThreadRecord>,
    /// Deferred 2D blend (so extrude-z / extrude-z-round blends vertical seam edges cleanly in SolidCore!)
    pub deferred_blend: Option<Box<DeferredBlend2D>>,
    /// If created directly from `thread-iso`, remembers base thread spec so `(- m6 0.1)` offsets cleanly!
    pub thread_base: Option<ThreadRecord>,
    /// Whether the profile's Ink field is the true distance (outside, inside) to its region, so a
    /// grown extrusion of it is the rolling-ball offset (see `class2`).
    pub exact: (bool, bool),
    /// A circle or ring, kept through rigid placements, for concentric `loft-z`.
    pub radial: Option<Radial>,
    /// How far the profile can grow before growing closes a gap or hole (0: not known safe).
    /// Within it the grown profile shrunk back is the profile, so rounding a grown extrusion's
    /// rims by the growth is its exact offset.
    pub grow_limit: f64,
    /// Its Ink field, where known beyond a circle's (a rect, or a bore with flats,
    /// `(max (circle-2d r) (- (abs x) f))`), so a field built on it stays exact; with the
    /// regions it was made for, so any later change to `regions` (a move, a union) voids it.
    pub field: Option<Rc<(Field, Vec<Region2>)>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeferredBlend2D {
    pub a: Profile2D,
    pub b: Profile2D,
    pub bop: BooleanOp,
    pub kind: Blend,
    pub radius: f64,
}

#[derive(Clone)]
pub struct SolidVal {
    /// A prism this solid is: a profile's regions extruded along z over `[z0, z1]`, so a union
    /// of prisms of one profile is built as one (SolidCore cannot cut a union of coaxial
    /// cylinders of one radius by a cone).
    pub prism: Option<Rc<(Vec<Region2>, f64, f64)>>,
    /// How it was made and where it was placed since, for `shared_walls`.
    pub made: Option<Rc<(shared_walls::Made, Mat4)>>,
    /// Exact Z-aligned rounded disc `(center, major, minor, z0, z1)` so horizontal Z-clips
    /// revolve the exact clipped 2D meridian directly without NURBS-plane SSI.
    pub disc_z: Option<([f64; 3], f64, f64, f64, f64)>,
    /// Exact origin-centered Z-aligned torus `(major, minor)` so vertical half-plane sector cuts
    /// through the Z axis revolve the exact meridian sector directly without conic NURBS SSI.
    pub torus_z: Option<(f64, f64)>,
    /// The base and tools of the subtraction this solid is, `A − H1 − H2 ...`, so a union that
    /// SolidCore cannot build directly can be built as `(A ∪ N) − ∪(Hi − N)`.
    pub diff: Option<Rc<(Body, Vec<Body>)>>,
    pub bodies: Vec<Rc<Body>>,
    pub provenance: Vec<String>,
    pub threads: Vec<ThreadRecord>,
    /// Monotonic solid identity (`covers[0]`) plus IDs of any solids unioned into this one,
    /// enabling exact lattice absorption `min(U, max(A, Opaque)) ≡ U` whenever `A ⊆ U`.
    pub covers: Vec<u64>,
}

impl PartialEq for SolidVal {
    fn eq(&self, other: &Self) -> bool {
        fn same_body(a: &Body, b: &Body) -> bool {
            std::ptr::eq(a, b) || matches!((a.to_record(), b.to_record()), (Ok((x, _)), Ok((y, _))) if x == y)
        }
        let same_cut = match (&self.diff, &other.diff) {
            (None, None) => true,
            (Some(a), Some(b)) => Rc::ptr_eq(a, b) || (same_body(&a.0, &b.0) && a.1.len() == b.1.len() && a.1.iter().zip(&b.1).all(|(x, y)| same_body(x, y))),
            _ => false,
        };
        same_cut
            && self.prism == other.prism
            && self.disc_z == other.disc_z
            && self.torus_z == other.torus_z
            && self.threads == other.threads
            && self.provenance == other.provenance
            && self.bodies.len() == other.bodies.len()
            && self.bodies.iter().zip(&other.bodies).all(|(a, b)| same_body(a, b))
    }
}

#[derive(serde::Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    // Only called for matched axis-specific builtins.
    fn suffix(name: &str) -> Self {
        match name.as_bytes().last() {
            Some(b'x') => Self::X,
            Some(b'y') => Self::Y,
            Some(b'z') => Self::Z,
            _ => unreachable!("expected an axis suffix on {name}"),
        }
    }

    fn unit(self) -> [f64; 3] {
        let mut n = [0.; 3];
        n[self as usize] = 1.;
        n
    }
}

impl SolidVal {
    pub(super) fn single(body: Body, provenance: Vec<String>, threads: Vec<ThreadRecord>) -> Self {
        Self::of(vec![Rc::new(body)], provenance, threads)
    }

    pub(super) fn of(bodies: Vec<Rc<Body>>, provenance: Vec<String>, threads: Vec<ThreadRecord>) -> Self {
        Self { prism: None, disc_z: None, made: None, torus_z: None, diff: None, bodies, provenance, threads, covers: vec![next_solid_id()] }
    }

    fn prism(body: Body, tag: &str, regions: Vec<Region2>, lo: f64, hi: f64) -> Val {
        let mut solid = Self::single(body, vec![tag.into()], vec![]);
        solid.prism = Some(Rc::new((regions, lo, hi)));
        Val::Solid(solid)
    }

    pub(super) fn prim(body: Body, tag: &str) -> Val {
        Val::Solid(Self::single(body, vec![tag.into()], vec![]))
    }

    pub(super) fn id(&self) -> Option<u64> {
        self.covers.first().copied()
    }
}

impl std::fmt::Debug for SolidVal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SolidVal").field("n_bodies", &self.bodies.len()).field("provenance", &self.provenance).finish()
    }
}

#[derive(Clone, Debug)]
pub struct BodyDef {
    pub name: String,
    pub params: Vec<(String, SExpr)>,
    pub clauses: Vec<SExpr>,
    pub env_snapshot: Rc<Env>,
    pub source_file: PathBuf,
}

#[derive(Clone, Debug)]
pub struct EvaluatedBody {
    pub name: String,
    pub solid: SolidVal,
    pub color: Option<[f32; 3]>,
    pub frames: HashMap<String, Mat4>,
    pub pmi: ProductPmi,
    pub(crate) keep: Option<Keep>,
}

/// What a body is kept under, and what is: one just built has no solids there yet; one from the store has them, and none
/// in its `SolidVal`.
#[derive(Clone)]
pub(crate) struct Keep {
    pub(crate) key: u128,
    pub(crate) body: Arc<KeptBody>,
}

impl std::fmt::Debug for Keep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Keep({:032x})", self.key)
    }
}

#[derive(Clone, Debug)]
pub struct AssemblyDef {
    pub name: String,
    pub clauses: Vec<SExpr>,
    pub env_snapshot: Rc<Env>,
}

#[derive(Clone, Debug)]
pub struct Closure {
    /// Its `fn` name (empty for a `lambda`), to say where a refusal arose.
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<SExpr>,
    pub env: Rc<Env>,
    pub source_file: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClampedAxis {
    pub axis: usize, // 0=x, 1=y, 2=z
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SegOffset {
    pub axis: usize,
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Debug)]
pub enum Val {
    Free(Scalar),
    Heights([Scalar; 2]),
    Lifted(Box<(Profile2D, [Scalar; 2])>),
    FreePrism(Scalar, [f64; 2]),
    FreeRing([Scalar; 2]),
    Num(f64, bool),
    Bool(bool),
    Str(String),
    Vec(Vec<Val>),
    Map(Rc<BTreeMap<String, Val>>),
    Frame(Mat4),
    Linear(LinearExpr),
    Convex(ConvexLinearExpr),
    Clamped(ClampedAxis),
    SegOffset(SegOffset),
    Stepped(Stepped),
    /// `|st|` for an unclamped 1D periodic `Stepped` coordinate (e.g. `abs(mod(z+20, 2.5) - 1.25)`).
    PeriodicAbs(Stepped),
    Wire(Box<wire::Piece>),
    DistCircle2D {
        cx: f64,
        cy: f64,
    },
    /// Everywhere inside at this level. A later offset must re-read the field.
    Full,
    /// Exact 2D distance to one or more polylines (`polyline-distance-2d` and their `min` union),
    /// yielding a union of 2D capsules (`stadium_2d`) once shifted to a positive radius `r`.
    DistPolyline2D {
        paths: Vec<Vec<[f64; 2]>>,
        cap: f64,
    },
    DistSeg2D {
        axes: [usize; 2],
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    },
    /// Exact 2D distance to a ray `{ origin + t * dir, t >= 0 }` (`len2(u, min(0, v))`).
    DistRay2D {
        origin: [f64; 2],
        dir: [f64; 2],
    },
    /// Exact 3D distance to a horizontal disc `{ hypot(x-cx, y-cy) <= radius, z = cz }`
    /// (`len2(max(0, rho - radius), z - cz)`).
    DistDiscZ {
        cx: f64,
        cy: f64,
        cz: f64,
        radius: f64,
    },
    /// Exact 3D distance to a half-infinite Z cylinder `{ hypot(x-cx, y-cy) <= r_flat, z_dir*(z - z_shoulder) <= 0 }`
    /// (`len2(max(0, rho - r_flat), max(0, z_dir*(z - z_shoulder)))`).
    DistCapCylZ {
        cx: f64,
        cy: f64,
        r_flat: f64,
        z_shoulder: f64,
        z_dir: f64,
    },
    Slab(SlabVal),
    HalfSpace(HalfSpaceVal),
    Clip(Vec<ClipItem>),
    Neg(Box<Val>),
    Profile(Profile2D),
    /// A 2D profile embedded in a 3D plane via rigid/uniform-scale affine `warp`:
    /// local `(u, v, w)` -> world `frame[3] + u*frame[0] + v*frame[1] + w*frame[2]` (right-handed).
    PlacedProfile {
        profile: Profile2D,
        frame: Mat4,
    },
    Solid(SolidVal),
    /// A max / min tree of cone and plane fields (see `region`).
    Field(Field),
    /// An unbounded region, built once bounded (see `region`).
    Region(Region),
    Closure(Rc<Closure>),
    BodyDef(Rc<BodyDef>),
    AssemblyDef(Rc<AssemblyDef>),
    Module(Rc<ModuleVal>),
    Opaque(Refusal),
    /// A top-level `def`, evaluated when first read (`InkEvaluator::force`).
    Lazy(Rc<Thunk>),
    Nil,
}

/// One load per file, catalog member and namespace. This identity survives the separate
/// evaluator walks used by parallel prebuild, unlike a pointer or a display name.
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash)]
struct ModuleKey {
    file: PathBuf,
    member: Option<String>,
    ns: Option<String>,
}

/// Each declaration captures the bindings in scope at that point. Copy only
/// references into those snapshots, even for a module with large function bodies.
#[derive(Clone, Debug, Default)]
pub struct Bindings(HashMap<Rc<str>, Rc<Val>>);

impl Bindings {
    fn insert(&mut self, name: String, value: Val) {
        self.0.insert(name.into(), Rc::new(value));
    }

    fn get(&self, name: &str) -> Option<&Val> {
        self.0.get(name).map(Rc::as_ref)
    }

    fn contains_key(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn iter(&self) -> impl Iterator<Item = (&str, &Val)> {
        self.0.iter().map(|(k, v)| (k.as_ref(), v.as_ref()))
    }
}

#[derive(Clone, Debug)]
pub struct ModuleVal {
    pub bindings: Bindings,
    /// The first import's arguments and text defaults, before command-line overrides.
    given: BTreeMap<String, Val>,
}

#[derive(Clone, Debug, Default)]
pub struct Env {
    module: Arc<ModuleKey>,
    pub bindings: Bindings,
    /// How each shape binding was made, so offset mode can re-derive it at another level.
    pub recipes: HashMap<String, Rc<Recipe>>,
    /// The offset-mode context each binding was evaluated in (see `made_in`).
    pub made: HashMap<String, Made>,
    pub parent: Option<Rc<Env>>,
}

/// The context a shape is read in: (level, revolve's off-axis reading, offset-shape's emax).
pub type Made = (f64, Rewrite<()>, Distance);

/// Only a leaf where a rewrite changes the geometry needs to know whether
/// it survived a shift. A sphere, for example, has no max to round.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rewrite<T> {
    Skip,
    Apply(T),
    Unknown,
}
use Rewrite::*;

impl<T> Rewrite<T> {
    fn through(self, folded: Option<bool>) -> Self {
        match (self, folded) {
            (Skip, _) | (_, Some(false)) => Skip,
            (rule, Some(true)) => rule,
            _ => Unknown,
        }
    }
}

/// Index of the coordinate changes between the leaf and its distance rewrite.
/// Zero denotes the coordinate system where the offset was requested.
type Distance = Rewrite<usize>;
const WORLD: Distance = Apply(0);

/// The context shapes are being read in now.
pub fn made_in() -> Made {
    (level(), OFF_AXIS.get(), EXACT_CTX.get())
}

/// An expression and the scope it was evaluated in.
#[derive(Debug)]
pub struct Recipe {
    /// A map callback receives shapes at a particular level. Replay an
    /// element for a different placement only at that same level.
    map_level: Option<f64>,
    pub expr: SExpr,
    pub env: Rc<Env>,
    pub file: PathBuf,
}

impl Env {
    pub fn child(parent: &Rc<Env>) -> Self {
        Self { bindings: Bindings::default(), recipes: HashMap::new(), made: HashMap::new(), module: Arc::clone(&parent.module), parent: Some(Rc::clone(parent)) }
    }

    /// Binds `name` to `val`, remembering how it was made.
    pub fn bind(&mut self, name: &str, val: Val, expr: &SExpr, env: &Rc<Env>, file: &Path) {
        self.bind_made(name, val);
        self.recipes.insert(name.to_string(), Rc::new(Recipe { map_level: None, expr: expr.clone(), env: Rc::clone(env), file: file.to_path_buf() }));
    }

    /// Whether `name` resolves to a closure (as `get` would, without cloning it).
    pub fn has_closure(&self, name: &str) -> bool {
        if let Some(v) = self.bindings.get(name) {
            return matches!(v, Val::Closure(_));
        }
        if let Some((alias, rest)) = name.split_once('.') {
            if let Some(Val::Module(m)) = self.get(alias) {
                return matches!(m.bindings.get(rest), Some(Val::Closure(_)));
            }
        }
        self.parent.as_ref().is_some_and(|p| p.has_closure(name))
    }

    /// Whether `name` resolves to a lazy def not yet read.
    pub fn is_lazy(&self, name: &str) -> bool {
        if let Some(v) = self.bindings.get(name) {
            return matches!(v, Val::Lazy(_));
        }
        if let Some((alias, rest)) = name.split_once('.') {
            match self.get(alias) {
                Some(Val::Module(m)) => return matches!(m.bindings.get(rest), Some(Val::Lazy(_))),
                // An alias that is itself a def not yet read (`(def m lib)`).
                Some(Val::Lazy(_)) => return true,
                _ => {}
            }
        }
        self.parent.as_ref().is_some_and(|p| p.is_lazy(name))
    }

    /// Binds `name` to a value evaluated just now (in the current `made_in` context).
    pub fn bind_made(&mut self, name: &str, val: Val) {
        self.bindings.insert(name.to_string(), val);
        self.made.insert(name.to_string(), made_in());
    }

    /// The context the binding `name` resolves to was evaluated in.
    pub fn made_of(&self, name: &str) -> Option<Made> {
        if self.bindings.contains_key(name) {
            return self.made.get(name).copied();
        }
        self.parent.as_ref().and_then(|p| p.made_of(name))
    }

    /// The recipe of the binding `name` resolves to (`None` for one bound without one).
    pub fn recipe(&self, name: &str) -> Option<Rc<Recipe>> {
        if self.bindings.contains_key(name) {
            return self.recipes.get(name).cloned();
        }
        self.parent.as_ref().and_then(|p| p.recipe(name))
    }

    pub fn get(&self, name: &str) -> Option<Val> {
        if let Some(v) = self.bindings.get(name) {
            return Some(v.clone());
        }
        if let Some((alias, rest)) = name.split_once('.') {
            match self.get(alias) {
                Some(Val::Module(m)) => return m.bindings.get(rest).cloned(),
                Some(poison @ Val::Opaque(_)) => return Some(poison),
                _ => {}
            }
        }
        self.parent.as_ref().and_then(|p| p.get(name))
    }
}

// ============================================================ Exported Scene Graph

pub struct ExportScene {
    pub root_name: String,
    pub is_assembly: bool,
    pub products: Vec<SceneProduct>,
    pub root_idx: usize,
    /// (ink_target_path, product_idx, matrix placing the product's geometry in the world)
    pub instance_targets: Vec<(String, usize, Mat4)>,
    pub provenance: Vec<String>,
    pub threads: Vec<ThreadRecord>,
    pub loaded_files: BTreeSet<PathBuf>,
    /// The `--target` as Ink names it (`alias.body`, `assembly/instance`), when one was given.
    pub target: Option<String>,
    pub openings: Vec<OpeningCall>,
}

/// An `opening-2d` exported exactly: the call as written in `file` and the Ink source of the
/// exact shape it was exported as (a polygon with `(vec u v 0 r)` rounds), so the export can be
/// certified against Ink's exact rounds rather than its sampled opening, and how far that
/// sampled opening can stand from it.
#[derive(Clone, Debug)]
pub struct OpeningCall {
    pub file: PathBuf,
    pub form: SExpr,
    pub exact_ink: String,
    /// How far Ink's sampled opening can stand from the exact one (`opening::sampled_tolerance`).
    pub ink_tol_mm: f64,
}

/// A solid of a product: built by this export (and let go of once written), or the record another wrote from it.
pub enum Shape {
    Built(Rc<Body>),
    Written,
    Kept(Arc<solidcore_record::brep::Brep>),
}

impl Shape {
    pub(crate) fn kept(&self) -> bool {
        matches!(self, Self::Kept(_))
    }

    pub(crate) fn built(&self) -> Option<&Rc<Body>> {
        match self {
            Self::Built(b) => Some(b),
            Self::Written | Self::Kept(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        self.built()?.bounds().ok()
    }
}

pub struct SceneProduct {
    pub name: String,
    /// The part its definition comes from (see `BodyDef::origin`), naming apart products that
    /// share a name.
    pub origin: String,
    pub bodies: Vec<(String, Shape, Option<[f32; 3]>)>,
    /// What its bodies are kept under, and whether they are of the left hand.
    pub(crate) keep: Option<(Keep, bool)>,
    pub children: Vec<(usize, Mat4, String)>,
    /// How its bodies were made (a part's, not its siblings'): a `--target` needs only its own.
    pub provenance: Vec<String>,
    pub pmi: ProductPmi,
}

/// Products of one name from different parts (two catalog parts' `part` bodies and `root`
/// assemblies) named `ORIGIN.NAME`, so the STEP file tells them apart; the root keeps its name.
fn name_apart(products: &mut [SceneProduct], root_idx: usize) {
    let mut origins: HashMap<String, BTreeSet<String>> = HashMap::new();
    for p in products.iter() {
        origins.entry(p.name.clone()).or_default().insert(p.origin.clone());
    }
    for (i, p) in products.iter_mut().enumerate() {
        if i == root_idx || origins.get(&p.name).is_none_or(|o| o.len() < 2) || p.origin.is_empty() {
            continue;
        }
        let new = format!("{}.{}", p.origin, p.name);
        for (bn, _, _) in &mut p.bodies {
            if let Some(rest) = bn.strip_prefix(p.name.as_str()) {
                *bn = format!("{new}{rest}");
            }
        }
        p.name = new;
    }
}

// ============================================================ Evaluator Context

pub struct InkEvaluator {
    pub(crate) source_replay: bool,
    /// The revision Ink loaded for the construction record, before any thread substitutions.
    pub(crate) revision: Option<String>,
    /// The export is measured both ways against Ink's field before it is written.
    pub(crate) certified: bool,
    /// Bodies are taken from the store and kept there: the `ink` program that answers this export's questions.
    keeping: Option<u128>,
    /// What earlier exports kept is taken, not only added to.
    pub(crate) reuse: bool,
    /// What every walk of the model, and Ink, found in the files read.
    pub(crate) read: Arc<crate::sources::Sources>,
    /// The text of each file as this evaluator read it.
    sources: HashMap<PathBuf, Rc<reads::Source>>,
    pub(crate) materials: BTreeMap<String, JsonVal>,
    pub freeform: bool,
    polygon_reads: PolygonReads,
    /// Parent index, operation and arguments for each placed distance field.
    offset_maps: Vec<(usize, String, String, Arc<ModuleKey>)>,
    pub thread_mode: String, // "refuse" | "tap-drill" | "nominal"
    pub param_overrides: HashMap<String, f64>,
    entry_file: PathBuf,
    polygon_input_checked: bool,
    /// Ink's validation of all ranges in the entry model, shared by its parallel walks.
    pub(crate) ranges: Arc<std::sync::OnceLock<Result<BTreeSet<String>, String>>>,
    /// The routed cables, shared by every walk of the model.
    pub(crate) routed_cache: Arc<std::sync::Mutex<HashMap<String, Arc<wire::Routed>>>>,
    /// Default for the entry file, including the scope for bare instance names.
    pub(crate) entry_default: Option<String>,
    pub loaded_files: BTreeSet<PathBuf>,
    module_cache: HashMap<Arc<ModuleKey>, Rc<ModuleVal>>,
    /// Keeps `Rc<BodyDef>` alive alongside the cached evaluation so pointer keys cannot alias.
    pub body_cache: HashMap<(usize, String), (Rc<BodyDef>, EvaluatedBody)>,
    imports: Arc<HashMap<PathBuf, PathBuf>>,
    frame_index: Arc<construction::FrameIndex>,
    pub ink_paths: Vec<PathBuf>,
    /// std defs evaluated so far.
    std_values: HashMap<String, Val>,
    pub openings: Vec<OpeningCall>,
    /// Each module's top-level fns and defs, including those defined after a caller.
    file_scope: HashMap<Arc<ModuleKey>, Bindings>,
    families: HashMap<PathBuf, module::FamilyIndex>,
    /// Aliases of one catalog have separate parameters but read the same immutable records.
    json_objects: HashMap<PathBuf, Rc<BTreeMap<String, Val>>>,
    probing: bool,
    /// The bodies and assemblies whose frames an unplaced `frame-of` is reading, innermost
    /// last: one reading its own frames is an error, not a loop.
    frames_reading: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_scopes_share_values_and_keep_their_own_bindings() {
        let mut env = Env::default();
        env.bindings.insert("codes".into(), Val::Vec(vec![Val::Num(120.0, false)]));
        let captured = env.clone();
        assert!(std::ptr::eq(env.bindings.get("codes").unwrap(), captured.bindings.get("codes").unwrap()));
        env.bindings.insert("codes".into(), Val::Nil);
        assert!(matches!(captured.get("codes"), Some(Val::Vec(_))));
    }

    #[test]
    fn a_record_is_read_beside_the_file_else_from_the_import_directories() {
        let dir = std::env::temp_dir().join(format!("ink-step-record-{}", std::process::id()));
        fs::create_dir_all(dir.join("catalog/parts")).unwrap();
        fs::create_dir_all(dir.join("design")).unwrap();
        fs::write(dir.join("catalog/parts/p.json"), r#"{"w": 7}"#).unwrap();
        let ink = dir.join("design/m.ink");
        fs::write(&ink, "(import \"std\")\n(body b (shape (box (get (read-json \"parts/p.json\") \"w\") 2 2)))\n").unwrap();
        let beside = || {
            let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
            ev.ink_paths = vec![dir.join("catalog")];
            ev.local_body(&ink, None).map(|_| ev.loaded_files.iter().any(|f| f.ends_with("design/parts/p.json")))
        };
        assert!(!beside().unwrap());
        fs::create_dir(dir.join("design/parts")).unwrap();
        fs::write(dir.join("design/parts/p.json"), r#"{"w": 5}"#).unwrap();
        assert!(beside().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn assembly_for_and_let_repeat_and_name_instances() {
        let dir = std::env::temp_dir().join(format!("ink-step-for-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ink = dir.join("m.ink");
        fs::write(
            &ink,
            "(import \"std\")\n(body post (shape (box 2 2 2)))\n(assembly root\n  (let ((gap 10) (n 3))\n    (for i (range n) (instance post-$i post (at (move (* gap i) 0 0))))))\n",
        )
        .unwrap();
        let scene = InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&ink, None).unwrap();
        let placed: Vec<(String, f64)> = scene.instance_targets.iter().map(|(p, _, m)| (p.clone(), m[3][0])).collect();
        assert_eq!(placed, vec![("root/post-0".into(), 0.0), ("root/post-1".into(), 10.0), ("root/post-2".into(), 20.0)]);
        // One prototype for the three.
        assert_eq!(scene.instance_targets.iter().map(|t| t.1).collect::<BTreeSet<_>>().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failing_def_fails_only_what_reads_it() {
        let dir = std::env::temp_dir().join(format!("ink-step-poison-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ink = dir.join("m.ink");
        fs::write(&ink, "(def bad (nth (vec 1 2) 5))\n(def ok 3)\n(body plate (shape (box 20 10 ok)))\n(body broken (shape (box bad 10 4)))\n").unwrap();
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        assert!(ev.evaluate_file(&ink, Some("plate")).is_ok());
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        match ev.evaluate_file(&ink, Some("broken")) {
            Err(EvalError::Runtime(msg)) => assert!(msg.contains("`bad`") && msg.contains("out of bounds"), "{msg}"),
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("broken must fail"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn std_parses_and_scalar_helpers_evaluate() {
        let lib = std_lib();
        assert!(lib.fns.len() > 200, "std fns parsed: {}", lib.fns.len());
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let env = Rc::new(default_env().unwrap());
        let mut num = |src: &str| match ev.eval_expr(&parse_sexp(src).unwrap()[0], &env, Path::new("t.ink")).unwrap() {
            Val::Num(v, _) => v,
            other => panic!("{src}: {other:?}"),
        };
        assert!((num("(sync-pitch-r 5 16)") - 40.0 / PI).abs() < 1e-12);
        assert!((num("(acos 0.5)") - PI / 3.0).abs() < 1e-12);
        assert!((num("(mod -1 3)") - 2.0).abs() < 1e-12);
        assert!((num("(fold + 0 (range 5))") - 10.0).abs() < 1e-12);
        assert!((num("(apply max (vec 1 7 3))") - 7.0).abs() < 1e-12);
        assert!((num("(fold + 0 (range 1 6 2))") - 9.0).abs() < 1e-12);
        assert!((num("(len (concat (vec 1 2) (vec 3)))") - 3.0).abs() < 1e-12);
        assert!((num("(select -1 4 5)") - 4.0).abs() < 1e-12);
        let c = num("(sync-belt-center-distance 5 16 32 75)");
        assert!((c - 126.86).abs() < 0.01, "{c}");
    }
}
