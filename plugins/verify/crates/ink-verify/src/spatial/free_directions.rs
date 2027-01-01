//! Which straight exits are clear for a part (or a rigid group of parts)?
//!
//! Candidates are the six world axes, the moving parts' own local axes (so an angled bolt is
//! tried along its shank), any preferred axes, and any caller-supplied directions, with only
//! numerically identical directions dropped. Each is proven with [`check_swept`] over the travel that takes the movers' box clear of the obstacles' box
//! plus a margin, all candidates in parallel. Nothing is sampled: a direction is clear, or
//! blocked with the obstacle, travel, and a witness point, or unresolved.

use crate::fastener::ThreadZones;
use crate::scene::AssemblyScene;
use crate::swept::{Budget, check_swept_with_budget};
use crate::types::{Aabb, PrecisionPreset, SweptOptions, SweptPath};
use ink::v3::dot;
use ink_core::V3;

pub(crate) use ink::v3::direction as unit;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Cosine threshold for numerically identical unit directions (~8e-5 deg).
pub const DEDUP_COS_TOL: f64 = 1.0 - 1e-12;
/// Default gap (mm) left between the movers' box and the obstacles' box at the end of travel.
pub const DEFAULT_EXIT_MARGIN_MM: f64 = 2.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FreeDirectionsOptions {
    /// Also try each moving part's local `±X, ±Y, ±Z` (its pose's rotation applied).
    pub include_local_axes: bool,
    /// Extra `(label, direction)` candidates; directions need not be unit length.
    pub extra_directions: Vec<(String, V3)>,
    /// Axes the caller would rather exit along, best first. Each is also tried as a candidate,
    /// and `best_exit` is the clear direction matching the earliest of them.
    pub prefer_axes: Vec<V3>,
    pub precision: PrecisionPreset,
    pub min_clearance_mm: f64,
    /// Obstacles the movers may slide along at zero clearance even when `min_clearance_mm > 0`.
    pub sliding_parts: Vec<String>,
    pub exit_margin_mm: f64,
}

impl Default for FreeDirectionsOptions {
    fn default() -> Self {
        Self {
            include_local_axes: true,
            extra_directions: Vec::new(),
            prefer_axes: Vec::new(),
            precision: PrecisionPreset::Draft,
            min_clearance_mm: 0.0,
            sliding_parts: Vec::new(),
            exit_margin_mm: DEFAULT_EXIT_MARGIN_MM,
        }
    }
}

/// One proven candidate direction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DirectionProbe {
    pub label: String,
    /// Unit world direction (for a helical probe, the screw axis).
    pub direction: V3,
    pub travel_mm: f64,
    pub clear: bool,
    /// `passed`, `blocked`, or `unresolved` (never counted as clear).
    pub status: String,
    pub blocked_by: Option<String>,
    pub failure_t_mm: Option<f64>,
    pub witness_point: Option<V3>,
    pub n_evals: usize,
    pub wall_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FreeDirectionsResult {
    pub moving: Vec<String>,
    pub n_obstacles: usize,
    pub has_clear_exit: bool,
    /// The clear direction matching the earliest preferred axis, then the shortest travel,
    /// then the earliest candidate.
    pub best_exit: Option<DirectionProbe>,
    pub clear_directions: Vec<DirectionProbe>,
    pub blocked_directions: Vec<DirectionProbe>,
    /// Every candidate, in the order tried.
    pub all_directions: Vec<DirectionProbe>,
    pub wall_ms: f64,
}

