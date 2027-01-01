//! Continuous zero-tunneling swept withdrawal / insertion proofs.
//!
//! A part (or rigid subassembly) is moved along a path and every placed part is an obstacle.
//! The prover never samples the path: it covers space-time `(x, y, z, s)` with boxes and
//! proves each one clear with outward-rounded interval arithmetic, so an obstacle of any
//! thickness is either proven clear or found.
//!
//! Per `(segment, moving part, obstacle)`:
//! 1. Broadphase: the obstacle's box against the box swept by the moving part over the whole
//!    segment. Too far apart: dismissed.
//! 2. Branch-and-bound over 4D cells, earliest travel first. A cell is cut down to the box the
//!    moving part sweeps over the cell's own travel range, then:
//!    - proven clear when one field is non-negative throughout (to the contact tolerance), or,
//!      for a required clearance `c`, when wherever the obstacle is the moving part is absent
//!      from everything within `c`;
//!    - a block when a point is proven inside both bodies (or two points closer than `c`),
//!      which is then bisected along the path to the earliest travel it still holds;
//!    - otherwise split, along a dimension the proof at the cell's centre depends on.
//!
//! Pairs are proven independently and in parallel, so a result does not depend on thread
//! timing; the earliest block along the path is the answer.
//!
//! What the answers mean, with `tol` the precision preset's tolerance:
//! - `passed`: at every travel outside allowed zones no point is deeper than `tol / 4` inside both bodies (contact
//!   and sliding are allowed), or the gap stays at least `c - tol / 4` for parts that are not
//!   sliding when `min_clearance_mm = c > 0`.
//! - `blocked`: `failure_t_mm` is a travel with a proven point deeper than `tol / 8` inside both
//!   bodies (or a proven pair closer than `c - tol / 8`), and `certified_travel_mm` is within
//!   `tol` of it: the travel before the block is proven clear. If the evaluation budget runs
//!   out first, the block is still proven but `certified_travel_mm` is further back and the
//!   reason says so.
//! - `unresolved`: neither could be proven from `certified_travel_mm` on, within the
//!   evaluation budget. Never reported as a pass. The case to expect: a required clearance
//!   above roughly two thirds of the true gap where the gap is not along an axis of the moving
//!   part and the obstacle both (a part turned 45 degrees to its neighbour, an edge passing an
//!   edge). A proof there has to carve the neighbourhood of every cell out of small boxes, and
//!   the cost grows as the margin shrinks.
//!
//! Each pair is proven in the obstacle's own frame when the obstacle is turned off the world
//! axes (`pair`), so a fit turned as a whole (a keyed shaft at any angle) costs what it would
//! standing square.
//!
//! Cost. Fits whose surfaces lie along the parts' axes (shafts in bores, plates, slots) take
//! thousands of evaluations. Two curved surfaces meeting at an angle to every axis take
//! hundreds of thousands at the standard preset, more on a helix: with only signs to go on,
//! the travel just before the block is proven with boxes the size of the tolerance. A coarser
//! preset is the lever; a separating-plane proof from the fields' gradients is the fix.
//!
//! For non-fastener pairs at zero required clearance, bounded local contact zones follow their
//! named parts over every segment. Only overlap inside the zones is allowed. A declaration
//! anchored to an assembly rather than an individual body grants no exemption when peeling.
//!
//! Catalog fasteners: a seated screw, nut, or washer and its mate may overlap inside the
//! automatic zone `verify check` grants them (thread engagement in a tapped bore or nut,
//! bearing seats), held where it starts, but only on a first segment that moves the pair
//! apart along the fastener's own axis the way it comes free (a headed screw head first, a nut
//! off the end of its screw). Every other motion, and any overlap outside the zone, blocks. A
//! fastener turning on its own axis is proven against its solid of revolution, which holds it
//! at every angle at once.
//!
//! `min_gap_mm` is what was proven, not a measurement: on a block, the proven penetration
//! floor (negative) or the too-small gap at the witness; on a pass, the minimum over all
//! placed obstacles of the floor the proof established (0 where contact was allowed,
//! `c - tol / 4` where clearance was demanded, or the conservative AABB gap for obstacles
//! dismissed by broadphase), or nothing when there are no placed obstacles.
//!
//! The fields are only assumed to be negative inside and positive outside each solid, with the
//! solid inside its shape's certified `local_aabb`; no distance or Lipschitz property is assumed.

mod body;
mod geom;
mod hull;
mod mover;
mod pair;
mod path;
mod proof;
mod shortcuts;
mod witness;

pub use geom::unit_stable;
pub(crate) use mover::check_custom_mover_with_budget;
pub use mover::{check_swept_custom_mover, check_swept_custom_mover_indices};
pub(crate) use pair::search_frame;

use crate::fastener::{
    FastenerKind, STUD_MAX_DRIFT_MM, ThreadZones, auto_fastener_contact_zone, axis_offset, mat_mul_t_vec, orthonormalize_frame, proper_rigid, stud_deepest_z, stud_zone_maps,
    threaded_port_zone,
};
use crate::rigid::{IntervalRigid, RigidTransform};
use crate::scene::AssemblyScene;
use crate::types::{Aabb, PrecisionPreset, SweptOptions, SweptPath, SweptResult};
use body::{Body, Need, Tolerance};
use hull::ExemptZone;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::UnOp;
use ink_core::interval::{self, I};
use ink_core::v3::dot;
use pair::{Outcome, Pair};
use path::{Segment, segments_of};
use proof::Proof;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::ops::Index;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

