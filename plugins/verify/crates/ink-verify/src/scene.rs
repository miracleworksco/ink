//! Ink assembly loader and deduplicated exact-SDF scene representation.
//!
//! Key performance breakthrough over naive per-instance world-space verification:
//! 1. Deduplicates `LocalShape` by `NodeId`: identical fasteners, bearings, gears, and links
//!    compile and build their local tight AABB + `SdfOctree` ONCE.
//! 2. Compiles each placed instance's `Xf` (rotation + translation graph) into 12 tiny scalar
//!    `Tape`s so poses at any time `t` evaluate in nanoseconds with ZERO tape recompilation.
//! 3. Provides a zero-file `SceneBuilder` for programmatic analytic SDF test fixtures and
//!    multi-hundred-part stress benchmarks (e.g., 200+ part planetary actuator).

mod builder;
mod contacts;
mod drawn;
mod loader;
mod loose;

pub use builder::SceneBuilder;
pub use loader::parse_param_override;
pub(crate) use loose::Loose;

use crate::dfm::BrakeProfile;
use crate::fastener::{FastenerSpec, ThreadStud};
use crate::fields::Fields;
use crate::octree::SdfOctree;
use crate::rigid::RigidTransform;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_interval_in, eval_point};
use ink_core::graph::{Graph, NodeId};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_lang::Xf;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

/// Default local octree depth when building `LocalShape`s (lazy-built on demand).
pub const DEFAULT_OCTREE_DEPTH: u8 = 4;
pub const DEFAULT_OCTREE_MAX_NODES: usize = 2048;

/// Deduplicated local-space exact SDF geometry.
pub struct LocalShape {
    pub id: usize,
    pub label: String,
    pub tape: Arc<Tape>,
    pub local_aabb: Aabb,
    /// True if `local_aabb` is a certified enclosure of the solid (false if the loader only
    /// had a fallback search window for an unbounded or timed-out extent query).
    pub bounds_proven: bool,
    /// True if the shape's own local SDF depends on time `Var::T` (e.g. a moving belt's teeth).
    pub depends_on_t: bool,
    octree: OnceLock<SdfOctree>,
}

impl std::fmt::Debug for LocalShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalShape")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("tape_len", &self.tape.len())
            .field("local_aabb", &self.local_aabb)
            .field("bounds_proven", &self.bounds_proven)
            .field("depends_on_t", &self.depends_on_t)
            .finish()
    }
}

impl LocalShape {
    pub fn new(id: usize, label: String, tape: Arc<Tape>, local_aabb: Aabb, bounds_proven: bool, depends_on_t: bool) -> Self {
        Self { id, label, tape, local_aabb, bounds_proven, depends_on_t, octree: OnceLock::new() }
    }

    /// Lazily build and cache the local `SdfOctree` (built at most once per unique shape!).
    pub fn octree(&self, ctx: &Ctx) -> &SdfOctree {
        if let Some(oct) = self.octree.get() {
            return oct;
        }
        // Build outside `OnceLock::get_or_init`: `SdfOctree::build` uses Rayon internally on
        // large tapes, and Rayon work-stealing inside a `OnceLock` critical section can re-enter
        // the same `OnceLock` on the same worker thread and deadlock.
        let built = SdfOctree::build(&self.tape, ctx, self.local_aabb, DEFAULT_OCTREE_DEPTH, DEFAULT_OCTREE_MAX_NODES);
        self.octree.get_or_init(|| built)
    }

    /// Exact local SDF evaluation at point `p_local`.
    #[inline]
    pub fn eval_local(&self, p_local: V3, ctx: &Ctx) -> f64 {
        if !self.depends_on_t
            && let Some(oct) = self.octree.get()
        {
            let t = oct.tape_at(p_local, &self.tape);
            return eval_point(t, ctx, p_local);
        }
        eval_point(&self.tape, ctx, p_local)
    }

    /// True if this shape's local octree has already been built.
    #[inline]
    pub fn has_octree(&self) -> bool {
        self.octree.get().is_some()
    }

    /// Borrow the cached local octree if already built (zero-cost non-building lookup).
    #[inline]
    pub(crate) fn octree_if_built(&self) -> Option<&SdfOctree> {
        self.octree.get()
    }

    /// Exact solidity predicate `f(p_local).is_finite() && f(p_local) < 0.0`,
    /// short-circuiting proven bounds and octree `Inside`/`Outside` cells.
    #[inline]
    pub fn is_solid_local(&self, p_local: V3, ctx: &Ctx) -> bool {
        if !p_local[0].is_finite() || !p_local[1].is_finite() || !p_local[2].is_finite() {
            return false;
        }
        if !self.depends_on_t {
            if self.bounds_proven
                && (p_local[0] < self.local_aabb.lo[0]
                    || p_local[0] > self.local_aabb.hi[0]
                    || p_local[1] < self.local_aabb.lo[1]
                    || p_local[1] > self.local_aabb.hi[1]
                    || p_local[2] < self.local_aabb.lo[2]
                    || p_local[2] > self.local_aabb.hi[2])
            {
                return false;
            }
            if let Some(oct) = self.octree.get() {
                return match oct.classify_point(p_local, &self.tape) {
                    crate::octree::PointClass::Outside => false,
                    crate::octree::PointClass::Inside => true,
                    crate::octree::PointClass::Boundary(t) => {
                        let v = eval_point(t, ctx, p_local);
                        v.is_finite() && v < 0.0
                    }
                };
            }
        }
        let v = eval_point(&self.tape, ctx, p_local);
        v.is_finite() && v < 0.0
    }

