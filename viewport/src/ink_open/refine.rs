use super::bodies::{Source, window_ends};
use super::cache::{self, Fitted, Keyed};
use super::cells::{
    FinalizeTiming, FrontierCell, GradPlanState, LONG_IN_TIME, Leaf, LocalSets, Made, TapeMemo, Whole, bounded_lipschitz, cells_frontier, choose_windows, finalize_cell,
    finalize_cell_with, formula_tape_axes, is_heavy_cell, marks_fast, split_checked, subdivide_cell, subdivide_cell_par, subdivide_with_mask, window_specialize_tape,
};
use super::fit_pass::{kept_all, proxy_fitted};
use super::motion::with_span;
use super::program::Program;
use super::{OpenCtx, OpenProgress, OpenStage};
use ink::eval::Ctx;
use ink::interval::I;
use ink::tape::Tape;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

struct BodyWork {
    k: usize,
    ctxs: Vec<Ctx>,
    /// Optional per-window specialized spatial-only root tapes (built when `!far_body`,
    /// `b.timed`, and `bisect_dt == 0.0`, i.e., `ctxs.len() >= cx.windows`).
    win_roots: Vec<Option<Arc<Tape>>>,
    far_body: bool,
    frontiers: Vec<Vec<FrontierCell>>,
    s: f64,
    final_s: Option<f64>,
    memo: TapeMemo,
}

impl BodyWork {
    /// The time slices a leaf's slope is bisected in: a timed body's whose windows are wider than the finest.
    fn bisect_dt(&self, bodies: &[Source], min_dt: f64, cx: &OpenCtx) -> f64 {
        if bodies[self.k].timed && self.ctxs.len() < cx.windows { min_dt } else { 0.0 }
    }

    fn root_of<'a>(&'a self, wi: usize, fallback: &'a Arc<Tape>) -> &'a Arc<Tape> {
        self.win_roots.get(wi).and_then(Option::as_ref).unwrap_or(fallback)
    }
}

/// Up to 4 cells from each of up to 4 windows, spread evenly over both: what `estimate_finalize_per_box` times.
fn sample_cells<'a>(windows: impl ExactSizeIterator<Item = (&'a Ctx, &'a [FrontierCell])>) -> impl Iterator<Item = (&'a Ctx, &'a FrontierCell)> {
    let step = (windows.len() / 4).max(1);
    windows.step_by(step).take(4).flat_map(|(ctx, front)| {
        let take = front.len().min(4);
        front.iter().step_by((front.len() / take.max(1)).max(1)).take(take).map(move |c| (ctx, c))
    })
}

/// The boxes and seconds the next level down will take, grown as the last two levels grew (else
/// 4x the boxes and 1.5x the seconds).
fn next_level(levels: &[(f64, f64)]) -> (f64, f64) {
    let n = levels.len();
    let growth = |f: fn(&(f64, f64)) -> f64| if n >= 2 { (f(&levels[n - 1]) / f(&levels[n - 2]).max(1e-9)).max(1.0) } else { 4.0 };
    let (boxes, seconds) = levels[n - 1];
    (boxes * growth(|l| l.0), seconds * if n >= 2 { growth(|l| l.1) } else { 1.5 })
}

// Both a timed formula and a kept model can store slopes from GradTimeCache.
pub(super) const TIME_SLOPES: &[u8] = b"time-slopes-v2";

pub(super) fn formula_key(b: &Source, cx: &OpenCtx) -> cache::Key {
    let mut h = Keyed::new(super::FORMULA_VERSION);
    h.program(&Program::from_tape(&b.tape, &cx.all)).promises(&b.tape, &cx.all).grids(&b.tape.grids).f64s(&b.lo).f64s(&b.hi);
    h.u64(b.timed as u64).u64(cx.o.own as u64).f64(cx.o.grid).u64(cx.o.boxes as u64);
    if b.timed {
        h.bytes(TIME_SLOPES).u64(cx.windows as u64).f64(cx.t0).f64(cx.t1);
    }
    h.u64(b.paint.len() as u64);
    for (k, t) in &b.paint {
        h.u64(*k as u64).program(&Program::from_tape(t, &cx.all)).promises(t, &cx.all).grids(&t.grids);
    }
    h.done()
}

fn estimate_finalize_per_box(probes: &[(&Source, &Ctx, &FrontierCell, f64)], ctx0: &Ctx) -> f64 {
    if probes.is_empty() {
        return 0.0;
    }
    let t0 = Instant::now();
    let mut acc = 0.0f64;
    for &(b, ctx, c, bisect_dt) in probes {
        let t = c.tape.as_deref().unwrap_or(&b.tape);
        let bx = std::array::from_fn(|a| I::new(c.lo[a], c.hi[a]));
        acc += bounded_lipschitz(t, ctx0, ctx, bx, bisect_dt).min(1.0);
    }
    std::hint::black_box(acc);
    let threads = rayon::current_num_threads().max(1) as f64;
    // Include ~1.6x factor for marks_fast + scheduling overhead on top of grad eval.
    (t0.elapsed().as_secs_f64() / probes.len() as f64) * 1.6 / threads
}

