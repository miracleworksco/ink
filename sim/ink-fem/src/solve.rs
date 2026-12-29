use crate::cells::place;
use crate::eval::Ctx;
use crate::memory;
use crate::multigrid::Multigrid;
use crate::numerics::{dot, expansion_sum, max_nonfinite, worse_rhs_pair};
use crate::report::{
    Footprint, Incomplete, NamedMessage, Report, Subject, SurfaceMeasure, Warning, cells_of, glued_warning_with, interface_shared_what, interface_stepped_what,
    material_left_warning, material_left_what, spread_of, thin_left_warning, told_gap,
};
use crate::solution::{Landing, NO_FIX, Solution};
use crate::surface::Facet;
use crate::system::System;
use crate::{Boundary, Fix, Held, Physics, RegionSel, Setup, SetupRef};
use ink_core::{V3, v3};
use rayon::prelude::*;
use std::time::Instant;

mod assemble;
mod classify;
mod connect;
mod freeing;
mod held;
mod holds;
mod loads;
mod over_time;
mod parted;
mod readout;
mod redesign;
mod rigid;
mod run;
mod settle;
mod study;

use assemble::{Mesh, Model, assemble};
use classify::{classify, key, refine};
use connect::{Pieces, connect};
use freeing::free_supports;
use held::held_cells_setup;
use holds::{Surfaces, hold_fixes};
use loads::{Loads, loads};
use over_time::{set_up_transient, transient};
use readout::{Buckled, Reactions, Supports, buckling, field_of, fix_footprints, fully_held, held_reads, near_support_at, reactions, supports, surface_reads};
use redesign::run_redesign;
use rigid::{node_reliable, rigid};
use run::{Modes, Rhs, Run, lift, modal, solve_static};
use settle::{Cells, Unresolved, keep, kept, settle};
use study::Study;

/// Clamp penalty, relative to the material coefficient / h^2.
const PENALTY: f64 = 1e3;

/// Centroid c and omega with J omega = t, so forces w_n (omega x r_n) sum to no force and exactly t.
/// Regularised: a region along a line has no inertia about it and takes no torque about it.
fn torque_turn(nodes: &[(u32, f64)], pos: impl Fn(u32) -> V3, t: V3) -> (V3, V3) {
    let wsum: f64 = nodes.iter().map(|n| n.1).sum();
    let c: V3 = std::array::from_fn(|k| nodes.iter().map(|&(n, w)| w * pos(n)[k]).sum::<f64>() / wsum);
    let mut j = [[0.0f64; 3]; 3];
    for &(n, w) in nodes {
        let r = v3::sub(pos(n), c);
        let r2 = v3::dot(r, r);
        for a in 0..3 {
            for b in 0..3 {
                j[a][b] += w * (if a == b { r2 } else { 0.0 } - r[a] * r[b]);
            }
        }
    }
    let tr = (j[0][0] + j[1][1] + j[2][2]).max(1e-300);
    for (a, row) in j.iter_mut().enumerate() {
        row[a] += 1e-12 * tr;
    }
    (c, ink_core::v3::solve3(&j, t))
}

#[derive(Debug)]
pub enum SolveError {
    InvalidMirror(String),
    Failed(String),
    Budget(String),
    Named {
        message: String,
        template: NamedMessage,
        invalid_mirror: bool,
    },
    /// The call's time limit passed (`ink_kernel::stop`) before the solve finished.
    Stopped,
}

/// Past the call's time limit (`ink require --timeout`) a solve stops at its next phase or solver
/// iteration: what it built is dropped and nothing of it is cached. With no limit set this is one
/// atomic load.
pub(crate) fn halt() -> Result<(), SolveError> {
    if ink_kernel::stop::reached() { Err(SolveError::Stopped) } else { Ok(()) }
}

/// `halt` for what a solve hands on (a landing kept, the solution): also stopped where the limit
/// was reset since `limit` (`ink mcp`'s next call), so a phase a stop cut short is never kept.
fn ended(limit: ink_kernel::stop::Limit) -> Result<(), SolveError> {
    if limit.reached() { Err(SolveError::Stopped) } else { halt() }
}

impl SolveError {
    pub(crate) fn named(s: &Setup, template: NamedMessage) -> Self {
        Self::named_as(s, template, false)
    }

    pub(crate) fn invalid_mirror_named(s: &Setup, template: NamedMessage) -> Self {
        Self::named_as(s, template, true)
    }

    fn named_as(s: &Setup, template: NamedMessage, invalid_mirror: bool) -> Self {
        Self::Named { message: template.render(&names(&s.loads, |l| &l.name), &names(&s.fixes, |f| &f.name)), template, invalid_mirror }
    }

    pub fn is_invalid_mirror(&self) -> bool {
        matches!(self, Self::InvalidMirror(_) | Self::Named { invalid_mirror: true, .. })
    }

    pub fn is_stopped(&self) -> bool {
        matches!(self, Self::Stopped)
    }

    pub fn into_named(self) -> Option<NamedMessage> {
        match self {
            Self::Named { template, .. } => Some(template),
            _ => None,
        }
    }
}

impl From<String> for SolveError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<&str> for SolveError {
    fn from(message: &str) -> Self {
        Self::Failed(message.into())
    }
}

impl std::fmt::Display for SolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidMirror(s) | Self::Failed(s) | Self::Budget(s) | Self::Named { message: s, .. } => f.write_str(s),
            Self::Stopped => f.write_str("the solve was stopped by the time limit"),
        }
    }
}

pub fn solve<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Result<Solution, String> {
    solve_checked(s, ctx).map_err(|e| e.to_string())
}

pub fn solve_checked<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Result<Solution, SolveError> {
    solve_from(s.into(), ctx, None, None)
}

/// Reusable settled cells produced by `sampled()`, kept in memory across studies on the same `Doc`
/// (e.g. different loads on the same supported part and grid).
pub struct SampledCells {
    cells: Cells,
    missed_at: Option<(V3, String)>,
}