    /// What is proven of every point of `local`: 1, none is solid; -1, all are; 0, neither. It
    /// agrees with [`Self::is_solid_local`] at each of them.
    pub(crate) fn local_sign(&self, local: &Aabb, ctx: &Ctx) -> i8 {
        if !self.depends_on_t && self.bounds_proven && local.intersect(&self.local_aabb).is_none() {
            return 1;
        }
        let tape = self.octree.get().filter(|_| !self.depends_on_t).map_or(&self.tape, |oct| oct.tape_over(local, &self.tape));
        let v = eval_interval_in(tape, ctx, local.to_intervals(), None, &mut Vec::new());
        i8::from(v.lo > 0.0) - i8::from(v.hi < 0.0)
    }

    /// Exact world-space solidity predicate `f_world(p_world) < 0.0`.
    #[inline]
    pub fn is_solid_world(&self, p_world: V3, pose: &RigidTransform, ctx: &Ctx) -> bool {
        self.is_solid_local(pose.inv_apply_point(p_world), ctx)
    }

    /// Exact world-space SDF evaluation at `p_world` under rigid `pose`.
    #[inline]
    pub fn eval_world(&self, p_world: V3, pose: &RigidTransform, ctx: &Ctx) -> f64 {
        self.eval_local(pose.inv_apply_point(p_world), ctx)
    }

    /// Exact local SDF value + analytic gradient `[f, df/dx, df/dy, df/dz]` at `p_local`.
    #[inline]
    pub fn eval_local_grad(&self, p_local: V3, ctx: &Ctx) -> [f64; 4] {
        let t = if self.depends_on_t { &self.tape } else { self.octree.get().map_or(&self.tape, |oct| oct.tape_at(p_local, &self.tape)) };
        eval_grad(t, ctx, p_local)
    }

    /// Exact world-space SDF value + analytic world gradient `[f, gx, gy, gz]`.
    #[inline]
    pub fn eval_world_grad(&self, p_world: V3, pose: &RigidTransform, ctx: &Ctx) -> [f64; 4] {
        let g = self.eval_local_grad(pose.inv_apply_point(p_world), ctx);
        let wg = pose.apply_vec([g[1], g[2], g[3]]);
        [g[0], wg[0], wg[1], wg[2]]
    }

    /// Outward-rounded conservative interval enclosure of `f_world` over `world_box`.
    #[inline]
    pub fn eval_world_interval(&self, world_box: &[I; 3], pose: &RigidTransform, ctx: &Ctx, slots: &mut Vec<I>) -> I {
        let local_box = pose.inv_apply_box(world_box);
        let t = if self.depends_on_t {
            &self.tape
        } else {
            let local_aabb = Aabb::new([local_box[0].lo, local_box[1].lo, local_box[2].lo], [local_box[0].hi, local_box[1].hi, local_box[2].hi]);
            self.octree.get().map_or(&self.tape, |oct| oct.tape_over(&local_aabb, &self.tape))
        };
        eval_interval_in(t, ctx, local_box, None, slots)
    }
}

/// Compiled time-varying rigid transform for fast nanosecond pose evaluation at any `t`.
#[derive(Clone)]
pub struct CompiledXf {
    pub(super) r: [[Tape; 3]; 3],
    pub(super) t: [Tape; 3],
    /// A fixed frame in what is placed.
    within: RigidTransform,
}

impl std::fmt::Debug for CompiledXf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompiledXf").finish()
    }
}

impl CompiledXf {
    pub fn compile(g: &Graph, xf: &Xf) -> Self {
        let r = std::array::from_fn(|i| std::array::from_fn(|j| Tape::new(g, xf.r[i][j])));
        let t = std::array::from_fn(|i| Tape::new(g, xf.t[i]));
        Self { r, t, within: RigidTransform::IDENTITY }
    }

    /// Where a frame fixed in what this places goes.
    pub(super) fn then(self, frame: &RigidTransform) -> Self {
        Self { within: self.within.compose(frame), ..self }
    }

    /// Evaluate the rigid transform at `ctx` (using `ctx.t` and `ctx.params`).
    pub fn eval(&self, ctx: &Ctx) -> RigidTransform {
        let origin = [0.0; 3];
        let r = std::array::from_fn(|i| std::array::from_fn(|j| eval_point(&self.r[i][j], ctx, origin)));
        let t = std::array::from_fn(|i| eval_point(&self.t[i], ctx, origin));
        RigidTransform::from_rt(r, t).compose(&self.within)
    }
}

/// A stated fastener drive takes precedence over a tool guessed from the part name.
/// Dimensions are nominal tool widths across flats in mm (or Phillips / Pozidriv / Torx numbers).
#[derive(Clone, Copy, Debug)]
pub enum FastenerDrive {
    /// On a flange or domed nut, the wrench starts where the flats begin.
    ExternalHex { mm: f64, base: Option<V3> },
    /// The drive frame origin is the key tip when seated, in body coordinates.
    HexSocket { mm: f64, floor: Option<V3> },
    /// Numbered Phillips cross recess (`PH0`, `PH1`, `PH2`, ...).
    Phillips { size: u8, floor: Option<V3> },
    /// Numbered Pozidriv cross recess (`PZ0` to `PZ4`), which a Phillips tip does not fit.
    Pozidriv { size: u8, floor: Option<V3> },
    /// Numbered Torx hexalobular socket (`T6`, `T8`, `T10`, ...).
    Torx { size: u8, floor: Option<V3> },
    /// Do not substitute a cap screw key for a different or unsized drive.
    Unsupported,
}

pub(crate) use ink::lang::heat_set::{HeatSetMount, PilotFit};

/// Catalog bearing nominal dimensions in mm (bore on local Z axis, centered at `z = 0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BearingSpec {
    pub bore_diameter_mm: f64,
    pub outer_diameter_mm: f64,
    pub width_mm: f64,
    pub is_linear: bool,
}