pub(crate) const CONTACT_NOTE: &str = ". Bounded contact zones allow overlap between non-fastener parts only inside the declared regions";

/// Outward slack (mm) on every box handed to a field: covers the float composition of
/// segment transforms, far below any tolerance.
const PAD_MM: f64 = 1e-9;
/// Field evaluations one pair may spend before it reports `unresolved`.
pub(crate) const MAX_EVALS: usize = 8_000_000;
/// Per-pair budgets of the rounds a decision escalates through before the full [`MAX_EVALS`].
pub(crate) const DECIDE_ROUNDS: [usize; 3] = [256, 32_768, 524_288];
/// Evaluations one cell may spend carving the corners off its grown box.
const BALL_COVER_EVALS: usize = 1024;
/// Travel intervals a cell's range is cut into when looking for a block in it.
const WITNESS_SAMPLES: usize = 2;

/// Verify continuous zero-tunneling withdrawal of `moving_parts` along `path` against `placed_parts`.
///
/// The moving parts travel together as one rigid body; `path` is in world coordinates and
/// starts from their placed poses. `placed_parts = None` means every other part. Insertion
/// along the reversed path is the same proof.
pub fn check_swept(scene: &AssemblyScene, moving_parts: &[String], placed_parts: Option<&[String]>, path: &SweptPath, opts: &SweptOptions) -> Result<SweptResult, String> {
    check_swept_with_budget(scene, moving_parts, placed_parts, path, opts, Budget::full(), &ThreadZones::new(scene))
}

/// Same as [`check_swept`], with contact and seated-fastener exclusion zones turned off so any
/// physical overlap blocks (for checking whether a part can genuinely move without solid collision).
pub fn check_swept_physical(scene: &AssemblyScene, moving_parts: &[String], placed_parts: Option<&[String]>, path: &SweptPath, opts: &SweptOptions) -> Result<SweptResult, String> {
    check_swept_with_budget(scene, moving_parts, placed_parts, path, opts, Budget { decide: true, zones: false, ..Budget::full() }, &ThreadZones::new(scene))
}

/// The pairs that sweeps along one path, with one budget and a growing set of moving parts, have
/// settled: a pair's proof does not depend on what else moves, so the next sweep answers from
/// here what running it again would.
#[derive(Default)]
pub(crate) struct Settled(Mutex<FxHashMap<(usize, String, String), (usize, Outcome)>>);

impl Settled {
    fn get(&self, q: &Queued) -> Option<(usize, Outcome)> {
        self.0.lock().unwrap().get(&q.key()).cloned()
    }

    /// Was the path left open, or blocked, against an obstacle that is `decisive`?
    pub(crate) fn rules_out(&self, decisive: impl Fn(&str) -> bool) -> bool {
        self.0.lock().unwrap().iter().any(|((_, _, obstacle), (_, o))| o.open() && decisive(obstacle))
    }
}

/// How much a swept request may spend, and on what.
#[derive(Clone, Copy)]
pub(crate) struct Budget<'a> {
    /// Field evaluations one pair may spend.
    pub(crate) max_evals: usize,
    /// Settle only whether the path is blocked: stop at the first escalation round in which any
    /// pair proves a block (see [`DECIDE_ROUNDS`]), instead of spending the full budget
    /// certifying the travel before it to find which obstacle blocks first.
    pub(crate) decide: bool,
    /// Allow overlap inside seated-fastener, threaded-port and declared contact zones. Off, an
    /// engaged thread or a declared fit blocks like any other overlap (a retention proof: a
    /// tapped part does not slide off its screw).
    pub(crate) zones: bool,
    /// Pairs `(lo, hi)` whose declared contact zone is allowed with `zones` off: a face modelled
    /// a hair into its mate, which holds nothing, so a retention lift may leave it.
    pub(crate) released: &'a [(usize, usize)],
    /// For a caller to whom blocked and unresolved are the same answer: the obstacles, by name,
    /// that rule the path out unless proven clear of. Past the second of [`DECIDE_ROUNDS`] the
    /// pairs against them get their whole budget first, one at a time, and the first left open
    /// ends the sweep.
    pub(crate) decisive: Option<&'a (dyn Fn(&str) -> bool + Sync)>,
    /// What earlier sweeps along this same path settled.
    pub(crate) settled: Option<&'a Settled>,
}

impl Budget<'static> {
    pub(crate) fn full() -> Self {
        Self { max_evals: MAX_EVALS, decide: false, zones: true, released: &[], decisive: None, settled: None }
    }
}