/// `solve_checked`, handing `keep` (where given) what `set_up` would give (timings apart), so a cached
/// solve keeps its setup's entry too; with `cells`, starting from the cells the cache keeps under that
/// key (`settle::kept`) in place of sampling them, and keeping there the cells it samples.
pub(crate) fn solve_from(s: SetupRef<'_>, ctx: &Ctx, keep: Option<&mut (dyn FnMut(Landing) + Send)>, cells: Option<u128>) -> Result<Solution, SolveError> {
    solve_from_with_hints(s, ctx, keep, cells, None, None).map(|(sol, _)| sol)
}

/// Like `solve_from`, also accepting optional in-memory `SampledCells` (to skip re-sampling across
/// studies on the same `Doc`) and an optional `Solution` from a different grid resolution (to warm-start
/// static PCG), returning freshly sampled cells when `cells_in` was `None`.
pub(crate) fn solve_from_with_hints(
    s: SetupRef<'_>,
    ctx: &Ctx,
    keep: Option<&mut (dyn FnMut(Landing) + Send)>,
    cells: Option<u128>,
    cells_in: Option<&SampledCells>,
    warm: Option<&Solution>,
) -> Result<(Solution, Option<std::sync::Arc<SampledCells>>), SolveError> {
    let mut cells_out = None;
    let done = solve_with(s, ctx, None, keep.map_or(Land::No, Land::Keep), cells, cells_in, Some(&mut cells_out), warm, None)?;
    Ok((done.solved(), cells_out))
}

/// A study set up and stopped where its solve would start; its report's loads are the solve's, to the bit.
pub fn set_up<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Result<Landing, SolveError> {
    set_up_from(s.into(), ctx, None)
}

/// `set_up`, its cells kept under `cells` as `solve_from`'s are.
pub(crate) fn set_up_from(s: SetupRef<'_>, ctx: &Ctx, cells: Option<u128>) -> Result<Landing, SolveError> {
    solve_with(s, ctx, None, Land::Only, cells, None, None, None, None).map(|done| match done {
        Done::Landed(l) => *l,
        Done::Solved(_) => unreachable!("a setup asked alone is not solved"),
    })
}

enum Land<'a> {
    No,
    Only,
    Keep(&'a mut (dyn FnMut(Landing) + Send)),
}

enum Done {
    Solved(Box<Solution>),
    Landed(Box<Landing>),
}

impl Done {
    fn solved(self) -> Solution {
        match self {
            Done::Solved(s) => *s,
            Done::Landed(_) => unreachable!("a solve asked for is solved"),
        }
    }
}

/// Caps solver threads at sqrt(effective cells) / 16: past that a solve's short parallel loops only
/// wait (measured: an 82,700-cell bar 34 -> 28.5 CPU s). Uses the post-refinement cell count (so
/// slender parts that refine deeply, like a column, are not trapped on 1 thread by a coarse bbox/h).
/// Results are thread-count independent (`ordered_sum`).
fn sized_for<R: Send>(s: &Setup, actual_cells: usize, f: impl FnOnce() -> R + Send) -> R {
    let coarse: f64 = (0..3).map(|i| ((s.hi[i] - s.lo[i]) / s.h).ceil().max(1.0)).product();
    let cells = coarse.max(actual_cells as f64);
    let threads = (cells.sqrt() / 16.0).ceil().max(1.0) as usize;
    if threads >= rayon::current_num_threads() {
        return f();
    }
    match rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(256 << 20).build() {
        Ok(pool) => pool.install(f),
        Err(_) => f(),
    }
}

/// The assembled static elastic study a redesign drives; a cut cell's pieces are separate cells.
pub trait Assembly {
    fn cells(&self) -> usize;
    fn h(&self) -> f64;
    /// Grid index, centre and material volume (mm^3).
    fn cell(&self, i: usize) -> ([i64; 3], V3, f64);
    fn cells_at(&self, idx: [i64; 3]) -> std::ops::Range<usize>;
    /// Whether a fix holds all of a cell's material (its hold then lives in its neighbours' matrices).
    fn held(&self) -> Vec<bool>;
    /// Scales each cell's stiffness (and supports' penalties) by `mult`, solves warm to relative
    /// residual `tol`, and returns the compliance (N mm).
    fn solve(&mut self, mult: &[f64], tol: f64) -> Result<f64, String>;
    /// d(u^T K u)/d(mult_i) at the last u, support terms included; for stationary supports, the
    /// multiplier-weighted sum equals compliance and negated energies are the compliance slopes.
    fn energies(&self) -> Vec<f64>;
}

/// A static elastic solve whose cells' stiffness `redesign` sets; the solution is its last solve's.
pub fn solve_redesigned<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx, redesign: &mut (dyn FnMut(&mut dyn Assembly) -> Result<(), String> + Send)) -> Result<Solution, String> {
    let s = s.into();
    solve_with(s, ctx, Some(redesign), Land::No, None, None, None, None, None).map(Done::solved).map_err(|e| e.to_string())
}

#[cfg(test)]
fn solve_checked_threads(s: &Setup, ctx: &Ctx) -> Result<(Solution, usize), SolveError> {
    let mut threads = 0usize;
    let done = solve_with(s.into(), ctx, None, Land::No, None, None, None, None, Some(&mut threads))?;
    Ok((done.solved(), threads))
}

/// For the tests of what the cache keeps of the cells, each alone in its process.
#[cfg(test)]
pub(crate) mod sampling {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    /// How often a solve or setup here sampled its cells.
    pub(crate) static TIMES: AtomicUsize = AtomicUsize::new(0);
    /// Run where the cells are sampled, before they are kept: a time limit passing mid-setup.
    pub(crate) static THEN: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);

    pub(super) fn done() {
        TIMES.fetch_add(1, Relaxed);
        if let Some(then) = *THEN.lock().unwrap() {
            then();
        }
    }
}