/// Dedicated catalog threaded fastener receiver (nut, T-nut, PEM clinch nut, heat-set insert, standoff).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadedReceiverKind {
    Nut,
    TNut,
    ClinchNut,
    HeatSetInsert,
    Standoff,
}

/// Catalog installation dimensions in mm, relative to the part.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SheetMount {
    pub frame: RigidTransform,
    pub hole_min: f64,
    pub hole_max: f64,
    pub edge_min: f64,
}

/// A catalog connector's contact cavities: a point on each one's axis and the axis, in the part's
/// frame, and the pitch between them (mm). A crimp contact or a mating pin goes in each, never a
/// screw.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContactCavities {
    pub axes: Vec<(V3, V3)>,
    pub pitch_mm: f64,
}

/// What the model says a part is for. Fabrication checks make only `Make` parts by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartRole {
    /// Nothing says otherwise: a part to fabricate (or a catalog part, see `is_catalog`).
    #[default]
    Make,
    /// Context only (`(attr role "reference")`, `(attr bom false)`, ...): a wall, a desk, a kit stand-in.
    Reference,
    /// Bought as is (`(attr process "buy")`, `(attr buy true)`, `(attr cots true)`): a belt, a kit part.
    Bought,
}

/// A bend the model states natively through a std sheet (`sheet-folded` / `sheet-flat`).
#[derive(Clone, Debug)]
pub(crate) struct NativeBend {
    /// 1-based, in the sheet's bend-mark order.
    pub index: usize,
    pub angle_deg: f64,
    pub inside_radius_mm: f64,
    pub allowance_mm: f64,
    pub k_factor: f64,
    /// The bend line in flat-blank coordinates.
    pub from: [f64; 2],
    pub to: [f64; 2],
}

/// An unrelieved bend end reported by the native press-brake checker on the flat blank.
#[derive(Clone, Debug)]
pub(crate) struct NativeReliefIssue {
    pub bend: usize,
    pub flat_pt: [f64; 2],
    pub min_width_mm: f64,
    pub min_depth_mm: f64,
    pub message: String,
}

/// Two parallel bends closer than the V-die support requirement on the flat blank.
#[derive(Clone, Debug)]
pub(crate) struct NativeBendSpacingIssue {
    pub bend_a: usize,
    pub bend_b: usize,
    pub web_mm: f64,
    pub required_mm: f64,
    pub message: String,
}

/// Why the press-brake planner returned no complete forming order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SequenceGap {
    /// The planner's verdict: no collision-free order, clearance unresolved, budget spent, or why
    /// no search ran.
    pub verdict: String,
    /// Bends already formed in the deepest attempt, where every remaining stroke was blocked.
    pub formed: Vec<usize>,
    /// Blocked strokes there that overlap a measured punch profile or the part itself.
    pub collisions: Vec<String>,
    /// Blocked strokes there whose clearance could not be shown either way.
    pub unresolved: Vec<String>,
    /// What the unresolved strokes ran into, once each (e.g. `ram and punch clamp (not measured)`).
    pub unresolved_against: Vec<String>,
}

/// Native sheet data of a part's body. `bends` is empty when the data could not be read at load.
#[derive(Clone, Debug)]
pub(crate) struct NativeSheet {
    /// The profile that judged it: the one asked for, or the shop its stock names (`BrakeProfile::Auto`).
    pub profile: BrakeProfile,
    pub thickness_mm: f64,
    pub bends: Vec<NativeBend>,
    /// Set when the planner could not return a complete forming order.
    pub sequence: Option<SequenceGap>,
    /// Flat-blank checks independent of whether a forming order was found.
    pub support_issues: Vec<String>,
    pub unverified: Vec<String>,
    /// The planner's typed hole and slot clearance findings in the flat blank.
    pub cut_clearances: Vec<ink_lang::brake::CutClearance>,
    /// Unrelieved bend ends proven on the flat blank by the native brake checker.
    pub relief_issues: Vec<NativeReliefIssue>,
    /// Parallel bends whose die-support zones collide on the flat blank.
    pub spacing_issues: Vec<NativeBendSpacingIssue>,
}

/// A body, kept so its native sheet data is read only when a sheet check asks.
pub(crate) struct SheetSource {
    body: ink_lang::Body,
    /// One plan per brake profile, each read on first asking.
    native: [OnceLock<Option<NativeSheet>>; BrakeProfile::ALL.len()],
}

impl SheetSource {
    pub(crate) fn new(body: ink_lang::Body) -> Self {
        Self { body, native: Default::default() }
    }
}

impl std::fmt::Debug for SheetSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SheetSource").field("body", &self.body.name).finish()
    }
}