/// Internal entry point with an explicit budget (used by the exit probes in `free_directions`
/// and `draft_sequence`, which only need to know whether an exit is clear and, if not, a
/// proven blocker).
pub(crate) fn check_swept_with_budget<'a>(
    scene: &'a AssemblyScene,
    moving_parts: &[String],
    placed_parts: Option<&[String]>,
    path: &SweptPath,
    opts: &SweptOptions,
    budget: Budget<'_>,
    zones: &ThreadZones<'a>,
) -> Result<SweptResult, String> {
    let started = std::time::Instant::now();
    validate_options(opts)?;
    let tol = Tolerance::of(opts.precision.tol_mm());
    let clearance = opts.min_clearance_mm;

    if moving_parts.is_empty() {
        return Err("no moving parts named".into());
    }
    let moving = scene.resolve_parts(moving_parts, "moving")?;
    let placed: Vec<usize> = match placed_parts {
        Some(list) => {
            let placed = scene.resolve_parts(list, "placed")?;
            if let Some(&both) = placed.iter().find(|i| moving.contains(i)) {
                return Err(format!("part '{}' is both moving and placed", scene.parts[both].name));
            }
            placed
        }
        None => (0..scene.parts.len()).filter(|i| !moving.contains(i)).collect(),
    };
    let sliding = scene.resolve_parts(&opts.sliding_parts, "sliding")?;
    let segments = segments_of(path)?;

    if let Some(&i) = moving.iter().chain(&placed).find(|&&i| !scene.shapes[scene.parts[i].shape_id].bounds_proven) {
        return Err(format!("part '{}' has no certified bounding box (unbounded or extent search did not finish); swept proof requires bounded shapes", scene.parts[i].name));
    }

    let (ctx, poses) = if opts.at_time_s == scene.ctx.t {
        (scene.ctx.clone(), scene.parts.iter().map(|p| p.pose).collect::<Vec<_>>())
    } else {
        if let Some(&i) = moving.iter().chain(&placed).find(|&&i| scene.parts[i].deforms) {
            return Err(format!(
                "part '{}' changes shape over time and its bounds were taken at t = {} s; load the scene at t = {} s",
                scene.parts[i].name, scene.ctx.t, opts.at_time_s
            ));
        }
        if let Some(&i) = moving.iter().chain(&placed).find(|&&i| scene.parts[i].depends_on_time_solve) {
            return Err(format!("part '{}' depends on a time-dependent solve evaluated at t = {} s; load the scene at t = {} s", scene.parts[i].name, scene.ctx.t, opts.at_time_s));
        }
        let (ctx, poses, _) = scene.poses_at(opts.at_time_s);
        (ctx, poses)
    };

    let body = |i: usize| Body::of(&scene.shapes[scene.parts[i].shape_id], &ctx);
    let name = |i: usize| scene.parts[i].name.as_str();
    let mut proofs = Proofs::default();
    for (k, seg) in segments.iter().enumerate() {
        for &m in &moving {
            let base = seg.before.compose(&IntervalRigid::from_rigid(&poses[m]));
            let mover = body(m);
            let (swept, speed) = sweep_bounds(k, seg, &base, mover, name(m))?;
            for &o in &placed {
                let need = if clearance > 0.0 && !sliding.contains(&o) { Need::Clearance(clearance) } else { Need::Contact };
                let obstacle = body(o);
                let bounds = poses[o].apply_aabb(&obstacle.shape.local_aabb);
                proofs.add(k, name(m), name(o), &swept, &bounds, need, || {
                    pair_of(scene, seg, (m, o), (mover, obstacle), &base, &poses[..], &ctx, need, tol, speed, budget, opts.precision, zones, k == 0)
                });
            }
        }
    }
    let names = |ids: &[usize]| ids.iter().map(|&i| name(i).to_string()).collect();
    Ok(proofs.conclude(&segments, tol, budget, clearance, names(&moving), names(&placed), started))
}

/// The proof of part `m` along `seg` past part `o`, with what the design lets them share. `first` when `seg` starts from
/// the seated poses, which are what a fastener's zone is built at.
fn pair_of<'a>(
    scene: &'a AssemblyScene,
    seg: &Segment,
    (m, o): (usize, usize),
    (mover, obstacle): (Body<'a>, Body<'a>),
    base: &IntervalRigid,
    poses: &(impl Index<usize, Output = RigidTransform> + ?Sized),
    ctx: &Ctx,
    need: Need,
    tol: Tolerance,
    speed: f64,
    budget: Budget<'_>,
    precision: PrecisionPreset,
    zones: &ThreadZones<'a>,
    first: bool,
) -> Option<Pair<'a>> {
    let zone = if budget.zones && first && need == Need::Contact { exempt_zone(scene, seg, m, o, poses, ctx, precision, zones) } else { None };
    match zone {
        // A fitting's zone is held to its port. When the port is what moves, the stud is proven moving the other way past
        // the port held still; if the reversed sweep cannot be bounded, fall back to the original pair without the zone
        // rather than dismissing it.
        Some(Exempt::PortMoves(zone)) => {
            let stud = IntervalRigid::from_rigid(&poses[o]);
            let swapped = seg.reversed().and_then(|back| {
                let dir = seg.linear_dir()?.map(|d| d.mid());
                let (_, rev_speed) = sweep_bounds(0, &back, &stud, obstacle, &scene.parts[o].name).ok()?;
                Some((back, dir, rev_speed))
            });
            match swapped {
                Some((back, dir, rev_speed)) => Pair::new(&back, obstacle, &stud, mover, &poses[m], need, tol, rev_speed, Some(zone), false).map(|p| p.swapped(dir)),
                None => Pair::new(seg, mover, base, obstacle, &poses[o], need, tol, speed, None, false),
            }
        }
        zone => Pair::new(seg, mover, base, obstacle, &poses[o], need, tol, speed, zone.map(Exempt::into_zone), scene.parts[m].fastener.is_some()).map(|p| {
            match (budget.zones, budget.released.contains(&(m.min(o), m.max(o)))) {
                (true, _) => p.with_contacts(scene, m, o),
                (false, true) => p.with_released_contacts(scene, m, o),
                (false, false) => p,
            }
        }),
    }
}