/// The cells sampled, split and settled, and where material was missed (by the walk, the cells or
/// their count): all a solve reads of the shape's and materials' fields before its holds, and what
/// `settle::keep` keeps.
fn sampled(st: &Study, refinements: &[crate::Refinement]) -> Result<(Cells, Option<(V3, String)>), SolveError> {
    let (classified, said, missed_at, mut missed) = classify(st)?;
    halt()?;
    let (split, short, lost, uncounted, apart) = refine(st, classified, refinements, missed.branches)?;
    if missed_at.is_none() {
        missed.taken.extend(lost);
    }
    missed.apart.extend(apart);
    let cells = settle(st, split, short, said, &missed.taken, &missed.apart)?;
    halt()?;
    let missed_at = missed_at.or_else(|| cells.missed.clone()).or(uncounted);
    Ok((cells, missed_at))
}

fn solve_with(
    SetupRef { setup: s, refinements }: SetupRef<'_>,
    ctx: &Ctx,
    redesign: Option<&mut (dyn FnMut(&mut dyn Assembly) -> Result<(), String> + Send)>,
    land: Land<'_>,
    cells_at: Option<u128>,
    cells_in: Option<&SampledCells>,
    cells_out: Option<&mut Option<std::sync::Arc<SampledCells>>>,
    warm: Option<&Solution>,
    threads_out: Option<&mut usize>,
) -> Result<Done, SolveError> {
    let t0 = Instant::now();
    let limit = ink_kernel::stop::Limit::current();
    halt()?;
    let st = Study::new(s, ctx)?;
    let h = st.h;
    // Refuse an oversized comparison before even unpacking cached cells.
    if let Some(previous) = warm
        && s.split_as.is_some_and(|base| h < base)
        && h < previous.h
    {
        st.budget.refinement(s, previous.report.volume)?;
    }

    halt()?;
    // Written while the setup goes on; waited for where this returns.
    let mut _keeping = None;
    let (cells, missed_at) = if let Some(cached) = cells_in {
        st.budget.check(s, cached.cells.counted)?;
        memory::warn(s, h, cached.cells.counted, false);
        (cached.cells.clone(), cached.missed_at.clone())
    } else {
        match kept(cells_at, &st)? {
            Some((cells, missed_at)) => {
                // Said as `settle` says it.
                st.budget.check(s, cells.counted)?;
                memory::warn(s, h, cells.counted, false);
                if let Some(slot) = cells_out {
                    *slot = Some(std::sync::Arc::new(SampledCells { cells: cells.clone(), missed_at: missed_at.clone() }));
                }
                (cells, missed_at)
            }
            None => {
                let (cells, missed_at) = sampled(&st, refinements)?;
                #[cfg(test)]
                sampling::done();
                if let Some(k) = cells_at {
                    // Cells a stop cut short are never kept, nor any where the limit was reset since.
                    ended(limit)?;
                    _keeping = Some(keep(k, &st, &cells, &missed_at));
                }
                if let Some(slot) = cells_out {
                    ended(limit)?;
                    *slot = Some(std::sync::Arc::new(SampledCells { cells: cells.clone(), missed_at: missed_at.clone() }));
                }
                (cells, missed_at)
            }
        }
    };
    halt()?;
    let actual_cells = cells.classified.len();
    sized_for(s, actual_cells, || {
        if let Some(slot) = threads_out {
            *slot = rayon::current_num_threads();
        }
        solve_after_sample(s, ctx, &st, cells, missed_at, redesign, land, warm, limit, t0)
    })
}

/// Pressure, films and face fixes can materialize the whole surface during setup.
/// A one-axis restraint can ask about the opposite side of the part (flat_normal_hold).
pub(crate) fn streams_refined_surface(s: &Setup) -> bool {
    s.transient.is_none()
        && s.modes == 0
        && s.loads.iter().all(|l| l.pressure.is_none())
        && s.fixes.iter().all(|fx| {
            matches!(fx.boundary, Boundary::Mirror { .. })
                || (matches!(fx.region, RegionSel::Field(_)) && fx.film.is_none() && (s.physics.ndof() == 1 || !fx.normal && fx.dofs.iter().filter(|d| **d).count() != 1))
        })
}