fn refine_body_frontiers(w: &mut BodyWork, bodies: &[Source], s: f64, first: bool, cx: &OpenCtx) -> Result<usize, String> {
    cx.check()?;
    let stop_open = || cx.stopped();
    let b = &bodies[w.k];
    if w.far_body {
        let far = crate::scene::far_cut(b.lo, b.hi, s);
        let memo = &w.memo;
        w.frontiers = w
            .ctxs
            .par_iter()
            .map(|ctx| {
                cx.check()?;
                let mut out = Vec::new();
                cells_frontier(&b.tape, ctx, b.lo, b.hi, s, far.as_deref(), 0, memo, &mut out);
                Ok(out)
            })
            .collect::<Result<Vec<_>, String>>()?;
    } else if w.ctxs.len() < 8 {
        let memo = &w.memo;
        for (ctx, front) in w.ctxs.iter().zip(&mut w.frontiers) {
            cx.check()?;
            let prev = std::mem::take(front);
            *front = if first {
                prev.into_par_iter().flat_map(|c| subdivide_cell_par(&b.tape, c, ctx, s, 8, memo, &stop_open)).collect()
            } else {
                prev.into_par_iter()
                    .flat_map_iter(|c| {
                        let mut local = Vec::new();
                        split_checked(&b.tape, c, ctx, s, memo, &stop_open, &mut local);
                        local
                    })
                    .collect()
            };
            cx.check()?;
        }
    } else {
        let memo = &w.memo;
        let can_spec = first && b.timed && w.ctxs.len() >= cx.windows;
        if can_spec && w.win_roots.is_empty() {
            w.win_roots.resize_with(w.ctxs.len(), || None);
        }
        if !w.win_roots.is_empty() {
            w.frontiers.par_iter_mut().zip(&w.ctxs).zip(&mut w.win_roots).try_for_each(|((front, ctx), wr)| -> Result<(), String> {
                cx.check()?;
                if first && wr.is_none() {
                    *wr = window_specialize_tape(&b.tape, ctx);
                }
                let root = wr.as_ref().unwrap_or(&b.tape);
                let local_memo = wr.is_some().then(TapeMemo::new_local);
                let m = local_memo.as_ref().unwrap_or(memo);
                let prev = std::mem::take(front);
                let mut out = Vec::with_capacity(prev.len() * 2);
                if first {
                    for c in prev {
                        if stop_open() {
                            return cx.check();
                        }
                        subdivide_cell(root, c, ctx, s, m, &stop_open, &mut out);
                    }
                } else {
                    for c in prev {
                        if stop_open() {
                            return cx.check();
                        }
                        split_checked(root, c, ctx, s, m, &stop_open, &mut out);
                    }
                }
                cx.check()?;
                *front = out;
                Ok(())
            })?;
        } else {
            w.frontiers.par_iter_mut().zip(&w.ctxs).try_for_each(|(front, ctx)| -> Result<(), String> {
                cx.check()?;
                let prev = std::mem::take(front);
                let mut out = Vec::with_capacity(prev.len() * 2);
                if first {
                    for c in prev {
                        if stop_open() {
                            return cx.check();
                        }
                        subdivide_cell(&b.tape, c, ctx, s, memo, &stop_open, &mut out);
                    }
                } else {
                    for c in prev {
                        if stop_open() {
                            return cx.check();
                        }
                        split_checked(&b.tape, c, ctx, s, memo, &stop_open, &mut out);
                    }
                }
                cx.check()?;
                *front = out;
                Ok(())
            })?;
        }
    }
    w.s = s;
    Ok(w.frontiers.iter().map(Vec::len).sum::<usize>())
}

