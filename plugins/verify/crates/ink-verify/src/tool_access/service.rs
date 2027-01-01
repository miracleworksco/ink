//! Serviceability: how many parts must come off to swap one, and in what order?
//!
//! A part leaves along a straight line: one of its candidate directions (the world axes and
//! its own axes, both ways). Everything its sweep runs into along that line has to be gone
//! first, and each of those parts needs a line of its own, with the target and everything
//! not yet removed still in place. That set, the blockers of a part along a direction, is a
//! fact of the geometry: it does not depend on what else has been removed, so what is learnt
//! about a pair is kept for the whole search.
//!
//! A coarse grid finds most blockers by proving a point lies inside both parts. Declared
//! contacts and overlaps sampled inside a thread withdrawal zone during motion need the
//! swept prover. Only the prover can call a way clear, and only once a plan has nothing
//! else known in its way. A sweep the prover could not settle counts as blocked, and the
//! answer says so.
//!
//! The search is over plans: a direction for the target and for every part that has to go.
//! Plans are grown cheapest first, by the removals they are already known to need (those
//! made, the parts waiting to leave, the parts known to be in their way), so the first plan
//! completed is one with the fewest removals among the candidate directions. A plan dies when
//! a part it needs is fixed, or is waiting on the part it blocks, or when it needs more than
//! `max_removals`.
//!
//! The default precision is `draft`: whether a part is in the way does not turn on the last
//! hundredth of a millimetre, and tight curved fits (a bearing in its bore) cost the prover
//! far more at finer presets.

use super::access::{exit_travel, unit};
use crate::fastener::ThreadZones;
use crate::rigid::RigidTransform;
use crate::scene::AssemblyScene;
use crate::swept::{Passing, check_swept};
use crate::types::{Aabb, PrecisionPreset, SweptOptions, SweptPath};
use ink_core::V3;
use ink_core::interval::I;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Plans looked at before the search gives up.
const MAX_PLANS: usize = 20_000;
/// Most blockers are touching: the first place a block is looked for is this far along.
const NEAR_TRAVEL_MM: f64 = 2.0;
/// Further places along the line where a block is looked for before the prover is asked.
const TRAVEL_SAMPLES: usize = 8;
/// Points per axis of the grid a block is looked for on.
const GRID: usize = 12;
/// Pairs settled at once when looking for the next blocker.
const BATCH: usize = 16;

fn default_max_removals() -> usize {
    8
}

