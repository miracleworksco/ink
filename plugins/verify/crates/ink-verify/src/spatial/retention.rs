//! Is each part fastened, or does it only touch? Contact is not retention: an arm whose bolts
//! were left out still touches its frame face to face, so the connectivity graph links it.
//!
//! Each part that is not a fastener or context, and that touches something, is lifted by
//! `lift_mm` along 26 directions in the world frame and 26 in its own (faces, edges and corners
//! of a cube, so a bracket in a corner can leave both faces at once), everything else in place.
//! It is free along the first direction where the swept prover shows either
//! - a lift of `lift_mm` (no tunneling, sliding contact allowed) that ends at least
//!   `lift_mm / 2` clear of every part that was near it, or
//! - a slide of [`SLIDE_MM`] with nothing stopping it, though it may still touch its guide (an
//!   unbolted bracket in a slot).
//!
//! Where empty bolt holes remain on a fixed mate, also sweep along the bolt axis
//! with any hooked neighbours and try turning about a shaft or the hole pattern. The bolt axis is
//! square to the joint, so any travel proven along it opens the joint by as much, and that alone
//! frees the group, however soon something else stops it: an unscrewed board in a closed case
//! rattles between its posts and the lid. [`PLAY_MM`] of it is enough.
//!
//! A bolt head, a clamping plate, a nut on a shaft or a cover over a pocket blocks both. Engaged
//! threads and declared fits block too: these proofs allow no overlap inside seated-fastener or
//! contact zones, so a tapped part does not slide off its screw, and interference stops every
//! motion at the start. Without an empty hole, play shorter than the lift or slide (a bolt in its
//! clearance hole, a part in a tight cage) is not reported. A part is never called free unless it
//! is proven free. A sweep left unresolved (a part's balls and races against a bore) does not make
//! it held either: a group some direction of which is unresolved, and none proven free, is
//! `unproven`, and is judged by the same evidence as a free one, so it fails with an empty fastener
//! hole. So is a group that only a screw not known to hold joins to another.
//!
//! Solder, adhesive, magnets, springs, snap detents, friction and stand-in bodies also hold parts,
//! and geometry alone cannot show them. A free part fails with evidence that a fastener is
//! missing: an empty hole through its contact face (material of the part all round it) opening
//! onto a void in the part it leaves (a bore, a tapped hole, a slot), with nothing in it. That is
//! what removing a bolt leaves behind. A slide along a slot with seated clamps at separate
//! stations is reported as friction-dependent, even if some holes are unused.
//! A loaded support, journal or moving guide also fails if
//! a continuous sweep shows that it can leave the whole assembly. Other free parts without a
//! missing screw are `resting`: their hold is unknown. Holes are searched for on a grid; one finer than its spacing can be missed, so a
//! missed hole can only turn a failure into a `resting` note, never the reverse.
//!
//! A screw can keep a part captive without pressing on it. A sampled gap under a planar head
//! leaves the clamp open even when the screw cannot get out of a closed hole.
//! Parts are lifted in rigid groups, not one at a time. Two parts are bonded when they cannot
//! leave each other: a screw and the part its thread is engaged in, that screw and every part
//! under its head down to the thread (unless the head is drawn off them and they are proven to slide out from under it), two parts that overlap at rest, a heat-set insert and its
//! host, the bodies of one bought unit (a motor's rotor and housing), and a catalog bearing and
//! the bore that seats it (it leaves only by being pressed out, which `fastener-fit` judges; its
//! balls and races against the bore leave a lift unresolved). An overlap a declared
//! contact zone excuses bonds only where it captures, as a press fit does: a face modelled a hair
//! into its mate comes out along its normal and holds nothing, so the lift may leave that zone.
//! Each connected group is lifted as one rigid body against everything outside it, so a bracket
//! whose base bolts are missing comes off with the sensor screwed to it. A group proven to
//! lift clear is a real way the assembly comes apart whatever the bonds inside it, so a wrong bond
//! can only hide a loose joint inside a group, never invent one. Every group is lifted, the
//! largest too: which side of a joint is lifted must not decide it, since a bracket carrying a
//! sensor outnumbers the bar it hangs on. Groups that hold a `role reference` part or a part
//! without proven bounds are not lifted, so a group on a reference part is always lifted off it.
//! Search for holes from both sides of each contact, so a bolt hole over a slot is found
//! whichever side moves.
//! A group that touches nothing within [`TOUCH_MM`], apart from a larger one, is `floating`:
//! nothing the model shows holds it, but a link of a chain whose hinges are not modelled is held
//! too, so it fails only on the same evidence, an empty hole opening across the gap onto a hole
//! in the part it faces (an arm left a millimetre above its column, its bolts out).

mod loaded;
pub use loaded::{LoadedRetention, check_loaded_retention};

use super::free_directions::{FreeDirectionsOptions, swept_options};
use crate::fastener::ThreadZones;
use crate::narrowphase::{NarrowphaseOptions, pair_query, prepare_shape};
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, PartRole, ThreadedReceiverKind};
use crate::swept::{Budget, Settled, check_swept_with_budget};
use crate::types::{Aabb, CheckVerdict, PairQueryResult, PrecisionPreset, SweptPath, SweptResult};
use ink::v3::{add, cross, direction as unit, dot, scale, sub};
use ink_core::V3;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Default straight lift (mm) a part must come free over.
pub const DEFAULT_LIFT_MM: f64 = 1.0;
/// Parts closer than this at rest touch (the default connectivity tolerance).
const TOUCH_MM: f64 = 0.5;
/// The hardware bench draws seated heads up to 0.02 mm off the face (e.g. the
/// cabinet lid and stage carriage). Allow that drawing clearance and one probe step.
/// This is a reporting threshold, not a measure of preload.
const HEAD_CLEARANCE_MM: f64 = 0.02 + crate::joints::screw::SEAT_PROBE_MM;
/// Hole search: grid spacing, the largest radius a hole may have, and how far into each part
/// the probe plane sits from its contact witness.
const GRID_MM: f64 = 0.5;
const MAX_HOLE_RADIUS_MM: f64 = 8.0;
const RAY_STEP_MM: f64 = 0.2;
const INSET_MM: f64 = 0.1;
/// A part that slides this far, even touching its guide, is free.
const SLIDE_MM: f64 = 5.0;
/// The least travel off its empty bolt holes that shows a group is loose: twice the draft
/// tolerance, so a clamped part is proven blocked over it.
const PLAY_MM: f64 = 0.1;
/// Smallest hole a fastener goes through (an M1 clearance hole is 1.2 mm).
const MIN_HOLE_MM: f64 = 1.0;
/// Smallest thread a fastener engages: an M1's tap drill is 0.75 mm and its minor diameter 0.73.
const MIN_THREAD_MM: f64 = 0.7;
/// Steps (mm) between the sections of a connector's contact cavity, and along the rays in one.
const CONTACT_SECTION_MM: f64 = 0.1;
const CONTACT_STEP_MM: f64 = 0.05;
/// A fastener hole has its own part round it for a head or nut to bear on: at least this many
/// hole diameters of wall, on six of the eight rays. (An ISO 4762 head overhangs its clearance
/// hole by 0.31 diameters.) A tube's or sleeve's wall is thinner.
const LAND_PER_HOLE: f64 = 0.3;
/// Depths past a free part's face at which the mate's hole is looked for: flush first, then
/// across a gap of up to [`TOUCH_MM`] in this many steps.
const GAP_STEPS: usize = 5;
/// An empty hole deeper than this many diameters is a passage through the part.
const PASSAGE_PER_HOLE: f64 = 12.0;
/// Bound the search for groups that can come off only together. A cap with
/// two carriages, a pinion, a shaft, a wheel and a spacer needs six additions.
const MAX_HOOK_MERGES: usize = 8;
/// Field evaluations one swept pair may spend proving a part free.
const SWEEP_EVALS: usize = 1_000_000;
/// And proving at a glance that a part passes the screws it hangs on.
const GLANCE_EVALS: usize = 50_000;
/// Grid points per contact face; a larger face is searched on a coarser grid (reported).
const MAX_GRID_POINTS: usize = 250_000;
/// Grid points along each side of a patch ruled out at once.
const PATCH: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetentionOptions {
    /// How far a part must lift clear. Shorter play (a bolt in its clearance hole, a part in a
    /// tight cage) is reported only off an empty bolt hole.
    pub lift_mm: f64,
    pub precision: PrecisionPreset,
}

impl Default for RetentionOptions {
    fn default() -> Self {
        Self { lift_mm: DEFAULT_LIFT_MM, precision: PrecisionPreset::Draft }
    }
}

/// An empty hole through a free part's contact face.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmptyHole {
    /// World point on the contact face at the hole's sampled centre.
    pub at: V3,
    /// Smallest sampled diameter (mm).
    pub diameter_mm: f64,
    /// The part it opens into.
    pub into: String,
    /// The part it goes through: the named part itself, or one fastened to it.
    pub through: String,
}

/// How a free part was proven free.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    /// Clear of everything it touched after `lift_mm`; along a bolt axis, off the joint the
    /// empty holes go through by `travel_mm`.
    Lifts,
    /// [`SLIDE_MM`] with nothing stopping it.
    Slides,
    /// A turn that displaces the empty bolt pattern.
    Spins,
    /// Not proven held: a sweep along this path was left unresolved, and none proven free.
    Unproven,
}

/// A proven or possible movement, classified by what holds the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hold {
    Unfastened,
    Resting,
    Friction,
}

/// A part proven free with everything else in place, with the parts fastened to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FreePart {
    /// The group's largest part that is not a fastener.
    pub part: String,
    /// The other parts of its group, which move with it (fasteners included).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves_with: Vec<String>,
    /// Leads of other groups carried along because they obstructed withdrawal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooked: Vec<String>,
    /// World pivot and signed angle in degrees for a spin about `direction`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<(V3, f64)>,
    pub status: Hold,
    pub motion: Motion,
    /// The first free direction (`+Z`, `local+X-Y`, ...), its unit world vector, and how far.
    pub direction_label: String,
    pub direction: V3,
    pub travel_mm: f64,
    /// Parts outside its group it touched at rest.
    pub leaves: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub empty_holes: Vec<EmptyHole>,
    pub detail: String,
}

/// A group that touches nothing within [`TOUCH_MM`]: nothing in the model holds it. It fails with
/// `empty_holes`, opening across the gap onto holes in what it faces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Floating {
    /// The group's largest part that is not a fastener, and the other parts of its group.
    pub part: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves_with: Vec<String>,
    /// The nearest part outside the group within the lift and end gap, and its clearance (mm).
    pub nearest: Option<String>,
    pub gap_mm: Option<f64>,
    /// It is a wire or a hose: it bends, and is held where its ends are, so that it touches nothing says nothing of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bends: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub empty_holes: Vec<EmptyHole>,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetentionResult {
    /// No loaded escape, missing fastener or floating part with an empty hole.
    pub retained: bool,
    pub lift_mm: f64,
    pub n_parts_checked: usize,
    /// Parts the design makes or buys: all but reference ones.
    pub n_parts: usize,
    /// Fasteners hold; they are not lifted (`attachments` reads their threads and seats).
    pub n_fasteners_skipped: usize,
    /// Not lifted: context parts (`role reference`), parts without certified bounds, and parts
    /// that touch nothing.
    pub n_reference_skipped: usize,
    pub n_unbounded_skipped: usize,
    /// Those without certified bounds, by name: where one is is not known, so the others are lifted as if it were not there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unbounded: Vec<String>,
    /// Parts that nothing but a wire or a hose joins to the rest, and that the design does not say hang there: nothing holds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_by_wire: Vec<String>,
    pub n_floating_skipped: usize,
    /// Groups of fastened parts lifted (groups holding a reference or unbounded part excepted).
    pub n_groups_lifted: usize,
    /// Joints of the model's own motion between groups that touch (a carriage on its rail): a
    /// slide along one is by design and not tried.
    pub n_jointed: usize,
    pub unfastened: Vec<FreePart>,
    pub resting: Vec<FreePart>,
    /// Sliding is possible without friction, but the stack shows seated slot clamps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub friction: Vec<FreePart>,
    /// Screws that keep a stack captive but have no sampled seat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub head_gaps: Vec<String>,
    #[serde(default)]
    pub loaded: LoadedRetention,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floating: Vec<Floating>,
    /// Sweeps that settled neither way.
    pub n_unresolved: usize,
    /// Groups (named by their lead part) proven neither held nor free, with no empty fastener
    /// hole as evidence: listed, not failed. With one they are `unfastened`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unproven: Vec<String>,
    pub n_swept_checks: usize,
    /// Coarsest hole-search grid used (mm): holes narrower than this may be missed.
    pub hole_grid_mm: f64,
    pub wall_ms: f64,
}