/// A slab a fix holds, too thin for cell (`ctr`, `size`) to be split or parted at.
fn thin_slab(s: &Setup, fi: usize, (ctr, size): (V3, f64), why: &str) -> SolveError {
    SolveError::named(
        s,
        NamedMessage::with_subject(
            "fix '",
            Subject::Fix(fi),
            format!(
                "' holds a slab of the part thinner than its cells resolve near {:?} mm: its region leaves free material on both its sides within a cell of {size} mm, {why}. Write the hold at least two cells thick; where it leaves a sliver of the part free beyond it, extend the hold to the face; where it stands for a plane of symmetry, model one side and declare the cut (mirror name axis coordinate); or refine (res r)",
                ctr.map(|v| (v * 1000.0).round() / 1000.0),
            ),
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn solve_after_sample(
    s: &Setup,
    ctx: &Ctx,
    st: &Study,
    mut cells: Cells,
    missed_at: Option<(V3, String)>,
    redesign: Option<&mut (dyn FnMut(&mut dyn Assembly) -> Result<(), String> + Send)>,
    land: Land<'_>,
    warm: Option<&Solution>,
    limit: ink_kernel::stop::Limit,
    t0: Instant,
) -> Result<Done, SolveError> {
    let redesigned = redesign.is_some();
    let (ndof, h) = (st.ndof, st.h);

    parted::part_at_holds(st, &mut cells);
    halt()?;
    let mut surf = Surfaces::new(st, &cells);
    let mut holds = hold_fixes(st, &cells, &mut surf)?;
    if let Err((fi, ci)) = parted::sides_held(st, &cells, &holds.held_parts) {
        return Err(thin_slab(
            s,
            fi,
            place(&st.grid, &cells.classified[ci]),
            "and no edge of it can be read off its field there. Write its region as a distance ((- (abs (- x c)) w))",
        ));
    }
    halt()?;
    let mut held = held_cells_setup(st, &mut cells, &mut holds)?;
    halt()?;
    let mut joined = connect(st, &cells, &holds, &held, missed_at);
    // Only pressure still asks which field fixes reach a point.
    if !s.loads.iter().any(|l| l.pressure.is_some()) {
        holds.held_parts = Vec::new();
    }
    let build_stiffness = !matches!(land, Land::Only);
    halt()?;
    let (mut sys, mut f, mut f_held_abs, mesh) = assemble(st, &cells, &holds, &mut held, &joined.keep, build_stiffness)?;
    halt()?;
    let model = Model { st, cells: &cells, holds: &holds, lent: &held.lent, mesh: &mesh };
    let mut freed = free_supports(&model, &mut sys, &mut f, &mut f_held_abs)?;

    // The fixes' penalty RHS, kept apart so compliance is the loads' work alone (a rigidly moved part read 1.9e8 N mm).
    sys.fold(&mut f, ndof);
    sys.fold_abs(&mut f_held_abs, ndof);
    let f_held = f.clone();
    // The loads summed apart too: added to a far larger `f_held` first, a load rounds to its ulp.
    let (mut f_loads, mut f_loads_abs) = (vec![0.0; f.len()], vec![0.0; f.len()]);
    let (mut loads, mut rhs_exact) =
        loads(&model, &mut sys, &mut f, &mut f_loads, &f_held_abs, &mut f_loads_abs, &mut surf, &mut joined.incomplete, (joined.dropped_cells, joined.dropped_volume))?;
    halt()?;
    // Held material's samples served the loads alone; free them (often the study's largest allocation).
    holds.held_parts = Vec::new();
    if s.transient.is_some() {
        holds.tables.values_mut().for_each(|t| t.held = Vec::new());
    } else {
        holds.tables = Default::default();
    }
    let model = Model { st, cells: &cells, holds: &holds, lent: &held.lent, mesh: &mesh };
    for i in 0..f.len() {
        let d = i % ndof;
        loads.rhs_stats.held_abs_max[d] = max_nonfinite(loads.rhs_stats.held_abs_max[d], f_held_abs[i]);
        loads.rhs_stats.abs_max[d] = max_nonfinite(loads.rhs_stats.abs_max[d], ink_core::interval::add_dir(f_held_abs[i], f_loads_abs[i], true));
        loads.rhs_stats.net_max[d] = max_nonfinite(loads.rhs_stats.net_max[d], f[i].abs());
    }
    let mut src_pair = (0.0_f64, 0.0_f64);
    for supp in &rhs_exact.source_supports {
        let mut a_axis = [0.0_f64; 3];
        let mut n_axis = [0.0_f64; 3];
        for &dof in supp {
            let i = dof as usize;
            let d = i % ndof;
            a_axis[d] = max_nonfinite(a_axis[d], rhs_exact.src_abs[i]);
            n_axis[d] = max_nonfinite(n_axis[d], f[i].abs());
        }
        for d in 0..ndof {
            src_pair = worse_rhs_pair(src_pair, (a_axis[d], n_axis[d]));
        }
    }
    (loads.rhs_stats.source_abs, loads.rhs_stats.source_net) = src_pair;
    rhs_exact.source_supports = Vec::new();
    let mut dof_pair = (0.0_f64, 0.0_f64);
    for i in 0..f.len() {
        if rhs_exact.src_count[i] < 2 {
            continue;
        }
        let abs_i = rhs_exact.src_abs[i];
        let fi = f[i];
        let exp = &mut rhs_exact.exps[rhs_exact.exp_idx[i] as usize];
        let exact_net = if exp.first().is_some_and(|x| x.is_nan()) { None } else { expansion_sum(exp) };
        match exact_net {
            None => dof_pair = (f64::INFINITY, 0.0),
            Some(_) if !fi.is_finite() || !abs_i.is_finite() => dof_pair = (f64::INFINITY, 0.0),
            // An exact zero here is no proof of cancellation: each source was already rounded when
            // its total was spread over its own region, so a multi-source zero is refused too.
            Some(en) => dof_pair = worse_rhs_pair(dof_pair, (abs_i, en.abs().min(fi.abs()))),
        }
    }
    (loads.rhs_stats.dof_abs, loads.rhs_stats.dof_net) = dof_pair;
    let rhs_source = if s.modes == 0 && s.transient.is_none() { std::mem::take(&mut rhs_exact.rhs_source) } else { Vec::new() };
    rhs_exact.rhs_source = Vec::new();

    let mut rhs = Rhs { f, f_held, f_loads };
    let (rigid, rigid_warnings) = rigid(&model, &mut sys, &rhs.f, &mut joined.parent, build_stiffness)?;
    halt()?;
    let mut warnings: Vec<Warning> = rigid_warnings.into_iter().map(Warning::Plain).collect();
    warnings.extend(holds.notes.iter().cloned());
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let modal_only_fix_surface = s.modes > 0
        && !s.fixes.iter().any(|fx| {
            !matches!(fx.boundary, Boundary::Mirror { .. })
                && (!matches!(fx.region, RegionSel::Field(_))
                    || (fx.boundary == Boundary::Unspecified
                        && fx.value.iter().all(|v| matches!(v, Held::Number(0.0)))
                        && (fx.normal || fx.dofs.iter().filter(|d| **d).count() == 1)))
        });
    let local_fixes = !surf.split.is_empty() && streams_refined_surface(s);
    let partial = (matches!(land, Land::Only) || modal_only_fix_surface || local_fixes) && surf.only_near_fixes(st);
    let fix_footprints = fix_footprints(&model, &sys, &mut surf);
    let landing = |report, cells, cell_at| Landing { physics: s.physics, h, bounds: (s.lo, s.hi), report, origin: st.grid.origin, dims: st.dims, cells, cell_at };
    match land {
        Land::Only => {
            let report = landed(&model, &sys, held.held_edge, joined, loads, &mut surf, warnings, fix_footprints, t0)?;
            ended(limit)?;
            return Ok(Done::Landed(Box::new(landing(report, sys.cells, mesh.cell_at))));
        }
        Land::Keep(keep) => {
            ended(limit)?;
            if let Ok(report) = landed(&model, &sys, held.held_edge, joined.clone(), loads.clone(), &mut surf, warnings.clone(), fix_footprints.clone(), t0) {
                keep(landing(report, sys.cells.clone(), mesh.cell_at.clone()));
            }
        }
        Land::No => {}
    }
    halt()?;
    let node_reliable = node_reliable(&model, &sys);

    let t1 = Instant::now();
    let need_base_mg = s.modes > 0 || (s.transient.is_none() && redesign.is_none());
    let mg = need_base_mg.then(|| Multigrid::build(&sys, &mesh.final_idx)).transpose()?;
    halt()?;
    let Modes { modes_out, rigid_modes, mass_kg, modal_u, mut mode_shapes, modal_iters, modal_ok } = if s.modes > 0 {
        modal(&model, &sys, mg.as_ref().expect("base multigrid"), &rigid, warm)?
    } else {
        Modes { modes_out: Vec::new(), rigid_modes: 0, mass_kg: 0.0, modal_u: None, mode_shapes: Vec::new(), modal_iters: 0, modal_ok: true }
    };
    // Its eigensolver, and the static or transient CG below, break off at the limit: stopped, not failed.
    halt()?;
    let lift = lift(&model, &sys);
    let mut run = Run::new(sys.ndofs);
    let (mut rhs_lifted, mut rhs_lifted_source, mut rhs_lifted_held_abs) = (Vec::new(), Vec::new(), Vec::new());
    if s.modes == 0 && s.transient.is_none() && redesign.is_none() {
        let lifted = solve_static(
            &sys,
            mg.as_ref().expect("base multigrid"),
            &rhs,
            &f_held_abs,
            &f_loads_abs,
            rhs_exact,
            &lift,
            s.tol,
            warm.map(|prev| (prev, mesh.final_pos.as_slice())),
            &mut run,
        );
        (rhs_lifted, rhs_lifted_source, rhs_lifted_held_abs) = (lifted.rhs, lifted.rhs_source, lifted.held_abs);
        for d in 0..ndof {
            loads.rhs_stats.held_abs_max[d] = max_nonfinite(loads.rhs_stats.held_abs_max[d], lifted.held_abs_max[d]);
            loads.rhs_stats.lifted_abs_max[d] = max_nonfinite(loads.rhs_stats.lifted_abs_max[d], lifted.lifted_abs_max[d]);
            loads.rhs_stats.lifted_net_max[d] = max_nonfinite(loads.rhs_stats.lifted_net_max[d], lifted.lifted_net_max[d]);
        }
        loads.rhs_stats.lifted_dof_abs = lifted.lifted_dof_abs;
        loads.rhs_stats.lifted_dof_net = lifted.lifted_dof_net;
    } else {
        drop(rhs_exact);
    }
    halt()?;
    let mut levels = mg.as_ref().map_or(1, |m| m.levels.len() + 1);
    if let Some(redesign) = redesign {
        run_redesign(&model, &mut sys, &mut run, &rhs, &rigid.holds, &mut freed, redesign)?;
    }
    let mut reads = readout::SurfaceReads::default();
    if let (Some(tr), 0) = (s.transient, s.modes) {
        reads = surface_reads(&model, &sys, &surf);
        levels = transient(&model, tr, &mut sys, &mut rhs, &mut loads, &mut joined, &mut warnings, &node_reliable, &lift, &reads, &surf, &mut run)?;
    }
    halt()?;
    let mut u = modal_u.unwrap_or(std::mem::take(&mut run.x));
    sys.expand(&mut u, ndof);
    let mut solve_ms = t1.elapsed().as_secs_f64() * 1e3;

    let Reactions { reactions, reaction_moments, free_motions, free_motion_fixes, amplitudes } = reactions(&model, &sys, &u, &freed, &loads);
    let energy = dot(&u, &rhs.f_loads);

    let mut cell_field: Vec<[f64; 6]> = sys.cells.par_iter().map(|c| halt().map(|()| field_of(st, &sys, c, &u))).collect::<Result<_, _>>()?;

    let Supports { near_support, clear, possible_cuts, unstated_holds, cuts, planes } = supports(&model, &sys, &mut surf);
    let near: Vec<bool> = near_support.iter().map(|&f| f != NO_FIX).collect();
    warnings.extend(setup_warnings(&model, &mut joined, &loads, &surf, &near, true));
    let Run { iters, res, history, breaks: history_breaks, peak_time, peak, time_levels, .. } = run;
    halt()?;
    // Free the setup samples before the buckling search. A partial surface
    // served only the fixes, so read the full surface in batches afterwards.
    surf.samples = None;
    surf.fix_samples = None;
    if partial {
        surf.facets = None;
    }
    let Buckled { buckle_out, buckle_reversed, modeled_buckle, parity_sectors } =
        buckling(&model, &mut sys, mg, &u, res, redesigned, &cell_field, &rigid, &freed, &cuts, &joined.incomplete, &surf.measures, warm, &mut mode_shapes)?;
    halt()?;
    if s.modes == 0 && s.transient.is_none() {
        let start = Instant::now();
        reads = surface_reads(&model, &sys, &surf);
        solve_ms += start.elapsed().as_secs_f64() * 1e3;
        halt()?;
    }
    if let Some(b) = &buckle_out {
        match b.answer() {
            Some((low, f)) if low <= 1.0 => warnings.push(Warning::Plain(buckled_warning(low, f, b.at, h))),
            Some(_) => {}
            None => warnings.push(Warning::BucklingUnresolved),
        }
    }
    let modal = s.modes > 0;
    let tol = if s.transient.is_some() { s.tol.max(1e-6) } else { s.tol };
    let converged = if modal { modal_ok } else { res <= tol };
    let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
    let failure = if !(finite(&u) && energy.is_finite() && (modal || res.is_finite()) && modes_out.iter().all(|m| m.0.is_finite())) {
        Some(format!(
            "the solve broke down: its residual or solution is not finite (relative residual {res:e} after {} iterations): a material \
             or load coefficient not finite, or a singular stiffness",
            if modal { modal_iters } else { iters }
        ))
    } else if !converged && modal {
        Some(format!("the eigensolver did not converge to the {} lowest modes in {modal_iters} iterations", s.modes))
    } else if !converged {
        Some(format!("the solver did not reach its tolerance {tol:e}: relative residual {res:e} after {iters} iterations"))
    } else {
        None
    };
    let mut report = Report {
        modes: modes_out,
        rigid_modes,
        mass_kg,
        iterations: if modal { modal_iters } else { iters },
        levels,
        residual: if modal { 0.0 } else { res },
        converged,
        failure,
        history,
        history_breaks,
        peak_time,
        peak,
        time_levels,
        solve_ms,
        reactions,
        reaction_moments: if ndof == 3 { reaction_moments } else { Vec::new() },
        energy,
        free_motions,
        free_motion_fixes,
        buckle: buckle_out,
        buckle_reversed,
        modeled_buckle,
        parity_sectors,
        possible_cuts,
        unstated_holds,
        ..setup_report(&model, &sys, held.held_edge, joined, loads, surf.measures, warnings, fix_footprints, setup_ms)
    };
    report.render_warnings(&names(&s.loads, |l| &l.name), &names(&s.fixes, |f| &f.name));
    let held = held_reads(&model, &sys, &u, &amplitudes, &mut cell_field);
    let mut sol = Solution {
        key: None,
        physics: s.physics,
        h,
        bounds: (s.lo, s.hi),
        origin: st.grid.origin,
        dims: st.dims,
        cells: sys.cells,
        cell_at: mesh.cell_at,
        node_idx: mesh.final_idx,
        depth: cells.depth,
        node_reliable,
        u,
        thermal_drive: st.thermal_drive.load(std::sync::atomic::Ordering::Relaxed) || (ndof == 1 && s.transient.is_none() && rhs.f_loads.iter().any(|&v| v != 0.)),
        rhs: if s.modes == 0 && s.transient.is_none() { rhs.f } else { Vec::new() },
        rhs_source,
        rhs_lifted,
        rhs_lifted_source,
        rhs_lifted_held_abs,
        held,
        cell_field,
        near_support,
        clear,
        plane_holds: planes,
        surface_points: reads.points.into(),
        surface_own: reads.own.into(),
        surface_normals: reads.normals.into(),
        surface_held: reads.held.into(),
        corners: None,
        loads: std::sync::OnceLock::new(),
        left: Default::default(),
        fields_set: false,
        climbed: std::sync::OnceLock::new(),
        peaks: std::sync::OnceLock::new(),
        reads: std::sync::OnceLock::new(),
        spr_adj: std::sync::OnceLock::new(),
        report,
        mode_shapes,
    };
    own_corners(&mut sol, s, ctx);
    ended(limit)?;
    Ok(Done::Solved(Box::new(sol)))
}

pub(crate) fn own_corners(sol: &mut Solution, s: &Setup, ctx: &Ctx) {
    if s.modes == 0 && matches!(s.physics, Physics::Elastic { .. }) && sol.valid().is_ok() {
        let judge = s.split_as.unwrap_or(sol.h);
        sol.attach(std::sync::Arc::new(crate::Corners::new(s.shape.clone(), ctx.clone(), s.strength.clone(), judge, crease_margin(s.support_margin, judge))));
    }
}

/// Stress within this of a sharp inside corner is read apart. Sized by the claim's `judge` cells, not each
/// grid's own, so every grid of a ladder reads the same points (per-grid margins gave a grid error of 22).
pub fn crease_margin(margin: f64, judge: f64) -> f64 {
    margin.max(2.0 * judge)
}

/// A uniformly held thin layer has no interior support edge when it covers every sample of each facet
/// (nearly) facing the held direction.
fn thin_normal_restraint(fx: &Fix, held: f64, facets: &[Facet], samples: &[V3], ctx: &Ctx, h: f64) -> bool {
    let RegionSel::Field(t) = &fx.region else { return false };
    if fx.film.is_some() || !fx.free.is_empty() || fx.value.iter().any(|v| matches!(v, Held::Field(_))) {
        return false;
    }
    let normals = if fx.normal {
        let at: Vec<_> = facets.iter().map(|f| f.at).collect();
        Some(crate::eval::eval_grads(t, ctx, &at).into_iter().map(|g| v3::direction([g[1], g[2], g[3]]).unwrap_or([0.0; 3])).collect::<Vec<_>>())
    } else {
        if fx.dofs.iter().filter(|d| **d).count() != 1 {
            return false;
        }
        None
    };
    let axis = fx.dofs.map(|d| if d { 1.0 } else { 0.0 });
    let selected = fx.region.holds_on_surface(ctx, samples, h);
    let mut area = 0.0;
    for (i, (f, inside)) in facets.iter().zip(selected.as_chunks::<4>().0).enumerate() {
        if v3::dot(f.normal, normals.as_ref().map_or(axis, |v| v[i])).abs() > 0.9 {
            match inside.iter().filter(|d| **d).count() {
                4 => area += f.area,
                0 => {}
                _ => return false,
            }
        }
    }
    area > 0.0 && held <= 0.1 * h * area
}

fn flat_normal_hold(fx: &Fix, facets: &[Facet], samples: &[V3], ctx: &Ctx, h: f64) -> Option<(usize, f64)> {
    if fx.normal || fx.film.is_some() || !fx.free.is_empty() || fx.dofs.iter().filter(|d| **d).count() != 1 || fx.value.iter().any(|v| matches!(v, Held::Field(_))) {
        return None;
    }
    let axis = fx.dofs.iter().position(|d| *d)?;
    let selected = fx.region.holds_on_surface(ctx, samples, h);
    let mut plane = None;
    for (f, inside) in facets.iter().zip(selected.as_chunks::<4>().0) {
        if f.normal[axis].abs() < 1.0 - 1e-8 || !inside.iter().any(|v| *v) {
            continue;
        }
        if !inside.iter().all(|v| *v) {
            return None;
        }
        let coord = f.corners[0][axis];
        let at = plane.get_or_insert(coord);
        if (coord - *at).abs() > 1e-8 * h {
            return None;
        }
    }
    let at = plane?;
    let mut sides = [false; 2];
    for (f, inside) in facets.iter().zip(selected.as_chunks::<4>().0) {
        for p in f.corners {
            if p[axis] < at - 1e-8 * h {
                sides[0] = true;
            }
            if p[axis] > at + 1e-8 * h {
                sides[1] = true;
            }
        }
        if f.normal[axis].abs() > 1.0 - 1e-8 && (f.corners[0][axis] - at).abs() < 1e-8 * h && !inside.iter().all(|v| *v) {
            return None;
        }
    }
    (sides[0] != sides[1]).then_some((axis, at))
}

fn landed(
    model: &Model,
    sys: &System,
    held_edge: f64,
    mut joined: Pieces,
    mut loads: Loads,
    surf: &mut Surfaces,
    mut warnings: Vec<Warning>,
    fix_footprints: Vec<Option<Footprint>>,
    t0: Instant,
) -> Result<Report, SolveError> {
    let (s, st) = (model.st.s, model.st);
    if let (Some(tr), 0) = (s.transient, s.modes) {
        set_up_transient(model, tr, sys, &mut loads, &mut joined, &mut warnings)?;
    }
    let mut loaded: Vec<usize> = loads.landed.iter().flatten().map(|&(c, _)| c).collect();
    loaded.sort_unstable();
    loaded.dedup();
    let at: Vec<V3> = loaded.iter().map(|&c| place(&st.grid, &sys.cells[c]).0).collect();
    let mut near = vec![false; sys.cells.len()];
    for (&c, by) in loaded.iter().zip(near_support_at(model, &at, surf)) {
        near[c] = by;
    }
    warnings.extend(setup_warnings(model, &mut joined, &loads, surf, &near, false));
    let mut report = setup_report(model, sys, held_edge, joined, loads, surf.measures.clone(), warnings, fix_footprints, t0.elapsed().as_secs_f64() * 1e3);
    report.render_warnings(&names(&s.loads, |l| &l.name), &names(&s.fixes, |f| &f.name));
    Ok(report)
}

fn setup_warnings(model: &Model, joined: &mut Pieces, loads: &Loads, surf: &Surfaces, near: &[bool], solved: bool) -> Vec<Warning> {
    let (s, unresolved) = (model.st.s, &model.cells.unresolved);
    let of = &cells_of(model.st.h, model.cells.depth);
    joined.incomplete.extend(joined.duplicate_cut.iter().enumerate().filter(|(_, duplicate)| **duplicate).map(|(fix, _)| Incomplete::DuplicateCut { fix }));
    let taken = if solved { "was solved" } else { "is set up" };
    let mut warnings: Vec<Warning> = std::mem::take(&mut joined.insulated_notes)
        .into_iter()
        .map(|(volume, at)| Warning::Plain(format!("{volume:.4} mm^3 in cells near {at:?} mm has no temperature fix or convection surface and {taken} as insulated")))
        .collect();
    warnings.append(&mut joined.idle);
    warnings.extend(load_warnings(s, &loads.landed, &loads.fixed, near));
    warnings.extend(unresolved.glued.map(told_gap).map(|(n, at, w)| Warning::Plain(glued_warning_with(n, at, w, model.st.h, of, solved))));
    warnings.extend(unresolved.thin_left.map(|(n, at)| Warning::Plain(thin_left_warning(n, at, of, unresolved.thin_gap))));
    // Smaller cells do not settle a face they step across, so the layer's own advice to refine is left out beside one.
    let layer = if unresolved.stepped.is_some() { material_left_what } else { material_left_warning };
    warnings.extend(unresolved.material_left.map(|(n, at)| Warning::Plain(layer(n, at, of))));
    // Its message is of a stiffness or conductivity placed wrong: where yield or density alone changes, it would mislead.
    let shared = unresolved.interface_shared.filter(|&(_, at, plane)| model.st.stiffness_varies(at, 0.5 * plane));
    warnings.extend(shared.map(|(n, at, plane)| Warning::Plain(interface_shared_what(n, at, plane, of))));
    warnings.extend(unresolved.stepped.map(|(n, at)| Warning::Plain(interface_stepped_what(n, at, of))));
    warnings.extend(surf.measures.iter().enumerate().filter(|(_, m)| m.unseen().is_some()).map(|(measure, _)| Warning::UnseenMeasure { measure }));
    warnings.extend(loads.pressure_lost.iter().map(|&(load, lost, all)| Warning::PressureLost { load, lost, all, solved }));
    warnings
}

fn setup_report(
    model: &Model,
    sys: &System,
    held_edge: f64,
    joined: Pieces,
    loads: Loads,
    surface_measures: Vec<SurfaceMeasure>,
    warnings_raw: Vec<Warning>,
    fix_footprints: Vec<Option<Footprint>>,
    setup_ms: f64,
) -> Report {
    let Model { st, cells, holds, mesh, .. } = *model;
    let s = st.s;
    let Unresolved { stepped, glued, thin_left, thin_gap, material_left, interface_shared } = cells.unresolved;
    let Loads { applied, applied_moments, pressure_error, footprints: mut load_footprints, rhs_stats, .. } = loads;
    // A body force has a footprint of its own before the named loads.
    let body = load_footprints.len().saturating_sub(s.loads.len());
    let load_spread = s
        .loads
        .iter()
        .zip(&loads.landed)
        .enumerate()
        .map(|(i, (l, cells))| {
            let mut largest = 0.0_f64;
            let spread = spread_of(cells.iter().map(|&(c, w)| {
                let (at, h) = place(&st.grid, &sys.cells[c]);
                if w > 0.0 {
                    largest = largest.max(h);
                }
                (at, w)
            }));
            if let Some(Some(f)) = load_footprints.get_mut(body + i) {
                f.load_cell = largest;
            }
            (l.name.clone(), spread)
        })
        .collect();
    Report {
        memory_estimate: memory::needed(s, cells.counted),
        cells_full: mesh.n_full,
        cells_cut: mesh.n_cut,
        cells_refined: sys.cells.iter().filter(|c| c.level > 0).count(),
        refine_depth: cells.depth,
        nodes: mesh.nn,
        dofs: sys.ndofs,
        // Not a film's clamps: theirs weigh by the area they cool.
        clamped_volume: mesh.clamp_cells.iter().map(|&(_, k)| &holds.clamps[k]).filter(|cl| s.fixes[cl.fix].film.is_none()).map(|cl| cl.vol).sum(),
        held_edge,
        dropped_cells: joined.dropped_cells,
        dropped_volume: joined.dropped_volume,
        dropped_at: joined.dropped_at,
        incomplete: joined.incomplete,
        pressure_error,
        sliver_volume: cells.slivers.volume,
        volume: mesh.volume,
        unresolved_volume: unresolved_volume(st, sys, cells, mesh),
        setup_ms,
        applied,
        applied_moments: if st.ndof == 3 { applied_moments } else { Vec::new() },
        warnings_raw,
        glued,
        glued_between: None,
        thin_left,
        thin_gap,
        material_left,
        interface_shared,
        interface_stepped: stepped,
        surface_measures,
        load_spread,
        load_footprints,
        fix_footprints,
        centroid: centroid(st, sys),
        rhs_held_abs_max: rhs_stats.held_abs_max,
        rhs_abs_max: rhs_stats.abs_max,
        rhs_net_max: rhs_stats.net_max,
        rhs_lifted_abs_max: rhs_stats.lifted_abs_max,
        rhs_lifted_net_max: rhs_stats.lifted_net_max,
        rhs_source_abs: rhs_stats.source_abs,
        rhs_source_net: rhs_stats.source_net,
        rhs_dof_abs: rhs_stats.dof_abs,
        rhs_dof_net: rhs_stats.dof_net,
        rhs_lifted_dof_abs: rhs_stats.lifted_dof_abs,
        rhs_lifted_dof_net: rhs_stats.lifted_dof_net,
        ..Report::default()
    }
}

fn unresolved_volume(st: &Study, sys: &System, cells: &Cells, mesh: &Mesh) -> f64 {
    // A taken sliver is resolved as its taker is.
    let frac = |c: &crate::occupancy::Classified| match cells.slivers.taken.get(&key(c)) {
        Some(&(idx, level, sub)) => cells.classified_at(st, idx).map(|i| &cells.classified[i]).find(|t| t.level == level && t.sub == sub).map_or(0.0, |t| t.frac),
        None => c.frac,
    };
    sys.cells.iter().enumerate().filter(|(i, _)| frac(&cells.classified[mesh.classified_of[*i]]) < 0.5).map(|(_, c)| c.frac * place(&st.grid, c).1.powi(3)).sum()
}

fn centroid(st: &Study, sys: &System) -> V3 {
    let (mut w, mut m) = (0.0, [0.0; 3]);
    for c in &sys.cells {
        let (ctr, size) = place(&st.grid, c);
        let v = c.frac * size.powi(3);
        w += v;
        (0..3).for_each(|a| m[a] += v * ctr[a]);
    }
    m.map(|v| v / w.max(1e-300))
}

/// Over half a load inside held material goes straight to its reaction; over half within the
/// support margin causes stress the headline peak leaves out.
fn load_warnings(s: &Setup, landed: &[Vec<(usize, f64)>], held: &[f64], near_support: &[bool]) -> Vec<Warning> {
    let mut out = Vec::new();
    let heat = s.physics.ndof() != 3;
    for (li, cells) in landed.iter().enumerate() {
        let total: f64 = cells.iter().map(|c| c.1).sum();
        if total <= 0.0 {
            continue;
        }
        let share = |f: &dyn Fn(usize) -> f64| cells.iter().map(|&(c, w)| w * f(c)).sum::<f64>() / total;
        let inside = share(&|c| held[c].min(1.0));
        let near = share(&|c| if near_support[c] { 1.0 - held[c].min(1.0) } else { 0.0 });
        if inside > 0.5 {
            out.push(Warning::LoadInsideFix { load: li, heat, share: inside });
        } else if near > 0.5 {
            out.push(Warning::LoadNearSupport { load: li, share: near, margin: s.support_margin.max(2.0 * s.h) });
        }
    }
    out
}

pub fn buckled_warning(low: f64, factor: f64, at: V3, h: f64) -> String {
    let at = at.map(|v| (v * 100.0).round() / 100.0);
    let n = |v: f64| format!("{}", (v * 1e4).round() / 1e4);
    format!(
        "buckles: the loads may reach its linear buckling load (its factor {} to {}, by linear buckling analysis on cells of {h} mm; the \
         first mode moves most at {at:?}). A linear static study does not model the buckle: its stresses, displacements and safety \
         factors say nothing past it. Lower the load or stiffen the part where its buckling mode, (study-field s displacement (mode 1)), moves",
        n(low),
        n(factor)
    )
}

fn names<T>(items: &[T], name: impl Fn(&T) -> &String) -> Vec<&str> {
    items.iter().map(|i| name(i).as_str()).collect()
}

#[cfg(test)]
mod tests;