/// One part going straight past another: what [`crate::movement`] asks of the prover, and where the design lets the two
/// share space.
pub(crate) struct Passing<'a>(Pair<'a>);

/// Where the only two parts of a [`Passing`] are.
struct Two([(usize, RigidTransform); 2]);

impl Index<usize> for Two {
    type Output = RigidTransform;
    fn index(&self, part: usize) -> &RigidTransform {
        &self.0[usize::from(self.0[0].0 != part)].1
    }
}

impl<'a> Passing<'a> {
    /// Part `m` along `dir` past part `o`, each where given. They may overlap by `extra` mm past what `precision` leaves
    /// unsaid, and if `shared` where the design lets them as they leave their seats. None where their boxes never meet.
    /// `shapes` are what each is taken to be here, which may be more or less than it is drawn as.
    pub(crate) fn new(
        scene: &'a AssemblyScene,
        [m, o]: [(usize, RigidTransform); 2],
        shapes: [usize; 2],
        (dir, travel): (V3, f64),
        clearance: f64,
        extra: f64,
        shared: bool,
        zones: &ThreadZones<'a>,
        precision: PrecisionPreset,
    ) -> Option<Self> {
        let seg = &segments_of(&SweptPath::Linear { direction: dir, travel_mm: travel }).ok()?[0];
        let bodies = shapes.map(|shape| Body::of(&scene.shapes[shape], &scene.ctx));
        let base = IntervalRigid::from_rigid(&m.1);
        let mut tol = Tolerance::of(2.0 * precision.tol_mm());
        // Depths inside both bodies: half of how far the two overlap. A block is nearly as deep as a pass may be, so that
        // little is a block here and clear to who traces it.
        (tol.witness, tol.certify) = (0.9 * tol.certify + 0.5 * extra, tol.certify + 0.5 * extra);
        let need = if clearance > 0.0 { Need::Clearance(clearance) } else { Need::Contact };
        let budget = Budget { zones: shared, ..Budget::full() };
        pair_of(scene, seg, (m.0, o.0), bodies.into(), &base, &Two([m, o]), &scene.ctx, need, tol, 1.0, budget, precision, zones, true).map(Self)
    }

    /// None if it is clear, or a point of both and how far along the way it is one; `Err` where `max_evals` settle neither.
    pub(crate) fn settle(&self, max_evals: usize) -> Result<Option<(V3, f64)>, ()> {
        let mut proof = self.0.proof();
        for evals in DECIDE_ROUNDS.into_iter().filter(|&b| b < max_evals).chain([max_evals]) {
            let out = proof.run(evals, None);
            match out.hit {
                Some(hit) => return Ok(Some((hit.point, hit.s))),
                None if out.exhausted => {}
                None if out.unresolved => return Err(()),
                None => return Ok(None),
            }
        }
        Err(())
    }

    /// Which of the points, each at its travel along the way, are where the design lets the two be.
    pub(crate) fn shares(&self, at: &[(V3, f64)]) -> Vec<bool> {
        let pair = &self.0;
        let at: Vec<(V3, f64)> = at.iter().map(|&(p, s)| (pair.search.inv_apply_point(std::array::from_fn(|k| p[k] - s * pair.carry[k])), s)).collect();
        let margin = pair.tol.witness;
        let mut shared: Vec<bool> = at.iter().map(|&(p, _)| pair.exempt_zone.as_ref().is_some_and(|z| z.eval_box(&Aabb::new(p, p)).lo <= margin)).collect();
        let (mover, zones) = pair.declared.unwrap_or((usize::MAX, &[]));
        let placed: Vec<V3> = at.iter().map(|&(p, _)| pair.obstacle_mid.inv_apply_point(p)).collect();
        let moved: Vec<V3> = at.iter().map(|&(p, s)| pair.frame(I::point(s)).mid_rigid().inv_apply_point(p)).collect();
        for zone in zones {
            let values = |tape: &ink_core::tape::Tape, moving: bool| {
                let mut out = Vec::new();
                ink_core::eval::eval_points(tape, pair.mover.ctx, if moving { &moved } else { &placed }, &mut out);
                out
            };
            let (a, b) = (values(&zone.a, zone.anchor == mover), zone.b.as_ref().map(|b| values(b, zone.anchor != mover)));
            for (k, shared) in shared.iter_mut().enumerate() {
                *shared |= a[k].max(b.as_ref().map_or(f64::NEG_INFINITY, |b| b[k])) <= margin;
            }
        }
        shared
    }
}

/// The box a mover sweeps over a whole segment from `base`, and the speed that balances travel
/// against space when splitting cells.
fn sweep_bounds(k: usize, seg: &Segment, base: &IntervalRigid, mover: Body, name: &str) -> Result<(Aabb, f64), String> {
    let swept_frame = seg.frame(base, I::new(0.0, seg.length));
    if !base.is_finite() || !swept_frame.is_finite() {
        return Err(format!("segment {k} motion for '{name}' overflows finite pose bounds"));
    }
    let swept = swept_frame.apply_aabb(&mover.shape.local_aabb);
    if !swept.is_valid() {
        return Err(format!("segment {k} swept bounding box for '{name}' is not finite"));
    }
    Ok((swept, seg.max_speed(&swept)))
}