impl RetentionResult {
    /// A part that was not lifted, or came to no answer, is not held as far as this knows.
    pub fn verdict(&self) -> CheckVerdict {
        if !self.retained {
            CheckVerdict::Failed
        } else if !self.head_gaps.is_empty()
            || !self.resting.is_empty()
            || !self.loaded.not_checked.is_empty()
            || !self.floating.is_empty()
            || !self.unproven.is_empty()
            || !self.held_by_wire.is_empty()
            || self.n_unbounded_skipped > 0
        {
            CheckVerdict::Incomplete
        } else if self.n_groups_lifted == 0 && self.n_parts < 2 {
            CheckVerdict::NothingToCheck
        } else {
            CheckVerdict::Passed
        }
    }

    /// What was not lifted, or not settled, in words.
    pub fn not_checked(&self) -> Vec<String> {
        let named = |of: Vec<&str>| {
            let more = if of.len() > 4 { format!(" and {} more", of.len() - 4) } else { String::new() };
            format!("{}{more}", of.iter().take(4).copied().collect::<Vec<_>>().join(", "))
        };
        let loose = |bends: bool| -> Vec<&str> { self.floating.iter().filter(|f| f.empty_holes.is_empty() && f.bends == bends).map(|f| f.part.as_str()).collect() };
        let (floating, wires) = (loose(false), loose(true));
        let mut out = self.loaded.skipped.clone();
        out.extend_from_slice(&self.loaded.not_checked);
        out.extend_from_slice(&self.head_gaps);
        let resting = self.resting.iter().filter(|l| !self.loaded.findings.iter().any(|f| f.part == l.part)).map(|l| l.part.as_str()).collect::<Vec<_>>();
        if !resting.is_empty() {
            out.push(format!("{}: only resting. No fastener or positive stop established", named(resting)));
        }
        if self.n_groups_lifted == 0 && self.n_parts < 2 {
            out.push(format!("{} part(s) and nothing they stand on: there is nothing to lift them off", self.n_parts));
        }
        if !floating.is_empty() {
            out.push(format!("{}: touches nothing within {TOUCH_MM} mm, so there was nothing to lift it off. Place what holds it", named(floating)));
        }
        if !self.held_by_wire.is_empty() {
            out.push(format!(
                "{}: only a wire holds it. Fix it to the rest, or say on which wire it sits on purpose, (relate PART WIRE hanging)",
                named(self.held_by_wire.iter().map(String::as_str).collect())
            ));
        }
        if !wires.is_empty() {
            out.push(format!("{}: what bends is not lifted", named(wires)));
        }
        if !self.unproven.is_empty() {
            out.push(format!("{}: whether it holds, as no lift of it was settled", named(self.unproven.iter().map(String::as_str).collect())));
        }
        if self.n_unbounded_skipped > 0 {
            out.push(format!("{}: no proven bounds, so it was not lifted, nor the others off it", named(self.unbounded.iter().map(String::as_str).collect())));
        }
        out
    }

    pub fn problems(&self) -> Vec<String> {
        let floating = self.floating.iter().filter(|f| !f.empty_holes.is_empty());
        self.loaded
            .findings
            .iter()
            .map(|f| &f.detail)
            .chain(self.unfastened.iter().map(|l| &l.detail))
            .chain(floating.map(|f| &f.detail))
            .map(|d| format!("[retention] {d}"))
            .collect()
    }
}

/// One movable part's surroundings at rest.
struct Rest {
    part: usize,
    /// Parts whose boxes come within the lift and end gap, and within a slide.
    near: Vec<usize>,
    along: Vec<usize>,
    rest: Vec<(usize, PairQueryResult)>,
    touching: Vec<usize>,
}

/// What lifting one group showed.
struct Lifted {
    group: usize,
    lead: usize,
    /// Parts outside the group it touched at rest.
    touching: Vec<usize>,
    probed: bool,
    hooked: Vec<usize>,
    rotation: Option<(V3, f64)>,
    /// Groups it touches that it moves along as the model runs.
    joints: Vec<usize>,
    /// Touches nothing outside the group.
    floating: bool,
    /// The path proven: its label, direction, motion and travel (mm).
    free: Option<(String, V3, Motion, f64)>,
    /// The first path a sweep left unresolved.
    unsettled: Option<Unsettled>,
    holes: Vec<EmptyHole>,
    grid: f64,
    unresolved: usize,
    sweeps: usize,
}

/// A path a sweep could not settle: what was tried, about which pivot, carrying which groups.
#[derive(Clone)]
struct Unsettled {
    label: String,
    direction: V3,
    tried: Motion,
    travel: f64,
    rotation: Option<(V3, f64)>,
    hooked: Vec<usize>,
}

/// What carrying a group along one bolt path showed: the proof if it passed (the groups carried
/// and every part moved), else the first sweep left unresolved.
#[derive(Default)]
struct Carried {
    freed: Option<(Unsettled, Vec<usize>)>,
    unsettled: Option<Unsettled>,
    unresolved: usize,
    sweeps: usize,
}

/// `f` of each item in parallel, up to the first in order whose answer is `done`: what trying them
/// one at a time and stopping there would give.
fn up_to_first<T: Sync, A: Send>(items: &[T], f: impl Fn(&T) -> Result<A, String> + Sync, done: impl Fn(&A) -> bool + Sync) -> Result<Vec<A>, String> {
    let first = AtomicUsize::new(usize::MAX);
    let found: Vec<Option<Result<A, String>>> = items
        .par_iter()
        .enumerate()
        .map(|(k, item)| {
            // `first` only falls, so every item up to its last value is tried.
            (k <= first.load(Ordering::Relaxed)).then(|| {
                let answer = f(item);
                if answer.as_ref().map_or(true, &done) {
                    first.fetch_min(k, Ordering::Relaxed);
                }
                answer
            })
        })
        .collect();
    found.into_iter().take(first.into_inner().saturating_add(1)).flatten().collect()
}

/// Does `test` hold of any of `pairs`? The one it last held of is tried first.
fn any_pair(pairs: &[(usize, usize)], last: &AtomicUsize, test: impl Fn(usize, usize) -> bool) -> bool {
    let hint = last.load(Ordering::Relaxed);
    if pairs.get(hint).is_some_and(|&(m, j)| test(m, j)) {
        return true;
    }
    let found = pairs.iter().enumerate().position(|(k, &(m, j))| k != hint && test(m, j));
    if let Some(k) = found {
        last.store(k, Ordering::Relaxed);
    }
    found.is_some()
}

/// Union-find over part indices: the lowest index of each part's connected component.
pub(crate) fn components(n: usize, bonds: impl IntoIterator<Item = (usize, usize)>) -> Vec<usize> {
    fn find(up: &mut [usize], mut a: usize) -> usize {
        while up[a] != a {
            up[a] = up[up[a]];
            a = up[a];
        }
        a
    }
    let mut up: Vec<usize> = (0..n).collect();
    for (a, b) in bonds {
        let (ra, rb) = (find(&mut up, a), find(&mut up, b));
        up[ra.max(rb)] = ra.min(rb);
    }
    (0..n).map(|i| find(&mut up, i)).collect()
}

/// Is part `k` solid at world point `at`? A point outside its world box needs no field.
pub(crate) fn solid_at(scene: &AssemblyScene, k: usize, at: V3) -> bool {
    let p = &scene.parts[k];
    (0..3).all(|c| at[c] >= p.world_aabb.lo[c] && at[c] <= p.world_aabb.hi[c]) && scene.shapes[p.shape_id].is_solid_world(at, &p.pose, &scene.ctx)
}

/// Heat-set inserts and the parts that hold them.
fn heat_set_bonds(scene: &AssemblyScene) -> Vec<(usize, usize)> {
    scene.inserts().iter().flat_map(|i| i.hosts().map(move |host| (i.part, host))).collect()
}

/// The bought units of several parts, by index (a motor's rotor and housing, a servo's output and
/// case). A unit is an instance whose parts are all bodies one file defines under one catalog
/// record, at least two different ones; copies of one part placed side by side (four feet) are not
/// one. `screws` counts a fastener as a body of its record (a clamp collar's own screws).
pub(crate) fn bought_units(scene: &AssemblyScene, screws: bool) -> Vec<Vec<usize>> {
    let parts = &scene.parts;
    let mut under: std::collections::BTreeMap<&str, Vec<usize>> = std::collections::BTreeMap::new();
    for (k, p) in parts.iter().enumerate() {
        if let Some((parent, _)) = p.name.rsplit_once('/') {
            under.entry(parent).or_default().push(k);
        }
    }
    under
        .into_values()
        .filter(|ks| {
            let first = &parts[ks[0]];
            ks.iter().all(|&k| first.same_unit(&parts[k]) && (screws || !parts[k].is_fastener())) && ks.iter().any(|&k| parts[k].shape_id != parts[ks[0]].shape_id)
        })
        .collect()
}

/// The bodies of one bought unit: its vendor holds them together, so they leave nothing as one.
pub(crate) fn unit_bonds(scene: &AssemblyScene) -> Vec<(usize, usize)> {
    bought_units(scene, false).iter().flat_map(|ks| ks[1..].iter().map(|&k| (ks[0], k))).collect()
}

fn motion_samples(scene: &AssemblyScene) -> Vec<Vec<RigidTransform>> {
    // Moments the model's own motion is sampled at, to tell a joint from a loose part.
    match scene.t_span {
        Some((t0, t1)) if t0 < t1 => [t0, 0.5 * (t0 + t1), t1].iter().map(|&t| scene.poses_at(t).1).collect(),
        _ => Vec::new(),
    }
}

/// The pieces of one bought unit whose file puts them in assemblies of their own, since they go on
/// one after another (an encoder's base under its screws, then its cover): once built, its vendor's
/// catches hold them as [`unit_bonds`] says of bodies side by side. An instance whose parts are all
/// of one catalog record, no body of it twice: two motors under one instance are two units.
fn piece_bonds(scene: &AssemblyScene) -> Vec<(usize, usize)> {
    let parts = &scene.parts;
    let mut under: std::collections::BTreeMap<&str, Vec<usize>> = std::collections::BTreeMap::new();
    for (k, p) in parts.iter().enumerate() {
        for (cut, _) in p.name.match_indices('/') {
            under.entry(&p.name[..cut]).or_default().push(k);
        }
    }
    let moments = std::cell::LazyCell::new(|| motion_samples(scene));
    let one_unit = |ks: &Vec<usize>| {
        let first = &parts[ks[0]];
        let mut shapes: Vec<_> = ks.iter().map(|&k| parts[k].shape_id).collect();
        shapes.sort_unstable();
        shapes.dedup();
        if ks.len() < 2 || first.record_id.is_none() || shapes.len() != ks.len() || ks.iter().any(|&k| parts[k].record_id != first.record_id || parts[k].is_fastener()) {
            return false;
        }
        // A catalog can sell a kit. A change of relative pose at a sampled
        // moment rules out treating the whole kit as a single rigid unit.
        !ks.iter().any(|&k| parts[k].is_moving)
            || moments.iter().all(|poses| {
                let moved = poses[first.id].compose(&first.pose.inverse());
                ks.iter().all(|&k| same_pose(&moved.compose(&parts[k].pose), &poses[k]))
            })
    };
    under.values().filter(|ks| one_unit(ks)).flat_map(|ks| ks[1..].iter().map(|&k| (ks[0], k))).collect()
}

