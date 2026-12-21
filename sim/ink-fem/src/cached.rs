use crate::eval::Ctx;
use crate::solve::{SampledCells, set_up_from, solve_from_with_hints};
use crate::{Landing, Report, Setup, SetupRef, Solution, SolveError};
use ink_kernel::cache;
use std::sync::Arc;

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Cached {
    pub(super) tol: f64,
    pub(super) solution: Solution,
}

/// None on a looser tol or out-of-range ordinals: a clean cache miss.
pub(super) fn cached_solution(cached: Cached, setup: &Setup, key: u128) -> Option<Solution> {
    let Cached { tol, mut solution } = cached;
    if tol > setup.tol || !solution.report.valid_for(setup) || solution.report.reactions.len() != setup.fixes.len() {
        return None;
    }
    (solution.report.cached, solution.key) = (true, Some(key));
    solution.report.name_from(setup);
    Some(solution)
}

pub(super) fn cached_landing(mut landing: Landing, setup: &Setup) -> Option<Landing> {
    if !landing.report.valid_for(setup) || !landing.report.reactions.is_empty() {
        return None;
    }
    landing.report.cached = true;
    landing.report.name_from(setup);
    Some(landing)
}

/// Solve, cached on disk by `Setup::key`. A failed solve is not stored (a looser tol might reach it);
/// its setup is stored as `set_up_cached` would, failed or not, where none is yet. It starts from the
/// cells an earlier setup or solve kept (`cells_key`), and keeps those it samples.
pub fn solve_cached_checked<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Result<Solution, SolveError> {
    solve_cached_at(s, ctx).map(|(sol, _)| sol)
}

/// `solve_cached_checked` with the tolerance the solve was made to: the setup's, or a tighter stored
/// solve's that served it.
pub fn solve_cached_at<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Result<(Solution, f64), SolveError> {
    solve_cached_with_hints(s, ctx, None, None).map(|(sol, tol, _)| (sol, tol))
}

/// Like `solve_cached_at`, accepting optional in-memory `SampledCells` and a warm-start `Solution`
/// from another grid resolution, and returning freshly sampled cells for caller-side reuse.
pub fn solve_cached_with_hints<'a>(
    s: impl Into<SetupRef<'a>>,
    ctx: &Ctx,
    cells_in: Option<&SampledCells>,
    warm: Option<&Solution>,
) -> Result<(Solution, f64, Option<Arc<SampledCells>>), SolveError> {
    let s = s.into();
    let setup = s.setup;
    let key = s.key(ctx);
    let at = key.as_ref().map_or(ctx, |(_, at)| at);
    if let Some((k, _)) = key
        && let Some(cached) = cache::load::<Cached>("studies", k)
    {
        let tol = cached.tol;
        if let Some(mut sol) = cached_solution(cached, setup, k) {
            // Its report pruned from the cache apart from it, or unreadable, or another solve's: store it
            // again (reading it keeps it fresh).
            if sol.report.settled() && cache::load::<SolvedReport>(REPORTS, k).is_none_or(|r| r.tol != tol) {
                cache::store(REPORTS, k, &SolvedReport { tol, report: sol.report.clone() });
            }
            // Corners are not stored: attach them as the solve did.
            crate::solve::own_corners(&mut sol, setup, at);
            cache::served();
            return Ok((sol, tol, None));
        }
    }
    let cells = cells_key(s, ctx);
    let (mut sol, sampled) = match set_up_key(s, ctx).filter(|&(k, _)| cache::enabled() && cache::load::<serde::de::IgnoredAny>("setups", k).is_none()) {
        Some((k, _)) => solve_from_with_hints(s, at, Some(&mut |landing| cache::store_if_absent("setups", k, &landing)), cells, cells_in, warm)?,
        None => solve_from_with_hints(s, at, None, cells, cells_in, warm)?,
    };
    sol.key = key.as_ref().map(|(k, _)| *k);
    cache::computed();
    if let Some((k, _)) = key
        && sol.report.failure.is_none()
    {
        cache::store("studies", k, &Cached { tol: setup.tol, solution: sol.clone() });
        if sol.report.settled() {
            cache::store(REPORTS, k, &SolvedReport { tol: setup.tol, report: sol.report.clone() });
        }
    }
    Ok((sol, setup.tol, sampled))
}

/// Each stored solve's report (its reactions with it) apart from its fields, by the same key: a
/// whole solve can be hundreds of MB to read back, its report a few KB.
pub(super) const REPORTS: &str = "solved-reports";

#[derive(serde::Serialize, serde::Deserialize)]
struct SolvedReport {
    tol: f64,
    report: Report,
}

/// The report of a settled solve stored for this setup at exactly its tolerance, without reading the
/// solve: the answer to "is this solved, and what holds it?" in the time a setup is read back. Only
/// the same tolerance: it sets how pressure is integrated, so a tighter solve's reactions balance
/// loads other than the ones this setup lands.
pub fn solved_report<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Option<Report> {
    let s = s.into();
    let (k, _) = s.key(ctx)?;
    let SolvedReport { tol, mut report } = cache::load(REPORTS, k)?;
    if tol != s.setup.tol || !report.settled() || !report.valid_for(s.setup) || report.reactions.len() != s.setup.fixes.len() {
        return None;
    }
    report.cached = true;
    report.name_from(s.setup);
    Some(report)
}

/// `set_up`, cached on disk apart from solves; its key holds tol, to which pressure is integrated.
/// Its cells are kept apart from it (`cells_key`), for the solve after it to start from: nothing of
/// the landing, whose loads are no solve's reactions, is read by a solve.
pub fn set_up_cached<'a>(s: impl Into<SetupRef<'a>>, ctx: &Ctx) -> Result<Landing, SolveError> {
    let s = s.into();
    let key = set_up_key(s, ctx);
    if let Some((k, _)) = key
        && let Some(landing) = cache::load::<Landing>("setups", k)
        && let Some(landing) = cached_landing(landing, s.setup)
    {
        cache::served();
        return Ok(landing);
    }
    let landing = set_up_from(s, key.as_ref().map_or(ctx, |(_, at)| at), cells_key(s, ctx))?;
    cache::computed();
    if let Some((k, _)) = key {
        cache::store("setups", k, &landing);
    }
    Ok(landing)
}

fn set_up_key(s: SetupRef<'_>, ctx: &Ctx) -> Option<(u128, Ctx)> {
    s.key_as(ctx, &format!("set up to {:?}", s.setup.tol), &[], s.setup.both_ways)
}

/// Where the cache keeps a study's settled cells (`solve::settle::kept`), apart from its setup's
/// entry and its solve's: all a solve's key holds, so cells are read back only for the very shape,
/// materials, fixes, loads, cells' size and refinements they were sampled for, by this code. Neither
/// tol (it sets the solver's residual and how pressure is integrated) nor `both_ways` (buckling's)
/// is read before the cells settle, so a setup's cells serve its solve to any tolerance.
fn cells_key(s: SetupRef<'_>, ctx: &Ctx) -> Option<u128> {
    if !cache::enabled() {
        return None;
    }
    s.key_as(ctx, "cells", &[], false).map(|(k, _)| k)
}