fn default_precision() -> PrecisionPreset {
    PrecisionPreset::Draft
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceAccessRequest {
    /// The part to swap.
    pub target_part: String,
    /// Directions the target may leave along; `None` is the world axes and the part's own
    /// axes, both ways. The parts in its way always get theirs.
    #[serde(default)]
    pub directions: Option<Vec<V3>>,
    /// Parts that cannot be taken off (the frame, anything welded or bonded).
    #[serde(default)]
    pub fixed_base_parts: Vec<String>,
    /// Most parts that may be removed to free the target.
    #[serde(default = "default_max_removals")]
    pub max_removals: usize,
    /// How far a part must travel to count as out; `None` takes it clear of the assembly's
    /// bounding box.
    #[serde(default)]
    pub travel_mm: Option<f64>,
    /// Pairs that never block each other: threads in an untapped hole, press fits, anything
    /// modelled as overlapping on purpose.
    #[serde(default)]
    pub ignore_pairs: Vec<(String, String)>,
    /// Parts left out altogether: wiring and whatever else is pushed aside by hand.
    #[serde(default)]
    pub ignore_parts: Vec<String>,
    #[serde(default)]
    pub min_clearance_mm: f64,
    #[serde(default = "default_precision")]
    pub precision: PrecisionPreset,
}

impl ServiceAccessRequest {
    pub fn new(target_part: impl Into<String>) -> Self {
        Self {
            target_part: target_part.into(),
            directions: None,
            fixed_base_parts: Vec::new(),
            max_removals: default_max_removals(),
            travel_mm: None,
            ignore_pairs: Vec::new(),
            ignore_parts: Vec::new(),
            min_clearance_mm: 0.0,
            precision: default_precision(),
        }
    }
}

/// One part taken off on the way to the target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceRemovalStep {
    pub part: String,
    pub direction: V3,
    pub travel_mm: f64,
    /// The part whose way out this one was in.
    pub unblocks: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceAccessResult {
    pub serviceable: bool,
    pub target_part: String,
    pub parts_to_remove_count: usize,
    /// The parts to take off, in order, before the target.
    pub removal_order: Vec<ServiceRemovalStep>,
    pub target_exit_direction: Option<V3>,
    pub target_travel_mm: Option<f64>,
    /// When unserviceable: the part that stopped the plan that got furthest.
    pub blocked_by: Option<String>,
    pub reason: String,
    /// Swept proofs run (pairs settled by a sampled overlap need none).
    pub n_sweeps: usize,
    pub wall_ms: f64,
}

/// Find the fewest parts to remove so that `req.target_part` can be taken out.
///
/// `Err` is a malformed request; a part that cannot be freed is `Ok` with `serviceable = false`.
pub fn check_service_access(scene: &AssemblyScene, req: &ServiceAccessRequest) -> Result<ServiceAccessResult, String> {
    let started = std::time::Instant::now();
    let target = scene.find_part(&req.target_part)?;
    let n = scene.parts.len();
    let mut fixed = vec![false; n];
    for name in &req.fixed_base_parts {
        fixed[scene.find_part(name)?] = true;
    }
    if fixed[target] {
        return Err(format!("target '{}' is listed in fixed_base_parts", req.target_part));
    }
    let mut ignored: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (a, b) in &req.ignore_pairs {
        let (ia, ib) = (scene.find_part(a)?, scene.find_part(b)?);
        ignored[ia].push(ib);
        ignored[ib].push(ia);
    }
    let mut absent = vec![false; n];
    for name in &req.ignore_parts {
        absent[scene.find_part(name)?] = true;
    }
    if absent[target] {
        return Err(format!("target '{}' is listed in ignore_parts", req.target_part));
    }
    if let Some(i) = (0..n).find(|&i| !absent[i] && !scene.shapes[scene.parts[i].shape_id].bounds_proven) {
        return Err(format!(
            "part '{}' has no certified bounding box (unbounded or extent search did not finish); service access proof requires bounded shapes",
            scene.parts[i].name
        ));
    }
    let opts = SweptOptions { min_clearance_mm: req.min_clearance_mm, precision: req.precision, sliding_parts: Vec::new(), at_time_s: scene.ctx.t };
    crate::swept::validate_options(&opts)?;
    if let Some(t) = req.travel_mm
        && !(t.is_finite() && t > 0.0)
    {
        return Err(format!("travel_mm must be finite and > 0, got {t}"));
    }
    let target_dirs = match &req.directions {
        None => None,
        Some(list) if list.is_empty() => return Err("directions is empty".into()),
        Some(list) => Some(list.iter().map(|&d| unit(d).ok_or_else(|| format!("direction must be a finite non-zero vector, got {d:?}"))).collect::<Result<Vec<_>, _>>()?),
    };

    scene.prebuild_octrees((0..n).filter(|&i| !absent[i]).map(|i| scene.parts[i].shape_id));

    let mut search = Search {
        scene,
        req,
        target,
        target_dirs,
        fixed,
        ignored,
        absent,
        dirs: FxHashMap::default(),
        probes: FxHashMap::default(),
        n_sweeps: 0,
        unsettled: false,
        interfering: Vec::new(),
    };
    let outcome = search.run()?;

    let name = |i: usize| scene.parts[i].name.clone();
    let mut notes = String::new();
    if search.unsettled {
        notes += "; some sweeps could not be settled and were counted as blocked";
    }
    if let Some(&(a, b)) = search.interfering.first() {
        notes +=
            &format!(". '{}' and '{}' already overlap as assembled. Check the mating geometry. Using ignore_pairs disables all collision checks between them", name(a), name(b));
    }
    if req.min_clearance_mm == 0.0 && search.probes.iter().any(|(&(part, _), p)| p.candidates.iter().any(|&other| scene.swept_contact_pair(part, other).is_some())) {
        notes += crate::swept::CONTACT_NOTE;
    }
    let mut result = ServiceAccessResult {
        serviceable: false,
        target_part: name(target),
        parts_to_remove_count: 0,
        removal_order: Vec::new(),
        target_exit_direction: None,
        target_travel_mm: None,
        blocked_by: None,
        reason: String::new(),
        n_sweeps: search.n_sweeps,
        wall_ms: 0.0,
    };
    match outcome {
        Outcome::Free { removed, exit } => {
            if !removed.is_empty() && req.fixed_base_parts.is_empty() {
                notes += ". No base was fixed, so the search could remove any part";
            }
            result.serviceable = true;
            result.parts_to_remove_count = removed.len();
            result.removal_order = removed
                .iter()
                .map(|r| ServiceRemovalStep {
                    part: name(r.part),
                    direction: search.dirs[&r.part][r.dir],
                    travel_mm: search.probes[&(r.part, r.dir)].travel,
                    unblocks: name(r.unblocks),
                })
                .collect();
            let dir = search.dirs[&target][exit];
            let travel = search.probes[&(target, exit)].travel;
            result.target_exit_direction = Some(dir);
            result.target_travel_mm = Some(travel);
            result.reason = match removed.len() {
                0 => format!("'{}' comes straight out along {dir:?} ({travel:.1} mm)", name(target)),
                k => format!("'{}' comes out along {dir:?} after removing {k} part(s): {}", name(target), removed.iter().map(|r| name(r.part)).collect::<Vec<_>>().join(", ")),
            } + &notes;
        }
        Outcome::Stuck(dead) => {
            result.reason = match dead {
                Some(d) => {
                    let (blocker, blocked) = (name(d.blocker), name(d.blocked));
                    let (by, why) = match d.why {
                        Why::Fixed => (d.blocker, format!("'{blocker}' is in the way of '{blocked}' and is fixed")),
                        Why::Waiting => (d.blocked, format!("'{blocked}' has to go first, and cannot leave while '{blocker}' is in place")),
                        Why::TooMany => (
                            d.blocker,
                            format!("at least {} parts have to come off first, over max_removals = {} ('{blocker}' is in the way of '{blocked}')", d.cost, req.max_removals),
                        ),
                    };
                    result.blocked_by = Some(name(by));
                    format!("'{}' cannot be freed: {why}", name(target))
                }
                None => format!("'{}' cannot be freed: the search looked at {MAX_PLANS} plans without finishing one", name(target)),
            } + &notes;
        }
    }
    result.wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(result)
}

/// A grid point proven `depth` inside both parts, with `part` moved by `shift`.
fn overlap_witness(scene: &AssemblyScene, part: usize, other: usize, shift: V3, depth: f64) -> Option<V3> {
    let (a, b) = (&scene.parts[part], &scene.parts[other]);
    let (shape_a, shape_b) = (&scene.shapes[a.shape_id], &scene.shapes[b.shape_id]);
    let moved = Aabb::new(std::array::from_fn(|k| a.world_aabb.lo[k] + shift[k]), std::array::from_fn(|k| a.world_aabb.hi[k] + shift[k]));
    let region = moved.intersect(&b.world_aabb)?;
    let pose_a = RigidTransform::from_rt(a.pose.r, std::array::from_fn(|k| a.pose.t[k] + shift[k]));
    let mut slots = Vec::new();
    let at = |k: usize, i: usize| region.lo[k] + (region.hi[k] - region.lo[k]) * (i as f64 + 0.5) / GRID as f64;
    for i in 0..GRID {
        for j in 0..GRID {
            for l in 0..GRID {
                let p = [at(0, i), at(1, j), at(2, l)];
                if shape_b.is_solid_world(p, &b.pose, &scene.ctx) && shape_a.is_solid_world(p, &pose_a, &scene.ctx) {
                    // The proof: both fields negative over the whole cube about the point.
                    let cube = p.map(|v| I::new(v - depth, v + depth));
                    if shape_b.eval_world_interval(&cube, &b.pose, &scene.ctx, &mut slots).hi < 0.0 && shape_a.eval_world_interval(&cube, &pose_a, &scene.ctx, &mut slots).hi < 0.0
                    {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// What is known about one candidate being in a part's way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// A point inside both was found, or the prover found a block.
    Blocked,
    /// No overlap found on the grid; not proven.
    Open,
    /// Proven clear by the prover.
    Clear,
}

/// What is known about one part leaving along one direction.
struct Probe {
    travel: f64,
    /// Every part its sweep could touch (by bounding box): fixed ones first, then nearest first.
    candidates: Vec<usize>,
    ways: Vec<Way>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Removal {
    part: usize,
    dir: usize,
    unblocks: usize,
}

/// A partial plan: parts already out, and the parts still to get out, each along a chosen
/// direction. The last goal is worked on; the first is the target.
#[derive(Clone)]
struct Plan {
    removed: Vec<Removal>,
    goals: Vec<(usize, usize)>,
}

type PlanKey = (Vec<usize>, Vec<(usize, usize)>);

impl Plan {
    fn out(&self) -> Vec<usize> {
        self.removed.iter().map(|r| r.part).collect()
    }

    /// What decides the rest of the search from here: which parts are out, and the goals.
    fn key(&self) -> PlanKey {
        let mut out = self.out();
        out.sort_unstable();
        (out, self.goals.clone())
    }
}

enum Why {
    Fixed,
    Waiting,
    TooMany,
}

/// Where a plan died.
struct Dead {
    blocker: usize,
    blocked: usize,
    why: Why,
    cost: usize,
    progress: (bool, isize),
}

enum Outcome {
    Free { removed: Vec<Removal>, exit: usize },
    Stuck(Option<Dead>),
}

/// Plans waiting to be grown: cheapest first; among equals the newest, so a plan is followed
/// to its end before its siblings are opened.
#[derive(Default)]
struct Frontier {
    queue: BinaryHeap<(Reverse<usize>, usize)>,
    plans: Vec<Plan>,
    seen: FxHashSet<PlanKey>,
    deepest: Option<Dead>,
}

struct Search<'a> {
    scene: &'a AssemblyScene,
    req: &'a ServiceAccessRequest,
    target: usize,
    target_dirs: Option<Vec<V3>>,
    fixed: Vec<bool>,
    ignored: Vec<Vec<usize>>,
    absent: Vec<bool>,
    dirs: FxHashMap<usize, Vec<V3>>,
    probes: FxHashMap<(usize, usize), Probe>,
    n_sweeps: usize,
    unsettled: bool,
    /// Pairs found overlapping in their assembled pose.
    interfering: Vec<(usize, usize)>,
}

impl Search<'_> {
    /// Candidate directions of a part: the world axes, then the part's own where they differ.
    fn directions(&mut self, part: usize) -> usize {
        if let Some(d) = self.dirs.get(&part) {
            return d.len();
        }
        let dirs = match (&self.target_dirs, part == self.target) {
            (Some(list), true) => list.clone(),
            _ => {
                let mut dirs: Vec<V3> = Vec::with_capacity(12);
                let r = self.scene.parts[part].pose.r;
                let own = (0..3).map(|j| [r[0][j], r[1][j], r[2][j]]);
                for axis in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].into_iter().chain(own) {
                    for d in [axis, axis.map(|v: f64| -v)] {
                        if let Some(d) = unit(d)
                            && !dirs.iter().any(|e| e[0] * d[0] + e[1] * d[1] + e[2] * d[2] > 1.0 - 1e-9)
                        {
                            dirs.push(d);
                        }
                    }
                }
                dirs
            }
        };
        let count = dirs.len();
        self.dirs.insert(part, dirs);
        count
    }

    /// Set up what is known about `part` leaving along `dir`: who could be in its way, and
    /// for each whether a sampled overlap already shows that it is.
    fn probe(&mut self, part: usize, dir: usize) {
        if self.probes.contains_key(&(part, dir)) {
            return;
        }
        let scene = self.scene;
        let d = self.dirs[&part][dir];
        let own = scene.parts[part].world_aabb;
        let travel = self.req.travel_mm.unwrap_or_else(|| {
            let rest = (0..scene.parts.len()).filter(|&i| i != part && !self.absent[i]).map(|i| scene.parts[i].world_aabb).reduce(|a, b| a.union(&b));
            rest.map_or(1.0, |b| exit_travel(&own, &b, d))
        });
        // The box the part's own box sweeps, with room for the clearance and rounding.
        let end = Aabb::new(std::array::from_fn(|k| own.lo[k] + travel * d[k]), std::array::from_fn(|k| own.hi[k] + travel * d[k]));
        let swept = own.union(&end).expand(self.req.min_clearance_mm + 1e-6);
        let mut candidates: Vec<usize> = (0..scene.parts.len())
            .filter(|&i| i != part && !self.absent[i] && !self.ignored[part].contains(&i))
            .filter(|&i| swept.intersect(&scene.parts[i].world_aabb).is_some())
            .collect();
        candidates.sort_by(|&a, &b| {
            let key = |i: usize| (!self.fixed[i], own.gap(&scene.parts[i].world_aabb));
            let (ka, kb) = (key(a), key(b));
            ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1)).then(a.cmp(&b))
        });

        // Look for overlaps that settle a pair without a sweep.
        let depth = self.req.precision.tol_mm() / 8.0;
        let near = NEAR_TRAVEL_MM.min(travel);
        let found: Vec<(bool, bool)> = candidates
            .par_iter()
            .map(|&other| {
                // Raw overlap cannot settle a declared pair. Let the continuous proof
                // check its zone in the correct frame at every travel, including zero.
                if scene.swept_contact_pair(part, other).is_some() {
                    return (false, false);
                }
                if overlap_witness(scene, part, other, [0.0; 3], depth).is_some() {
                    return (true, true);
                }
                let far = (1..=TRAVEL_SAMPLES).map(|j| travel * j as f64 / TRAVEL_SAMPLES as f64);
                let hit = std::iter::once(near).chain(far).find_map(|s| overlap_witness(scene, part, other, d.map(|v| s * v), depth).map(|p| (p, s)));
                let Some(hit) = hit else { return (false, false) };
                // Translating mated threads without turning can put their crests through
                // each other. A witness in the sweep's withdrawal zone settles nothing.
                let pair = [part, other];
                if self.req.min_clearance_mm == 0.0 && pair.iter().any(|&i| scene.parts[i].fastener.is_some() || scene.parts[i].thread_stud.is_some()) {
                    let poses = pair.map(|i| (i, scene.parts[i].pose));
                    let shapes = pair.map(|i| scene.parts[i].shape_id);
                    let pass = Passing::new(scene, poses, shapes, (d, travel), 0.0, 0.0, true, &ThreadZones::new(scene), self.req.precision);
                    if pass.is_some_and(|p| p.shares(&[hit])[0]) {
                        return (false, false);
                    }
                }
                (true, false)
            })
            .collect();
        let mut ways = Vec::with_capacity(candidates.len());
        for (&other, (blocked, as_assembled)) in candidates.iter().zip(found) {
            let pair = (part.min(other), part.max(other));
            if as_assembled && !self.interfering.contains(&pair) {
                self.interfering.push(pair);
            }
            ways.push(if blocked { Way::Blocked } else { Way::Open });
        }
        self.probes.insert((part, dir), Probe { travel, candidates, ways });
    }

    /// Parts known to be in the way of `part` along `dir` and not out yet, in probe order.
    fn known_blockers(&self, part: usize, dir: usize, out: &[usize]) -> impl Iterator<Item = usize> + '_ {
        let probe = &self.probes[&(part, dir)];
        let out = out.to_vec();
        probe.candidates.iter().zip(&probe.ways).filter(move |(c, w)| **w == Way::Blocked && !out.contains(c)).map(|(c, _)| *c)
    }

    /// Ask the prover about the candidates of `(part, dir)` not yet settled and not out,
    /// a batch at a time, until one turns out to be in the way (returned) or all are clear.
    fn prove_next(&mut self, part: usize, dir: usize, out: &[usize]) -> Result<Option<usize>, String> {
        let scene = self.scene;
        let d = self.dirs[&part][dir];
        let (travel, open): (f64, Vec<(usize, usize)>) = {
            let probe = &self.probes[&(part, dir)];
            let open = (0..probe.candidates.len()).filter(|&k| probe.ways[k] == Way::Open && !out.contains(&probe.candidates[k]));
            (probe.travel, open.map(|k| (k, probe.candidates[k])).collect())
        };
        let opts = SweptOptions { min_clearance_mm: self.req.min_clearance_mm, precision: self.req.precision, sliding_parts: Vec::new(), at_time_s: scene.ctx.t };
        // One part moving past another is the other moving back past it. The prover is asked
        // with the smaller part moving, which it settles sooner, and the other way round only
        // if that leaves the pair unsettled. Returns (blocked, settled, proofs run).
        let sweep = |mover: usize, placed: usize, direction: V3| {
            let path = SweptPath::Linear { direction, travel_mm: travel };
            check_swept(scene, &[scene.parts[mover].name.clone()], Some(&[scene.parts[placed].name.clone()]), &path, &opts)
        };
        let volume = |i: usize| scene.parts[i].world_aabb.volume();
        let back = d.map(|v| -v);
        let settle = |&(_, other): &(usize, usize)| -> Result<(bool, bool, usize), String> {
            let ways = if volume(part) <= volume(other) { [(part, other, d), (other, part, back)] } else { [(other, part, back), (part, other, d)] };
            for (n, (mover, placed, direction)) in ways.into_iter().enumerate() {
                let swept = sweep(mover, placed, direction)?;
                if swept.passed || swept.status == "blocked" {
                    return Ok((!swept.passed, true, n + 1));
                }
            }
            Ok((true, false, 2))
        };
        for batch in open.chunks(BATCH) {
            let results: Vec<Result<(bool, bool, usize), String>> = batch.par_iter().map(settle).collect();
            let mut first = None;
            for (&(k, other), result) in batch.iter().zip(results) {
                let (blocked, settled, runs) = result?;
                self.n_sweeps += runs;
                self.unsettled |= !settled;
                let probe = self.probes.get_mut(&(part, dir)).expect("probed");
                probe.ways[k] = if blocked { Way::Blocked } else { Way::Clear };
                if blocked && first.is_none() {
                    first = Some(other);
                }
            }
            if first.is_some() {
                return Ok(first);
            }
        }
        Ok(None)
    }

    /// Removals `plan` cannot do with fewer than: those made, one per part waiting to leave,
    /// and one per part already known to be in a waiting part's way.
    fn bound(&self, plan: &Plan) -> usize {
        let out = plan.out();
        let mut more: Vec<usize> = Vec::new();
        for &(part, dir) in &plan.goals {
            for b in self.known_blockers(part, dir, &out) {
                if !more.contains(&b) && !plan.goals.iter().any(|g| g.0 == b) {
                    more.push(b);
                }
            }
        }
        plan.removed.len() + plan.goals.len() - 1 + more.len()
    }

    /// Why `plan` cannot be finished, if what is known already says so.
    fn dead_end(&self, plan: &Plan) -> Option<Dead> {
        let &(top_part, top_dir) = plan.goals.last().expect("a plan has a goal");
        let out = plan.out();
        let cost = self.bound(plan);
        // What to report: a plan short of removals before one that hit a wall, and of those
        // the one that needs fewest; of walls, the one hit furthest in.
        let dead = |blocker: usize, blocked: usize, why: Why| {
            let too_many = matches!(why, Why::TooMany);
            let progress = (too_many, if too_many { -(cost as isize) } else { plan.removed.len() as isize });
            Some(Dead { blocker, blocked, why, cost, progress })
        };
        for (idx, &(part, dir)) in plan.goals.iter().enumerate().rev() {
            let known: Vec<usize> = self.known_blockers(part, dir, &out).collect();
            if let Some(&b) = known.iter().find(|&&b| self.fixed[b]) {
                return dead(b, part, Why::Fixed);
            }
            if let Some(&b) = known.iter().find(|&&b| plan.goals[..idx].iter().any(|g| g.0 == b)) {
                return dead(b, part, Why::Waiting);
            }
        }
        if cost > self.req.max_removals {
            // The part that is one too many: one in this goal's way, else this goal itself.
            let known_top = self.known_blockers(top_part, top_dir, &out).next();
            return match (known_top, plan.goals.len()) {
                (Some(b), _) => dead(b, top_part, Why::TooMany),
                (None, n) if n >= 2 => dead(top_part, plan.goals[n - 2].0, Why::TooMany),
                _ => None,
            };
        }
        None
    }

    /// Queue `plan` at its bound, unless it is a dead end; `fresh` plans are also dropped when
    /// one with the same parts out and the same goals was queued before.
    fn admit(&mut self, plan: Plan, fresh: bool, frontier: &mut Frontier) {
        let &(part, dir) = plan.goals.last().expect("a plan has a goal");
        self.probe(part, dir);
        if let Some(dead) = self.dead_end(&plan) {
            if frontier.deepest.as_ref().is_none_or(|d| dead.progress > d.progress) {
                frontier.deepest = Some(dead);
            }
        } else if !fresh || frontier.seen.insert(plan.key()) {
            frontier.queue.push((Reverse(self.bound(&plan)), frontier.plans.len()));
            frontier.plans.push(plan);
        }
    }

    fn run(&mut self) -> Result<Outcome, String> {
        let mut frontier = Frontier::default();
        for dir in (0..self.directions(self.target)).rev() {
            self.admit(Plan { removed: Vec::new(), goals: vec![(self.target, dir)] }, true, &mut frontier);
        }
        while let Some((Reverse(queued_bound), id)) = frontier.queue.pop() {
            if frontier.plans.len() > MAX_PLANS {
                return Ok(Outcome::Stuck(None));
            }
            let mut plan = frontier.plans[id].clone();
            // Follow the plan while it costs no more: a goal with a clear way out leaves.
            loop {
                // Re-check against the shared probe cache: another plan may have proven a fixed,
                // cyclic, or over-budget blocker on one of this plan's goals since it was queued.
                if let Some(dead) = self.dead_end(&plan) {
                    if frontier.deepest.as_ref().is_none_or(|d| dead.progress > d.progress) {
                        frontier.deepest = Some(dead);
                    }
                    break;
                }
                if self.bound(&plan) > queued_bound {
                    self.admit(plan, false, &mut frontier);
                    break;
                }
                let &(part, dir) = plan.goals.last().expect("a plan has a goal");
                let out = plan.out();
                let known = self.known_blockers(part, dir, &out).next();
                if let Some(blocker) = known {
                    // It has to go first, along one of its own directions.
                    for d in (0..self.directions(blocker)).rev() {
                        let mut next = plan.clone();
                        next.goals.push((blocker, d));
                        self.admit(next, true, &mut frontier);
                    }
                    break;
                }
                if self.prove_next(part, dir, &out)?.is_some() {
                    // The prover found a blocker the samples missed: the plan costs more now.
                    self.admit(plan, false, &mut frontier);
                    break;
                }
                plan.goals.pop();
                match plan.goals.last() {
                    // Nothing cheaper is left in the queue, so this plan is a smallest one.
                    None => return Ok(Outcome::Free { removed: plan.removed, exit: dir }),
                    Some(&(below, _)) => plan.removed.push(Removal { part, dir, unblocks: below }),
                }
                // The same parts out with the same goals left: another plan got here first.
                if !frontier.seen.insert(plan.key()) {
                    break;
                }
            }
        }
        Ok(Outcome::Stuck(frontier.deepest))
    }
}