/// How close outside a bearing's outer diameter (mm) a bore seats it: a printed bore's play.
const SEAT_GAP_MM: f64 = 0.15;

/// Catalog bearings and the parts whose bores seat them: a part with material within
/// [`SEAT_GAP_MM`] outside the outer diameter at mid width on 4 of 16 rays, where such parts
/// together hold 14 of the 16 (a housing's bore, or both halves of a split one).
fn bearing_bonds(scene: &AssemblyScene) -> Vec<(usize, usize)> {
    let parts = &scene.parts;
    parts
        .par_iter()
        .enumerate()
        .filter_map(|(b, p)| Some((b, p, p.bearing?)))
        .flat_map_iter(|(b, p, spec)| {
            let r = 0.5 * spec.outer_diameter_mm;
            let rays: Vec<[V3; 3]> = (0..16)
                .map(|k| {
                    let (s, c) = (std::f64::consts::TAU * k as f64 / 16.0).sin_cos();
                    [0.02, 0.5 * SEAT_GAP_MM, SEAT_GAP_MM].map(|g| p.pose.apply_point([(r + g) * c, (r + g) * s, 0.0]))
                })
                .collect();
            let reach = p.world_aabb.expand(SEAT_GAP_MM + 0.1);
            let held: Vec<(usize, [bool; 16])> = (0..parts.len())
                .filter(|&k| k != b && !parts[k].is_fastener() && !p.same_unit(&parts[k]) && parts[k].world_aabb.intersect(&reach).is_some())
                .map(|k| (k, std::array::from_fn(|d| rays[d].iter().any(|&w| solid_at(scene, k, w)))))
                .filter(|(_, on)| on.iter().filter(|&&x| x).count() >= 4)
                .collect();
            let all = (0..16).filter(|&d| held.iter().any(|(_, on)| on[d])).count();
            let out: Vec<(usize, usize)> = if all >= 14 { held.into_iter().map(|(k, _)| (b, k)).collect() } else { Vec::new() };
            out
        })
        .collect()
}

/// The 26 directions of a cube's faces, edges and corners in `frame`, labelled.
fn directions(frame: Option<&RigidTransform>, out: &mut Vec<(String, V3)>) {
    const AXES: [&str; 3] = ["X", "Y", "Z"];
    for i in -1i32..=1 {
        for j in -1i32..=1 {
            for k in -1i32..=1 {
                let v = [i as f64, j as f64, k as f64];
                let Some(u) = unit(frame.map_or(v, |f| f.apply_vec(v))) else { continue };
                if out.iter().any(|(_, e)| dot(*e, u) > 1.0 - 1e-9) {
                    continue;
                }
                let mut label = if frame.is_some() { "local".to_string() } else { String::new() };
                for (c, s) in [i, j, k].into_iter().zip(AXES) {
                    if c != 0 {
                        label += if c > 0 { "+" } else { "-" };
                        label += s;
                    }
                }
                out.push((label, u));
            }
        }
    }
}

/// The relative motion of a neighbour expressed in the group's loaded frame.
/// For x' = R x + t, a point on the rotation axis perpendicular to it is
/// (t_perp + cot(theta/2) axis × t) / 2. The sweep still has to prove the turn.
fn joint_axis(lead: usize, other: usize, moments: &[Vec<RigidTransform>], frame: &RigidTransform) -> Option<(V3, V3)> {
    let relative = |poses: &[RigidTransform]| poses[lead].inverse().compose(&poses[other]);
    moments.windows(2).find_map(|w| {
        let delta = relative(&w[1]).compose(&relative(&w[0]).inverse());
        let r = delta.r;
        let skew = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
        let denom = 3.0 - r[0][0] - r[1][1] - r[2][2];
        if denom <= 1e-12 {
            return None;
        }
        let axis = unit(skew)?;
        let t = sub(delta.t, scale(axis, dot(axis, delta.t)));
        let pivot = scale(add(t, scale(cross(skew, t), 1.0 / denom)), 0.5);
        Some((frame.apply_point(pivot), frame.apply_vec(axis)))
    })
}

/// Candidate paths for a group whose empty bolt holes are on a fixed mate.
/// A moving partner can locate an off-centre shaft. Only the pivot and direction
/// are inferred here. The same continuous sweep as for withdrawal decides.
fn bolt_paths(group: &Lifted, axes: &[V3], moments: &[Vec<RigidTransform>], scene: &AssemblyScene, lift: f64) -> Vec<(Motion, SweptPath)> {
    let mut paths = Vec::new();
    for &direction in axes {
        paths.push((Motion::Lifts, SweptPath::Linear { direction, travel_mm: lift }));
        paths.push((Motion::Slides, SweptPath::Linear { direction, travel_mm: SLIDE_MM }));
    }
    let centroid = scale(group.holes.iter().fold([0.0; 3], |p, h| add(p, h.at)), 1.0 / group.holes.len() as f64);
    let joints = group.touching.iter().filter_map(|&j| joint_axis(group.lead, j, moments, &scene.parts[group.lead].pose));
    for (axis_origin, axis) in joints.chain(axes.iter().map(|&u| (centroid, u))) {
        let radius = |p| ink::v3::norm(cross(sub(p, axis_origin), axis));
        let angle = group.holes.iter().map(|h| h.diameter_mm / radius(h.at)).fold(0.0, f64::max).to_degrees().clamp(2.0, 30.0);
        // A turn around a single coaxial hole does not displace the pattern.
        if !group.holes.iter().any(|h| 2.0 * radius(h.at) * (0.5 * angle.to_radians()).sin() >= h.diameter_mm * 0.5) {
            continue;
        }
        for angle_deg in [angle, -angle] {
            paths.push((Motion::Spins, SweptPath::Rotate { axis_origin, axis, angle_deg }));
        }
    }
    // Last, so a group with room for more is reported by the farther motion.
    if PLAY_MM < lift {
        paths.extend(axes.iter().map(|&direction| (Motion::Lifts, SweptPath::Linear { direction, travel_mm: PLAY_MM })));
    }
    paths
}

/// Lift every group of fastened parts by `opts.lift_mm` along each candidate direction, all else
/// in place.
pub fn check_retention(scene: &AssemblyScene, opts: &RetentionOptions) -> Result<RetentionResult, String> {
    check_retention_within(scene, opts, SWEEP_EVALS)
}

fn contact_at_rest(scene: &AssemblyScene, i: usize, j: usize, precision: PrecisionPreset) -> PairQueryResult {
    let (a, b) = (&scene.parts[i], &scene.parts[j]);
    let query =
        |precision| pair_query(&scene.shapes[a.shape_id], &a.pose, &scene.shapes[b.shape_id], &b.pose, &scene.ctx, &NarrowphaseOptions { precision, max_dist_mm: TOUCH_MM });
    let q = query(precision);
    // A draft separation bound can lack a contact witness on a narrow ledge.
    if q.upper_bound_mm > TOUCH_MM && q.lower_bound_mm <= TOUCH_MM && precision == PrecisionPreset::Draft && !b.is_fastener() {
        let fine = query(PrecisionPreset::Standard);
        if fine.upper_bound_mm <= TOUCH_MM {
            return fine;
        }
    }
    q
}