/// When every formula body has many time windows (e.g. 256-window moving belts), probe
/// 16 stratified windows first (~20 ms, ~40 MiB) to pick the target cell size, then stream
/// all windows straight from root into `finalize` instead of holding hundreds of MiB of
/// intermediate `FrontierCell` tapes across every window at once.
fn streamed_multi_window_probe(work: &mut [BodyWork], bodies: &[Source], target: f64, level: i32, min_dt: f64, began_boxes: Instant, cx: &OpenCtx) -> Result<(), String> {
    let stop_open = || cx.stopped();
    let t_probe = Instant::now();
    type ProbeWin = (usize, Option<Arc<Tape>>, Vec<FrontierCell>);
    // A window's cells each keep their own tape. Of a long formula of t (a routed cable) sixteen
    // windows' held 11 GB: four say as much, and `finalize` streams the rest.
    let long_t = work.iter().any(|w| bodies[w.k].tape.len() > LONG_IN_TIME);
    let most = if long_t { 4 } else { 16 };
    let scale = 256.0 / most as f64;
    let mut probe_fronts: Vec<Vec<ProbeWin>> = work
        .par_iter()
        .map(|w| {
            let b = &bodies[w.k];
            let nw = w.ctxs.len();
            let take = most.min(nw);
            let can_spec = b.timed && nw >= cx.windows;
            let memo = TapeMemo::new();
            let s0 = target * (level as f64).exp2();
            (0..take)
                .into_par_iter()
                .map(|i| {
                    let wi = (i * nw) / take;
                    let wr = can_spec.then(|| window_specialize_tape(&b.tape, &w.ctxs[wi])).flatten();
                    let root = wr.as_ref().unwrap_or(&b.tape);
                    let local_memo = wr.is_some().then(TapeMemo::new_local);
                    let m = local_memo.as_ref().unwrap_or(&memo);
                    let mut out = Vec::new();
                    subdivide_cell(root, FrontierCell { lo: b.lo, hi: b.hi, tape: None, depth: 0 }, &w.ctxs[wi], s0, m, &stop_open, &mut out);
                    (wi, wr, out)
                })
                .collect()
        })
        .collect();
    cx.check()?;
    let proj_boxes = |pf: &[Vec<ProbeWin>]| -> usize {
        pf.iter()
            .zip(work.iter())
            .map(|(ws, w)| {
                let sum: usize = ws.iter().map(|(_, _, f)| f.len()).sum();
                ((sum as f64) * (w.ctxs.len() as f64) / (ws.len().max(1) as f64)).ceil() as usize
            })
            .sum()
    };
    let mut p_level = level;
    let mut p_boxes = proj_boxes(&probe_fronts);
    let mut p_levels = vec![(p_boxes as f64, t_probe.elapsed().as_secs_f64() * scale)];
    let probe_fin_per_box = |pf: &[Vec<ProbeWin>]| -> f64 {
        let mut probes: Vec<(&Source, &Ctx, &FrontierCell, f64)> = Vec::new();
        for (ws, w) in pf.iter().zip(work.iter()) {
            let (b, bisect_dt) = (&bodies[w.k], w.bisect_dt(bodies, min_dt, cx));
            probes.extend(sample_cells(ws.iter().map(|(wi, _, front)| (&w.ctxs[*wi], front.as_slice()))).map(|(ctx, c)| (b, ctx, c, bisect_dt)));
        }
        estimate_finalize_per_box(&probes, &cx.ctx0)
    };
    while p_level > 0 {
        let (est_next_boxes, est_next_s) = next_level(&p_levels);
        let est_fin_s = if cx.o.seconds > 0.0 { probe_fin_per_box(&probe_fronts) * est_next_boxes } else { 0.0 };
        if est_next_boxes > cx.o.boxes as f64 || (cx.o.seconds > 0.0 && began_boxes.elapsed().as_secs_f64() + est_next_s + est_fin_s > cx.o.seconds) {
            break;
        }
        p_level -= 1;
        let s_next = target * (p_level as f64).exp2();
        let t_step = Instant::now();
        for (ws, w) in probe_fronts.iter_mut().zip(work.iter()) {
            let b = &bodies[w.k];
            let memo = TapeMemo::new();
            ws.par_iter_mut().for_each(|(wi, wr, front)| {
                let root = wr.as_ref().unwrap_or(&b.tape);
                let local_memo = wr.is_some().then(TapeMemo::new_local);
                let m = local_memo.as_ref().unwrap_or(&memo);
                let prev = std::mem::take(front);
                let mut out = Vec::with_capacity(prev.len() * 2);
                for c in prev {
                    split_checked(root, c, &w.ctxs[*wi], s_next, m, &stop_open, &mut out);
                }
                *front = out;
            });
        }
        cx.check()?;
        p_boxes = proj_boxes(&probe_fronts);
        p_levels.push((p_boxes as f64, t_step.elapsed().as_secs_f64() * scale));
    }
    let mut body_s: Vec<f64> = vec![target * (p_level as f64).exp2(); work.len()];
    if p_level > 0 {
        let mut s_sel = target * (p_level as f64).exp2();
        let s_heavy = (target * 2.0).max(target);
        let box_cap = cx.o.boxes;
        let mut cur_est = p_boxes;
        while s_sel > s_heavy && cur_est < box_cap {
            // Every cell of a long formula of t is heavy, however small: past the budget, coarser ones do.
            if long_t && began_boxes.elapsed().as_secs_f64() > cx.o.seconds {
                break;
            }
            let next_s = (s_sel * 0.5).max(s_heavy);
            let eligible: Vec<bool> = probe_fronts
                .iter()
                .zip(work.iter())
                .map(|(ws, w)| {
                    let b = &bodies[w.k];
                    ws.iter().flat_map(|(_, wr, f)| f.iter().map(move |c| c.tape.as_deref().unwrap_or(wr.as_deref().unwrap_or(&b.tape)))).any(is_heavy_cell)
                })
                .collect();
            if !eligible.iter().any(|&e| e) {
                break;
            }
            let next_pf: Vec<Vec<ProbeWin>> = probe_fronts
                .iter()
                .zip(work.iter())
                .zip(&eligible)
                .map(|((ws, w), &is_heavy)| {
                    if !is_heavy {
                        return ws.clone();
                    }
                    let b = &bodies[w.k];
                    let memo = TapeMemo::new();
                    ws.par_iter()
                        .map(|(wi, wr, front)| {
                            let root = wr.as_ref().unwrap_or(&b.tape);
                            let local_memo = wr.is_some().then(TapeMemo::new_local);
                            let m = local_memo.as_ref().unwrap_or(&memo);
                            let mut out = Vec::with_capacity(front.len() * 2);
                            for c in front {
                                split_checked(root, c.clone(), &w.ctxs[*wi], next_s, m, &stop_open, &mut out);
                            }
                            (*wi, wr.clone(), out)
                        })
                        .collect()
                })
                .collect();
            let next_est = proj_boxes(&next_pf);
            if next_est.saturating_mul(10) > box_cap.saturating_mul(9) {
                break;
            }
            for (bs, &is_heavy) in body_s.iter_mut().zip(&eligible) {
                if is_heavy {
                    *bs = next_s;
                }
            }
            probe_fronts = next_pf;
            cur_est = next_est;
            s_sel = next_s;
        }
    }
    // Seed the already-subdivided probe windows directly into `w.frontiers[wi]` so `finalize`
    // reuses them instead of recomputing those 16 windows per body from scratch.
    for ((w, &bs), ws) in work.iter_mut().zip(&body_s).zip(probe_fronts) {
        w.s = bs;
        w.final_s = Some(bs);
        if ws.iter().any(|(_, wr, _)| wr.is_some()) {
            w.win_roots.resize_with(w.ctxs.len(), || None);
        }
        for (wi, wr, front) in ws {
            w.frontiers[wi] = front;
            if let Some(wr) = wr {
                w.win_roots[wi] = Some(wr);
            }
        }
    }
    cx.phase.note(|| format!("streamed multi-window refine (est boxes={p_boxes}, s={:?}) probed in {:.3} s", body_s, t_probe.elapsed().as_secs_f64()));
    Ok(())
}

