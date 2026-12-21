use super::PreviewFrame;
use super::bodies::{Source, dummy_tape};
use super::cache::{self, Fitted, Keyed};
use super::cells::refused_formulas;
use super::{FIT_VERSION, FitNow, OpenCtx, OpenProgress, OpenStage, V, assembly_fit_mm};
use crate::scene::{Anchor, Body, Dump, GeoPatch, Scene};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Measured on a robot arm, a linear axis, a CoreXY gantry and a 1,155-body robot against the assembly-sized cell that came
/// before: 0.96x the fitted bytes in all, and no more refused boxes on any of them.
pub(super) const CELL_MM: f64 = 0.5;
const BODY_CELLS: f64 = 24.0;

#[cfg(test)]
pub(super) static CANCEL_AT_CUT: AtomicUsize = AtomicUsize::new(usize::MAX);

#[cfg(test)]
fn maybe_cancel_at_cut(k: usize, cancel: Option<&std::sync::atomic::AtomicBool>) {
    if k == CANCEL_AT_CUT.load(Ordering::Relaxed)
        && let Some(c) = cancel
    {
        c.store(true, Ordering::Release);
    }
}

/// The coarsest cell a body is fitted in: `CELL_MM` at a fit grid of 800, held within 4x of the
/// assembly's own cell (`scene`, its size over the fit grid) only for models far from the size of
/// hardware. For an assembly of 0.1 m to 3 m it is the same whatever the assembly, so a catalog
/// part fitted once is fitted for every assembly it is put in.
fn fit_top(scene: f64, fit_grid: f64) -> f64 {
    assembly_fit_mm(fit_grid).min(4.0 * scene).max(scene / 4.0)
}

/// The cell a body is fitted in, from its own size alone: its longest side over `BODY_CELLS`,
/// a power of two within half of `top` and `top`, so a small part stays sharp in a large assembly.
fn body_cell(lo: V, hi: V, top: f64) -> f64 {
    let long = (0..3).map(|k| hi[k] - lo[k]).fold(0., f64::max);
    (long / BODY_CELLS).log2().floor().exp2().clamp(top / 2.0, top)
}