/// A pair waiting to be proven, named for the answer.
struct Queued<'a> {
    seg: usize,
    mover: &'a str,
    obstacle: &'a str,
    pair: Pair<'a>,
}

impl Queued<'_> {
    fn key(&self) -> (usize, String, String) {
        (self.seg, self.mover.to_string(), self.obstacle.to_string())
    }
}

/// The pairs of one swept request, proven independently and in parallel, then read off into
/// one answer.
#[derive(Default)]
struct Proofs<'a> {
    queued: Vec<Queued<'a>>,
    /// The least box gap among the pairs broadphase dismissed.
    dismissed_gap: Option<f64>,
}

impl<'a> Proofs<'a> {
    /// Queue the pair `make` sets up, unless broadphase dismisses it: the obstacle's `bounds`
    /// further than the need reaches from the box the mover `swept`, in the world or in the
    /// pair's search frame.
    fn add(&mut self, seg: usize, mover: &'a str, obstacle: &'a str, swept: &Aabb, bounds: &Aabb, need: Need, make: impl FnOnce() -> Option<Pair<'a>>) {
        let gap = swept.gap_down(bounds);
        match if gap > need.reach() { None } else { make() } {
            Some(pair) => self.queued.push(Queued { seg, mover, obstacle, pair }),
            None => self.dismissed_gap = Some(self.dismissed_gap.map_or(gap, |g| g.min(gap))),
        }
    }

    /// Prove every queued pair, in parallel.
    ///
    /// The full proof shares each segment's earliest proven block across the pairs, so once one
    /// obstacle blocks at travel `s`, no other obstacle spends budget past `s`.
    ///
    /// Deciding proves the pairs in rounds of growing budget ([`DECIDE_ROUNDS`], then the full
    /// one), each pair on its own: no shared state, so which pairs prove which blocks never
    /// depends on thread timing, and neither does the blocker named when two block at the same
    /// travel. A pair a round settles keeps its outcome; the rest carry on from where they
    /// stopped with the next budget, so the rounds cost no more than one run would.
    /// The first round in which a pair has proven a block in the first segment not settled clear
    /// ends it: the path is blocked whatever the pairs still unsettled would show. Those in that
    /// segment carry on for as much again, limited to the travel short of the earliest block
    /// (fixed before they start, so still independent of timing), which finds any block
    /// before it they can afford and costs next to nothing when the block is at the start. What
    /// they still leave unsettled is reported as the budget running out (the answer names a
    /// proven blocker, which may then not be the first one along the path, and says the
    /// ordering is uncertain).
    fn prove(&self, segments: &[Segment], budget: Budget<'_>) -> Vec<Outcome> {
        if !budget.decide {
            let cutoffs: Vec<AtomicU64> = segments.iter().map(|s| AtomicU64::new(s.length.to_bits())).collect();
            return self.queued.par_iter().map(|q| q.pair.prove_with_budget(budget.max_evals, Some(&cutoffs[q.seg]))).collect();
        }
        let known: Vec<Option<(usize, Outcome)>> = self.queued.iter().map(|q| budget.settled.and_then(|s| s.get(q))).collect();
        // Each pair's proof carries on from where the last round left it; one settled by an
        // earlier sweep answers in the round it took then.
        let mut proofs: Vec<Proof> = self.queued.iter().map(|q| q.pair.proof()).collect();
        let step = |i: usize, p: &mut Proof, round: usize| match &known[i] {
            Some((at, o)) if *at <= round => o.clone(),
            Some(_) => Outcome::unstarted(),
            None => p.run(round, None),
        };
        let keep = |i: usize, round: usize, o: &Outcome| {
            if let Some(s) = budget.settled
                && known[i].is_none()
                && (!o.exhausted || round == budget.max_evals)
            {
                s.0.lock().unwrap().entry(self.queued[i].key()).or_insert_with(|| (round, o.clone()));
            }
        };
        let rounds: Vec<usize> = DECIDE_ROUNDS.into_iter().filter(|&b| b < budget.max_evals).chain([budget.max_evals]).collect();
        let mut outcomes: Vec<Outcome> = self.queued.iter().map(|_| Outcome::unstarted()).collect();
        for (r, &round) in rounds.iter().enumerate() {
            proofs.par_iter_mut().zip(&mut outcomes).enumerate().for_each(|(i, (p, o))| {
                if o.exhausted {
                    *o = step(i, p, round);
                    keep(i, round, o);
                }
            });
            // A block decides the path only in the first segment not yet settled clear: a later
            // segment starts from a pose the body may never reach.
            let pairs = || self.queued.iter().zip(&outcomes);
            let first_open = pairs().filter(|(_, o)| o.open()).map(|(q, _)| q.seg).min();
            let first_hit = pairs().filter(|(q, _)| Some(q.seg) == first_open).filter_map(|(_, o)| o.hit.map(|h| h.s)).min_by(f64::total_cmp);
            if let (Some(k), Some(s)) = (first_open, first_hit) {
                // Give the pairs this round left unsettled in that segment the round again, now
                // only short of the block: one blocking earlier is still found, and the travel
                // past the block is not proven. The limit is fixed before they start, and a
                // pair's own proven block stands.
                let limit = round.saturating_mul(2).min(budget.max_evals);
                proofs.par_iter_mut().zip(&mut outcomes).enumerate().for_each(|(i, (p, o))| {
                    // One known to end without a block has none to find.
                    let clear = known[i].as_ref().is_some_and(|(_, o)| o.hit.is_none());
                    if o.exhausted && self.queued[i].seg == k && o.hit.is_none() && !clear {
                        *o = p.run(limit, Some(&AtomicU64::new(s.to_bits())));
                    }
                });
                break;
            }
            if !outcomes.iter().any(|o| o.exhausted) {
                break;
            }
            if let Some(decisive) = budget.decisive
                && round >= DECIDE_ROUNDS[1]
            {
                let decides = |i: usize| decisive(self.queued[i].obstacle);
                if (0..outcomes.len()).any(|i| outcomes[i].unresolved && !outcomes[i].exhausted && decides(i)) {
                    break;
                }
                // The one that got least far first: it is the likeliest to stay open.
                let mut open: Vec<usize> = (0..outcomes.len()).filter(|&i| outcomes[i].exhausted && decides(i)).collect();
                open.sort_by(|&a, &b| outcomes[a].certified.total_cmp(&outcomes[b].certified));
                let ruled_out = open.into_iter().any(|i| {
                    for &round in &rounds[r + 1..] {
                        outcomes[i] = step(i, &mut proofs[i], round);
                        keep(i, round, &outcomes[i]);
                        if !outcomes[i].exhausted {
                            break;
                        }
                    }
                    outcomes[i].open()
                });
                if ruled_out {
                    break;
                }
            }
        }
        outcomes
    }