/// If global refinement stopped early (e.g. a few CornerReach bodies blew the budget),
/// refine any body that still has GPU-heavy cells (CornerReach, jump ops like floor/atan2
/// in gears/repeats, or large unpruned tapes) uniformly down toward `target * 2` so coarse
/// 5-10 mm boxes with unbounded slopes or mega-tapes cannot hang the GPU. Each body's next
/// level is staged against remaining box/time/cancel budgets and committed only if complete,
/// preserving `scene`'s equal-halving-per-axis leaf packing invariant.
fn refine_heavy_bodies(work: &mut [BodyWork], bodies: &[Source], target: f64, level: i32, began_boxes: Instant, cx: &OpenCtx) -> Result<(), String> {
    let mut cur_boxes: usize = work.iter().flat_map(|w| &w.frontiers).map(Vec::len).sum();
    let mut s_sel = target * (level as f64).exp2();
    let s_heavy = (target * 2.0).max(target);
    let box_cap = if cx.o.boxes > 0 { cx.o.boxes } else { usize::MAX };
    let heavy_deadline = (cx.o.seconds > 0.0).then(|| std::time::Duration::try_from_secs_f64(cx.o.seconds * 3.0).ok().and_then(|d| began_boxes.checked_add(d))).flatten();
    while s_sel > s_heavy && cur_boxes < box_cap && heavy_deadline.is_none_or(|d| Instant::now() < d) {
        let next_s = (s_sel * 0.5).max(s_heavy);
        let t_sel = Instant::now();
        let eligible: Vec<bool> = work
            .iter()
            .map(|w| {
                let b = &bodies[w.k];
                !w.far_body && w.frontiers.iter().enumerate().any(|(wi, f)| f.iter().any(|c| is_heavy_cell(c.tape.as_deref().unwrap_or(w.root_of(wi, &b.tape)))))
            })
            .collect();
        if !eligible.iter().any(|&e| e) {
            break;
        }
        let non_heavy_boxes: usize = work.iter().zip(&eligible).filter(|(_, e)| !**e).map(|(w, _)| w.frontiers.iter().map(Vec::len).sum::<usize>()).sum();
        // Probe up to 64 stratified cells per eligible body (<1 ms, 0 MB) before materializing
        // a full staged refinement across hundreds of windows: avoids allocating GBs of
        // simplified tapes for a step that clearly exceeds `box_cap`, and lets the final
        // heavy refinement step stream cell-by-cell straight into `finalize`.
        if box_cap < usize::MAX {
            let probe_growth = |w: &BodyWork, s_target: f64| -> (usize, usize, usize) {
                let b = &bodies[w.k];
                let body_boxes: usize = w.frontiers.iter().map(Vec::len).sum();
                let nw = w.frontiers.len();
                let w_step = (nw / 16).max(1);
                // (64 cells however many windows: an untimed body's one window gives them all.)
                let per_window = 64 / nw.div_ceil(w_step).clamp(1, 16);
                let (mut sin, mut sout) = (0usize, 0usize);
                let no_stop = || false;
                let mut local = Vec::new();
                for (wi, (front, ctx)) in w.frontiers.iter().zip(&w.ctxs).enumerate().step_by(w_step).take(16) {
                    if front.is_empty() {
                        continue;
                    }
                    let root = w.root_of(wi, &b.tape);
                    let take = front.len().min(per_window);
                    let c_step = (front.len() / take).max(1);
                    for c in front.iter().step_by(c_step).take(take) {
                        local.clear();
                        split_checked(root, c.clone(), ctx, s_target, &w.memo, &no_stop, &mut local);
                        sin += 1;
                        sout += local.len();
                    }
                }
                let est = if sin > 0 { (body_boxes as f64 * sout as f64 / sin as f64).ceil() as usize } else { body_boxes };
                (body_boxes, est, sin)
            };
            let mut proj_total = non_heavy_boxes;
            let mut all_streamable = true;
            let mut all_sampled = true;
            for (w, &is_heavy) in work.iter().zip(&eligible) {
                if !is_heavy {
                    continue;
                }
                let (body_boxes, est, sin) = probe_growth(w, next_s);
                proj_total = proj_total.saturating_add(est);
                if sin < 16.min(body_boxes) {
                    all_sampled = false;
                }
                if w.ctxs.len() < 8 {
                    all_streamable = false;
                }
            }
            // Clearly over `box_cap` (> 1.25x): skip the doomed speculative pass cleanly.
            if all_sampled && proj_total.saturating_mul(4) > box_cap.saturating_mul(5) {
                break;
            }
            // Fits comfortably (<= 90% of `box_cap`) AND is the final heavy step (either
            // at `s_heavy` or the step after clearly exceeds `box_cap`): fuse this final
            // subdivision directly into `finalize` per window so peak RAM holds only ~16
            // active cells' simplified tapes instead of hundreds of thousands at once.
            if all_sampled && all_streamable && proj_total.saturating_mul(10) <= box_cap.saturating_mul(9) {
                let is_final = if next_s <= s_heavy {
                    true
                } else {
                    let after_s = (next_s * 0.5).max(s_heavy);
                    let mut proj_after = non_heavy_boxes;
                    for (w, &is_heavy) in work.iter().zip(&eligible) {
                        if !is_heavy {
                            continue;
                        }
                        let (_, est_after, _) = probe_growth(w, after_s);
                        proj_after = proj_after.saturating_add(est_after);
                    }
                    proj_after.saturating_mul(4) > box_cap.saturating_mul(5)
                };
                if is_final {
                    for (w, &is_heavy) in work.iter_mut().zip(&eligible) {
                        if is_heavy {
                            w.final_s = Some(next_s);
                            w.s = next_s;
                        }
                    }
                    cx.phase.note(|| format!("refine heavy s={next_s:.3} fused into finalize (est boxes={proj_total}) in {:.3} s", t_sel.elapsed().as_secs_f64()));
                    break;
                }
            }
        }
        let staged_total = AtomicUsize::new(non_heavy_boxes);
        let over_budget = AtomicBool::new(false);
        let stop_heavy = || cx.stopped() || over_budget.load(Ordering::Relaxed) || heavy_deadline.is_some_and(|d| Instant::now() >= d);
        let account = |n: usize| {
            if box_cap < usize::MAX && n > 0 && staged_total.fetch_add(n, Ordering::Relaxed).saturating_add(n) > box_cap {
                over_budget.store(true, Ordering::Relaxed);
            }
        };
        let staged_all: Vec<Option<Vec<Vec<FrontierCell>>>> = work
            .par_iter()
            .zip(&eligible)
            .map(|(w, &is_heavy)| {
                if !is_heavy || stop_heavy() {
                    return None;
                }
                let b = &bodies[w.k];
                let memo = &w.memo;
                if w.ctxs.len() < 8 {
                    let mut out = Vec::with_capacity(w.frontiers.len());
                    for (ctx, front) in w.ctxs.iter().zip(&w.frontiers) {
                        if stop_heavy() {
                            return None;
                        }
                        let f: Vec<FrontierCell> = front
                            .par_iter()
                            .flat_map_iter(|c| {
                                let mut local = Vec::new();
                                if !stop_heavy() {
                                    split_checked(&b.tape, c.clone(), ctx, next_s, memo, &stop_heavy, &mut local);
                                    account(local.len());
                                }
                                local
                            })
                            .collect();
                        if stop_heavy() {
                            return None;
                        }
                        out.push(f);
                    }
                    Some(out)
                } else {
                    w.frontiers
                        .par_iter()
                        .zip(&w.ctxs)
                        .enumerate()
                        .map(|(wi, (front, ctx))| {
                            let root = w.root_of(wi, &b.tape);
                            let local_memo = w.win_roots.get(wi).and_then(Option::as_ref).map(|_| TapeMemo::new_local());
                            let m = local_memo.as_ref().unwrap_or(memo);
                            let mut out = Vec::with_capacity(front.len() * 2);
                            for c in front {
                                if stop_heavy() {
                                    return None;
                                }
                                let before = out.len();
                                split_checked(root, c.clone(), ctx, next_s, m, &stop_heavy, &mut out);
                                account(out.len() - before);
                            }
                            (!stop_heavy()).then_some(out)
                        })
                        .collect()
                }
            })
            .collect();
        cx.check()?;
        let mut any_committed = false;
        for (w, staged) in work.iter_mut().zip(staged_all) {
            let Some(next_frontiers) = staged else {
                continue;
            };
            let old_len: usize = w.frontiers.iter().map(Vec::len).sum();
            let new_len: usize = next_frontiers.iter().map(Vec::len).sum();
            let next_total = cur_boxes - old_len + new_len;
            if next_total <= box_cap {
                w.frontiers = next_frontiers;
                w.s = next_s;
                cur_boxes = next_total;
                any_committed = true;
            }
        }
        cx.phase.note(|| format!("refine heavy s={next_s:.3} boxes={cur_boxes} in {:.3} s", t_sel.elapsed().as_secs_f64()));
        if !any_committed || over_budget.load(Ordering::Relaxed) || heavy_deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
        s_sel = next_s;
    }
    Ok(())
}