/// Lightweight 1-box AABB fitted `Dump` used as a temporary preview proxy for still bodies
/// awaiting background fitting (0 formulas, 6 axis-aligned planes, 1 cell).
fn proxy_box_dump(lo: V, hi: V) -> Dump {
    let b_lo = lo.map(|v| v as f32);
    let b_hi = hi.map(|v| v as f32);
    if (0..3).any(|a| !b_lo[a].is_finite() || !b_hi[a].is_finite() || b_hi[a] <= b_lo[a]) {
        return Dump { lo: b_lo, hi: b_hi, bodies: vec![Body { start: 0, count: 0, full: 0, lo: b_lo, hi: b_hi }], ..Dump::default() };
    }
    let span: V = std::array::from_fn(|a| hi[a] - lo[a]);
    let max_span = span[0].max(span[1]).max(span[2]);
    let pad = |a: usize| (1e-3 * max_span).min(0.25 * span[a]);
    let plo: V = std::array::from_fn(|a| lo[a] + pad(a));
    let phi: V = std::array::from_fn(|a| hi[a] - pad(a));
    let quads = vec![
        crate::scene::Quad { c: [-phi[0], 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [plo[0], -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [-phi[1], 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [plo[1], 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [-phi[2], 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [plo[2], 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
    ];
    let atoms = (0..6).map(|p| crate::scene::Atom { p, q: -1, k: 0.0 }).collect();
    let atom_idx = vec![0, 1, 2, 3, 4, 5];
    // 6-atom truth table: inside iff all 6 half-space planes are negative (bits == 63 -> byte 8 bit 7).
    let ops = vec![255, 0, 0, 0, 0, 0, 0, 0, 0x80];
    let programs = vec![crate::scene::Program { offset: 0, count: 9, slots: 0, root: 0, qoffset: 0, qcount: 6, closed: 3 }];
    let cells = vec![crate::scene::Cell { lo: b_lo, hi: b_hi, program: 0, lipschitz: 1.0 }];
    let body = Body { start: 0, count: 1, full: 0, lo: b_lo, hi: b_hi };
    Dump { lo: b_lo, hi: b_hi, cell: 0.0, compiled: HashMap::new(), bodies: vec![body], instances: Vec::new(), cells, programs, quads, atoms, atom_idx, ops }
}

pub(super) fn proxy_key(b: &Source) -> cache::Key {
    Keyed::new("proxy").f64s(&b.lo).f64s(&b.hi).done()
}

pub(super) fn proxy_fitted(b: &Source) -> (Arc<Fitted>, cache::Key) {
    let store = proxy_box_dump(b.lo, b.hi);
    let boxes = store.cells.len();
    (Arc::new(Fitted::Fitted { store: Box::new(store), boxes, refused: 0, formulas: None }), proxy_key(b))
}

/// A still body's fit: the steps it is fitted from (`whole`, its tape lowered), what the kernel
/// reads of its tape that they drop (`Keyed::promises`), its box and the fitter's options.
pub(super) fn fit_key(b: &Source, whole: &[crate::fit::Step], ctx0: &ink::eval::Ctx, fit_mm: f64, f: &crate::fit::Options, own: usize) -> cache::Key {
    Keyed::new(FIT_VERSION)
        .steps(whole)
        .promises(&b.tape, ctx0)
        .f64s(&b.lo)
        .f64s(&b.hi)
        .f64(body_cell(b.lo, b.hi, fit_mm))
        .f64(f.tol)
        .f64(f.least)
        .u64(f.cuts as u64)
        .u64(f.levels as u64)
        .u64(f.surfaces as u64)
        .u64(own as u64)
        .done()
}

/// Each distinct key's kept value, looked up in parallel (a cache on disk decodes each).
pub(super) fn kept_all<T: Send + Sync>(keys: &[Option<cache::Key>], get: impl Fn(&cache::Key) -> Option<Arc<T>> + Sync) -> HashMap<cache::Key, Option<Arc<T>>> {
    let mut distinct: Vec<cache::Key> = keys.iter().flatten().copied().collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.into_par_iter().map(|k| (k, get(&k))).collect()
}

pub(super) struct FitPassResult {
    pub(super) fitted: Vec<Option<Arc<Fitted>>>,
    pub(super) fit_keys: Vec<Option<cache::Key>>,
    /// Pre-lowered shape steps for painted still bodies (`!timed && grids.is_empty()`), reused
    /// by `parts::lower_parts` to avoid lowering the same tape a second time.
    pub(super) lowered_still: Vec<Option<Arc<Vec<crate::fit::Step>>>>,
    pub(super) unfit: Vec<String>,
    pub(super) fit_mm: f64,
    pub(super) fit_s: f64,
    pub(super) fit_later: usize,
    pub(super) counts: cache::Counts,
    pub(super) compiled_done: AtomicUsize,
}

/// A group of just-fitted, paintless bodies. Formulas and paint need new
/// tables and are installed with the final scene.
pub struct Batch<'a> {
    layout: &'a Dump,
    ready: Vec<(usize, cache::Key, &'a Dump)>,
}

impl Batch<'_> {
    /// Append what fits the scene's growth limit. A failed patch leaves the
    /// scene intact. Any bodies left out still arrive with the final scene.
    pub fn append(self, scene: &mut Scene, keys: &mut cache::BodyKeys) -> Option<GeoPatch> {
        let mut stores = vec![None; self.layout.bodies.len()];
        let mut changed = Vec::new();
        for &(i, _, store) in &self.ready {
            stores[i] = Some(store);
            changed.push(i);
        }
        while !changed.is_empty() {
            if let Ok(patch) = scene.patch(self.layout, &stores, &changed, Anchor::Block(3)) {
                for &(i, key, _) in &self.ready[..changed.len()] {
                    keys.bodies[i] = Some((key, true));
                }
                return Some(patch);
            }
            changed.truncate(changed.len() / 2);
        }
        None
    }
}

type Stream<'a> = Option<(&'a Dump, &'a mut (dyn FnMut(PreviewFrame) -> Result<(), String> + Send + 'a))>;

/// Priority key for bounded/cancellable full refits (`FitNow::All`): fit clear bodies first
/// (leaving even one clear body unfitted disables `lean_sheets` and forces inline interpreted
/// `sheets_tiled`), then rank by GPU unfitted cost (`steps * sqrt(cells)`) so spilling and
/// heavy-formula bodies finish ahead of tiny cheap parts if `fit_seconds` runs out.
pub(super) fn refit_priority(clear: bool, steps: usize, cells: f64) -> (bool, f64, f64) {
    (clear, steps as f64 * cells.max(1.0).sqrt(), cells)
}

/// `last`: no pass after this one fits these bodies again, so a fitted body's tape may go.
pub(super) fn fit_bodies(bodies: &mut [Source], size: f64, now: FitNow, last: bool, cx: &OpenCtx, mut updates: Stream<'_>) -> Result<FitPassResult, String> {
    let (o, cache, generation, cancel, on_progress) = (cx.o, cx.cache, cx.generation, cx.cancel, cx.on_progress);
    let mut counts = cache::Counts::default();
    let fit_mm = o.fit_mm.unwrap_or_else(|| fit_top((size / o.fit_grid).log2().floor().exp2(), o.fit_grid));
    let mut fit_o = crate::fit::Options::default();
    if fit_mm.is_finite() && fit_mm > 0.0 {
        // Keep sub-box tolerance anchored to 1% of the coarsest fit cell so micro-ripples
        // (e.g. 20 um stator laminations) don't blow up octrees 10x below grid scale.
        fit_o.least = (fit_o.tol * fit_mm).max(fit_o.least);
    }
    let began_fit = Instant::now();
    let mut fitted: Vec<Option<Arc<Fitted>>> = vec![None; bodies.len()];
    // Each fitted body's key (a preview's box its own): what it was made from, for `Opened::keys`.
    let mut fit_keys: Vec<Option<cache::Key>> = vec![None; bodies.len()];
    let mut lowered_still: Vec<Option<Arc<Vec<crate::fit::Step>>>> = vec![None; bodies.len()];
    let mut fit_later = 0;
    let is_preview = matches!(now, FitNow::PreviewFor(_));
    let total_bodies = bodies.len();
    let compiled_done = AtomicUsize::new(0);
    let own = o.own;
    if o.fit && fit_mm.is_finite() && fit_mm > 0.0 {
        let fit_cap = (o.fit_seconds.is_finite() && o.fit_seconds > 0.0).then_some(o.fit_seconds);
        let (now, seconds) = match now {
            FitNow::All => (FitNow::All, fit_cap),
            FitNow::For(s) if !s.is_finite() || s <= 0.0 => (FitNow::For(0.0), None),
            FitNow::For(s) => match fit_cap {
                Some(cap) if s >= cap => (FitNow::All, Some(cap)),
                _ => (FitNow::For(s), Some(s)),
            },
            FitNow::PreviewFor(s) if !s.is_finite() || s <= 0.0 => (FitNow::PreviewFor(0.0), None),
            FitNow::PreviewFor(s) => match fit_cap {
                Some(cap) if s >= cap => (FitNow::PreviewFor(cap), Some(cap)),
                _ => (FitNow::PreviewFor(s), Some(s)),
            },
        };
        let deadline = seconds.and_then(|s| std::time::Duration::try_from_secs_f64(s).ok()).and_then(|d| began_fit.checked_add(d));
        let late = crate::fit::Late::new(deadline).or_cancelled(cancel);
        type KeyedBody = (Option<cache::Key>, usize, Option<Arc<Vec<crate::fit::Step>>>);
        let keyed: Vec<KeyedBody> = bodies
            .par_iter()
            .map(|b| {
                cx.check()?;
                if b.timed || !b.tape.grids.is_empty() {
                    return Ok((None, 0, None));
                }
                let whole = Arc::new(crate::fit::lowered(&b.tape, &cx.ctx0));
                let steps = whole.len();
                let key = crate::fit::fittable(&whole).then(|| fit_key(b, &whole, &cx.ctx0, fit_mm, &fit_o, own));
                Ok((key, steps, Some(whole)))
            })
            .collect::<Result<_, String>>()?;
        let mut keys = Vec::with_capacity(keyed.len());
        let mut body_steps = Vec::with_capacity(keyed.len());
        for (i, (key, steps, whole)) in keyed.into_iter().enumerate() {
            keys.push(key);
            body_steps.push(steps);
            lowered_still[i] = whole;
        }
        cx.phase.mark("fit keys");
        let mut misses: Vec<(cache::Key, Vec<usize>)> = Vec::new();
        let mut at: HashMap<cache::Key, usize> = HashMap::new();
        fit_keys.clone_from(&keys);
        // (Each key's kept body read at once: a restart's are on disk, a decode each.)
        let kept = kept_all(&keys, |key| cache.and_then(|c| c.fitted(key, generation.unwrap())));
        for (k, key) in keys.into_iter().enumerate() {
            let Some(key) = key else { continue };
            if let Some(f) = kept.get(&key).cloned().flatten() {
                fitted[k] = Some(f);
                counts.reused += 1;
                continue;
            }
            counts.made += 1;
            match at.get(&key) {
                Some(&i) => misses[i].1.push(k),
                None => {
                    at.insert(key, misses.len());
                    misses.push((key, vec![k]));
                }
            }
        }
        if matches!(now, FitNow::For(s) | FitNow::PreviewFor(s) if s <= 0.0) {
            if is_preview {
                for (_, ks) in &misses {
                    for &k in ks {
                        let (f, key) = proxy_fitted(&bodies[k]);
                        (fitted[k], fit_keys[k]) = (Some(f), Some(key));
                    }
                }
            }
            fit_later = misses.iter().map(|m| m.1.len()).sum();
            counts.made -= fit_later;
            misses.clear();
        }
        let guess = |i: usize| {
            let b = &bodies[misses[i].1[0]];
            crate::fit::guess_cells(b.lo, b.hi, body_cell(b.lo, b.hi, fit_mm))
        };
        let mut order: Vec<usize> = (0..misses.len()).collect();
        if matches!(now, FitNow::For(_) | FitNow::PreviewFor(_)) {
            // Short inline save/preview budgets stay smallest-first so quick bodies finish before
            // the inline budget expires while a full background refit handles the rest.
            order.sort_by(|&x, &y| guess(x).total_cmp(&guess(y)));
        } else if deadline.is_none() && cancel.is_none() {
            // Unlimited, non-cancellable cold fit: schedule largest bodies first (LPT) so peak
            // `BodyIn` buffers run while accumulated `Dump` output is still small, cutting both
            // peak RSS and tail wait.
            order.sort_by(|&x, &y| guess(y).total_cmp(&guess(x)));
        } else {
            // Bounded/cancellable full refit: fit clear bodies first, then heaviest GPU-cost
            // bodies first so a budget cutoff never strands clear sheets or spilling formulas.
            let priority = |i: usize| {
                let clear = misses[i].1.iter().any(|&k| bodies[k].look[5] > 0.0);
                let steps = body_steps[misses[i].1[0]];
                refit_priority(clear, steps, guess(i))
            };
            order.sort_by(|&x, &y| {
                let (cx, sx, gx) = priority(x);
                let (cy, sy, gy) = priority(y);
                cy.cmp(&cx).then_with(|| sy.total_cmp(&sx)).then_with(|| gy.total_cmp(&gx))
            });
        }
        let weight = |k: usize| guess(order[k]);
        let memo = crate::fit::Memo::default();
        let cut = |k: usize| {
            #[cfg(test)]
            maybe_cancel_at_cut(k, cancel);
            let bi = misses[order[k]].1[0];
            let b = &bodies[bi];
            crate::fit::body_until_lowered(&b.name, &b.tape, lowered_still[bi].clone(), &cx.ctx0, b.lo, b.hi, body_cell(b.lo, b.hi, fit_mm), &fit_o, Some(&late), &memo)
        };
        compiled_done.store(counts.reused, Ordering::Relaxed);
        if let Some(cb) = on_progress
            && !misses.is_empty()
        {
            cb(OpenProgress { stage: OpenStage::Compiling, done: counts.reused.min(total_bodies), total: total_bodies });
        }
        let report_fit_body = |idx: usize| {
            if let Some(cb) = on_progress {
                let inc = misses[order[idx]].1.len();
                let done = (compiled_done.fetch_add(inc, Ordering::Relaxed) + inc).min(total_bodies);
                cb(OpenProgress { stage: OpenStage::Compiling, done, total: total_bodies });
            }
        };
        // Share the fitter memo across groups. A bounded preview and an ordinary
        // exact open still use one uninterrupted stream. Limit redraws on big models.
        let group = if updates.is_some() { order.len().div_ceil(8).max(32) } else { order.len().max(1) };
        let mut stream = Vec::with_capacity(order.len());
        for chunk in order.chunks(group) {
            let start = stream.len();
            let report = |i| report_fit_body(start + i);
            let progress = on_progress.is_some().then_some(&report as &(dyn Fn(usize) + Sync));
            let results = crate::fit::fit_stream_with_progress(chunk.len(), &|i| weight(start + i), &|i| cut(start + i), &fit_o, &late, &memo, progress);
            if let Some((layout, publish)) = &mut updates
                && start + chunk.len() < order.len()
                && !cx.stopped()
            {
                let mut ready = Vec::new();
                for (&idx, result) in chunk.iter().zip(&results) {
                    let Some(r) = result.as_ref().filter(|r| r.refused == 0) else { continue };
                    let (key, ks) = &misses[idx];
                    for &k in ks {
                        if bodies[k].paint.is_empty() {
                            ready.push((k, *key, &r.store));
                        }
                    }
                }
                if !ready.is_empty() {
                    publish(PreviewFrame::Fitted(Batch { layout, ready }))?;
                }
            }
            stream.extend(results);
            if cx.stopped() {
                break;
            }
        }
        drop(memo);
        cx.phase.mark("fit stream");
        let inline_budget = matches!(now, FitNow::For(_) | FitNow::PreviewFor(_));
        let stop_refused = || (inline_budget && late.is_late()) || cache.map_or_else(|| cx.stopped(), |c| c.is_cleared(generation.unwrap()));
        let stored: Vec<Option<Fitted>> = stream
            .into_par_iter()
            .enumerate()
            .map(|(k, r)| {
                r.and_then(|mut s| {
                    let formulas = match s.refused {
                        0 => None,
                        _ => Some(refused_formulas(&mut s.store, &bodies[misses[order[k]].1[0]].tape, &cx.all, own, &stop_refused)?),
                    };
                    Some(Fitted::Fitted { store: Box::new(s.store), boxes: s.boxes, refused: s.refused, formulas })
                })
            })
            .collect();
        cx.phase.mark("fit refused formulas");
        let mut made: Vec<Option<Fitted>> = (0..misses.len()).map(|_| None).collect();
        for (k, f) in stored.into_iter().enumerate() {
            made[order[k]] = f;
        }
        let mut keeping = Vec::with_capacity(if cache.is_some() { misses.len() } else { 0 });
        for ((key, ks), f) in misses.into_iter().zip(made) {
            let f = match f {
                Some(f) => {
                    let f = Arc::new(f);
                    if cache.is_some() {
                        keeping.push((key, f.clone()));
                    }
                    f
                }
                None if matches!(now, FitNow::For(_) | FitNow::PreviewFor(_)) => {
                    if is_preview {
                        for &k in &ks {
                            let (f, key) = proxy_fitted(&bodies[k]);
                            (fitted[k], fit_keys[k]) = (Some(f), Some(key));
                        }
                    }
                    fit_later += ks.len();
                    counts.made -= ks.len();
                    continue;
                }
                None => Arc::new(Fitted::Unfit(format!("not fitted within the budget of {} s", o.fit_seconds))),
            };
            for k in ks {
                fitted[k] = Some(f.clone());
            }
        }
        if let Some(c) = cache {
            c.keep_all_fitted_if(keeping, generation.unwrap(), || cx.stopped());
        }
        cx.check()?;
    }
    let unfit: Vec<String> =
        fitted.iter().zip(bodies.iter()).filter_map(|(f, b)| if let Some(Fitted::Unfit(why)) = f.as_deref() { Some(format!("{}: {why}", b.name)) } else { None }).collect();
    let fit_s = began_fit.elapsed().as_secs_f64();
    cx.phase.mark("fit");
    cx.phase.note(|| format!("fit cache: {} reused, {} made, fit_mm {fit_mm}", counts.reused, counts.made));

    // Release tapes and pre-lowered steps of paintless bodies now: neither formula boxes nor paint will read them.
    let dummy = dummy_tape();
    let mut freed_any = false;
    for (k, b) in bodies.iter_mut().enumerate() {
        if b.paint.is_empty() {
            lowered_still[k] = None;
        }
        if last && (!is_preview || fit_later == 0) && b.paint.is_empty() && matches!(fitted[k].as_deref(), Some(Fitted::Fitted { .. })) {
            b.tape = dummy.clone();
            freed_any = true;
        }
    }
    if freed_any {
        crate::load::release_freed();
    }
    Ok(FitPassResult { fitted, fit_keys, lowered_still, unfit, fit_mm, fit_s, fit_later, counts, compiled_done })
}