    fn conclude(
        self,
        segments: &[Segment],
        tol: Tolerance,
        budget: Budget<'_>,
        clearance: f64,
        moving: Vec<String>,
        placed: Vec<String>,
        started: std::time::Instant,
    ) -> SweptResult {
        let outcomes = self.prove(segments, budget);
        let proofs = || self.queued.iter().zip(&outcomes);
        // Travel is in degrees on a rotation and in mm on everything else.
        let unit = match segments.iter().filter(|s| s.is_rotation()).count() {
            0 => " mm",
            n if n == segments.len() => "°",
            _ => "",
        };
        let total = segments.last().map_or(0.0, |s| s.offset + s.length);
        let mut result = SweptResult {
            passed: true,
            status: "passed".into(),
            reason: format!("clear: {total}{unit} certified against {} placed part(s)", placed.len()),
            moving,
            placed,
            blocked_by: None,
            min_gap_mm: None,
            failure_t_mm: None,
            witness_point: None,
            certified_travel_mm: total,
            total_travel_mm: total,
            n_evals: outcomes.iter().map(|o| o.n_evals).sum(),
            wall_ms: 0.0,
        };

        // The first segment any pair fails in decides the answer: later segments start from a
        // pose the body never reaches.
        let first = proofs().filter(|(_, o)| o.hit.is_some() || o.unresolved).map(|(q, _)| q.seg).min();
        if let Some(k) = first {
            let seg = &segments[k];
            let here = || proofs().enumerate().filter(move |(_, (q, _))| q.seg == k);
            let certified = here().map(|(_, (_, o))| o.certified).fold(seg.length, f64::min);
            result.passed = false;
            result.certified_travel_mm = interval::add_dir(seg.offset, certified, false);
            let any_exhausted = here().any(|(_, (_, o))| o.exhausted);
            let earliest_hit = here()
                .filter_map(|(i, (q, o))| o.hit.map(|h| (i, h, o.certified, q)))
                .min_by(|a, b| a.1.s.total_cmp(&b.1.s).then_with(|| a.2.total_cmp(&b.2)).then_with(|| a.0.cmp(&b.0)));
            if let Some((winner, hit, _, q)) = earliest_hit {
                let (mover, obstacle) = (q.mover, q.obstacle);
                let t_raw = seg.offset + hit.s;
                let lost_local = hit.s > 0.0 && t_raw == seg.offset;
                let t = if lost_local { interval::add_dir(seg.offset, hit.s, true) } else { t_raw };
                let local_note = if lost_local { format!(" (segment {k}, local travel {:.6}{unit})", hit.s) } else { String::new() };
                result.status = "blocked".into();
                result.blocked_by = Some(obstacle.to_string());
                result.failure_t_mm = Some(t);
                result.witness_point = Some(hit.point);
                result.min_gap_mm = Some(hit.gap);
                result.reason = if hit.gap < 0.0 {
                    format!("blocked by '{obstacle}' at {t:.4}{unit}{local_note}: '{mover}' runs into it")
                } else {
                    format!("blocked by '{obstacle}' at {t:.4}{unit}{local_note}: gap to '{mover}' is {:.4} mm, {clearance} mm required", hit.gap)
                };
                // Compare certified first-contact brackets across all other pairs in segments
                // 0..=k (including tolerance-passing contact pairs in this or earlier segments).
                let earlier_other = proofs()
                    .enumerate()
                    .filter_map(|(i, (q, o))| {
                        if q.seg > k || i == winner {
                            return None;
                        }
                        let bound = o.strict_clear.min(o.certified);
                        let earlier = if q.seg == k { bound < hit.s } else { bound < segments[q.seg].length };
                        earlier.then_some((interval::add_dir(segments[q.seg].offset, bound, false), q.obstacle))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((other_t, other)) = earlier_other {
                    let why = if any_exhausted { " (evaluation budget ran out)" } else { "" };
                    result.reason += &format!("; obstacle ordering is uncertain: '{other}' is only proven clear to {other_t:.4}{unit} and may contact earlier{why}");
                } else if hit.s - certified > tol.travel {
                    let why = if any_exhausted { " (evaluation budget ran out)" } else { " (within solver tolerance)" };
                    result.reason += &format!("; only the first {:.4}{unit} is proven clear, so the first block may be earlier{why}", result.certified_travel_mm);
                }
            } else {
                let (_, (q, o)) =
                    here().filter(|(_, (_, o))| o.unresolved).min_by(|a, b| a.1.1.certified.total_cmp(&b.1.1.certified)).expect("a failing segment has a failing pair");
                let (mover, obstacle) = (q.mover, q.obstacle);
                let t = interval::add_dir(seg.offset, o.certified, false);
                result.status = "unresolved".into();
                result.blocked_by = Some(obstacle.to_string());
                result.failure_t_mm = Some(t);
                result.reason = if o.exhausted {
                    format!(
                        "unresolved against '{obstacle}' beyond {t:.4}{unit}: the evaluation budget ran out proving '{mover}' clear of it; a coarser precision needs fewer evaluations"
                    )
                } else {
                    format!("unresolved against '{obstacle}' beyond {t:.4}{unit}: '{mover}' is within solver tolerance of blocking it; use a finer precision")
                };
            }
        } else {
            // Proven floor on the gap across every placed obstacle (including broadphase-dismissed
            // pairs): 0 where contact was allowed, `c - tol / 4` where clearance was demanded, and
            // the conservative AABB gap for dismissed pairs.
            result.min_gap_mm = self
                .queued
                .iter()
                .map(|q| match q.pair.need {
                    Need::Contact => 0.0,
                    Need::Clearance(c) => c - tol.certify,
                })
                .chain(self.dismissed_gap)
                .min_by(f64::total_cmp);
        }
        if self.queued.iter().any(|q| q.pair.declared.is_some()) {
            result.reason += CONTACT_NOTE;
        }
        result.wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        result
    }
}

pub fn path_total_travel(path: &SweptPath) -> f64 {
    match path {
        SweptPath::Linear { travel_mm, .. } | SweptPath::Helical { travel_mm, .. } => travel_mm.abs(),
        SweptPath::Rotate { angle_deg, .. } => angle_deg.abs(),
        SweptPath::MultiSegment { segments } => segments.iter().map(path_total_travel).sum(),
    }
}

/// Smallest `|cos|` between a segment's travel and a fastener's axis for it to count as
/// moving along that axis (about 2.6 degrees); the zone's radial margin catches any drift.
const FASTENER_AXIS_MIN_COS: f64 = 0.999;
/// Largest distance (mm) from a helix's axis to the fastener's axis for it to turn about it.
const FASTENER_AXIS_MAX_OFFSET_MM: f64 = 0.1;

/// The automatic fastener zone `verify check` grants a seated catalog fastener and its mate
/// (thread engagement in a tapped bore or nut, bearing seats), held where it starts, when the
/// first segment moves the pair apart along the fastener's own axis in a direction that frees
/// it: a headed screw or a nut only away from what it bears on, a part sitting on a headed
/// screw or a nut only off its far end, a headless screw or a washer either way. Overlap
/// outside the zone, and any other motion, still blocks.
/// A zone granted to a pair: held where it starts, or held to a port that is itself the mover.
enum Exempt {
    Held(ExemptZone),
    PortMoves(ExemptZone),
}

impl Exempt {
    fn into_zone(self) -> ExemptZone {
        match self {
            Exempt::Held(z) | Exempt::PortMoves(z) => z,
        }
    }
}

/// The automatic zone of a seated catalog fastener ([`fastener_exempt_zone`]) or G 1/4 fitting
/// ([`threaded_stud_exempt_zone`]) for this pair on the first segment, if it frees it.
fn exempt_zone<'a>(
    scene: &'a AssemblyScene,
    seg: &Segment,
    m: usize,
    o: usize,
    poses: &(impl Index<usize, Output = RigidTransform> + ?Sized),
    ctx: &Ctx,
    precision: PrecisionPreset,
    zones: &ThreadZones<'a>,
) -> Option<Exempt> {
    if scene.parts[m].fastener.is_none() && scene.parts[o].fastener.is_none() {
        return threaded_stud_exempt_zone(scene, seg, m, o, poses, ctx, precision, zones);
    }
    fastener_exempt_zone(scene, seg, m, o, poses, ctx, precision).map(Exempt::Held)
}

fn fastener_exempt_zone(
    scene: &AssemblyScene,
    seg: &Segment,
    m: usize,
    o: usize,
    poses: &(impl Index<usize, Output = RigidTransform> + ?Sized),
    ctx: &Ctx,
    precision: PrecisionPreset,
) -> Option<ExemptZone> {
    let (travel, helix_origin) = seg.coaxial_motion()?;
    let placed_box = |i: usize| poses[i].apply_aabb(&scene.shapes[scene.parts[i].shape_id].local_aabb);
    let overlap = placed_box(m).intersect(&placed_box(o))?;
    let zone = auto_fastener_contact_zone(scene, m, o, &poses[m], &poses[o], ctx, &overlap, None, precision)?;
    let anchor_pose = poses[zone.anchor_part];
    let axis = geom::unit_stable(anchor_pose.apply_vec([0.0, 0.0, 1.0]))?;
    if let Some(origin) = helix_origin
        && !(axis_offset(anchor_pose.t, axis, origin) <= FASTENER_AXIS_MAX_OFFSET_MM)
    {
        return None;
    }
    // The anchor's travel along its own +Z, relative to its mate.
    let cos = dot(geom::unit_stable(travel)?, axis);
    let along = if zone.anchor_part == m { cos } else { -cos };
    let spec = scene.parts[zone.anchor_part].fastener.as_ref()?;
    let frees = match spec.kind {
        FastenerKind::Screw if spec.has_planar_seat => along >= FASTENER_AXIS_MIN_COS,
        FastenerKind::Nut => along >= FASTENER_AXIS_MIN_COS,
        FastenerKind::Screw | FastenerKind::Washer => along.abs() >= FASTENER_AXIS_MIN_COS,
    };
    frees.then_some(ExemptZone { pose: anchor_pose, local: None, zone })
}

/// The seated-thread zone of a catalog G 1/4 stud in a threaded port ([`threaded_port_zone`]),
/// when the first segment is a straight pull of the stud out of its port along its own axis,
/// to within [`STUD_MAX_DRIFT_MM`] off it over the whole travel, whichever of the pair moves; the
/// zone is held to the port (so when the port moves, it says so). The thread's crests stand in for the unscrewing the straight pull
/// leaves out, as a catalog screw's do; every other motion (a helix included), and any overlap
/// outside the zone, still blocks.
fn threaded_stud_exempt_zone<'a>(
    scene: &'a AssemblyScene,
    seg: &Segment,
    m: usize,
    o: usize,
    poses: &(impl Index<usize, Output = RigidTransform> + ?Sized),
    ctx: &Ctx,
    precision: PrecisionPreset,
    zones: &ThreadZones<'a>,
) -> Option<Exempt> {
    let dir = seg.linear_dir()?;
    // `sign`: the stud's travel relative to its port is the segment's own when it is the mover.
    [(m, o, 1.0), (o, m, -1.0)].into_iter().find_map(|(stud, port, sign)| {
        let local_q = orthonormalize_frame(&scene.parts[stud].thread_stud?.frame)?;
        if !proper_rigid(&poses[stud]) || !proper_rigid(&poses[port]) {
            return None;
        }
        // Build the exact same search-frame zone anchor as `Pair::new`, so drift, absence, and
        // zone membership all see identical transforms with no world-scale cancellation.
        let search = search_frame(&poses[port]);
        let (anchor, (a_stud, c_stud), _) = stud_zone_maps(&poses[stud], &poses[port], &local_q, &search);
        let dir_s = if search == RigidTransform::IDENTITY { dir } else { mat_mul_t_vec(&IntervalRigid::from_rigid(&search).r, &dir) };
        let local = mat_mul_t_vec(&anchor.r, &dir_s);
        let off = interval::un(UnOp::Sqrt, interval::add_o(interval::un(UnOp::Square, local[0]), interval::un(UnOp::Square, local[1]))).hi;
        let out = interval::mul_o(I::point(-sign), local[2]).lo;
        if !(out >= FASTENER_AXIS_MIN_COS) {
            return None;
        }
        // Any stud point starts at `z <= deepest` and leaves along `-Z` at rate `>= out`, so once
        // `s > deepest / out` the entire stud is past `z < 0` and outside `beside`. Bounding drift
        // over `deepest / out` keeps zone eligibility independent of total exit travel.
        let deepest = stud_deepest_z(&a_stud, &c_stud, &scene.shapes[scene.parts[stud].shape_id].local_aabb);
        if !deepest.is_finite() {
            return None;
        }
        let s_eff = interval::div_o(I::point(deepest.max(0.0)), I::point(out)).hi;
        if !(s_eff.is_finite() && interval::mul_up(s_eff, off) <= STUD_MAX_DRIFT_MM) {
            return None;
        }
        let zone = threaded_port_zone(scene, stud, port, &local_q, &poses[stud], &poses[port], ctx, precision, zones)?;
        let ez = ExemptZone { pose: poses[stud], local: Some(local_q), zone };
        Some(if port == m { Exempt::PortMoves(ez) } else { Exempt::Held(ez) })
    })
}

/// Check that `path` is finite, non-degenerate, and well-formed without sweeping anything.
pub fn validate_path(path: &SweptPath) -> Result<(), String> {
    segments_of(path).map(|_| ())
}

pub(crate) fn endpoint(path: &SweptPath) -> Result<IntervalRigid, String> {
    let segments = segments_of(path)?;
    let end = segments.last().ok_or("empty path")?;
    Ok(end.frame(&end.before, I::point(end.length)))
}

pub(crate) fn validate_options(opts: &SweptOptions) -> Result<(), String> {
    let tol = Tolerance::of(opts.precision.tol_mm());
    let clearance = opts.min_clearance_mm;
    if !(clearance.is_finite() && clearance >= 0.0) {
        return Err(format!("min_clearance_mm must be finite and >= 0, got {clearance}"));
    }
    if clearance > 0.0 && clearance < tol.solver {
        return Err(format!("min_clearance_mm {clearance} is below the {} mm tolerance of the precision preset; use a finer preset", tol.solver));
    }
    if !opts.at_time_s.is_finite() {
        return Err(format!("at_time_s must be finite, got {}", opts.at_time_s));
    }
    Ok(())
}