fn finalize_one_body(mut w: BodyWork, bodies: &[Source], min_dt: f64, timing: Option<&FinalizeTiming>, compiled_done: &AtomicUsize, cx: &OpenCtx) -> Result<Made, String> {
    cx.check()?;
    let stop_open = || cx.stopped();
    let body_s = w.s;
    let final_s = w.final_s;
    let b = &bodies[w.k];
    let p = Program::from_tape(&b.tape, &cx.all);
    let whole = Whole::new(p, b.tape.grids.clone(), !b.timed && cx.o.own > 0, cx.o.own);
    let bisect_dt = w.bisect_dt(bodies, min_dt, cx);
    let fin_one = |c: FrontierCell, ctx: &Ctx, scratch: &mut [I], local_sets: &mut LocalSets| -> Leaf {
        finalize_cell(&b.tape, &cx.ctx0, c, ctx, &whole, scratch, local_sets, bisect_dt, timing)
    };
    struct TapeWinCache {
        /// Keeps the simplified `Arc<Tape>` alive for this window so its pointer address cannot
        /// be reused (preventing ABA collisions in `tape_cache` and `slope_memo`).
        _keep: Option<Arc<Tape>>,
        axes: u8,
        skip_repeat_slope: Option<bool>,
        grad: GradPlanState,
    }
    let all_pieces_mask = if !whole.has_own() { whole.all_pieces_mask() } else { 0 };
    let mut leaves: Vec<Vec<Leaf>> = if w.ctxs.len() < 8 {
        w.frontiers
            .into_iter()
            .zip(&w.ctxs)
            .map(|(front, ctx)| -> Result<Vec<Leaf>, String> {
                cx.check()?;
                let tw = ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b));
                let base_v = whole.base_ranges(tw);
                Ok(front.into_par_iter().map_init(|| (base_v.clone(), LocalSets::default()), |(scratch, local_sets), c| fin_one(c, ctx, scratch, local_sets)).collect())
            })
            .collect::<Result<Vec<_>, String>>()?
    } else {
        let memo = &w.memo;
        let frontiers = std::mem::take(&mut w.frontiers);
        let mut win_roots = std::mem::take(&mut w.win_roots);
        let can_spec = !whole.has_own() && b.timed && bisect_dt == 0.0;
        if win_roots.len() < frontiers.len() {
            win_roots.resize_with(frontiers.len(), || None);
        }
        let res = frontiers
            .into_par_iter()
            .zip(&w.ctxs)
            .zip(win_roots)
            .map(|((front, ctx), wr)| -> Result<Vec<Leaf>, String> {
                cx.check()?;
                // For streamed windows starting at depth 0, build the specialized spatial-only
                // tape once for this window and run with a window-local uncontended `TapeMemo`.
                let wr = match wr {
                    Some(t) => Some(t),
                    None if can_spec && front.len() == 1 && front[0].depth == 0 && front[0].tape.is_none() => window_specialize_tape(&b.tape, ctx),
                    None => None,
                };
                let win_root = wr.as_ref().unwrap_or(&b.tape);
                let local_memo = wr.is_some().then(TapeMemo::new_local);
                let win_memo = local_memo.as_ref().unwrap_or(memo);
                let tw = ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b));
                let mut scratch = whole.base_ranges(tw);
                let mut local_sets = LocalSets::default();
                let mut tape_cache: HashMap<usize, TapeWinCache, ink_core::hash::MixHash> = HashMap::default();
                let mut slope_memo: HashMap<(usize, [u64; 3], [u64; 3]), f64, ink_core::hash::MixHash> = HashMap::default();
                let mut kept_steps = 0usize;
                let mut fin_cell = |c: FrontierCell, active_mask: Option<u32>, scratch: &mut [I]| -> Leaf {
                    let t = c.tape.as_deref().unwrap_or(win_root);
                    let ptr = t as *const Tape as usize;
                    // What is kept here is kept for every window at once: a routed cable's cells, each
                    // with a tape of its own, held 21 GB. Both maps go by the tapes' addresses, so
                    // both start again.
                    if kept_steps > 1 << 19 {
                        (tape_cache, slope_memo, kept_steps) = Default::default();
                    }
                    if !tape_cache.contains_key(&ptr) {
                        kept_steps += t.len();
                    }
                    let entry = tape_cache.entry(ptr).or_insert_with(|| TapeWinCache {
                        _keep: c.tape.clone(),
                        axes: formula_tape_axes(t),
                        skip_repeat_slope: None,
                        grad: GradPlanState::Unseen,
                    });
                    // A tape that reads only some axes has one slope in every box alike on those axes: memoized by them alone.
                    let axes = entry.axes;
                    let key = (axes != 0b111 && axes != 0).then(|| {
                        let alo = std::array::from_fn(|a| if (axes & (1 << a)) != 0 { c.lo[a].to_bits() } else { 0 });
                        let ahi = std::array::from_fn(|a| if (axes & (1 << a)) != 0 { c.hi[a].to_bits() } else { 0 });
                        (ptr, alo, ahi)
                    });
                    if let Some(&slope) = key.as_ref().and_then(|k| slope_memo.get(k)) {
                        let t2 = timing.map(|_| Instant::now());
                        let (hash, mask) = match active_mask {
                            Some(active) if !whole.has_own() => (None, whole.prune_active_mask(active, c.lo, c.hi, scratch).0),
                            _ => marks_fast(t, ctx, None, &whole, c.lo, c.hi, scratch, &mut local_sets),
                        };
                        if let (Some(tm), Some(t2)) = (timing, t2) {
                            tm.mrk_ns.fetch_add(t2.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        }
                        return Leaf { lo: c.lo, hi: c.hi, hash, slope, mask };
                    }
                    let leaf = finalize_cell_with(
                        win_root,
                        &cx.ctx0,
                        c,
                        ctx,
                        &whole,
                        scratch,
                        &mut local_sets,
                        bisect_dt,
                        timing,
                        Some(&mut entry.grad),
                        active_mask,
                        &mut entry.skip_repeat_slope,
                    );
                    if let Some(key) = key {
                        slope_memo.insert(key, leaf.slope);
                    }
                    leaf
                };
                let out: Vec<Leaf> = if let Some(target_s) = final_s {
                    let mut out = Vec::with_capacity(front.len() * 4);
                    if all_pieces_mask != 0 {
                        for c in front {
                            if stop_open() {
                                return Err("cancelled".to_string());
                            }
                            let checked_entry = !(c.depth == 0 && c.tape.is_none());
                            subdivide_with_mask(win_root, c, ctx, target_s, win_memo, &stop_open, &whole, all_pieces_mask, &mut scratch, checked_entry, &mut |sub, active, sc| {
                                out.push(fin_cell(sub, Some(active), sc));
                            });
                        }
                    } else {
                        let mut local = Vec::new();
                        for c in front {
                            if stop_open() {
                                return Err("cancelled".to_string());
                            }
                            local.clear();
                            if c.depth == 0 && c.tape.is_none() {
                                subdivide_cell(win_root, c, ctx, target_s, win_memo, &stop_open, &mut local);
                            } else {
                                split_checked(win_root, c, ctx, target_s, win_memo, &stop_open, &mut local);
                            }
                            for sub in local.drain(..) {
                                out.push(fin_cell(sub, None, &mut scratch));
                            }
                        }
                    }
                    out
                } else {
                    front.into_iter().map(|c| fin_cell(c, (all_pieces_mask != 0).then_some(all_pieces_mask), &mut scratch)).collect()
                };
                Ok(out)
            })
            .collect::<Result<Vec<_>, String>>()?;
        w.memo.clear();
        res
    };
    let own = whole.kept(cx.o.own);
    let paint = (!b.paint.is_empty()).then(|| b.paint.iter().map(|(k, t)| (*k, Program::from_tape(t, &cx.all), t.grids.clone())).collect::<Vec<_>>());
    let (sets, renamed) = whole.sets();
    if !sets.is_empty() {
        for l in leaves.iter_mut().flatten() {
            if !(l.hash.is_some() && whole.keep_all_own) {
                l.mask = renamed[&l.mask];
            }
        }
    }
    if let Some(cb) = cx.on_progress {
        let done = (compiled_done.fetch_add(1, Ordering::Relaxed) + 1).min(bodies.len());
        cb(OpenProgress { stage: OpenStage::Compiling, done, total: bodies.len() });
    }
    Ok(Made { s: body_s, whole: whole.p, grids: whole.grids, own, paint, leaves, sets })
}

