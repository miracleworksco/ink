//! Step-aware tool-access proofs: can this tool reach that fastener, and work it?
//!
//! The tool's envelope is posed on the fastener and moved through what a stroke takes, each
//! motion a zero-tunneling swept proof against the parts installed so far:
//! 1. Approach: from its engaged pose the tool is withdrawn along its shaft (an open-end
//!    wrench: off the flats, along its jaw) until it is clear of the assembly. Putting the
//!    tool on is the same path backwards.
//! 2. Swing: tools that turn the fastener by swinging a handle are rotated about the shaft
//!    by the swing one stroke needs. Tools that must come off to take the next bite (an
//!    L-key, an open-end wrench) are then drawn off just far enough to turn freely and swung
//!    back to where the approach was proven, so the stroke can be repeated.
//!
//! The pose has two freedoms the caller may leave open: the clock angle of the handle about
//! the fastener's axis (indexed to the fastener's drive phase for hex keys and open-end
//! wrenches; every 30 degrees for free-indexing tools) and, for a ball-end key, the tilt of
//! the shaft off the axis (every 5 degrees up to the key's limit, leaning toward the handle,
//! tried only after every straight pose has failed). The first pose proven is the answer.
//!
//! A required clearance is proven directly by the swept solver's Euclidean clearance mode on
//! the nominal tool envelope, holding the clearance against every obstacle at any angle. The
//! part being worked on is never an obstacle.
//!
//! A cross or Torx driver's blade starts at the mouth of the recess, and its tip goes on down. The
//! tip is proven out of the recess first (see `recess`), with no clearance asked of so close a fit.
//!
//! A blocked approach is found the cheap way when it can be: points inside the tool, posed
//! where it stands and at a few places along its way out, are tested against the parts, and
//! one proven inside both is a block. Such a block reports no certified travel: the way up to
//! it was not proven. Only with no such point is the prover asked, and only it can pass a pose.
//!
//! Every clock angle is asked for a little before any is asked for much: one near miss can take the
//! prover's whole budget, and the next angle, or the swing the other way, is often clear at once. A
//! pose with a proven block is out for good, and one left open is asked again with more, up to all of
//! it. A larger tilt still waits for every pose of a smaller one.
//!
//! Only a finished proof is a pass. A motion the prover cannot settle within its budget (a
//! swing that misses by a millimetre or two at an angle to every world axis, or a blade a few
//! hundredths clear of a bore at one, is the case to expect) fails that pose, and the reason
//! says it could not be proven rather than naming a collision.

mod attempt;
mod insertion;
mod motion;
mod probe;
mod recess;
mod sequence;

pub use insertion::{DEFAULT_INSERTION_LENGTH_MM, insertion_request_for_part};
pub(crate) use motion::{exit_travel, unit};
pub(crate) use sequence::{check_step_tools, validate_tool_order};

use super::tools::ToolSpec;
use crate::rigid::RigidTransform;
use crate::scene::AssemblyScene;
use crate::swept::{Budget, DECIDE_ROUNDS, MAX_EVALS, check_custom_mover_with_budget};
use crate::types::{PrecisionPreset, SweptOptions, SweptPath, SweptResult};
use attempt::Attempt;
use ink_core::V3;
use motion::{across, flip_stroke_path, part_drive_phase_deg, stroke_path, tool_pose};
use probe::{interior_points, overlap};
use recess::recess_tip;
use serde::{Deserialize, Serialize};

/// Tilts tried for a ball-end key, in degrees.
const TILT_STEP_DEG: f64 = 5.0;
/// Travel added to the default approach, past the assembly's bounding box.
const EXIT_MARGIN_MM: f64 = 1.0;
/// Most blocked tools are blocked where they stand or just off it: after the engaged pose,
/// the first place along the approach an overlap is looked for is this far out.
const NEAR_TRAVEL_MM: f64 = 2.0;
/// Further places along the approach where an overlap is looked for before the prover is asked.
const TRAVEL_SAMPLES: usize = 8;
/// Evaluations a pair may spend while every clock angle is asked for the first time: what a key
/// down a set screw's bore takes, a sixtieth of all a pair may spend.
const FIRST_EVALS: usize = 1 << 17;
/// About how many points a tool's envelope is sampled with.
const TOOL_SAMPLES: f64 = 30_000.0;