/// Prove every candidate straight exit of `moving_parts` (moving together as one rigid body)
/// against `placed_parts` (`None` = every other part).
pub fn free_directions(scene: &AssemblyScene, moving_parts: &[String], placed_parts: Option<&[String]>, opts: &FreeDirectionsOptions) -> Result<FreeDirectionsResult, String> {
    let started = std::time::Instant::now();
    validate(opts)?;
    let moving = resolve(scene, moving_parts, "moving")?;
    let placed: Vec<usize> = match placed_parts {
        Some(list) => scene.resolve_parts(list, "placed")?,
        None => (0..scene.parts.len()).filter(|i| !moving.contains(i)).collect(),
    };
    let movers = names(scene, &moving);
    let obstacles = names(scene, &placed);
    let mover_box = union_aabb(scene, &moving);
    let obstacle_box = union_aabb(scene, &placed);
    let swept = swept_options(opts, scene.ctx.t);

    let candidates = candidates(scene, &moving, opts);
    let zones = ThreadZones::new(scene);
    let all_directions = candidates
        .par_iter()
        .map(|(label, dir)| {
            let travel = exit_travel(&mover_box, &obstacle_box, *dir, opts.exit_margin_mm);
            let path_of = |travel_mm| SweptPath::Linear { direction: *dir, travel_mm };
            probe(scene, &movers, &obstacles, label, *dir, travel, path_of, &swept, &zones)
        })
        .collect::<Result<Vec<_>, String>>()?;

    let best_exit = best_clear(all_directions.iter(), &opts.prefer_axes).map(|k| all_directions[k].clone());
    let (clear_directions, blocked_directions): (Vec<_>, Vec<_>) = all_directions.iter().cloned().partition(|p| p.clear);
    Ok(FreeDirectionsResult {
        moving: movers,
        n_obstacles: placed.len(),
        has_clear_exit: best_exit.is_some(),
        best_exit,
        clear_directions,
        blocked_directions,
        all_directions,
        wall_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

pub(crate) fn validate(opts: &FreeDirectionsOptions) -> Result<(), String> {
    if !(opts.exit_margin_mm.is_finite() && opts.exit_margin_mm > 0.0) {
        return Err(format!("exit_margin_mm must be finite and > 0, got {}", opts.exit_margin_mm));
    }
    for (label, d) in &opts.extra_directions {
        unit(*d).ok_or_else(|| format!("extra direction '{label}' must be finite and non-zero, got {d:?}"))?;
    }
    for d in &opts.prefer_axes {
        unit(*d).ok_or_else(|| format!("preferred axis must be finite and non-zero, got {d:?}"))?;
    }
    crate::swept::validate_options(&swept_options(opts, 0.0))
}

/// Swept options at the scene's own time, where its poses and bounds were taken.
pub(crate) fn swept_options(opts: &FreeDirectionsOptions, at_time_s: f64) -> SweptOptions {
    SweptOptions { min_clearance_mm: opts.min_clearance_mm, precision: opts.precision, sliding_parts: opts.sliding_parts.clone(), at_time_s }
}

/// Candidate `(label, unit direction)` list for `moving`, dropping only numerically identical directions.
pub(crate) fn candidates(scene: &AssemblyScene, moving: &[usize], opts: &FreeDirectionsOptions) -> Vec<(String, V3)> {
    const AXES: [(&str, V3); 6] =
        [("+X", [1.0, 0.0, 0.0]), ("-X", [-1.0, 0.0, 0.0]), ("+Y", [0.0, 1.0, 0.0]), ("-Y", [0.0, -1.0, 0.0]), ("+Z", [0.0, 0.0, 1.0]), ("-Z", [0.0, 0.0, -1.0])];
    let mut out: Vec<(String, V3)> = Vec::new();
    let mut push = |label: String, d: V3| {
        if let Some(u) = unit(d)
            && !out.iter().any(|(_, e)| dot(*e, u) > DEDUP_COS_TOL)
        {
            out.push((label, u));
        }
    };
    for (label, d) in AXES {
        push(label.into(), d);
    }
    for (k, d) in opts.prefer_axes.iter().enumerate() {
        push(format!("prefer[{k}]"), *d);
    }
    if opts.include_local_axes {
        for &m in moving {
            let r = scene.parts[m].pose.r;
            for (j, axis) in ["X", "Y", "Z"].iter().enumerate() {
                let col = [r[0][j], r[1][j], r[2][j]];
                for (sign, s) in [(1.0, "+"), (-1.0, "-")] {
                    let label = if moving.len() == 1 { format!("local{s}{axis}") } else { format!("{} local{s}{axis}", scene.parts[m].name) };
                    push(label, [sign * col[0], sign * col[1], sign * col[2]]);
                }
            }
        }
    }
    for (label, d) in &opts.extra_directions {
        push(label.clone(), *d);
    }
    out
}

/// Travel along unit `dir` after which the `moving` box sits `margin` clear of the `obstacles`
/// box (separated along at least one axis, and moving apart along it from then on).
pub(crate) fn exit_travel(moving: &Aabb, obstacles: &Aabb, dir: V3, margin: f64) -> f64 {
    if !obstacles.is_valid() {
        return margin;
    }
    let mut travel = f64::INFINITY;
    for k in 0..3 {
        let d = dir[k];
        if d.abs() < 1e-12 {
            continue;
        }
        let need = if d > 0.0 { obstacles.hi[k] + margin - moving.lo[k] } else { moving.hi[k] - obstacles.lo[k] + margin };
        travel = travel.min(need / d.abs());
    }
    travel.max(margin)
}

/// Travel prefixes proven before the full exit, in multiples of the precision preset's
/// tolerance. In a real assembly nearly every block is a contact within a fraction of a
/// millimetre of the assembled pose, and the earliest block on a prefix is the earliest block on
/// the whole path, so a short proof answers most directions at a small part of the cost of
/// proving every sliding contact and passing obstacle along the full exit. The lengths stay off
/// round numbers: a prefix ending exactly where a common clearance (0.1, 0.5, 1 mm) closes
/// is the most expensive proof there is.
const PREFIX_TOL: [f64; 3] = [1.5, 15.0, 150.0];
/// Per-pair evaluation cap for short prefix probes (`t < travel_mm`). A prefix only exists to
/// catch quick near-pose blocks cheaply; if it does not prove `blocked` within this cap, spending
/// hundreds of thousands of evaluations proving the prefix clear would be discarded anyway before
/// the full-travel proof runs.
const PREFIX_MAX_EVALS: usize = 8_000;

/// Prove `path_of(travel)`, trying the [`PREFIX_TOL`] prefixes first. A prefix proven blocked is
/// the answer; an unresolved one is not (a contact right at the prefix's end can be undecidable
/// there and decided by the longer path), so the next length is tried.
pub(crate) fn probe<'a>(
    scene: &'a AssemblyScene,
    movers: &[String],
    obstacles: &[String],
    label: &str,
    direction: V3,
    travel_mm: f64,
    path_of: impl Fn(f64) -> SweptPath,
    swept: &SweptOptions,
    zones: &ThreadZones<'a>,
) -> Result<DirectionProbe, String> {
    let started = std::time::Instant::now();
    let mut n_evals = 0;
    let tol = swept.precision.tol_mm();
    for t in PREFIX_TOL.into_iter().map(|k| k * tol).filter(|&t| t < travel_mm).chain([travel_mm]) {
        let max_evals = if t < travel_mm { PREFIX_MAX_EVALS } else { Budget::full().max_evals };
        let r = check_swept_with_budget(scene, movers, Some(obstacles), &path_of(t), swept, Budget { max_evals, decide: true, ..Budget::full() }, zones)?;
        n_evals += r.n_evals;
        if r.status == "blocked" || t == travel_mm {
            return Ok(DirectionProbe {
                label: label.into(),
                direction,
                travel_mm,
                clear: r.passed,
                status: r.status,
                blocked_by: r.blocked_by,
                failure_t_mm: r.failure_t_mm,
                witness_point: r.witness_point,
                n_evals,
                wall_ms: started.elapsed().as_secs_f64() * 1000.0,
            });
        }
    }
    unreachable!("the full travel is always tried last")
}

/// Rank of `dir` among the preferred axes (`prefer.len()` when none match).
pub(crate) fn prefer_rank(dir: V3, prefer: &[V3]) -> usize {
    prefer.iter().position(|p| unit(*p).is_some_and(|u| dot(u, dir) > DEDUP_COS_TOL)).unwrap_or(prefer.len())
}

/// Index of the best clear probe: earliest preferred axis, then shortest travel, then order.
pub(crate) fn best_clear<'a>(probes: impl IntoIterator<Item = &'a DirectionProbe>, prefer: &[V3]) -> Option<usize> {
    probes
        .into_iter()
        .enumerate()
        .filter(|(_, p)| p.clear)
        .min_by(|(i, a), (j, b)| prefer_rank(a.direction, prefer).cmp(&prefer_rank(b.direction, prefer)).then(a.travel_mm.total_cmp(&b.travel_mm)).then(i.cmp(j)))
        .map(|(i, _)| i)
}

pub(crate) fn union_aabb(scene: &AssemblyScene, ids: &[usize]) -> Aabb {
    ids.iter().fold(Aabb::empty(), |acc, &i| acc.union(&scene.parts[i].world_aabb))
}

pub(crate) fn names(scene: &AssemblyScene, ids: &[usize]) -> Vec<String> {
    ids.iter().map(|&i| scene.parts[i].name.clone()).collect()
}

/// Resolve a non-empty list of distinct part names.
pub(crate) fn resolve(scene: &AssemblyScene, list: &[String], role: &str) -> Result<Vec<usize>, String> {
    if list.is_empty() {
        return Err(format!("no {role} parts named"));
    }
    scene.resolve_parts(list, role)
}