pub(super) struct FormulaBoxes {
    pub(super) made_of: Vec<Option<Arc<Made>>>,
    pub(super) body_keys: Vec<Option<(cache::Key, bool)>>,
    pub(super) box_mm: f64,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_formula_boxes(
    bodies: &[Source],
    fitted: &mut [Option<Arc<Fitted>>],
    fit_keys: &mut [Option<cache::Key>],
    fit_later: &mut usize,
    counts: &mut cache::Counts,
    compiled_done: &AtomicUsize,
    proxies: bool,
    size: f64,
    cell: f64,
    fit_mm: f64,
    cx: &OpenCtx,
) -> Result<FormulaBoxes, String> {
    let total_bodies = bodies.len();
    let drawn: Vec<usize> = (0..bodies.len()).filter(|&k| fitted[k].is_none()).collect();
    let fkeys: Vec<Option<cache::Key>> = if cx.cache.is_some() {
        drawn
            .par_iter()
            .map(|&k| {
                cx.check()?;
                Ok(Some(formula_key(&bodies[k], cx)))
            })
            .collect::<Result<_, String>>()?
    } else {
        vec![None; drawn.len()]
    };
    cx.phase.mark("formula keys");
    let mut made_of: Vec<Option<Arc<Made>>> = vec![None; bodies.len()];
    let mut to_make: Vec<(usize, Option<cache::Key>)> = Vec::new();
    let mut body_keys: Vec<Option<(cache::Key, bool)>> = vec![None; bodies.len()];
    for (&k, key) in drawn.iter().zip(&fkeys) {
        body_keys[k] = key.map(|key| (key, false));
    }
    let kept = kept_all(&fkeys, |key| cx.cache.and_then(|c| c.formula(key, cx.generation.unwrap())));
    for (&k, key) in drawn.iter().zip(fkeys) {
        match key.and_then(|key| kept.get(&key).cloned().flatten()) {
            Some(m) => {
                made_of[k] = Some(m);
                counts.reused += 1;
                compiled_done.fetch_add(1, Ordering::Relaxed);
            }
            None => {
                counts.made += 1;
                to_make.push((k, key));
            }
        }
    }
    if let Some(cb) = cx.on_progress
        && (!to_make.is_empty() || *fit_later == 0)
    {
        let done = compiled_done.load(Ordering::Relaxed).min(total_bodies);
        cb(OpenProgress { stage: OpenStage::Compiling, done, total: total_bodies });
    }
    let target = 4.0 * cell;
    let mut box_mm = made_of.iter().flatten().map(|m| m.s).fold(f64::INFINITY, f64::min);
    // A preview draws nothing of what it has not made.
    if proxies && !to_make.is_empty() {
        for &(k, _) in &to_make {
            let (f, key) = proxy_fitted(&bodies[k]);
            (fitted[k], fit_keys[k]) = (Some(f), Some(key));
        }
        *fit_later += to_make.len();
        counts.made = counts.made.saturating_sub(to_make.len());
        to_make.clear();
    }
    if !to_make.is_empty() {
        let mut level = if cx.o.boxes == 0 && cx.o.seconds == 0.0 { 0 } else { (size / 25.0 / target).log2().ceil().max(0.0) as i32 };
        let began_boxes = Instant::now();
        let init_s = target * (level as f64).exp2();
        let t_win = Instant::now();
        let mut work: Vec<BodyWork> = to_make
            .par_iter()
            .map(|&(k, _)| {
                cx.check()?;
                let b = &bodies[k];
                let far_body = crate::scene::far_cut(b.lo, b.hi, target).is_some();
                let n = if b.timed && !far_body {
                    choose_windows(&b.tape, &cx.ctx0, &cx.all, b.lo, b.hi, cx.t0, cx.t1, cx.windows, target)
                } else if b.timed {
                    cx.windows
                } else {
                    1
                };
                let ctxs: Vec<Ctx> = if b.timed {
                    let ends = window_ends(cx.t0, cx.t1, n);
                    (0..ends.len() - 1).map(|w| with_span(&cx.ctx0, ends[w], ends[w + 1])).collect()
                } else {
                    vec![cx.all.clone()]
                };
                let frontiers = if far_body { Vec::new() } else { ctxs.iter().map(|_| vec![FrontierCell { lo: b.lo, hi: b.hi, tape: None, depth: 0 }]).collect() };
                Ok(BodyWork { k, ctxs, win_roots: Vec::new(), far_body, frontiers, s: init_s, final_s: None, memo: TapeMemo::new() })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let t_win_s = t_win.elapsed().as_secs_f64();
        cx.phase.note(|| {
            let info: Vec<_> = work.iter().map(|w| format!("{}(tape={},win={}/{})", bodies[w.k].name, bodies[w.k].tape.len(), w.ctxs.len(), cx.windows)).collect();
            format!("choose_windows: {:.3} s [{}]", t_win_s, info.join(", "))
        });
        let min_dt = if cx.t1 > cx.t0 { (cx.t1 - cx.t0) / cx.windows.max(1) as f64 } else { 0.0 };
        let mut streamed_from_root = false;
        if level > 0 && cx.o.boxes > 0 && work.iter().all(|w| !w.far_body && w.ctxs.len() >= 16) {
            streamed_multi_window_probe(&mut work, bodies, target, level, min_dt, began_boxes, cx)?;
            streamed_from_root = true;
        }
        if !streamed_from_root {
            let refine_all = |work: &mut [BodyWork], s: f64, first: bool| -> Result<usize, String> {
                work.par_iter_mut().map(|w| refine_body_frontiers(w, bodies, s, first, cx)).try_reduce(|| 0usize, |a, b| Ok(a + b))
            };
            let t_first = Instant::now();
            let boxes0 = refine_all(&mut work, target * (level as f64).exp2(), true)?;
            cx.phase.note(|| format!("refine level={level} s={:.3} boxes={boxes0} in {:.3} s", target * (level as f64).exp2(), t_first.elapsed().as_secs_f64()));
            let mut levels = vec![(boxes0 as f64, t_first.elapsed().as_secs_f64())];
            let sample_finalize_per_box = |work: &[BodyWork]| -> f64 {
                let mut probes: Vec<(&Source, &Ctx, &FrontierCell, f64)> = Vec::new();
                for w in work {
                    let (b, bisect_dt) = (&bodies[w.k], w.bisect_dt(bodies, min_dt, cx));
                    probes.extend(sample_cells(w.frontiers.iter().zip(&w.ctxs).map(|(front, ctx)| (ctx, front.as_slice()))).map(|(ctx, c)| (b, ctx, c, bisect_dt)));
                }
                estimate_finalize_per_box(&probes, &cx.ctx0)
            };
            while level > 0 {
                let (est_next_boxes, est_next_s) = next_level(&levels);
                let est_fin_s = if cx.o.seconds > 0.0 { sample_finalize_per_box(&work) * est_next_boxes } else { 0.0 };
                if (cx.o.boxes > 0 && est_next_boxes > cx.o.boxes as f64) || (cx.o.seconds > 0.0 && began_boxes.elapsed().as_secs_f64() + est_next_s + est_fin_s > cx.o.seconds) {
                    break;
                }
                level -= 1;
                let t = Instant::now();
                let next_boxes = refine_all(&mut work, target * (level as f64).exp2(), false)?;
                cx.phase.note(|| format!("refine level={level} s={:.3} boxes={next_boxes} in {:.3} s", target * (level as f64).exp2(), t.elapsed().as_secs_f64()));
                levels.push((next_boxes as f64, t.elapsed().as_secs_f64()));
            }
            if level > 0 {
                refine_heavy_bodies(&mut work, bodies, target, level, began_boxes, cx)?;
            }
        }
        for w in &mut work {
            if w.final_s.is_none() {
                w.memo.clear();
            }
        }
        let t_fin = Instant::now();
        let timing = std::env::var_os("INK_OPEN_TIMING").map(|_| FinalizeTiming::default());
        let fin_body = |w: BodyWork| finalize_one_body(w, bodies, min_dt, timing.as_ref(), compiled_done, cx);
        let made: Vec<Made> = if streamed_from_root {
            // Each streamed body already fans out across >= 16 time windows in parallel; finalize
            // one body at a time and trim freed tapes between bodies so peak RSS stays bounded.
            let mut out = Vec::with_capacity(work.len());
            for w in work {
                out.push(fin_body(w)?);
                crate::load::release_freed();
            }
            out
        } else {
            work.into_par_iter().map(fin_body).collect::<Result<Vec<_>, String>>()?
        };
        if let Some(tm) = &timing {
            cx.phase.note(|| {
                let info: Vec<_> = made.iter().map(|m| format!("prog={},leaves={}", m.whole.code.len(), m.leaves.iter().map(Vec::len).sum::<usize>())).collect();
                format!(
                    "finalize: {:.3} s (cpu-s lip={:.2} rep={:.2} mrk={:.2} inf={}) [{}]",
                    t_fin.elapsed().as_secs_f64(),
                    tm.lip_ns.load(Ordering::Relaxed) as f64 * 1e-9,
                    tm.rep_ns.load(Ordering::Relaxed) as f64 * 1e-9,
                    tm.mrk_ns.load(Ordering::Relaxed) as f64 * 1e-9,
                    tm.lip_inf.load(Ordering::Relaxed),
                    info.join(", ")
                )
            });
        }
        for m in &made {
            box_mm = box_mm.min(m.s);
        }
        let made_arcs: Vec<Arc<Made>> = made.into_iter().map(Arc::new).collect();
        if let Some(c) = cx.cache {
            let g = cx.generation.unwrap();
            to_make.par_iter().zip(&made_arcs).for_each(|(&(_, key), m)| {
                if let Some(key) = key {
                    c.keep_formula(key, g, m.clone());
                }
            });
        }
        for (&(k, _), m) in to_make.iter().zip(made_arcs) {
            cx.check()?;
            made_of[k] = Some(m);
        }
        crate::load::release_freed();
    }
    cx.phase.mark("formula boxes");
    if !box_mm.is_finite() {
        box_mm = fit_mm;
    }
    Ok(FormulaBoxes { made_of, body_keys, box_mm })
}