/// Which way the handle may swing, seen from the tool looking down the fastener's axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SwingDirection {
    /// One clear arc is enough: a stroke works it both ways, to tighten and to loosen.
    #[default]
    Either,
    /// Counter-clockwise from the clock angle (right-handed about the axis).
    Ccw,
    /// Clockwise from the clock angle.
    Cw,
    /// Both arcs must be clear.
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolAccessStage {
    Approach,
    Swing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolAccessRequest {
    /// The fastener or part the tool works on. Never an obstacle.
    pub target_part: String,
    /// The parts in place when the tool is used; `None` is the whole assembly.
    #[serde(default)]
    pub installed_parts: Option<Vec<String>>,
    /// Parts left out of the proof (e.g. a washer the socket sits on).
    #[serde(default)]
    pub ignore_parts: Vec<String>,
    pub tool: ToolSpec,
    /// World point where the tool meets the fastener: the top of its head, on its axis.
    pub engagement_point: V3,
    /// The fastener's drive axis, pointing out toward the tool.
    pub axis: V3,
    /// Length of the approach; `None` withdraws the tool clear of the assembly's bounding box.
    #[serde(default)]
    pub approach_travel_mm: Option<f64>,
    /// Handle direction about `axis`, in degrees; `None` searches.
    /// 0 is the world axis most across `axis` (X, else Y), angles right-handed about `axis`.
    #[serde(default)]
    pub handle_clock_deg: Option<f64>,
    /// Starting flip orientation for a flipping open-end wrench (`false` = upright, `true` =
    /// flipped 180° about its handle); `None` searches both when `handle_clock_deg` is `None`
    /// and defaults to `false` when `handle_clock_deg` is explicit.
    #[serde(default)]
    pub start_flipped: Option<bool>,
    /// Orientation of a hex flat normal about `axis`, in degrees from the 0-clock reference
    /// (matching catalog hex nuts whose flat normals include local `+X`); `None` derives it
    /// from the target part's local `+X` projected across `axis` (or `0°` if aligned with
    /// `axis`). Used by free clock search for indexed tools (hex keys and open-end wrenches).
    #[serde(default)]
    pub drive_phase_deg: Option<f64>,
    #[serde(default)]
    pub swing: SwingDirection,
    #[serde(default)]
    pub min_clearance_mm: f64,
    #[serde(default)]
    pub precision: PrecisionPreset,
}

impl ToolAccessRequest {
    pub fn new(target_part: impl Into<String>, tool: ToolSpec, engagement_point: V3, axis: V3) -> Self {
        Self {
            target_part: target_part.into(),
            installed_parts: None,
            ignore_parts: Vec::new(),
            tool,
            engagement_point,
            axis,
            approach_travel_mm: None,
            handle_clock_deg: None,
            start_flipped: None,
            drive_phase_deg: None,
            swing: SwingDirection::Either,
            min_clearance_mm: 0.0,
            precision: PrecisionPreset::Standard,
        }
    }

    /// A request with the engagement point found on the part: see [`engagement_point_on_part`].
    pub fn for_part(scene: &AssemblyScene, target_part: &str, tool: ToolSpec, axis: V3) -> Result<Self, String> {
        let point = engagement_point_on_part(scene, target_part, axis)?;
        Ok(Self::new(target_part, tool, point, axis))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolAccessResult {
    pub passed: bool,
    pub tool_label: String,
    pub target_part: String,
    /// `None` on a failure is a tool that does not fit the drive: no pose was tried.
    pub stage_failed: Option<ToolAccessStage>,
    /// The pose proven, or on a failure the pose that got furthest.
    pub used_clock_deg: Option<f64>,
    pub used_tilt_deg: Option<f64>,
    /// Starting flip orientation for a flipping open-end wrench (`Some(true)` when flipped).
    #[serde(default)]
    pub used_flipped: Option<bool>,
    /// Approach travel proven clear for that pose.
    pub certified_approach_mm: f64,
    /// Swing proven clear for that pose.
    pub certified_swing_deg: f64,
    /// Proven floor on the tool's clearance on a pass; on a failure, the clearance at the
    /// witness. `None` when nothing was near enough to bound it.
    pub min_clearance_mm: Option<f64>,
    pub blocked_by: Option<String>,
    /// A point of the blocking part the tool runs into (or comes too close to).
    pub witness_point: Option<V3>,
    pub reason: String,
    pub n_evals: usize,
    pub wall_ms: f64,
}

/// Where a tool meets a part: the middle of the part's highest face along `axis`.
///
/// The height is found by probing the exact solid along a grid of lines parallel to `axis`,
/// and the point is the centroid of the solid's section just under that height: the top of
/// a screw's head on the screw's axis, whatever its (looser) bounding box says. A feature
/// narrower than the grid (a twentieth of the part's width) can be missed; pass the point
/// yourself when that matters.
pub fn engagement_point_on_part(scene: &AssemblyScene, part: &str, axis: V3) -> Result<V3, String> {
    const LINES: i32 = 10;
    const STEPS: usize = 256;
    const SECTION: i32 = 24;
    let axis = unit(axis).ok_or_else(|| format!("axis must be a finite non-zero vector, got {axis:?}"))?;
    let p = &scene.parts[scene.find_part(part)?];
    let shape = &scene.shapes[p.shape_id];
    let (centre, half) = (shape.local_aabb.center(), shape.local_aabb.extents().map(|e| 0.5 * e));
    let a = p.pose.inv_apply_vec(axis);
    let (u, v) = across(a);
    let reach = |d: V3| half[0] * d[0].abs() + half[1] * d[1].abs() + half[2] * d[2].abs();
    let (ha, hu, hv) = (reach(a), reach(u), reach(v));
    let at = |su: f64, sv: f64, s: f64| -> V3 { std::array::from_fn(|k| centre[k] + su * u[k] + sv * v[k] + s * a[k]) };
    let inside = |q: V3| shape.is_solid_local(q, &scene.ctx);
    let mut top: Option<f64> = None;
    let mut slots = Vec::new();
    let min_step = (2.0 * ha / STEPS as f64).max(1e-9);
    let oct = (!shape.depends_on_t).then(|| shape.octree(&scene.ctx));
    let mut stack: Vec<(f64, f64)> = Vec::with_capacity(32);
    for i in -LINES..=LINES {
        for j in -LINES..=LINES {
            let (su, sv) = (hu * f64::from(i) / f64::from(LINES), hv * f64::from(j) / f64::from(LINES));
            let floor = top.unwrap_or(-ha);
            if floor >= ha {
                continue;
            }
            let base = at(su, sv, 0.0);
            stack.clear();
            stack.push((floor, ha));
            while let Some((lo_s, hi_s)) = stack.pop() {
                if hi_s <= top.unwrap_or(-ha) {
                    continue;
                }
                let seg = crate::wall::seg_box(base, a, lo_s, hi_s);
                let tape = oct.map_or(&shape.tape, |o| o.tape_over(&seg, &shape.tape));
                if ink_core::eval::eval_interval_in(tape, &scene.ctx, seg.to_intervals(), None, &mut slots).lo > 0.0 {
                    continue;
                }
                if hi_s - lo_s <= min_step {
                    // A leaf no longer than the old grid step: test its ends, top first.
                    let hit_s = if inside(at(su, sv, hi_s)) {
                        Some((hi_s, hi_s))
                    } else if inside(at(su, sv, lo_s)) {
                        Some((lo_s, hi_s))
                    } else {
                        None
                    };
                    if let Some((mut lo, mut hi)) = hit_s {
                        for _ in 0..40 {
                            let mid = 0.5 * (lo + hi);
                            if inside(at(su, sv, mid)) { lo = mid } else { hi = mid }
                        }
                        if top.is_none_or(|t| lo > t) {
                            top = Some(lo);
                        }
                        break;
                    }
                    continue;
                }
                let mid = 0.5 * (lo_s + hi_s);
                // Push lower half first so upper half is explored first (top-down pruning).
                stack.push((lo_s, mid));
                stack.push((mid, hi_s));
            }
        }
    }
    let s = top.ok_or_else(|| format!("no solid found on part '{}' along axis {axis:?}", p.name))?;
    // The centroid of the section a little under the top.
    let under = s - (0.01 * ha).min(0.1);
    let (mut n, mut cu, mut cv) = (0.0, 0.0, 0.0);
    for i in -SECTION..=SECTION {
        for j in -SECTION..=SECTION {
            let (su, sv) = (hu * f64::from(i) / f64::from(SECTION), hv * f64::from(j) / f64::from(SECTION));
            if inside(at(su, sv, under)) {
                (n, cu, cv) = (n + 1.0, cu + su, cv + sv);
            }
        }
    }
    let (cu, cv) = if n > 0.0 { (cu / n, cv / n) } else { (0.0, 0.0) };
    Ok(p.pose.apply_point(at(cu, cv, s)))
}

/// Prove (or refute) that `req.tool` reaches `req.target_part` and can work it.
///
/// `Err` is a malformed request; a tool that does not fit is `Ok` with `passed = false`.
pub fn check_tool_access(scene: &AssemblyScene, req: &ToolAccessRequest) -> Result<ToolAccessResult, String> {
    let started = std::time::Instant::now();
    let axis = unit(req.axis).ok_or_else(|| format!("axis must be a finite non-zero vector, got {:?}", req.axis))?;
    if !req.engagement_point.iter().all(|v| v.is_finite()) {
        return Err(format!("engagement_point must be finite, got {:?}", req.engagement_point));
    }
    if !(req.min_clearance_mm.is_finite() && req.min_clearance_mm >= 0.0) {
        return Err(format!("min_clearance_mm must be finite and >= 0, got {}", req.min_clearance_mm));
    }
    if let Some(t) = req.approach_travel_mm
        && !(t.is_finite() && t > 0.0)
    {
        return Err(format!("approach_travel_mm must be finite and > 0, got {t}"));
    }
    if let Some(c) = req.handle_clock_deg
        && !c.is_finite()
    {
        return Err(format!("handle_clock_deg must be finite, got {c}"));
    }
    if let Some(p) = req.drive_phase_deg
        && !p.is_finite()
    {
        return Err(format!("drive_phase_deg must be finite, got {p}"));
    }
    if req.start_flipped == Some(true) && !req.tool.flips() {
        return Err(format!("{}: start_flipped = true is only valid for a flipping open-end wrench", req.tool.label()));
    }
    let target = scene.find_part(&req.target_part)?;
    let mut left_out = vec![target];
    for name in &req.ignore_parts {
        left_out.push(scene.find_part(name)?);
    }
    let mut obstacles: Vec<usize> = match &req.installed_parts {
        Some(names) => names.iter().map(|n| scene.find_part(n)).collect::<Result<_, _>>()?,
        None => (0..scene.parts.len()).collect(),
    };
    obstacles.retain(|i| !left_out.contains(i));
    obstacles.sort_unstable();
    obstacles.dedup();
    if let Some(&i) = obstacles.iter().find(|&&i| !scene.shapes[scene.parts[i].shape_id].bounds_proven) {
        return Err(format!("part '{}' has no certified bounding box (unbounded or extent search did not finish); tool access proof requires bounded shapes", scene.parts[i].name));
    }

    if let Some(why) = scene.parts[target].drive.and_then(|drive| drive.refuses(&req.tool)) {
        let label = req.tool.label();
        return Ok(ToolAccessResult {
            passed: false,
            reason: format!("{label} does not fit '{}': {why}", scene.parts[target].name),
            tool_label: label,
            target_part: scene.parts[target].name.clone(),
            stage_failed: None,
            used_clock_deg: None,
            used_tilt_deg: None,
            used_flipped: None,
            certified_approach_mm: 0.0,
            certified_swing_deg: 0.0,
            min_clearance_mm: None,
            blocked_by: None,
            witness_point: None,
            n_evals: 0,
            wall_ms: started.elapsed().as_secs_f64() * 1000.0,
        });
    }

    let clearance = req.min_clearance_mm.max(req.tool.own_clearance_mm());
    let opts = SweptOptions { min_clearance_mm: clearance, precision: req.precision, sliding_parts: Vec::new(), at_time_s: scene.ctx.t };
    crate::swept::validate_options(&opts)?;
    let flips: &[bool] = if req.tool.flips() { &[false, true] } else { &[false] };
    let envelopes = flips.iter().map(|&f| req.tool.envelope(0.0, f)).collect::<Result<Vec<_>, _>>()?;
    let samples: Vec<Vec<V3>> = envelopes.iter().map(|env| interior_points(&env.shape, scene)).collect();
    let depth = req.precision.tol_mm() / 8.0;
    let bounds = obstacles.iter().map(|&i| scene.parts[i].world_aabb).reduce(|a, b| a.union(&b));
    let label = req.tool.label();
    let swing_deg = req.tool.required_swing_deg();
    let signs: &[f64] = match req.swing {
        SwingDirection::Either | SwingDirection::Both => &[1.0, -1.0],
        SwingDirection::Ccw => &[1.0],
        SwingDirection::Cw => &[-1.0],
    };

    let clocks: Vec<(f64, bool)> = match req.handle_clock_deg {
        Some(c) => vec![(c, req.start_flipped.unwrap_or(false))],
        None => {
            let base_phase = req.drive_phase_deg.unwrap_or_else(|| part_drive_phase_deg(&scene.parts[target].pose, axis));
            let mut candidates = req.tool.free_clocks_deg(base_phase);
            // When a hex-socket fastener's angular orientation (`drive_phase_deg`) is NOT explicitly
            // pinned, try the 6 primary 60° angles first, then fall back to 18 interleaved 15° phase
            // offsets (24 total clock angles) since a screw's hex socket can tighten to any phase.
            // Open-end wrenches stay strictly indexed to the modeled hex flats unless `--drive-phase`
            // or `--clock` is specified.
            if req.drive_phase_deg.is_none() && matches!(req.tool, ToolSpec::HexLKey(_)) {
                for offset in [15.0_f64, 30.0, 45.0] {
                    for cand in req.tool.free_clocks_deg(base_phase + offset) {
                        if !candidates.iter().any(|&(c, f)| f == cand.1 && (c - cand.0).abs() < 1e-6) {
                            candidates.push(cand);
                        }
                    }
                }
            }
            if let Some(f) = req.start_flipped {
                candidates.retain(|&(_, flipped)| flipped == f);
            }
            candidates
        }
    };
    let max_tilt = req.tool.max_tilt_deg();
    let mut tilts = vec![0.0];
    tilts.extend((1..).map(|k| f64::from(k) * TILT_STEP_DEG).take_while(|&t| t < max_tilt));
    if max_tilt > 0.0 {
        tilts.push(max_tilt);
    }

    let tip = recess_tip(scene, target, req, axis)?;
    let tip_opts = SweptOptions { min_clearance_mm: 0.0, ..opts.clone() };
    let axisym_shaft = axisymmetric_shaft_cylinder(&req.tool);
    let mut n_evals = 0;
    // One pose, each pair within `budget`: how it did, and whether that is undecided (nothing blocks it, and not
    // everything it passes is proven clear). `free`: whether the samples have already found no block on its way out.
    let mut attempt_at = |tilt: f64, clock: f64, start_flipped: bool, free: bool, budget: Budget| -> Result<Tried, String> {
        let pose = tool_pose(req.engagement_point, axis, clock, tilt);
        let shaft = pose.apply_vec([0.0, 0.0, 1.0]);
        let handle_x = pose.apply_vec([1.0, 0.0, 0.0]);
        let mut attempt = Attempt::clear(clock, tilt, start_flipped);

        if let Some((tip, depth)) = &tip {
            let path = SweptPath::Linear { direction: shaft, travel_mm: *depth };
            let swept = check_custom_mover_with_budget(scene, &label, tip, pose, &obstacles, &path, &tip_opts, budget)?;
            n_evals += swept.n_evals;
            if !swept.passed {
                attempt.approach(&swept);
                attempt.detail += ", in the recess";
                return Ok(Tried { attempt, open: unsettled(&swept), every_clock: false });
            }
        }

        let env_idx = usize::from(start_flipped && envelopes.len() > 1);
        let env = &envelopes[env_idx];
        let mut sweep = |path: &SweptPath| {
            let swept = check_custom_mover_with_budget(scene, &label, &env.shape, pose, &obstacles, path, &opts, budget)?;
            n_evals += swept.n_evals;
            Ok::<_, String>(swept)
        };

        // Approach: withdraw the starting orientation clear of the assembly.
        let dir = pose.apply_vec(env.withdraw_dir);
        let approach_travel = req.approach_travel_mm.unwrap_or_else(|| bounds.map_or(EXIT_MARGIN_MM, |b| exit_travel(&pose.apply_aabb(&env.shape.local_aabb), &b, dir)));
        if !free {
            let far = (1..=TRAVEL_SAMPLES).map(|j| approach_travel * j as f64 / TRAVEL_SAMPLES as f64);
            let found = [0.0, NEAR_TRAVEL_MM.min(approach_travel)].into_iter().chain(far).find_map(|s| {
                let moved = RigidTransform::from_rt(pose.r, std::array::from_fn(|k| pose.t[k] + s * dir[k]));
                overlap(scene, &env.shape, &samples[env_idx], &moved, &obstacles, depth).map(|(by, at)| (s, by, at, moved))
            });
            if let Some((s, by, at, moved)) = found {
                attempt.overlaps(&scene.parts[by].name, at, s, approach_travel, -depth);
                // At tilt == 0, if the proven overlap cube `at ± depth` lies strictly inside a
                // rotationally symmetric shaft cylinder about `axis`, every clock angle rotates
                // that cube onto the same circle inside the shaft and is guaranteed blocked too.
                let every_clock = tilt == 0.0
                    && axisym_shaft.is_some_and(|(r_cyl, z_lo, z_hi)| {
                        let p_loc = moved.inv_apply_point(at);
                        p_loc[0].hypot(p_loc[1]) + depth <= r_cyl && p_loc[2] - depth >= z_lo && p_loc[2] + depth <= z_hi
                    });
                return Ok(Tried { attempt, open: false, every_clock });
            }
        }
        let swept = sweep(&SweptPath::Linear { direction: dir, travel_mm: approach_travel })?;
        attempt.approach(&swept);
        let mut open = unsettled(&swept);

        // Swing: for flipping wrenches, certify a continuous two-stroke withdrawal, 180° roll,
        // and reseating cycle at the updated drive phase; otherwise one stroke + reindex.
        if attempt.passed && swing_deg > 0.0 {
            let mut clear_arcs: Vec<(f64, SweptResult)> = Vec::new();
            let mut blocked: Option<(f64, SweptResult)> = None;
            let (mut arcs_open, mut arcs_out) = (0, 0);
            for &sign in signs {
                let mut arc_open = false;
                let swept = match (env.flip_info, env.reindex_mm) {
                    (Some(flip), Some(reindex_mm)) => {
                        let w0 = pose.apply_vec(env.withdraw_dir);
                        let w1 = pose.apply_vec(flip.flipped_withdraw_dir);
                        let mut best_flip: Option<SweptResult> = None;
                        for lift in [flip.lift_mm, 0.0, -flip.lift_mm] {
                            let path = flip_stroke_path(req.engagement_point, shaft, handle_x, w0, w1, sign * swing_deg, reindex_mm, flip, lift, approach_travel);
                            let res = sweep(&path)?;
                            arc_open |= unsettled(&res);
                            if res.passed {
                                best_flip = Some(res);
                                break;
                            }
                            if best_flip.as_ref().is_none_or(|prev| res.certified_travel_mm > prev.certified_travel_mm) {
                                best_flip = Some(res);
                            }
                        }
                        best_flip.expect("at least one flip path tried")
                    }
                    _ => {
                        let path = stroke_path(req.engagement_point, shaft, pose.apply_vec(env.withdraw_dir), sign * swing_deg, env.reindex_mm, approach_travel);
                        let res = sweep(&path)?;
                        arc_open = unsettled(&res);
                        res
                    }
                };
                if swept.passed {
                    clear_arcs.push((sign, swept));
                    if req.swing == SwingDirection::Either {
                        break;
                    }
                } else {
                    if arc_open {
                        arcs_open += 1
                    } else {
                        arcs_out += 1
                    }
                    let replace = match &blocked {
                        None => true,
                        Some((_, prev)) => match req.swing {
                            SwingDirection::Both => swept.certified_travel_mm < prev.certified_travel_mm,
                            SwingDirection::Either => swept.certified_travel_mm > prev.certified_travel_mm,
                            SwingDirection::Ccw | SwingDirection::Cw => false,
                        },
                    };
                    if replace {
                        blocked = Some((sign, swept));
                    }
                }
            }
            let enough = if req.swing == SwingDirection::Either { 1 } else { signs.len() };
            // Clear with more evaluations, if at all, only where enough arcs are clear or may yet be.
            open = clear_arcs.len() < enough && signs.len() - arcs_out >= enough && arcs_open > 0;
            match blocked {
                Some((sign, swept)) if clear_arcs.len() < enough => attempt.swing(&swept, sign, swing_deg),
                _ => {
                    for (sign, swept) in &clear_arcs {
                        attempt.swing(swept, *sign, swing_deg);
                    }
                }
            }
        }
        Ok(Tried { attempt, open, every_clock: false })
    };

    // Straight poses, then the least tilt: at each, every pose with a little, then those left open with more.
    let mut poses: Vec<Tried> = Vec::new();
    let mut found: Option<Attempt> = None;
    'poses: for &tilt in &tilts {
        let first = poses.len();
        for (round, max_evals) in [FIRST_EVALS, DECIDE_ROUNDS[2], MAX_EVALS].into_iter().enumerate() {
            let budget = Budget { max_evals, decide: true, ..Budget::full() };
            if round == 0 {
                for &(clock, flipped) in &clocks {
                    let now = attempt_at(tilt, clock, flipped, false, budget)?;
                    let (passed, every_clock) = (now.attempt.passed, now.every_clock);
                    poses.push(now);
                    if passed || every_clock {
                        break;
                    }
                }
            } else {
                for t in poses[first..].iter_mut().filter(|t| t.open) {
                    *t = attempt_at(tilt, t.attempt.clock_deg, t.attempt.flipped, true, budget)?;
                    if t.attempt.passed {
                        break;
                    }
                }
            }
            if let Some(k) = (first..poses.len()).find(|&k| poses[k].attempt.passed) {
                found = Some(poses.swap_remove(k).attempt);
                break 'poses;
            }
            if !poses[first..].iter().any(|t| t.open) {
                break;
            }
        }
    }
    let tried = poses.len();
    let best = match found {
        Some(pass) => Some(pass),
        // The one that got furthest, and how far with a budget for that: a pose is out at its first proven block.
        None => {
            let mut best: Option<Attempt> = None;
            for t in poses {
                if best.as_ref().is_none_or(|b| t.attempt.beats(b)) {
                    best = Some(t.attempt);
                }
            }
            match best {
                Some(b) if b.certified_approach_mm > 0.0 => {
                    let budget = Budget { max_evals: DECIDE_ROUNDS[2], ..Budget::full() };
                    let again = attempt_at(b.tilt_deg, b.clock_deg, b.flipped, true, budget)?.attempt;
                    Some(if again.blocked_by.is_some() && !b.beats(&again) { again } else { b })
                }
                b => b,
            }
        }
    };

    let a = best.expect("at least one pose is tried");
    let pose_note = if a.tilt_deg > 0.0 { format!("clock {} deg, tilted {} deg", a.clock_deg, a.tilt_deg) } else { format!("clock {} deg", a.clock_deg) };
    let reason = if a.passed {
        let swing_note = if swing_deg > 0.0 { format!(" and {swing_deg} deg of swing ({})", a.arcs) } else { String::new() };
        format!(
            "{label} reaches '{}' at {pose_note}: {:.1} mm of approach{swing_note} proven clear of {} part(s)",
            scene.parts[target].name,
            a.certified_approach_mm,
            obstacles.len()
        )
    } else {
        let stage = if a.stage_failed == Some(ToolAccessStage::Swing) { "swing" } else { "approach" };
        let poses = if tried > 1 { format!("; no clear pose among the {tried} tried, this one got furthest") } else { String::new() };
        format!("{label} cannot work '{}': {stage} at {pose_note} {}{poses}", scene.parts[target].name, a.detail)
    };
    Ok(ToolAccessResult {
        passed: a.passed,
        tool_label: label,
        target_part: scene.parts[target].name.clone(),
        stage_failed: a.stage_failed,
        used_clock_deg: Some(a.clock_deg),
        used_tilt_deg: Some(a.tilt_deg),
        used_flipped: req.tool.flips().then_some(a.flipped),
        certified_approach_mm: a.certified_approach_mm,
        certified_swing_deg: a.certified_swing_deg,
        min_clearance_mm: a.min_gap_mm,
        blocked_by: a.blocked_by,
        witness_point: a.witness_point,
        reason,
        n_evals,
        wall_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// One pose, tried.
struct Tried {
    attempt: Attempt,
    /// Neither proven clear nor proven blocked: a larger budget may settle it.
    open: bool,
    /// Blocked where every clock angle is.
    every_clock: bool,
}

/// Whether a sweep ended with nothing proven to block it and something not proven clear.
fn unsettled(swept: &SweptResult) -> bool {
    !swept.passed && swept.status != "blocked"
}

/// Check tool access for multiple fasteners in parallel against one loaded `AssemblyScene`.
pub fn check_tool_access_batch(scene: &AssemblyScene, requests: &[ToolAccessRequest]) -> Result<Vec<ToolAccessResult>, String> {
    use rayon::prelude::*;
    if let [req] = requests {
        return Ok(vec![check_tool_access(scene, req)?]);
    }
    // A few tools touch few obstacles. For more than one wave of workers, build shared
    // trees up front so parallel sweeps do not race to build the same tree.
    if requests.len() > rayon::current_num_threads() {
        scene.prebuild_octrees(scene.parts.iter().map(|p| p.shape_id));
    }
    requests.par_iter().map(|req| check_tool_access(scene, req)).collect()
}

/// Solid cylinder `(radius, z_lo, z_hi)` centered on local `+Z` that is strictly inside `tool`
/// at every handle clock angle (`tilt == 0`). An overlap cube strictly inside this cylinder
/// proves every clock angle at `tilt == 0` collides with the same obstacle.
fn axisymmetric_shaft_cylinder(tool: &ToolSpec) -> Option<(f64, f64, f64)> {
    match tool {
        ToolSpec::HexLKey(k) => {
            let r = k.af_mm / 3.0_f64.sqrt();
            let engaged = match k.engaged_arm {
                super::tools::HexKeyArm::Short => k.short_arm_mm,
                super::tools::HexKeyArm::Long => k.long_arm_mm,
            };
            let bend = engaged - k.engagement_depth_mm - 0.5 * k.af_mm;
            (bend > -k.engagement_depth_mm).then_some((r, -k.engagement_depth_mm, bend))
        }
        ToolSpec::SocketRatchet(s) => {
            let face = -s.engagement_depth_mm;
            let z_lo = face + s.cavity_depth_mm;
            let z_hi = face + s.socket_len_mm + s.head_height_mm;
            let r = 0.5 * s.socket_nose_dia_mm.min(s.socket_drive_dia_mm).min(s.head_dia_mm);
            (z_hi > z_lo && r > 0.0).then_some((r, z_lo, z_hi))
        }
        ToolSpec::Screwdriver(_) | ToolSpec::OpenEndWrench(_) | ToolSpec::FingerPinch(_) => None,
    }
}