/// [`check_retention`] with `bolt_evals` field evaluations for each sweep along a bolt axis or
/// about a pivot (a test starves it).
fn check_retention_within(scene: &AssemblyScene, opts: &RetentionOptions, bolt_evals: usize) -> Result<RetentionResult, String> {
    let started = std::time::Instant::now();
    let lift = opts.lift_mm;
    if !(lift.is_finite() && lift > 0.0) {
        return Err(format!("lift must be finite and > 0 mm, got {lift}"));
    }
    let parts = &scene.parts;
    let n = parts.len();
    let bounded = |i: usize| scene.shapes[parts[i].shape_id].bounds_proven;
    let (mut n_fasteners, mut n_reference) = (0, 0);
    let unbounded: Vec<String> = (0..n).filter(|&i| !bounded(i)).map(|i| parts[i].name.clone()).collect();
    let mut movers = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if p.is_fastener() {
            n_fasteners += 1;
        } else if p.role == PartRole::Reference {
            n_reference += 1;
        } else if bounded(i) {
            movers.push(i);
        }
    }
    let mut shapes: Vec<usize> = parts.iter().map(|p| p.shape_id).collect();
    shapes.sort_unstable();
    shapes.dedup();
    shapes.par_iter().for_each(|&sid| prepare_shape(&scene.shapes[sid], &scene.ctx));
    // Material volume (mm³) of each shape, sampled at the centres of a 16³ grid over its box: an
    // L bracket's box is mostly air. It only decides which side of a joint is named.
    let mut material = vec![0.0; scene.shapes.len()];
    for (sid, v) in shapes
        .par_iter()
        .map(|&sid| {
            let sh = &scene.shapes[sid];
            let (lo, hi) = (sh.local_aabb.lo, sh.local_aabb.hi);
            let size = sub(hi, lo);
            let box_volume = size[0] * size[1] * size[2];
            if !box_volume.is_finite() {
                return (sid, f64::INFINITY);
            }
            const N: usize = 16;
            let at = |k: usize, c: usize| lo[c] + (k as f64 + 0.5) / N as f64 * size[c];
            let solid = (0..N * N * N).filter(|&k| sh.is_solid_local([at(k % N, 0), at(k / N % N, 1), at(k / (N * N), 2)], &scene.ctx)).count();
            (sid, box_volume * solid as f64 / (N * N * N) as f64)
        })
        .collect::<Vec<_>>()
    {
        material[sid] = v;
    }

    let end_gap = 0.5 * lift;
    let fd = FreeDirectionsOptions { precision: opts.precision, ..FreeDirectionsOptions::default() };
    let swept = swept_options(&fd, scene.ctx.t);
    let zones = ThreadZones::new(scene);
    let np = |max_dist_mm| NarrowphaseOptions { max_dist_mm, precision: opts.precision };
    let query = |m: usize, pose: &RigidTransform, j: usize, max_dist: f64| {
        let (me, other) = (&parts[m], &parts[j]);
        pair_query(&scene.shapes[me.shape_id], pose, &scene.shapes[other.shape_id], &other.pose, &scene.ctx, &np(max_dist))
    };
    // A part without bounds is near no other: it can neither be proven clear of one nor to stop it.
    let gap = |a: usize, b: usize| if bounded(a) && bounded(b) { parts[a].world_aabb.gap_down(&parts[b].world_aabb) } else { f64::INFINITY };
    let reach = lift + end_gap.max(TOUCH_MM);

    // A. What each movable part touches at rest.
    let rests: Vec<Rest> = movers
        .par_iter()
        .map(|&i| {
            // A part whose box starts farther than the lift plus the end gap stays clear of it.
            let near: Vec<usize> = (0..n).filter(|&j| j != i && gap(i, j) <= reach).collect();
            let mut out = Rest { part: i, near, along: Vec::new(), rest: Vec::new(), touching: Vec::new() };
            out.rest = out.near.iter().map(|&j| (j, contact_at_rest(scene, i, j, opts.precision))).collect();
            out.touching = out.rest.iter().filter(|(_, r)| r.upper_bound_mm <= TOUCH_MM).map(|&(j, _)| j).collect();
            if out.touching.is_empty() {
                return out;
            }
            out.along = (0..n).filter(|&j| j != i && gap(i, j) <= SLIDE_MM + TOUCH_MM).collect();
            out
        })
        .collect();
    let mut rest_of = vec![None; n];
    for (k, r) in rests.iter().enumerate() {
        rest_of[r.part] = Some(k);
    }

    // B. Bonds, and the rigid groups they make.
    let tol = opts.precision.tol_mm();
    // An overlap a declared zone excuses holds only if no move a hair past its depth, along a
    // face, edge or corner of a cube in the world or the part's own frame, is proven to leave it.
    let captures_overlap = |i: usize, j: usize, q: &PairQueryResult| {
        let shift = q.max_penetration_mm + 3.0 * tol;
        let mut ways = Vec::new();
        directions(None, &mut ways);
        directions(Some(&parts[i].pose), &mut ways);
        !ways.iter().any(|(_, u)| query(i, &RigidTransform::from_translation(scale(*u, shift)).compose(&parts[i].pose), j, shift).lower_bound_mm >= 0.0)
    };
    let overlaps: Vec<(usize, usize, bool)> = rests
        .par_iter()
        .flat_map_iter(|r| r.rest.iter().map(move |(j, q)| (r.part, *j, q)))
        .filter_map(|(i, j, q)| match scene.swept_contact_pair(i, j) {
            Some(_) if q.is_penetrating => Some((i, j, captures_overlap(i, j, q))),
            _ => (q.is_penetrating && q.max_penetration_mm > tol).then_some((i, j, true)),
        })
        .collect();
    let mut released: Vec<(usize, usize)> = overlaps.iter().filter(|o| !o.2).map(|&(i, j, _)| (i.min(j), i.max(j))).collect();
    released.sort_unstable();
    released.dedup();
    let mut bonds = crate::attachment::captures(scene, true);
    // The shank can stop a part sliding out of a closed hole even with air under
    // the head. That establishes capture, but the head cannot be counted as seated.
    // Ask once per screw, before grouping can hide the interface entirely.
    let head_gaps = (0..n)
        .into_par_iter()
        .filter_map(|s| {
            let joint = scene.screw(s)?;
            // Shoulder screws can seat on the shoulder and deliberately leave a pivot free.
            if !joint.profile.is_headed || joint.profile.r_shank > joint.profile.r_maj || joint.holds() != Some(true) {
                return None;
            }
            let thread = joint.thread?;
            let first = scene.layers(s)?.first()?;
            if -first.top <= HEAD_CLEARANCE_MM || first.part == thread.part || first.top < thread.engaged_z.1 || scene.round(s)?.iter().any(|&(_, z)| z == 0.0) {
                return None;
            }
            // A jack screw can be locked by nuts on either side of the work.
            // The near nut bears on the work in place of the head.
            let nut = |i: usize| parts[i].fastener.as_ref().is_some_and(|f| f.kind == crate::fastener::FastenerKind::Nut);
            if nut(first.part) && nut(thread.part) {
                return None;
            }
            Some(format!(
                "{} has a sampled gap of {:.3} mm under its head above {}. Seat the head or check what holds the part.",
                parts[s].name, -first.top, parts[first.part].name
            ))
        })
        .collect();
    bonds.extend(loaded::split_bonds(scene, &bonds));
    bonds.extend(overlaps.iter().filter(|o| o.2).map(|&(i, j, _)| (i, j)));
    bonds.extend(heat_set_bonds(scene));
    bonds.extend(unit_bonds(scene));
    bonds.extend(piece_bonds(scene));
    let fittings = loaded::shaft_bonds(scene);
    bonds.extend_from_slice(&fittings.bonds);
    bonds.extend(scene.holds.iter().map(|&(a, b, _)| (a, b)));
    bonds.extend(bearing_bonds(scene));
    // A part its screw's head does not press on is held only if it cannot get out from under it. Each group of such parts is tried on its own.
    let mut loose = crate::attachment::loose(scene, TOUCH_MM);
    let kept = |loose: &[(usize, usize)]| bonds.iter().copied().filter(|b| !loose.contains(b)).collect::<Vec<_>>();
    if !loose.is_empty() {
        let apart = components(n, kept(&loose));
        let mut groups: Vec<usize> = loose.iter().map(|l| apart[l.1]).collect();
        groups.sort_unstable();
        groups.dedup();
        let away = groups.par_iter().map(|&g| {
            let (mine, others): (Vec<usize>, Vec<usize>) = (0..n).filter(|&k| bounded(k) || apart[k] == g).partition(|&k| apart[k] == g);
            let mut screws: Vec<usize> = loose.iter().filter(|l| apart[l.1] == g && apart[l.0] != g).map(|l| l.0).collect();
            screws.sort_unstable();
            screws.dedup();
            if screws.is_empty() || !mine.iter().chain(&screws).all(|&k| bounded(k)) {
                return Ok(false);
            }
            let mut ways = Vec::new();
            directions(None, &mut ways);
            directions(Some(&parts[mine[0]].pose), &mut ways);
            for (_, u) in ways.into_iter().filter(|(_, u)| screws.iter().all(|&s| dot(parts[s].pose.apply_vec([0.0, 0.0, 1.0]), *u).abs() < 1e-6)) {
                // Till all of it is past every head it was under.
                let along = |ks: &[usize], far: bool| {
                    let ends = ks.iter().map(|&k| (0..3).map(|c| u[c] * if (u[c] > 0.0) == far { parts[k].world_aabb.hi[c] } else { parts[k].world_aabb.lo[c] }).sum::<f64>());
                    if far { ends.fold(f64::NEG_INFINITY, f64::max) } else { ends.fold(f64::INFINITY, f64::min) }
                };
                let travel_mm = (along(&screws, true) - along(&mine, false)).max(SLIDE_MM);
                let clears = |evals: usize, others: &[usize]| {
                    let budget = Budget { max_evals: evals, decide: true, zones: false, released: &released, decisive: None, settled: None };
                    let names = |ks: &[usize]| ks.iter().map(|&k| parts[k].name.clone()).collect::<Vec<_>>();
                    check_swept_with_budget(scene, &names(&mine), Some(&names(others)), &SweptPath::Linear { direction: u, travel_mm }, &swept, budget, &zones).map(|r| r.passed)
                };
                // Mostly it is the screw itself that stops it, in a hole that is closed: that is asked first, and at a glance.
                if clears(GLANCE_EVALS, &screws)? && clears(SWEEP_EVALS, &others)? {
                    return Ok(true);
                }
            }
            Ok(false)
        });
        let away: Vec<bool> = away.collect::<Result<_, String>>()?;
        loose.retain(|l| groups.iter().zip(&away).any(|(&g, &away)| away && apart[l.1] == g));
    }
    let root = components(n, kept(&loose));
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, &r) in root.iter().enumerate() {
        members[r].push(i);
    }
    let volume = |g: usize| members[g].iter().map(|&k| material[parts[k].shape_id]).sum::<f64>();
    // The larger of two groups, by material, then index.
    let larger = |a: usize, b: usize| (volume(a), a) > (volume(b), b);
    let groups: Vec<usize> = (0..n).filter(|&g| !members[g].is_empty()).collect();
    // The lead names a group: its largest part that is not a fastener.
    let lead = |g: usize| {
        members[g].iter().copied().filter(|&k| !parts[k].is_fastener()).max_by(|&a, &b| parts[a].world_aabb.volume().total_cmp(&parts[b].world_aabb.volume()).then(b.cmp(&a)))
    };
    let bends = |k: usize| parts[k].flexible_cable || scene.ties.get(k) == Some(&true);
    let liftable: Vec<usize> = groups
        .iter()
        .copied()
        .filter(|&g| members[g].iter().any(|&k| rest_of[k].is_some()) && members[g].iter().all(|&k| parts[k].role != PartRole::Reference && bounded(k)))
        .collect();
    let moments = motion_samples(scene);

    // C. Lift each group as one rigid body against everything outside it.
    let mut lifted: Vec<Lifted> = liftable
        .par_iter()
        .map(|&g| {
            let mine = &members[g];
            let inside = |k: usize| root[k] == g;
            let lead = lead(g).expect("a liftable group holds a mover");
            let mut out = Lifted {
                group: g,
                lead,
                touching: Vec::new(),
                probed: false,
                hooked: Vec::new(),
                rotation: None,
                joints: Vec::new(),
                floating: false,
                free: None,
                unsettled: None,
                holes: Vec::new(),
                grid: GRID_MM,
                unresolved: 0,
                sweeps: 0,
            };
            let mut touching: Vec<usize> = mine.iter().filter_map(|&m| rest_of[m]).flat_map(|r| rests[r].touching.iter().copied()).filter(|&j| !inside(j)).collect();
            // An outside part bearing on a fastener of the group touches it too.
            touching.extend(rests.iter().filter(|r| !inside(r.part) && r.touching.iter().any(|&f| inside(f) && parts[f].is_fastener())).map(|r| r.part));
            touching.sort_unstable();
            touching.dedup();
            out.touching = touching;
            // Keep the evidence of a disconnected wire, even though there is no rigid
            // lift or missing-bolt test for a flexible cable or an adhesive backing.
            let skip_lift = mine.iter().all(|&k| bends(k) || parts[k].adhesive || parts[k].is_fastener());
            if out.touching.is_empty() {
                // Apart from a larger group (the whole assembly as one group, or the largest of two
                // apart from each other, is what the rest leaves).
                out.floating = groups.iter().any(|&h| h != g && members[h].iter().any(|&k| !parts[k].is_fastener()) && larger(h, g));
                if out.floating && !skip_lift {
                    // Its holes, looked for across the gap to each part near it.
                    for r in mine.iter().filter(|&&m| !parts[m].is_fastener()).filter_map(|&m| rest_of[m]).map(|r| &rests[r]) {
                        let mates: Vec<usize> = mine.iter().copied().filter(|&k| k != r.part).collect();
                        for &(j, _) in r.rest.iter().filter(|(j, _)| !parts[*j].is_fastener()) {
                            let q = query(r.part, &parts[r.part].pose, j, reach);
                            let (Some(wa), Some(wb)) = (q.witness_a, q.witness_b) else { continue };
                            if !(q.upper_bound_mm <= reach) {
                                continue;
                            }
                            let across = (q.upper_bound_mm + 2.0 * RAY_STEP_MM).min(reach);
                            let theirs: Vec<usize> = members[root[j]].iter().copied().filter(|&k| k != j).collect();
                            let (mut holes, mut grid, _) = empty_holes(scene, r.part, j, wa, wb, &r.near, &mates, &theirs, across);
                            if holes.is_empty() {
                                let near_j: Vec<usize> = (0..n).filter(|&k| k != j && gap(j, k) <= reach).collect();
                                let (back, g, _) = empty_holes(scene, j, r.part, wb, wa, &near_j, &theirs, &mates, across);
                                (holes, grid) = (back, grid.max(g));
                            }
                            out.grid = out.grid.max(grid);
                            out.holes.extend(holes);
                        }
                    }
                }
                return Ok(out);
            }
            if skip_lift {
                return Ok(out);
            }
            // Members farther than the travel from every outside box cannot meet anything, so
            // the sweep follows the group's interface, not its size. Nearest pairs first.
            let cross = |within: f64| {
                let mut pairs: Vec<(f64, usize, usize)> =
                    mine.iter().flat_map(|&m| (0..n).filter(move |&j| !inside(j)).map(move |j| (gap(m, j), m, j))).filter(|&(d, ..)| d <= within).collect();
                pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
                let pairs: Vec<(usize, usize)> = pairs.into_iter().map(|(_, m, j)| (m, j)).collect();
                let mut moving: Vec<usize> = pairs.iter().map(|&(m, _)| m).collect();
                let mut placed: Vec<usize> = pairs.iter().map(|&(_, j)| j).collect();
                for v in [&mut moving, &mut placed] {
                    v.sort_unstable();
                    v.dedup();
                }
                (pairs, moving, placed)
            };
            let (cross_lift, movers_lift, near) = cross(reach);
            let (cross_slide, movers_slide, along) = cross(SLIDE_MM + TOUCH_MM);
            out.probed = true;
            let names = |ids: &[usize]| ids.iter().map(|&j| parts[j].name.clone()).collect::<Vec<_>>();
            let (movers_lift, near_names, movers_slide, along_names) = (names(&movers_lift), names(&near), names(&movers_slide), names(&along));
            let mut candidates = Vec::new();
            directions(None, &mut candidates);
            directions(Some(&parts[lead].pose), &mut candidates);
            // Only a proven pass frees a group, so a capped budget can only leave it held.
            // The first of `candidates` proven that `stopped` does not rule out at its end.
            let first_free = |out: &mut Lifted, tried: Motion, travel: f64, moving: &[String], obstacles: &[String], stopped: &(dyn Fn(V3) -> bool + Sync)| -> Result<(), String> {
                // Every obstacle here stays put.
                let sweep = |dir: V3, only_clear: bool| {
                    let path = SweptPath::Linear { direction: dir, travel_mm: travel };
                    let budget = Budget { max_evals: SWEEP_EVALS, decide: true, zones: false, released: &released, decisive: only_clear.then_some(&|_: &str| true), settled: None };
                    check_swept_with_budget(scene, moving, Some(obstacles), &path, &swept, budget, &zones)
                };
                let take = |out: &mut Lifted, (label, dir): &(String, V3), r: SweptResult| {
                    out.sweeps += 1;
                    match r.status.as_str() {
                        "passed" => out.free = Some((label.clone(), *dir, tried, travel)),
                        "blocked" => {}
                        _ => {
                            out.unresolved += 1;
                            out.unsettled.get_or_insert_with(|| Unsettled { label: label.clone(), direction: *dir, tried, travel, rotation: None, hooked: Vec::new() });
                        }
                    }
                };
                let mut rest = &candidates[..];
                while let (None, None, [way, tail @ ..]) = (&out.free, &out.unsettled, rest) {
                    rest = tail;
                    if !stopped(way.1) {
                        take(out, way, sweep(way.1, false)?);
                    }
                }
                // Once one path is unresolved, only a proven one changes the answer.
                if out.free.is_none() && out.unsettled.is_some() {
                    let tried = up_to_first(
                        rest,
                        |way| if stopped(way.1) { Ok(None) } else { sweep(way.1, true).map(Some) },
                        |r: &Option<SweptResult>| r.as_ref().is_some_and(|r| r.passed),
                    )?;
                    for (way, r) in rest.iter().zip(tried) {
                        if let Some(r) = r {
                            take(out, way, r);
                        }
                    }
                }
                Ok(())
            };
            let at = |m: usize, dir: V3, travel: f64| RigidTransform::from_translation(scale(dir, travel)).compose(&parts[m].pose);
            // Lifted clear of everything near, else slid SLIDE_MM: the first direction proven.
            let last = AtomicUsize::new(0);
            first_free(&mut out, Motion::Lifts, lift, &movers_lift, &near_names, &|dir| {
                any_pair(&cross_lift, &last, |m, j| !(query(m, &at(m, dir, lift), j, end_gap).lower_bound_mm >= end_gap))
            })?;
            // A fastener bearing across the group's boundary clamps it: a slide against that
            // clamp (a T-nut in its slot, a bolt in an adjustment slot) is what friction holds by
            // design. A lift off empty holes is still tried where none of them stops it.
            let bears = |r: &Rest, side: bool| inside(r.part) == side && r.touching.iter().any(|&f| inside(f) != side && parts[f].is_fastener() && !loose.contains(&(f, r.part)));
            let clamped = rests.iter().any(|r| bears(r, true) || bears(r, false));
            // A group that moves along a part it touches as the model runs sits on a joint there:
            // a slide along it is by design.
            if out.free.is_none() {
                let rel = |poses: &[RigidTransform], j: usize| poses[j].inverse().compose(&poses[lead]);
                out.joints = out.touching.iter().filter(|&&j| moments.windows(2).any(|w| !same_pose(&rel(&w[0], j), &rel(&w[1], j)))).map(|&j| root[j]).collect();
                out.joints.sort_unstable();
                out.joints.dedup();
            }
            // A slide on the carriage is intentional. A slide on the fixed base
            // as well is not. Keep both partners in the swept obstacle set.
            let test_joint = out.touching.iter().any(|&j| !out.joints.contains(&root[j]));
            if out.free.is_none() && test_joint && !clamped {
                let last = AtomicUsize::new(0);
                first_free(&mut out, Motion::Slides, SLIDE_MM, &movers_slide, &along_names, &|dir| {
                    any_pair(&cross_slide, &last, |m, j| query(m, &at(m, dir, SLIDE_MM), j, 0.0).is_penetrating)
                })?;
            }
            let mut axes = Vec::new();
            if out.free.is_some() || out.unsettled.is_some() || test_joint {
                // Inside one bought component (a fitting's housing and its insert) holding is the vendor's.
                let faces: Vec<(&Rest, usize, V3, V3)> = mine
                    .iter()
                    .filter(|&&m| !parts[m].is_fastener())
                    .filter_map(|&m| rest_of[m])
                    .flat_map(|r| rests[r].rest.iter().map(move |(j, q)| (r, *j, q)))
                    .map(|(r, j, q)| (&rests[r], j, q))
                    .filter(|&(r, j, _)| {
                        !inside(j) && r.touching.contains(&j) && (!out.joints.contains(&root[j]) || out.unsettled.is_some()) && !parts[r.part].same_unit(&parts[j])
                    })
                    .filter_map(|(r, j, q)| Some((r, j, q.witness_a?, q.witness_b?)))
                    .collect();
                let searched: Vec<_> = faces
                    .par_iter()
                    .map(|&(r, j, wa, wb)| {
                        let mates: Vec<usize> = mine.iter().copied().filter(|&k| k != r.part).collect();
                        let theirs: Vec<usize> = members[root[j]].iter().copied().filter(|&k| k != j).collect();
                        let (mut holes, mut grid, mut normals) = empty_holes(scene, r.part, j, wa, wb, &r.near, &mates, &theirs, TOUCH_MM);
                        // From the other side: a bolt hole in the part it leaves, opening onto a
                        // slot or a bore in this one (a slot has no wall on every ray from here).
                        if holes.is_empty() && !parts[j].is_fastener() {
                            let near_j: Vec<usize> = (0..n).filter(|&k| k != j && gap(j, k) <= reach).collect();
                            let (back, g, back_normals) = empty_holes(scene, j, r.part, wb, wa, &near_j, &theirs, &mates, TOUCH_MM);
                            (holes, grid) = (back, grid.max(g));
                            normals = back_normals.into_iter().map(|n| scale(n, -1.0)).collect();
                        }
                        (holes, grid, normals)
                    })
                    .collect();
                for (holes, grid, normals) in searched {
                    for n in normals {
                        let axis = scale(n, -1.0);
                        if axes.iter().all(|&u| dot(axis, u) < 5f64.to_radians().cos()) {
                            axes.push(axis);
                        }
                    }
                    out.grid = out.grid.max(grid);
                    out.holes.extend(holes);
                }
            }
            if out.free.is_none() && out.unsettled.is_none() && !out.holes.is_empty() && (0..n).all(bounded) {
                // A hole can be found from either side. Never take its mate along:
                // the proof must separate the two groups the bolt would have joined.
                let mates: Vec<usize> = out.holes.iter().flat_map(|h| [&h.into, &h.through]).map(|name| root[scene.name_to_index[name]]).filter(|&r| r != g).collect();
                // Near a fastener is not under it: a lid's screw passing a board's edge does not
                // hold the board down. One that clamps the group stops it within the play it is
                // found across.
                let holds = |dir: V3| {
                    let stops = |m: usize, j: usize| query(m, &at(m, dir, TOUCH_MM + PLAY_MM), j, 0.0).is_penetrating;
                    rests.iter().any(|r| {
                        let mine = inside(r.part);
                        r.touching.iter().any(|&f| inside(f) != mine && parts[f].is_fastener() && if mine { stops(r.part, f) } else { stops(f, r.part) })
                    })
                };
                let paths = bolt_paths(&out, &axes, &moments, scene, lift);
                // Parts that stay put whatever is carried along.
                let stays = |part: &str| {
                    let r = root[scene.name_to_index[part]];
                    mates.contains(&r) || !liftable.contains(&r)
                };
                // With a path left unresolved already (`open`), only a proven one changes the
                // answer, and one not clear of a part that stays put is never proven.
                let carry = |(motion, path): &(Motion, SweptPath), open: bool| -> Result<Carried, String> {
                    let settled = Settled::default();
                    let mut out = Carried::default();
                    // What a fastener bears on may slide or turn against it by design.
                    if clamped && !matches!(path, SweptPath::Linear { direction, .. } if *motion == Motion::Lifts && !holds(*direction)) {
                        return Ok(out);
                    }
                    let mut moving = mine.clone();
                    let mut hooked = Vec::new();
                    loop {
                        out.sweeps += 1;
                        let budget = Budget {
                            max_evals: bolt_evals,
                            decide: true,
                            zones: false,
                            released: &released,
                            decisive: (open || out.unsettled.is_some()).then_some(&stays),
                            settled: Some(&settled),
                        };
                        let result = check_swept_with_budget(scene, &names(&moving), None, path, &swept, budget, &zones)?;
                        let (label, direction, travel, rotation) = match *path {
                            SweptPath::Linear { direction, travel_mm } => ("bolt axis", direction, travel_mm, None),
                            SweptPath::Rotate { axis_origin, axis, angle_deg } => ("rotation axis", axis, 0.0, Some((axis_origin, angle_deg))),
                            _ => unreachable!(),
                        };
                        let way = |hooked| Unsettled { label: label.into(), direction, tried: *motion, travel, rotation, hooked };
                        if result.passed {
                            out.freed = Some((way(hooked), moving));
                            break;
                        }
                        // Even an unresolved pair can suggest a group to carry.
                        // Only a fresh proof of the entire union can free it. Until one does, the
                        // first path left unresolved stands: the group is not proven held.
                        if result.status != "blocked" {
                            out.unresolved += 1;
                            out.unsettled.get_or_insert_with(|| way(hooked.clone()));
                        }
                        if (open || out.unsettled.is_some()) && settled.rules_out(stays) {
                            break;
                        }
                        let Some(blocker) = result.blocked_by else { break };
                        let b = root[scene.name_to_index[&blocker]];
                        if hooked.len() == MAX_HOOK_MERGES || mates.contains(&b) || !liftable.contains(&b) || hooked.contains(&b) {
                            break;
                        }
                        moving.extend_from_slice(&members[b]);
                        hooked.push(b);
                    }
                    Ok(out)
                };
                let mut take = |c: Carried| {
                    out.sweeps += c.sweeps;
                    out.unresolved += c.unresolved;
                    out.unsettled = out.unsettled.take().or(c.unsettled);
                    if let Some((way, moving)) = c.freed {
                        out.rotation = way.rotation;
                        out.free = Some((way.label, way.direction, way.tried, way.travel));
                        out.hooked = way.hooked;
                        out.touching.retain(|j| !moving.contains(j));
                    }
                    (out.free.is_some(), out.unsettled.is_some())
                };
                let mut rest = &paths[..];
                let mut state = (false, false);
                while let ((false, false), [path, tail @ ..]) = (state, rest) {
                    rest = tail;
                    state = take(carry(path, false)?);
                }
                if let (false, true) = state {
                    for c in up_to_first(rest, |path| carry(path, true), |c| c.freed.is_some())? {
                        take(c);
                    }
                }
            }
            Ok(out)
        })
        .collect::<Result<_, String>>()?;

    // D. A free group each of whose neighbours is smaller and comes off too is not listed: each
    // of its joints is listed from the smaller side, whose search covers both faces of it (two
    // groups that only rest on each other both lift off, and the smaller is named).
    let groups_of = |l: &Lifted| {
        let mut gs: Vec<usize> = l.touching.iter().map(|&j| root[j]).collect();
        gs.sort_unstable();
        gs.dedup();
        gs
    };
    // Where the larger of two is proven to come off the smaller, and only the smaller's own search was left unresolved, that
    // proof is the smaller's too, the other way, if nothing else is within its reach.
    let alone = |g: usize, h: usize, travel: f64| members[g].iter().all(|&m| (0..n).all(|k| root[k] == g || root[k] == h || gap(m, k) > travel));
    let mirrored: Vec<(usize, (String, V3, Motion, f64))> = lifted
        .iter()
        .filter_map(|l| {
            let (label, dir, motion, travel) = l.free.as_ref()?;
            let &[g] = groups_of(l).as_slice() else { return None };
            let straight = matches!(motion, Motion::Lifts | Motion::Slides) && label != "bolt axis" && l.hooked.is_empty();
            let open = lifted.iter().any(|m| m.group == g && m.free.is_none() && m.unsettled.is_some());
            let back = label
                .chars()
                .map(|c| {
                    if c == '+' {
                        '-'
                    } else if c == '-' {
                        '+'
                    } else {
                        c
                    }
                })
                .collect();
            (straight && open && larger(l.group, g) && alone(g, l.group, *travel)).then(|| (g, (back, scale(*dir, -1.0), *motion, *travel)))
        })
        .collect();
    for (g, free) in mirrored {
        lifted.iter_mut().filter(|m| m.group == g).for_each(|m| m.free = Some(free.clone()));
    }
    let free_of = |g: usize| lifted.iter().find(|l| l.group == g && l.free.is_some());
    let shadowed = |l: &Lifted| groups_of(l).iter().all(|&g| free_of(g).is_some() && larger(l.group, g));
    // Two groups with only a screw not known to hold through both: the smaller is in question where it would lift along that screw
    // if the screw were not there. The screw's head stops it here, or its shank stands in its hole's wall.
    let maybe = crate::attachment::captures(scene, false);
    let doubtful: rustc_hash::FxHashSet<usize> = maybe.iter().map(|m| m.0).collect();
    let lifts = |g: usize, along: V3| {
        let of = |ids: Vec<usize>| ids.into_iter().map(|k| parts[k].name.clone()).collect::<Vec<_>>();
        let sure = |k: &usize| !doubtful.contains(k);
        let moving: Vec<usize> = members[g].iter().copied().filter(sure).collect();
        let near = |k: usize| moving.iter().any(|&m| parts[m].world_aabb.expand(opts.lift_mm + TOUCH_MM).intersect(&parts[k].world_aabb).is_some());
        let others = of((0..n).filter(|&k| root[k] != g && sure(&k) && near(k)).collect());
        let budget = Budget { zones: false, released: &released, max_evals: SWEEP_EVALS, decide: true, ..Budget::full() };
        let path = SweptPath::Linear { direction: along, travel_mm: opts.lift_mm };
        check_swept_with_budget(scene, &of(moving), Some(&others), &path, &swept, budget, &zones).map_or(true, |r| r.status != "blocked")
    };
    let in_question = |g: usize| {
        let through = |s: usize| maybe.iter().any(|&(t, j)| t == s && larger(root[j], g));
        let axis = |s: usize| parts[s].pose.apply_vec([0.0, 0.0, 1.0]);
        maybe.iter().filter(|&&(s, k)| root[k] == g && through(s)).any(|&(s, _)| lifts(g, axis(s)) || lifts(g, scale(axis(s), -1.0)))
    };
    // A slot nut moves with the screw and the plate. The slot lips are
    // outside that group. Check the two sides bear on the same support,
    // even when the smaller group we slid was the support itself.
    let slot_clamps = |l: &Lifted, direction: V3| {
        let &[other] = groups_of(l).as_slice() else { return None };
        let bears = |a: usize, b: usize, toward: V3| {
            let at = RigidTransform::from_translation(scale(toward, PLAY_MM)).compose(&parts[a].pose);
            query(a, &at, b, 0.0).is_penetrating
        };
        for (g, mate) in [(l.group, other), (other, l.group)] {
            let mut clamps = Vec::new();
            for &s in &members[g] {
                let Some(joint) = scene.screw(s) else { continue };
                let Some(thread) = joint.thread else { continue };
                let nut = thread.part;
                if root[nut] != g || parts[nut].receiver_kind != Some(ThreadedReceiverKind::TNut) || !joint.profile.is_headed || joint.holds() != Some(true) {
                    continue;
                }
                let axis = parts[s].pose.apply_vec([0., 0., 1.]);
                if dot(axis, direction).abs() > 1e-6 {
                    continue;
                }
                let Some(rail) = scene.layers(s).and_then(|layers| layers.first()).filter(|r| r.top == 0.0 && r.part != nut) else { continue };
                let rail = rail.part;
                let down = scale(axis, -1.);
                if root[rail] != g || !bears(s, rail, down) {
                    continue;
                }
                let Some(r) = rest_of[rail] else { continue };
                for &beam in &rests[r].touching {
                    if root[beam] == mate && bears(nut, beam, axis) && bears(rail, beam, down) {
                        clamps.push((rail, beam, dot(parts[s].pose.t, direction), joint.profile.r_way));
                    }
                }
            }
            let Some(&(rail, beam, ..)) = clamps.first() else { continue };
            let across = |a, b| (a, b) == (rail, beam) || (a, b) == (beam, rail);
            if !clamps.iter().all(|&(a, b, ..)| across(a, b)) || !l.holes.iter().all(|h| across(scene.name_to_index[&h.through], scene.name_to_index[&h.into])) {
                continue;
            }
            // Require separate head footprints along the slide. A single station can pivot.
            let left = clamps.iter().map(|&(_, _, x, r)| x + r).fold(f64::INFINITY, f64::min);
            let right = clamps.iter().map(|&(_, _, x, r)| x - r).fold(f64::NEG_INFINITY, f64::max);
            if left < right {
                return Some((rail, clamps.len()));
            }
        }
        None
    };
    let (mut unfastened, mut resting, mut friction) = (Vec::new(), Vec::new(), Vec::new());
    let mut unproven = Vec::new();
    for l in &lifted {
        if l.holes.is_empty() && in_question(l.group) {
            unproven.push(parts[l.lead].name.clone());
            continue;
        }
        if !(l.free.is_some() && !shadowed(l) || l.free.is_none() && l.unsettled.is_some()) {
            continue;
        }
        // A group proven free is reported by that proof; else by the first path left unresolved.
        let unsettled = l.unsettled.as_ref().filter(|_| l.free.is_none());
        let (label, dir, motion, travel) = l.free.clone().unwrap_or_else(|| {
            let u = unsettled.expect("unsettled");
            (u.label.clone(), u.direction, Motion::Unproven, u.travel)
        });
        let (rotation, carried) = unsettled.map_or((l.rotation, &l.hooked), |u| (u.rotation, &u.hooked));
        if motion == Motion::Unproven && l.holes.is_empty() {
            unproven.push(parts[l.lead].name.clone());
            continue;
        }
        let part = parts[l.lead].name.clone();
        let mut moves_with: Vec<String> = members[l.group].iter().filter(|&&k| k != l.lead).map(|&k| parts[k].name.clone()).collect();
        moves_with.sort();
        let mut leaves: Vec<String> = l.touching.iter().filter(|&&j| !carried.contains(&root[j])).map(|&j| parts[j].name.clone()).collect();
        leaves.sort();
        let with = match moves_with.len() {
            0 => String::new(),
            k => format!(" with {k} part(s) fastened to it ({})", moves_with.join(", ")),
        };
        let hooked: Vec<_> = carried.iter().filter_map(|&g| lead(g)).map(|k| parts[k].name.clone()).collect();
        let with = if hooked.is_empty() { with } else { format!("{with}, carrying {}", hooked.join(", ")) };
        let way = format!("{label} ({:.3}, {:.3}, {:.3})", dir[0], dir[1], dir[2]);
        let moves = match motion {
            // Something may stop it further on: only the joint is shown to open.
            Motion::Lifts if label == "bolt axis" => format!("{part}{with} moves at least {travel} mm along {way} off {}", leaves.join(", ")),
            Motion::Lifts => format!("{part}{with} lifts {travel} mm along {way} clear of {}", leaves.join(", ")),
            Motion::Slides => format!("{part}{with} slides {travel} mm along {way} with nothing stopping it ({} touch it)", leaves.join(", ")),
            Motion::Spins => {
                let (pivot, degrees) = rotation.unwrap();
                format!("{part}{with} spins {degrees:.2}° about {way} through {pivot:?}")
            }
            Motion::Unproven => {
                let tried = match (unsettled.map(|u| u.tried), rotation) {
                    (_, Some((pivot, degrees))) => format!("turn of {degrees:.2}° about {way} through {pivot:?}"),
                    (Some(Motion::Slides), _) => format!("slide of {travel} mm along {way}"),
                    _ => format!("lift of {travel} mm along {way}"),
                };
                format!("{part}{with} is not proven held to {}: its {tried} was left unresolved", leaves.join(", "))
            }
        };
        let slot = (motion == Motion::Slides).then(|| slot_clamps(l, dir)).flatten();
        let (status, detail) = match (slot, l.holes.first()) {
            (Some((rail, count)), _) => {
                let holes = if l.holes.is_empty() { String::new() } else { format!(" {} holes empty. Check whether the maker requires them for its load rating.", l.holes.len()) };
                (
                    Hold::Friction,
                    format!("{} is clamped by {count} screws. Along the slot ({way}) it relies on friction alone. No holding force is established.{holes}", parts[rail].name),
                )
            }
            (_, Some(h)) => (
                Hold::Unfastened,
                format!(
                    "{moves}, and {} empty hole(s) through it open into what it touches (Ø{:.2} mm at ({:.3}, {:.3}, {:.3}) through {} into {}). A fastener is missing: seat one in each hole, or capture the part.",
                    l.holes.len(),
                    h.diameter_mm,
                    h.at[0],
                    h.at[1],
                    h.at[2],
                    h.through,
                    h.into
                ),
            ),
            (_, None) => (Hold::Resting, format!("{moves}. No empty fastener hole found: contact, or solder, adhesive or a fit the model does not show, holds it.")),
        };
        let found = FreePart {
            part,
            moves_with,
            hooked,
            rotation,
            status,
            motion,
            direction_label: label,
            direction: dir,
            travel_mm: travel,
            leaves,
            empty_holes: l.holes.clone(),
            detail,
        };
        match status {
            Hold::Unfastened => unfastened.push(found),
            Hold::Resting => resting.push(found),
            Hold::Friction => friction.push(found),
        }
    }
    let floating: Vec<Floating> = lifted
        .iter()
        .filter(|l| l.floating)
        .map(|l| {
            let part = parts[l.lead].name.clone();
            let mut moves_with: Vec<String> = members[l.group].iter().filter(|&&k| k != l.lead).map(|&k| parts[k].name.clone()).collect();
            moves_with.sort();
            let inside = |k: usize| root[k] == l.group;
            let nearest = members[l.group]
                .iter()
                .filter_map(|&m| rest_of[m])
                .flat_map(|r| rests[r].rest.iter().filter(|(j, _)| !inside(*j)))
                .min_by(|a, b| a.1.lower_bound_mm.total_cmp(&b.1.lower_bound_mm).then(a.0.cmp(&b.0)));
            let with = if moves_with.is_empty() { String::new() } else { format!(" with {} part(s) fastened to it ({})", moves_with.len(), moves_with.join(", ")) };
            let near = match nearest {
                Some((j, q)) => format!(" (nearest {}, at least {:.3} mm away)", parts[*j].name, q.lower_bound_mm.max(TOUCH_MM)),
                None => format!(" (nothing within {reach} mm)"),
            };
            let detail = match l.holes.first() {
                Some(h) => format!(
                    "{part}{with} touches nothing within {TOUCH_MM} mm{near}, and {} empty hole(s) through it open across the gap onto holes in what it faces (Ø{:.2} mm at ({:.3}, {:.3}, {:.3}) through {} into {}). A fastener is missing: seat it on what it mounts to and fasten it.",
                    l.holes.len(),
                    h.diameter_mm,
                    h.at[0],
                    h.at[1],
                    h.at[2],
                    h.through,
                    h.into
                ),
                None => format!("{part}{with} touches nothing within {TOUCH_MM} mm{near}: nothing the model shows holds it, and no empty fastener hole shows a missing bolt."),
            };
            Floating { part, moves_with, nearest: nearest.map(|(j, _)| parts[*j].name.clone()), gap_mm: nearest.map(|(_, q)| q.lower_bound_mm.max(TOUCH_MM)), bends: members[l.group].iter().all(|&k| parts[k].flexible_cable), empty_holes: l.holes.clone(), detail }
        })
        .collect();
    // What touches what with the wires gone, the largest lot of it the design's body. A lot apart from it that a wire touches hangs there.
    let touch = || rests.iter().flat_map(|r| r.touching.iter().map(|&j| (r.part, j))).chain((0..n).map(|k| (root[k], k)));
    let lot = components(n, touch().filter(|&(a, b)| !bends(a) && !bends(b)));
    let mut size = vec![0usize; n];
    (0..n).filter(|&k| !bends(k)).for_each(|k| size[lot[k]] += 1);
    let body = (0..n).max_by_key(|&g| (size[g], std::cmp::Reverse(g)));
    let mut on_wire = vec![false; n];
    touch().filter(|&(a, b)| bends(a) != bends(b)).for_each(|(a, b)| on_wire[lot[if bends(a) { b } else { a }]] = true);
    // Of what is said to hang on a wire the largest lot that touches it does: nothing says what holds a crumb beside it.
    let on = |k: usize, w: usize| touch().any(|t| t == (k, w) || t == (w, k));
    let lots = |(of, w): &(Vec<usize>, usize)| of.iter().filter(|&&k| !bends(k) && on(k, *w)).map(|&k| lot[k]).max_by_key(|&g| (size[g], std::cmp::Reverse(g)));
    let said: Vec<usize> = scene.hanging.iter().filter_map(lots).collect();
    let held_by_wire = (0..n).filter(|&k| !bends(k) && on_wire[lot[k]] && Some(lot[k]) != body && !said.contains(&lot[k])).map(|k| parts[k].name.clone()).collect();
    let checked = |r: &&Rest| !r.touching.is_empty() && !bends(r.part) && !parts[r.part].adhesive;
    let mut loaded = loaded::with_fittings(scene, fittings)?;
    let isolated =
        rests.iter().filter(|r| r.touching.is_empty() && !floating.iter().any(|f| f.part == parts[r.part].name)).map(|r| parts[r.part].name.as_str()).collect::<Vec<_>>();
    if !isolated.is_empty() {
        loaded.skipped.push(format!("{}: no contact to lift off", isolated.join(", ")));
    }
    Ok(RetentionResult {
        retained: loaded.findings.is_empty() && unfastened.is_empty() && floating.iter().all(|f| f.empty_holes.is_empty()),
        lift_mm: lift,
        n_parts_checked: rests.iter().filter(checked).count(),
        n_parts: parts.len() - n_reference,
        n_fasteners_skipped: n_fasteners,
        n_reference_skipped: n_reference,
        n_unbounded_skipped: unbounded.len(),
        unbounded,
        held_by_wire,
        n_floating_skipped: rests.iter().filter(|r| r.touching.is_empty()).count(),
        n_groups_lifted: lifted.iter().filter(|l| l.probed).count(),
        n_jointed: {
            let mut joints: Vec<(usize, usize)> = lifted.iter().flat_map(|l| l.joints.iter().map(|&h| (l.group.min(h), l.group.max(h)))).collect();
            joints.sort_unstable();
            joints.dedup();
            joints.len()
        },
        unfastened,
        friction,
        head_gaps,
        resting,
        loaded,
        floating,
        unproven,
        n_unresolved: lifted.iter().map(|l| l.unresolved).sum(),
        n_swept_checks: lifted.iter().map(|l| l.sweeps).sum(),
        hole_grid_mm: lifted.iter().map(|l| l.grid).fold(GRID_MM, f64::max),
        wall_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Two poses equal to well under a micrometre and a microradian.
fn same_pose(a: &RigidTransform, b: &RigidTransform) -> bool {
    a.r.iter().flatten().chain(&a.t).zip(b.r.iter().flatten().chain(&b.t)).all(|(x, y)| (x - y).abs() <= 1e-9)
}

/// Is world point `at`, just inside a face of part `k`, in one of `k`'s electrical contact cavities?
/// `inward` points into `k` along the hole, and the contact's own axis must run along it.
///
/// A groove or a recess can join a mounting hole to a contact, to any depth, so air between the two
/// is not enough. In a section, the point must be nearer the contact's axis than the cavity's wall is
/// each quarter turn from it: a contact's cavity is alike on all four sides, a groove leaves it on
/// some. And that must hold in every section from the face to the bottom of the hole at `at`.
fn at_contact(scene: &AssemblyScene, k: usize, at: V3, inward: V3) -> bool {
    let q = &scene.parts[k];
    let Some(c) = q.contacts.as_deref() else { return false };
    let depth = (0..3).map(|d| inward[d].abs() * (q.world_aabb.hi[d] - q.world_aabb.lo[d])).sum::<f64>();
    c.axes.iter().any(|&(o, u)| {
        let (o, u) = (q.pose.apply_point(o), q.pose.apply_vec(u));
        if dot(u, inward).abs() < 0.99 {
            return false;
        }
        let from = sub(at, o);
        let off = sub(from, scale(u, dot(from, u)));
        let far = dot(off, off).sqrt();
        let across = cross(u, if u[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] });
        let Some(v) = unit(off).or_else(|| unit(across)) else { return false };
        let w = cross(u, v);
        // The section `deep` past the face: `None` where the contact's axis is out in the open.
        let within = |deep: f64| -> Option<bool> {
            let axis = sub(add(at, scale(inward, deep)), off);
            const RAYS: usize = 16;
            let reach: [Option<f64>; RAYS] = std::array::from_fn(|n| {
                let (sin, cos) = (std::f64::consts::TAU * n as f64 / RAYS as f64).sin_cos();
                let ray = add(scale(v, cos), scale(w, sin));
                (0..).map(|s| s as f64 * CONTACT_STEP_MM).take_while(|&r| r < c.pitch_mm).find(|&r| solid_at(scene, k, add(axis, scale(ray, r))))
            });
            if reach.iter().flatten().count() < RAYS / 2 {
                return None;
            }
            // The first ray runs to the point itself.
            let quarters = (0..4).all(|n| reach[n * RAYS / 4].is_none_or(|r| far < r));
            let narrow = (0..RAYS / 2).any(|n| reach[n].zip(reach[n + RAYS / 2]).is_some_and(|(a, b)| a + b < c.pitch_mm));
            Some(quarters && narrow)
        };
        far < c.pitch_mm
            && within(0.0) == Some(true)
            && (1..)
                .map(|s| s as f64 * CONTACT_SECTION_MM)
                .take_while(|&deep| deep < depth && !solid_at(scene, k, add(at, scale(inward, deep))))
                .all(|deep| within(deep) != Some(false))
    })
}

/// Empty holes through part `i`'s face where it touches part `j` (rest witnesses `wa` on `i`,
/// `wb` on `j`), and the coarsest grid spacing searched. The faces tried are the six of `i`'s own
/// box and the plane through the witnesses normal to `j`'s field there. A grid point on a face is
/// a hole when, just inside `i`, it is void with `i`'s wall on all eight rays round it within
/// [`MAX_HOLE_RADIUS_MM`] through space no part fills, with a land of [`LAND_PER_HOLE`]
/// diameters of `i` (or of the `mates` fastened to it) past that wall on six of them, and, flush
/// or across a gap of up to `reach_mm` past the face, it is void in every part with `j`'s
/// material on at least six of eight rays and as much land of `j` (or of `theirs`, fastened to
/// it) past it on six (a bore, a tapped hole, a slot cut in material: not open air past `j`'s
/// edge, nor a tube's bore). A catalog bearing's bore takes a shaft, not a fastener: no hole
/// goes through a bearing, and none counts that opens onto its bore. Nor does one through or onto
/// a contact cavity of a catalog connector ([`at_contact`]).
fn empty_holes(scene: &AssemblyScene, i: usize, j: usize, wa: V3, wb: V3, near: &[usize], mates: &[usize], theirs: &[usize], reach_mm: f64) -> (Vec<EmptyHole>, f64, Vec<V3>) {
    let (pi, pj) = (&scene.parts[i], &scene.parts[j]);
    if pi.bearing.is_some() {
        return (Vec::new(), GRID_MM, Vec::new());
    }
    let solid = |k: usize, at: V3| solid_at(scene, k, at);
    // (outward normal, a point on the face just inside `i`, in-plane axes, extent about it).
    let mut faces: Vec<(V3, V3, [V3; 2], [f64; 4])> = Vec::new();
    let reach = pj.world_aabb.expand(reach_mm);
    let local = scene.shapes[pi.shape_id].local_aabb;
    for k in 0..3 {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        let axis = |m: usize| pi.pose.apply_vec(std::array::from_fn(|c| f64::from(u8::from(c == m))));
        for (sign, c) in [(-1.0, local.lo[k] + INSET_MM), (1.0, local.hi[k] - INSET_MM)] {
            let mut centre = [0.0; 3];
            centre[a] = 0.5 * (local.lo[a] + local.hi[a]);
            centre[b] = 0.5 * (local.lo[b] + local.hi[b]);
            centre[k] = c;
            let half = [0.5 * (local.hi[a] - local.lo[a]), 0.5 * (local.hi[b] - local.lo[b])];
            faces.push((scale(axis(k), sign), pi.pose.apply_point(centre), [axis(a), axis(b)], [-half[0], half[0], -half[1], half[1]]));
        }
    }
    let g = scene.shapes[pj.shape_id].eval_world_grad(wb, &pj.pose, &scene.ctx);
    // The contact plane itself, unless a box face already lies in it (a flange below a pilot boss
    // is parallel to the box's face but not in it).
    let in_plane = |n: V3| faces.iter().any(|f| dot(f.0, scale(n, -1.0)) > 1.0 - 1e-6 && dot(sub(f.1, add(wa, scale(n, INSET_MM))), n).abs() < INSET_MM);
    if let Some(n) = unit([g[1], g[2], g[3]]).filter(|&n| !in_plane(n)) {
        let seed = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        if let Some(u) = unit(cross(n, seed)) {
            let v = cross(n, u);
            let width = |axis: V3| (0..3).map(|k| axis[k].abs() * (pi.world_aabb.hi[k] - pi.world_aabb.lo[k])).sum::<f64>();
            let (wu, wv) = (width(u), width(v));
            faces.push((scale(n, -1.0), add(wa, scale(n, INSET_MM)), [u, v], [-wu, wu, -wv, wv]));
        }
    }
    let (mut holes, mut grid) = (Vec::<EmptyHole>::new(), GRID_MM);
    let mut normals = Vec::new();
    for (out, inside, [u, v], ext) in faces {
        let face = add(inside, scale(out, INSET_MM));
        // Only a face whose plane passes through `j`'s box can open into `j`.
        let across = (0..8).map(|c| dot(std::array::from_fn(|k| if c >> k & 1 == 0 { reach.lo[k] } else { reach.hi[k] }), out));
        let (near_side, far_side) = across.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| (a.min(t), b.max(t)));
        if !(near_side..=far_side).contains(&dot(face, out)) {
            continue;
        }
        let mut ext = ext;
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for c in 0..8 {
            let corner: V3 = std::array::from_fn(|k| if c >> k & 1 == 0 { reach.lo[k] } else { reach.hi[k] });
            for (k, axis) in [u, v].into_iter().enumerate() {
                let t = dot(sub(corner, face), axis);
                (lo[k], hi[k]) = (lo[k].min(t), hi[k].max(t));
            }
        }
        (ext[0], ext[1], ext[2], ext[3]) = (ext[0].max(lo[0]), ext[1].min(hi[0]), ext[2].max(lo[1]), ext[3].min(hi[1]));
        if ext[0] > ext[1] || ext[2] > ext[3] {
            continue;
        }
        let area = (ext[1] - ext[0]) * (ext[3] - ext[2]);
        let h = GRID_MM.max((area / MAX_GRID_POINTS as f64).sqrt());
        let rays: Vec<V3> = (0..8)
            .map(|k| {
                let (s, c) = (std::f64::consts::FRAC_PI_4 * k as f64).sin_cos();
                add(scale(u, c), scale(v, s))
            })
            .collect();
        // Only parts whose box meets the face or a mate's face within a hole's reach of it (a ray
        // out, and the two moves onto the hole's centre) can be in a probe's way.
        let probed = [ext[0], ext[1]]
            .into_iter()
            .flat_map(|a| [ext[2], ext[3]].map(|b| add(face, add(scale(u, a), scale(v, b)))))
            .flat_map(|p| [-INSET_MM, INSET_MM + reach_mm].map(|d| add(p, scale(out, d))))
            .fold(Aabb::empty(), |a, p| a.union(&Aabb::new(p, p)))
            .expand(3.0 * MAX_HOLE_RADIUS_MM + h);
        let near: Vec<usize> = near.iter().copied().filter(|&m| scene.parts[m].world_aabb.intersect(&probed).is_some()).collect();
        // Distance along each ray to `k`'s material, or `None` if another part comes first or
        // none is within reach.
        let wall = |k: usize, from: V3, ray: V3| {
            (1..=(MAX_HOLE_RADIUS_MM / RAY_STEP_MM) as usize).map(|s| s as f64 * RAY_STEP_MM).find_map(|r| {
                let q = add(from, scale(ray, r));
                if solid(k, q) {
                    Some(Some(r))
                } else if k != i && solid(i, q) || near.iter().any(|&m| m != k && solid(m, q)) {
                    Some(None)
                } else {
                    None
                }
            })?
        };
        // The hole's wall round `p`, just inside `i`, and the mate's hole it opens onto: where
        // that is probed (flush first, then across the gap to its surface) and its wall there.
        type Probe = ([f64; 8], V3, [Option<f64>; 8]);
        let probe_at = |p: V3| -> Option<Probe> {
            let up = sub(p, scale(out, INSET_MM));
            if solid(i, up) || solid(j, add(p, scale(out, INSET_MM))) || near.iter().any(|&m| solid(m, up)) {
                return None;
            }
            let mut hits = [0.0; 8];
            for (k, &ray) in rays.iter().enumerate() {
                hits[k] = wall(i, up, ray)?;
            }
            // Steps no coarser than across a contact's gap.
            let steps = ((reach_mm / (TOUCH_MM / GAP_STEPS as f64)).ceil() as usize).max(GAP_STEPS);
            for s in 0..=steps {
                let down = add(p, scale(out, INSET_MM + s as f64 * reach_mm / steps as f64));
                if solid(j, down) || near.iter().any(|&m| solid(m, down)) {
                    return None;
                }
                let theirs: [Option<f64>; 8] = std::array::from_fn(|k| wall(j, down, rays[k]));
                if theirs.iter().flatten().count() >= 6 {
                    return Some((hits, down, theirs));
                }
            }
            None
        };
        // Rays with a land of `LAND_PER_HOLE` diameters of `k` or its `fast` parts past the wall
        // of a hole about `from` (`None`: no wall on that ray).
        let landed = |k: usize, fast: &[usize], from: V3, walls: [Option<f64>; 8], diameter: f64| {
            let land = LAND_PER_HOLE * diameter;
            let steps = (land / RAY_STEP_MM).ceil() as usize;
            rays.iter()
                .zip(walls)
                .filter(|&(&ray, r)| {
                    r.is_some_and(|r| {
                        (1..=steps).all(|s| {
                            let q = add(from, scale(ray, r + (s as f64 * RAY_STEP_MM).min(land)));
                            solid(k, q) || fast.iter().any(|&m| solid(m, q))
                        })
                    })
                })
                .count()
        };
        // Patches of the grid no hole can be in: all of it inside a part's material, or a part
        // with none within a ray's length of it. Two or four box bounds settle what would take
        // hundreds of points each along a tube or beside a plate.
        let patch = |a: usize, b: usize| -> bool {
            let bound = |k: usize, grow: f64, from: f64, to: f64| {
                let q = &scene.parts[k];
                let lo = [a, b].map(|n| (n * PATCH) as f64 * h - grow);
                let hi = [a, b].map(|n| (n * PATCH + PATCH - 1) as f64 * h + grow);
                let corners = (0..8).map(|c| {
                    let at = |i: usize| ext[2 * i] + if c >> i & 1 == 0 { lo[i] } else { hi[i] };
                    let p = add(add(face, scale(out, if c >> 2 == 0 { from } else { to })), add(scale(u, at(0)), scale(v, at(1))));
                    q.pose.inv_apply_point(p)
                });
                let local = corners.fold(Aabb::empty(), |b, p| b.union(&Aabb::new(p, p))).expand(1e-6);
                scene.shapes[q.shape_id].local_sign(&local, &scene.ctx)
            };
            let ray = MAX_HOLE_RADIUS_MM;
            bound(i, 0.0, -INSET_MM, -INSET_MM) < 0
                || bound(j, 0.0, INSET_MM, INSET_MM) < 0
                || bound(i, ray, -INSET_MM, -INSET_MM) > 0
                || bound(j, ray, INSET_MM, INSET_MM + reach_mm) > 0
        };
        let seen = |p: V3, holes: &[EmptyHole]| holes.iter().any(|e| dot(sub(e.at, p), sub(e.at, p)).sqrt() < 0.5 * e.diameter_mm + h);
        let (nu, nv) = (((ext[1] - ext[0]) / h).ceil() as usize, ((ext[3] - ext[2]) / h).ceil() as usize);
        let mut searched = false;
        let mut empty = vec![None; (nu / PATCH + 1) * (nv / PATCH + 1)];
        for a in 0..=nu {
            for b in 0..=nv {
                let mut p = add(face, add(scale(u, ext[0] + a as f64 * h), scale(v, ext[2] + b as f64 * h)));
                if !(0..3).all(|k| p[k] >= reach.lo[k] && p[k] <= reach.hi[k]) || seen(p, &holes) {
                    continue;
                }
                searched = true;
                if *empty[a / PATCH * (nv / PATCH + 1) + b / PATCH].get_or_insert_with(|| patch(a / PATCH, b / PATCH)) {
                    continue;
                }
                let Some(mut found) = probe_at(p) else { continue };
                // Centre on the chords through it, then size the hole by its narrowest chord.
                for _ in 0..2 {
                    let hits = found.0;
                    let centred = add(p, add(scale(u, 0.5 * (hits[0] - hits[4])), scale(v, 0.5 * (hits[2] - hits[6]))));
                    match probe_at(centred) {
                        Some(again) => (p, found) = (centred, again),
                        None => break,
                    }
                }
                let (hits, down, theirs_walls) = found;
                let diameter = (0..4).map(|k| hits[k] + hits[k + 4]).fold(f64::INFINITY, f64::min);
                // A void running the part's length is a passage (an extrusion's core, a tube's
                // bore), not a hole a fastener was left out of.
                let deep = PASSAGE_PER_HOLE * diameter;
                let end = sub(p, scale(out, INSET_MM + deep));
                let passage = (1..=(deep / RAY_STEP_MM) as usize).all(|s| !solid(i, sub(p, scale(out, INSET_MM + s as f64 * RAY_STEP_MM))))
                    && rays.iter().step_by(2).all(|&ray| solid(i, add(end, scale(ray, 0.5 * diameter + 2.0 * RAY_STEP_MM))));
                // A connector's contact cavity takes a crimp contact or a mating pin. Its
                // mounting holes stand elsewhere, and still count.
                let up = sub(p, scale(out, INSET_MM));
                let contact = at_contact(scene, i, up, scale(out, -1.0)) || at_contact(scene, j, down, out);
                // The narrowest chord of `k`'s hole about `from`, each wall closed in on between the
                // ray steps it was found by.
                let bore = |k: usize, from: V3, walls: [Option<f64>; 8]| {
                    let half = |n: usize| {
                        let (mut open, mut shut) = (walls[n]? - RAY_STEP_MM, walls[n]?);
                        for _ in 0..12 {
                            let mid = 0.5 * (open + shut);
                            if solid(k, add(from, scale(rays[n], mid))) { shut = mid } else { open = mid }
                        }
                        Some(shut)
                    };
                    (0..4).filter_map(|n| Some(half(n)? + half(n + 4)?)).reduce(f64::min).unwrap_or(0.0)
                };
                // A hole a fastener passes, or a smaller one it is threaded into from such a hole.
                let fits = diameter >= MIN_HOLE_MM || bore(i, up, hits.map(Some)) >= MIN_THREAD_MM && bore(j, down, theirs_walls) >= MIN_HOLE_MM;
                let onto_bore = pj.bearing.is_some_and(|b| {
                    let l = pj.pose.inv_apply_point(p);
                    l[0].hypot(l[1]) < 0.5 * b.bore_diameter_mm
                });
                let ours = landed(i, mates, up, hits.map(Some), diameter);
                if fits && !contact && !passage && !onto_bore && !seen(p, &holes) && ours >= 6 && landed(j, theirs, down, theirs_walls, diameter) >= 6 {
                    normals.push(out);
                    holes.push(EmptyHole { at: p, diameter_mm: diameter, into: pj.name.clone(), through: pi.name.clone() });
                }
            }
        }
        if searched {
            grid = grid.max(h);
        }
    }
    (holes, grid, normals)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flange on a spigot under a collar: no ordinary lift or slide moves it, so only the search
    /// along its empty bolt holes can free it (it spins). Starving that search settles nothing,
    /// and a group with empty fastener holes that nothing settled is not retained.
    #[test]
    fn a_starved_bolt_axis_search_leaves_the_empty_holes_unfastened() {
        let src = r#"(import "std")
        (def tap (thread-iso 3 0.5))
        (def clear (cylinder-z 1.7 40))
        (fn pattern (s) (min (move s 12 0 0) (move s -12 0 0) (move s 0 12 0) (move s 0 -12 0)))
        (body base (shape (subtract (min (move (box 50 50 10) 0 0 -5) (cylinder-z 4 12) (move (cylinder-z 7 2) 0 0 6.2)) (pattern tap))) (attr role "reference"))
        (body flange (shape (subtract (move (cylinder-z 18 5) 0 0 2.5) (cylinder-z 4.2 30) (pattern clear))))
        (assembly root (instance base base) (instance flange flange))"#;
        let scene = AssemblyScene::load_str(src, "retention.ink", std::path::Path::new(env!("CARGO_MANIFEST_DIR")), None).unwrap();
        let full = check_retention(&scene, &RetentionOptions::default()).unwrap();
        assert_eq!((full.retained, full.unfastened[0].motion), (false, Motion::Spins), "{full:#?}");

        let starved = check_retention_within(&scene, &RetentionOptions::default(), 1).unwrap();
        assert!(starved.n_unresolved > 0 && !starved.retained && starved.unproven.is_empty(), "{starved:#?}");
        let [flange] = &starved.unfastened[..] else { panic!("{starved:#?}") };
        assert_eq!((flange.part.as_str(), flange.motion, flange.status, flange.empty_holes.len()), ("root/flange", Motion::Unproven, Hold::Unfastened, 4), "{flange:#?}");
        assert!(flange.detail.contains("was left unresolved") && flange.detail.contains("A fastener is missing"), "{}", flange.detail);
        // The path is kept as tried: a turn keeps its pivot and angle, a lift its bolt axis.
        assert_eq!(flange.rotation.is_some(), flange.direction_label == "rotation axis", "{flange:#?}");
        assert!(["bolt axis", "rotation axis"].contains(&flange.direction_label.as_str()), "{flange:#?}");
    }
}