/// A tapped hole the model declares: `(attr threads "tap-*=M6x1-6H ↧15")` on frames at the
/// holes' mouths, z out of the hole, in the part's local coordinates.
#[derive(Clone, Debug)]
pub(crate) struct DeclaredTap {
    pub frame: String,
    pub thread: String,
    pub mouth: V3,
    pub out: V3,
    /// Half the nominal major diameter.
    pub radius_mm: f64,
    pub pitch_mm: f64,
    /// Stated thread depth (`↧`), if any.
    pub depth_mm: Option<f64>,
    /// Minimum and maximum flat pilot depth below this mouth, independent of full thread depth.
    pub flat_pilot_mm: Option<(f64, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShaftHold {
    Clamp,
    Ring,
    Unknown,
}

/// One placed rigid (or time-varying) part instance in an assembly.
#[derive(Clone, Debug)]
pub struct PlacedPart {
    pub id: usize,
    pub name: String,
    pub shape_id: usize,
    /// Pose at scene's default evaluation time (`t = 0` or `t_span.0`).
    pub pose: RigidTransform,
    /// Outward-rounded world AABB at `pose`.
    pub world_aabb: Aabb,
    /// True if the placement transform depends on `t`.
    pub is_moving: bool,
    /// True if the shape's own SDF depends on `t` (deforming body).
    pub deforms: bool,
    /// True if this part's placement or shape reads parameters owned by a time-dependent solve
    /// (so evaluating at a time other than `scene.ctx.t` requires reloading the scene at that time).
    pub depends_on_time_solve: bool,
    /// Optional compiled time-varying transform for kinematic sweeps.
    pub time_xf: Option<CompiledXf>,
    /// Catalog/body display name (e.g. imported file stem or body name) for BOMs and manuals.
    pub catalog_name: Option<String>,
    /// Stated material name (from `(attr material ...)`), if any.
    pub material: Option<String>,
    /// Material stated in the part's catalog JSON record (if any), used as fallback when `(attr material ...)` is omitted.
    pub record_material: Option<String>,
    /// Stated fabrication process (from `(attr process ...)` or `(attr fabrication ...)`), if any.
    pub process: Option<String>,
    pub print_plan: ink_lang::print_plan::PrintPlan,
    /// Shop named on the design, never inferred from bought parts.
    pub manufacturer: Option<String>,
    /// True if this part is an imported COTS catalog component backed by a catalog record.
    pub is_catalog: bool,
    /// Declared reference or bought intent.
    pub role: PartRole,
    /// A routed jacket or an explicitly marked flexible cable.
    pub(crate) flexible_cable: bool,
    /// A cable tie that a wiring or a harness puts round its wires: on after what it lies over, and cut off to undo.
    pub(crate) tie: bool,
    /// The cable chain it is a link of, by its path: rigid itself, and part of one thing that bends.
    pub(crate) link_of: Option<String>,
    /// Purchase metadata such as a supplier's part number, even without a catalog import.
    pub(crate) purchase_info: bool,
    pub(crate) sheet: Option<Arc<SheetSource>>,
    pub(crate) taps: Vec<DeclaredTap>,
    /// Source file path of the part's defining body, if known.
    pub source_file: Option<String>,
    /// Which bought record the part's body comes from: equal for the bodies one imported file
    /// defines under one record, never for files or records that only share a name.
    pub(crate) record_id: Option<usize>,
    /// The imported part cites a standard size table or its maker's part number and sources.
    pub(crate) sourced_hardware: bool,
    /// Ungraded body family for comparing screw lengths only. Never a pull rating.
    pub(crate) fit_family: Option<&'static str>,
    /// Structured catalog fastener geometry metadata (bolts/screws, nuts/nylocks, flat washers),
    /// extracted from the catalog record for sound automatic seating/thread contact recognition.
    pub fastener: Option<FastenerSpec>,
    pub drive: Option<FastenerDrive>,
    /// A tool inferred from dimensions or a standard is not a declared drive. In
    /// particular, it must not disable the independent fastener-fit corridor check.
    pub(crate) inferred_drive: Option<Box<FastenerDrive>>,
    pub(crate) sheet_mount: Option<Box<SheetMount>>,
    pub(crate) heat_set: Option<Box<HeatSetMount>>,
    /// Where its panel is, of a part whose maker has it snap in (`installation.panel` of its record): the panel's face, `z`
    /// across it, in the part's own frame, and how thick a panel its maker allows, mm.
    pub(crate) snaps_in: Option<(RigidTransform, Option<[f64; 2]>)>,
    /// Catalog bearing geometry (deep-groove ball bearing or linear sleeve bushing), if any.
    pub bearing: Option<BearingSpec>,
    /// The declared means of locking a shaft. The fit comes from the installed solids.
    pub(crate) shaft_hold: Option<ShaftHold>,
    /// A study on this shape or an explicit load-bearing declaration.
    pub(crate) loaded: bool,
    /// Applied forces in world coordinates. Empty means gravity alone.
    /// An unknown or varying load cannot establish seating.
    pub(crate) forces: Option<Vec<V3>>,
    /// Adhesive backing is declared, but the bonded face and strength are unknown.
    pub(crate) adhesive: bool,
    /// A declared range of poses can change which way gravity acts on a seat.
    pub(crate) ranged_pose: bool,
    /// A parameterized rotation can identify a pivot even at one fixed setting.
    pub(crate) adjustable_angle: bool,
    /// Where a catalog connector takes its electrical contacts, if its record places them.
    pub(crate) contacts: Option<Box<ContactCavities>>,
    /// Dedicated threaded receiver kind (nut, T-nut, PEM clinch nut, heat-set insert, standoff).
    pub receiver_kind: Option<ThreadedReceiverKind>,
    /// A catalog G 1/4 BSPP male stud (a water-cooling fitting's thread), for the seated-thread
    /// zone of [`crate::fastener::threaded_port_zone`].
    pub thread_stud: Option<ThreadStud>,
    /// The model says this part is a fastener: `(attr fastener true)` on its instance or body.
    pub declared_fastener: bool,
    /// The body it is drawn in, where it is no catalog part and what it is was read from its shape
    /// ([`AssemblyScene::with_drawn_fasteners`]).
    pub(crate) drawn_from: Option<String>,
    /// Its record says it is a screw, bolt or stud, and not of what thread.
    pub(crate) unsized_fastener: bool,
}

impl PlacedPart {
    /// Automatic tool choice before falling back to the part name.
    pub fn tool_drive(&self) -> Option<FastenerDrive> {
        self.drive.or(self.inferred_drive.as_deref().copied())
    }

    /// Is `other` a body of the same bought record, beside this one in the same instance?
    pub(crate) fn same_unit(&self, other: &Self) -> bool {
        let parent = |p: &Self| p.name.rsplit_once('/').map(|n| n.0.to_string());
        self.record_id.is_some() && self.record_id == other.record_id && parent(self) == parent(other)
    }

    /// Evaluate this part's rigid pose at `ctx`.
    #[inline]
    pub fn pose_at(&self, ctx: &Ctx) -> RigidTransform {
        match &self.time_xf {
            Some(xf) => xf.eval(ctx),
            None => self.pose,
        }
    }

    /// True if this part is a standard fastener, as its metadata says: a catalog fastener
    /// record, a catalog part filed under `/fastener/` or `/fastener-imperial/` or named for a
    /// fastener standard, or `(attr fastener true)`. A custom part's own name never counts: a
    /// `nut-guard` stays in every collision check. Used by `--skip-fasteners`.
    pub fn is_fastener(&self) -> bool {
        if self.declared_fastener || self.fastener.is_some() {
            return true;
        }
        if !self.is_catalog {
            return false;
        }
        if let Some(src) = self.source_file.as_deref() {
            let norm = src.replace('\\', "/").to_ascii_lowercase();
            if norm.contains("/fastener/") || norm.contains("/fastener-imperial/") {
                return true;
            }
        }
        const CAT_KEYS: &[&str] = &[
            "iso4762", "iso7380", "iso10642", "din7984", "din912", "iso4032", "iso4035", "iso7040", "iso4161", "iso4026", "iso4027", "iso4028", "iso4029", "iso4014", "iso4017",
            "iso4162", "din931", "din933", "din934", "din985", "din6921", "din6923", "iso7089", "iso7090", "iso7092", "iso7093", "din127", "din9021", "din6797", "din6798",
            "iso7045", "iso7046", "iso14580", "iso14581", "iso14583", "b18.3", "b18.16", "wcp-0326", "shcs", "bhcs", "fhcs", "nln",
        ];
        const TOKENS: &[&str] = &["bolt", "screw", "nut", "locknut", "washer", "rivet", "fastener", "tnut", "stud"];
        self.catalog_name.as_deref().is_some_and(|cat| {
            let c = cat.to_ascii_lowercase();
            CAT_KEYS.iter().any(|k| c.contains(k)) || c.contains("t-nut") || c.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| TOKENS.contains(&w))
        })
    }
}

/// Which of `parts` a name means: its whole path, the end of one (`lid` for `root/lid`), or the only part under it.
pub fn part_named(parts: &[&str], name: &str, source: &str) -> Result<usize, String> {
    let named = |ok: &dyn Fn(&str) -> bool| -> Vec<usize> { (0..parts.len()).filter(|&i| ok(parts[i])).collect() };
    let list = |ids: &[usize]| ids.iter().take(5).map(|&i| parts[i]).collect::<Vec<_>>().join(", ");
    if let Some(i) = parts.iter().position(|p| *p == name) {
        return Ok(i);
    }
    let (suffix, inside) = (format!("/{name}"), format!("/{name}/"));
    match named(&|p| p.ends_with(&suffix)).as_slice() {
        [only] => Ok(*only),
        [] => match named(&|p| p.starts_with(&inside[1..]) || p.contains(&inside)).as_slice() {
            [only] => Ok(*only),
            [] => Err(format!("part '{name}' not found in assembly '{source}'")),
            many => Err(format!("part '{name}' not found in assembly '{source}': it places {} parts; name one: {}", many.len(), list(many))),
        },
        many => Err(format!("ambiguous part name '{name}'; matches include: {}", list(many))),
    }
}

/// High-level summary of a loaded `AssemblyScene` (returned by `ink-verify info`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneInfo {
    pub source: String,
    pub n_parts: usize,
    pub n_unique_shapes: usize,
    pub dedup_ratio: f64,
    pub n_moving_parts: usize,
    pub n_deforming_parts: usize,
    pub t_span: Option<(f64, f64)>,
    pub scene_aabb: Aabb,
    pub load_ms: f64,
    pub parts: Vec<PartSummary>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartSummary {
    pub name: String,
    pub shape_id: usize,
    pub tape_ops: usize,
    pub is_moving: bool,
    pub deforms: bool,
    pub world_aabb: Aabb,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

/// A bounded declaration whose local fields can be evaluated in the swept bodies' frames.
pub(crate) struct SweptZone {
    pub(crate) anchor: usize,
    pub(crate) a: Arc<Tape>,
    pub(crate) b: Option<Arc<Tape>>,
}

/// Declared `(contact A B ZONE)` metadata for a pair `(part_a, part_b)`.
///
/// Its zones as a sweep reads them, compiled on the first that reaches the pair.
pub struct ContactPairTapes {
    /// Keep the identity of each anchor even if two declarations coincide in the assembled pose.
    pub(crate) sweep_terms: Vec<(usize, NodeId, Option<NodeId>)>,
    pub(crate) swept_compiled: OnceLock<Vec<SweptZone>>,
    /// The zones a retention lift may leave ([`ContactPairTapes::released_swept_zones`]).
    pub(crate) released_compiled: OnceLock<Vec<SweptZone>>,
    /// True if any local zone SDF expression itself reads `t` or a time-solved parameter.
    pub(crate) zone_deforms: bool,
}

/// The stretches of one round wire, the parts its ends meet and the fittings already on them.
pub(crate) struct WireRun {
    pub bodies: Vec<usize>,
    pub pins: [Option<(usize, RigidTransform)>; 2],
    pub fittings: [Vec<usize>; 2],
    pub radius: f64,
    pub supplier: Vec<usize>,
}

/// Loaded exact-SDF assembly ready for swept, sequence, access, retention and wall checks.
pub struct AssemblyScene {
    pub(crate) drives: Vec<crate::attachment::Drive>,
    pub source: String,
    pub shapes: Vec<LocalShape>,
    pub parts: Vec<PlacedPart>,
    pub name_to_index: FxHashMap<String, usize>,
    /// Declared `(contact A B ZONE)` tapes keyed by ordered part index pair `(i.min(j), i.max(j))`.
    pub contact_pairs: FxHashMap<(usize, usize), ContactPairTapes>,
    /// Threads the model states, by (screw, part it threads into): the hole's diameter and the length of thread
    /// it is to have there, mm, and which relation says so. From its `thread-hole` and `thread-engaged` data (std's
    /// `self-tapped`).
    pub stated_threads: FxHashMap<(usize, usize), (f64, f64, usize)>,
    /// The parts that each `(relate PART WIRE hanging)` says hang on a wire on purpose, and that wire.
    pub hanging: Vec<(Vec<usize>, usize)>,
    /// Explicit holds between the two named parts, never inferred from a contact allowance.
    pub(crate) holds: Vec<(usize, usize, DeclaredHold)>,
    /// Which parts are a wiring's cable ties; none in a scene built by hand.
    pub ties: Vec<bool>,
    pub(crate) wires: Vec<WireRun>,
    pub ctx: Ctx,
    pub t_span: Option<(f64, f64)>,
    pub spring_motion: Option<ink_lang::SpringMotion>,
    pub load_ms: f64,
    /// The fields as graph nodes, for the kernel to answer of.
    pub fields: Option<Fields>,
    pub(crate) joints: crate::joints::Joints,
    /// The wires that do not lie, with why: nothing here is answered of them.
    pub not_laid: Vec<ink_lang::NotLaid>,
    /// Parts called fasteners that are drawn as none that is known, whole or in part.
    pub(crate) unread_fasteners: Vec<usize>,
    /// Parts shaped as bolts that nothing calls one, and no thread holds.
    pub(crate) shaped_as_bolts: Vec<usize>,
    /// Hardware taken off the bought parts it is drawn on ([`AssemblyScene::with_loose_hardware`]).
    pub(crate) loose: Vec<Loose>,
}

impl AssemblyScene {
    /// Identity of the evaluated bodies and contact allowances used by a sweep
    /// at the loaded time. A derivation without a stable key prevents reuse.
    pub fn swept_fingerprint(&self) -> Option<u128> {
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.word(self.parts.len() as u64).f64(self.ctx.t);
        for part in &self.parts {
            fp.str(&part.name).word(part.shape_id as u64);
            for &v in part.pose.r.iter().flatten().chain(&part.pose.t) {
                fp.f64(v);
            }
            // Both are plain data. Their derived formatting is scoped to this
            // executable by the program key below.
            fp.str(&format!("{:?}", part.fastener)).str(&format!("{:?}", part.thread_stud));
        }
        let mut tapes: Vec<&Tape> = self.shapes.iter().map(|s| s.tape.as_ref()).collect();
        fp.word(tapes.len() as u64);
        for shape in &self.shapes {
            fp.word(shape.bounds_proven as u64);
            for v in shape.local_aabb.lo.into_iter().chain(shape.local_aabb.hi) {
                fp.f64(v);
            }
        }
        // Capture the actual allowed regions, including which side carries each.
        let mut pairs: Vec<_> = self.contact_pairs.iter().collect();
        pairs.sort_unstable_by_key(|&(pair, _)| pair);
        fp.word(pairs.len() as u64);
        for (&(a, b), pair) in pairs {
            let zones = pair.swept_zones(self);
            fp.word(a as u64).word(b as u64).word(zones.len() as u64);
            for zone in zones {
                fp.word(zone.anchor as u64).word(zone.b.is_some() as u64);
                tapes.push(&zone.a);
                tapes.extend(zone.b.as_deref());
            }
        }
        ink_kernel::cache::question(&mut fp, &tapes, &self.ctx.project(&tapes))?;
        Some(ink_kernel::cache::key(ink_kernel::cache::program()?, fp.value()))
    }

    /// Build the missing local octrees of `shape_ids` in parallel, so later point and interval
    /// probes run on narrowed sub-tapes. Time-dependent shapes and small tapes (cheaper to
    /// evaluate whole) are skipped.
    pub(crate) fn prebuild_octrees(&self, shape_ids: impl IntoIterator<Item = usize>) {
        use rayon::prelude::*;
        let mut ids: Vec<usize> = shape_ids.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        ids.par_iter().for_each(|&sid| {
            let s = &self.shapes[sid];
            if !s.depends_on_t && !s.has_octree() && s.tape.len() >= 48 {
                let _ = s.octree(&self.ctx);
            }
        });
    }

    /// Look up compiled `(contact ...)` zone tapes for unordered pair `(i, j)`.
    pub fn contact_pair(&self, i: usize, j: usize) -> Option<&ContactPairTapes> {
        let key = if i <= j { (i, j) } else { (j, i) };
        self.contact_pairs.get(&key)
    }

    /// Declared zones with an unambiguous anchor and no fastener motion rules.
    pub(crate) fn swept_contact_pair(&self, i: usize, j: usize) -> Option<&ContactPairTapes> {
        self.contact_pair(i, j).filter(|pair| !pair.sweep_terms.is_empty())
    }

    /// The bends part `i`'s body states through a std sheet, as the kernel's press-brake planner
    /// reads them with `profile`'s tooling (read on first asking). `None` without native bend
    /// data: unbent stock, or a shape built around the sheet (e.g. a subtraction) or an unnamed one.
    pub(crate) fn native_sheet(&self, i: usize, profile: BrakeProfile) -> Option<&NativeSheet> {
        let src = self.parts[i].sheet.as_deref()?;
        let fields = self.fields.as_ref()?;
        let slot = &src.native[profile as usize];
        if let Some(done) = slot.get() {
            return done.as_ref();
        }
        let plan = {
            let g = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
            ink_lang::brake::plan(&g, &self.ctx, &src.body, &profile.rules())
        };
        let read = plan.map(|plan| {
            let bends: Vec<NativeBend> = plan
                .bends
                .iter()
                .map(|b| NativeBend {
                    index: b.bend,
                    angle_deg: b.angle_deg,
                    inside_radius_mm: b.inside_radius_mm,
                    allowance_mm: b.allowance_mm,
                    k_factor: b.k_factor,
                    from: b.from,
                    to: b.to,
                })
                .collect();
            let relief_issues: Vec<NativeReliefIssue> = plan.issues.iter().filter_map(|s| parse_native_relief_issue(s)).collect();
            let spacing_issues: Vec<NativeBendSpacingIssue> = plan.issues.iter().filter_map(|s| parse_native_spacing_issue(s)).collect();
            // Stock and clearance rules can fail even when a complete order exists.
            let sequence = (plan.steps.len() < bends.len()).then(|| sequence_gap(&plan.issues));
            let support_issues = plan.issues.iter().filter(|s| s.starts_with("Insufficient flange support")).cloned().collect();
            let unverified = plan.issues.iter().filter(|s| s.starts_with("Unverified:") && sequence.as_ref().is_none_or(|gap| gap.verdict != **s)).cloned().collect();
            NativeSheet {
                support_issues,
                unverified,
                profile: BrakeProfile::ALL.into_iter().find(|p| *p != BrakeProfile::Auto && p.rules().name == plan.rules).unwrap_or(profile),
                sequence,
                thickness_mm: if bends.is_empty() { f64::NAN } else { plan.thickness_mm },
                bends,
                cut_clearances: plan.cut_clearances,
                relief_issues,
                spacing_issues,
            }
        });
        slot.get_or_init(|| read).as_ref()
    }

    /// The parts these names ask for, by their whole names, once each: one with a `*` in it asks for every part it matches.
    pub fn parts_like(&self, asked: Vec<String>) -> Result<Vec<String>, String> {
        let mut named: Vec<String> = Vec::new();
        for name in asked {
            if !name.contains('*') {
                named.push(name);
                continue;
            }
            let all = || self.parts.iter().map(|p| p.name.as_str());
            let like: Vec<&str> = all().filter(|n| ink::lang::matches(&name, n)).collect();
            if like.is_empty() {
                return Err(format!("no part's name matches '{name}': {}", ink::lang::nearest(&name, "its parts", all())));
            }
            let new: Vec<String> = like.into_iter().filter(|n| !named.iter().any(|m| m == n)).map(String::from).collect();
            named.extend(new);
        }
        Ok(named)
    }

    /// For installed and ignored obstacles, a full assembly path selects all its leaves.
    /// A suffix must still identify one part. Never let it silently shadow a whole group.
    pub fn expand_part_set(&self, asked: &[String]) -> Result<Vec<String>, String> {
        let mut ids = Vec::new();
        for name in asked {
            let prefix = format!("{name}/");
            let mut group = self.parts.iter().filter(|p| p.name.starts_with(&prefix)).peekable();
            if group.peek().is_none() {
                ids.extend(self.find_parts(name)?);
                continue;
            }
            let suffix = format!("/{name}");
            if let Some(p) = self.parts.iter().find(|p| p.name.ends_with(&suffix) || p.drawn_from.as_ref().is_some_and(|from| from.ends_with(&suffix))) {
                return Err(format!("ambiguous part name '{name}': names an assembly and matches '{}'; list full part paths", p.name));
            }
            let start = ids.len();
            ids.extend(group.map(|p| p.id));
            if ids.len() - start == self.parts.len() && self.parts.len() > 1 {
                return Err(format!("'{name}' places all {} parts; name a smaller assembly or list its parts", self.parts.len()));
            }
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(ids.into_iter().map(|k| self.parts[k].name.clone()).collect())
    }

    /// Look up a part index by exact name (or suffix match if unambiguous). A name that ends at an
    /// instance placing one part (a catalog screw placed as its assembly) is that part.
    pub fn find_part(&self, name: &str) -> Result<usize, String> {
        match self.name_to_index.get(name) {
            Some(&idx) => Ok(idx),
            None => part_named(&self.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), name, &self.source),
        }
    }

    /// Resolve a list of distinct part names into scene indices.
    pub(crate) fn resolve_parts(&self, names: &[String], role: &str) -> Result<Vec<usize>, String> {
        let mut ids = Vec::with_capacity(names.len());
        for name in names {
            let i = self.find_part(name)?;
            if ids.contains(&i) {
                return Err(format!("{role} part '{name}' is listed twice"));
            }
            ids.push(i);
        }
        Ok(ids)
    }

    /// Evaluate all part poses and world AABBs at time `t_s` WITHOUT rebuilding any tapes or octrees.
    pub fn poses_at(&self, t_s: f64) -> (Ctx, Vec<RigidTransform>, Vec<Aabb>) {
        let mut ctx = self.ctx.clone();
        ctx.t = t_s;
        ctx.t_span = None;
        let poses: Vec<RigidTransform> = self.parts.iter().map(|p| p.pose_at(&ctx)).collect();
        let aabbs: Vec<Aabb> = self.parts.iter().zip(&poses).map(|(p, pose)| pose.apply_aabb(&self.shapes[p.shape_id].local_aabb)).collect();
        (ctx, poses, aabbs)
    }

    /// Produce a structured summary for `ink-verify info`.
    pub fn info(&self) -> SceneInfo {
        let n_parts = self.parts.len();
        let n_unique_shapes = self.shapes.len();
        let dedup_ratio = if n_unique_shapes > 0 { n_parts as f64 / n_unique_shapes as f64 } else { 1.0 };
        let n_moving_parts = self.parts.iter().filter(|p| p.is_moving).count();
        let n_deforming_parts = self.parts.iter().filter(|p| p.deforms).count();
        let mut scene_aabb = Aabb::empty();
        for (i, p) in self.parts.iter().enumerate() {
            scene_aabb = if i == 0 { p.world_aabb } else { scene_aabb.union(&p.world_aabb) };
        }
        let parts = self
            .parts
            .iter()
            .map(|p| PartSummary {
                name: p.name.clone(),
                shape_id: p.shape_id,
                tape_ops: self.shapes[p.shape_id].tape.len(),
                is_moving: p.is_moving,
                deforms: p.deforms,
                world_aabb: p.world_aabb,
                catalog_name: p.catalog_name.clone(),
                material: p.material.clone(),
            })
            .collect();
        SceneInfo {
            source: self.source.clone(),
            n_parts,
            n_unique_shapes,
            dedup_ratio,
            n_moving_parts,
            n_deforming_parts,
            t_span: self.t_span,
            scene_aabb,
            load_ms: self.load_ms,
            parts,
        }
    }
}

/// Parse `"Bend {id} ends in material near ({x}, {y}) without relief: cut at least {w} mm wide and {d} mm past the bend zone"`.
fn parse_native_relief_issue(s: &str) -> Option<NativeReliefIssue> {
    let rest = s.strip_prefix("Bend ")?;
    let (id_str, rest) = rest.split_once(" ends in material near (")?;
    let bend: usize = id_str.trim().parse().ok()?;
    let (xy_str, rest) = rest.split_once(") without relief: cut at least ")?;
    let (xs, ys) = xy_str.split_once(',')?;
    let flat_pt = [xs.trim().parse().ok()?, ys.trim().parse().ok()?];
    let (w_str, rest) = rest.split_once(" mm wide and ")?;
    let (d_str, _) = rest.split_once(" mm past")?;
    Some(NativeReliefIssue { bend, flat_pt, min_width_mm: w_str.trim().parse().ok()?, min_depth_mm: d_str.trim().parse().ok()?, message: s.to_string() })
}

/// One blocked stroke the planner reports after its verdict:
/// `"Bend {id} after [{formed}], {tool}: collision|clearance unresolved, flange {n} vs {obstacle} at {a} of {b} degrees"`.
/// Returns the formed bends, whether the clash is measured, and the obstacle without its angle.
fn parse_blocked_stroke(s: &str) -> Option<(Vec<usize>, bool, &str)> {
    let (_, rest) = s.strip_prefix("Bend ")?.split_once(" after [")?;
    let (formed, rest) = rest.split_once("], ")?;
    let formed = formed.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::parse).collect::<Result<Vec<usize>, _>>().ok()?;
    let (_tool, rest) = rest.split_once(": ")?;
    let (measured, rest) = if let Some(r) = rest.strip_prefix("collision, ") { (true, r) } else { (false, rest.strip_prefix("clearance unresolved, ")?) };
    let (_, obstacle) = rest.strip_prefix("flange ")?.split_once(" vs ")?;
    let obstacle = obstacle.rsplit_once(" at ").filter(|(_, a)| a.ends_with(" degrees")).map_or(obstacle, |(o, _)| o);
    Some((formed, measured, obstacle))
}

/// Read the planner's issues when it returned no complete order. The search pushes its verdict,
/// then the strokes blocked in its deepest attempt; a blank it could not search ends with why.
fn sequence_gap(issues: &[String]) -> SequenceGap {
    let strokes = issues.iter().rev().take_while(|s| parse_blocked_stroke(s).is_some()).count();
    let (head, tail) = issues.split_at(issues.len() - strokes);
    let mut gap = SequenceGap { verdict: head.last().cloned().unwrap_or_else(|| "the planner gave no reason".into()), ..Default::default() };
    for line in tail {
        let Some((formed, measured, obstacle)) = parse_blocked_stroke(line) else { continue };
        gap.formed = formed;
        if measured {
            gap.collisions.push(line.clone());
        } else {
            if !gap.unresolved_against.iter().any(|o| o == obstacle) {
                gap.unresolved_against.push(obstacle.to_string());
            }
            gap.unresolved.push(line.clone());
        }
    }
    gap
}

/// Parse `"Bends {a} and {b} are {gap} mm apart: whichever is bent second has {web} mm of flat on the die, under the {need} mm ..."`.
fn parse_native_spacing_issue(s: &str) -> Option<NativeBendSpacingIssue> {
    let rest = s.strip_prefix("Bends ")?;
    let (a_str, rest) = rest.split_once(" and ")?;
    let (b_str, rest) = rest.split_once(" are ")?;
    let (_gap_str, rest) = rest.split_once(" mm apart: whichever is bent second has ")?;
    let (web_str, rest) = rest.split_once(" mm of flat on the die, under the ")?;
    let (need_str, _) = rest.split_once(" mm ")?;
    Some(NativeBendSpacingIssue {
        bend_a: a_str.trim().parse().ok()?,
        bend_b: b_str.trim().parse().ok()?,
        web_mm: web_str.trim().parse().ok()?,
        required_mm: need_str.trim().parse().ok()?,
        message: s.to_string(),
    })
}

#[derive(Clone, Debug)]
pub(crate) struct DeclaredHold {
    pub kind: String,
    pub adhesive: Option<String>,
}
