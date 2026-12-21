//! Bodies cut, fitted and stored a batch at a time: the next batch cut while this one is fitted,
//! each body's cells fitted in chunks across threads, a wave at a time, and stored as they end.

use super::boxes;
use super::input::Late;
use super::memo::AxisMemo;
use super::store::{Item, Store, cell_slope};
use super::tree::{self, Built};
use super::{BodyIn, Memo, Options};
use crate::scene::{self, Dump};
use ink_core::hash::MixHash;
use rayon::prelude::*;
use std::collections::HashMap;
use std::hash::BuildHasher;

// Adjacent cells can all need deep subdivision. On a small edit, fixed-size runs can
// strand most of the work on a few threads. Aim for as many stealable runs per worker
// as in a full wave on 16 threads, without multiplying allocations on large bodies.
fn run_size(remaining: usize, workers: usize) -> (usize, usize) {
    const MAX_CHUNK: usize = 64;
    const RUNS_PER_WORKER: usize = 64;
    let target_runs = if workers == 1 { 1 } else { workers * RUNS_PER_WORKER };
    (remaining.div_ceil(target_runs).clamp(1, MAX_CHUNK), target_runs)
}

// Keep Rayon from combining neighboring runs back into large indivisible jobs.
fn wave_jobs<T: Sync>(wave: &[T], target_runs: usize) -> impl IndexedParallelIterator<Item = &T> {
    wave.par_iter().with_max_len(wave.len().div_ceil(target_runs))
}

#[test]
fn small_refits_leave_work_to_steal() {
    let cells = 6512; // Gimbal cradle after the exact boxes are stored.
    let (chunk, target) = run_size(cells, 16);
    let runs = vec![chunk; cells.div_ceil(chunk)];
    // With no steals, measure how many cells one job can keep to itself.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let largest = pool.install(|| wave_jobs(&runs, target).fold(|| 0, |n, cells| n + cells).max().unwrap());
    assert!(largest < 64, "one job held {largest} cells");
    assert_eq!(run_size(cells, 1).0, 64);
    assert_eq!(run_size(WAVE_CELLS, 16).0, 64);
    assert_eq!(run_size(0, 16).0, 1);
}

enum OwnedItem {
    Tree(Built, u64),
    Refused,
}

impl OwnedItem {
    fn as_item(&self) -> Item<'_> {
        self.keyed().0
    }

    fn keyed(&self) -> (Item<'_>, u64) {
        match self {
            OwnedItem::Tree(b, h) => (Item::Tree(b), *h),
            OwnedItem::Refused => (Item::Refused, 0),
        }
    }
}

struct OwnedRun {
    items: Vec<OwnedItem>,
    cells: Vec<scene::Cell>,
    boxes: usize,
    refused: usize,
}

#[allow(clippy::too_many_arguments)]
fn fit_chunk(
    b: &BodyIn,
    c0: usize,
    c1: usize,
    o: &Options,
    t: &mut tree::Table,
    prog_axes: &[u8],
    memo: &AxisMemo,
    short_sc: &mut boxes::ShortScratch,
    at: &mut HashMap<u64, u32, MixHash>,
    late: &Late,
) -> Option<OwnedRun> {
    let mut r = OwnedRun { items: Vec::new(), cells: Vec::with_capacity(c1 - c0), boxes: 0, refused: 0 };
    at.clear();
    let mut refused_id: Option<u32> = None;
    for c in c0..c1 {
        if (c - c0) & 31 == 0 && late.is_late() {
            return None;
        }
        let cell = &b.cells[c];
        let mut slope = None;
        // (A body's boxes fitted above the cell are stored before its cells are fitted, `fit_and_store`.)
        let p = cell.program as usize;
        boxes::fit_cell_with(&b.programs[p], cell.program, prog_axes[p], cell.lo, cell.hi, o, t, memo, short_sc, |lo, hi, built, cached_h| {
            let program = match built.state {
                2 => return,
                0 => {
                    r.refused += 1;
                    *refused_id.get_or_insert_with(|| {
                        r.items.push(OwnedItem::Refused);
                        r.items.len() as u32 - 1
                    })
                }
                _ => {
                    let key = Item::Tree(built);
                    let h = cached_h.unwrap_or_else(|| MixHash::default().hash_one(key));
                    let found = match at.get(&h) {
                        Some(&id) if r.items[id as usize].as_item() == key => Some(id),
                        Some(_) => r.items.iter().position(|it| it.as_item() == key).map(|pos| pos as u32),
                        None => None,
                    };
                    match found {
                        Some(id) => id,
                        None => {
                            let id = r.items.len() as u32;
                            r.items.push(OwnedItem::Tree(built.clone(), h));
                            at.entry(h).or_insert(id);
                            id
                        }
                    }
                }
            };
            r.boxes += 1;
            let lipschitz = if built.state == 0 { *slope.get_or_insert_with(|| cell_slope(b, cell)) } else { 0.0 };
            r.cells.push(scene::Cell { lo, hi, program, lipschitz });
        });
    }
    Some(r)
}

pub struct Stored {
    pub store: Dump,
    pub cells: usize,
    pub boxes: usize,
    pub refused: usize,
}

const BATCH_CELLS: f64 = 1.0e5;
const WAVE_CELLS: usize = 16 * 4096;

pub fn fit_stream(n: usize, weight: &(dyn Fn(usize) -> f64 + Sync), cut: &(dyn Fn(usize) -> Option<BodyIn> + Sync), o: &Options, late: &Late, memo: &Memo) -> Vec<Option<Stored>> {
    fit_stream_with_progress(n, weight, cut, o, late, memo, None)
}

#[allow(clippy::too_many_arguments)]
pub fn fit_stream_with_progress(
    n: usize,
    weight: &(dyn Fn(usize) -> f64 + Sync),
    cut: &(dyn Fn(usize) -> Option<BodyIn> + Sync),
    o: &Options,
    late: &Late,
    memo: &Memo,
    on_body_done: Option<&(dyn Fn(usize) + Sync)>,
) -> Vec<Option<Stored>> {
    stream(n, weight, cut, o, late, BATCH_CELLS, WAVE_CELLS, memo, on_body_done)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stream(
    n: usize,
    weight: &(dyn Fn(usize) -> f64 + Sync),
    cut: &(dyn Fn(usize) -> Option<BodyIn> + Sync),
    o: &Options,
    late: &Late,
    batch_cells: f64,
    wave_cells: usize,
    memo: &Memo,
    on_body_done: Option<&(dyn Fn(usize) + Sync)>,
) -> Vec<Option<Stored>> {
    // On multi-body assemblies (`n > 4` with full batch budget), run a bounded concurrent
    // per-body pipeline (`cut -> fit_and_store_one -> drop`) instead of rigid batch-to-batch
    // barriers: keeps all 16 cores saturated across serial `Store` / `let_go` tails while holding
    // at most `max_inflight` `BodyIn` buffers in RAM simultaneously.
    if n > 4 && batch_cells >= 1e4 {
        let max_inflight = rayon::current_num_threads().clamp(2, 6).min(n);
        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let dropped_cells = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<Stored>>> = (0..n).map(|_| std::sync::Mutex::new(None)).collect();
        (0..max_inflight).into_par_iter().for_each(|_| {
            while !late.is_late() {
                let k = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if k >= n {
                    break;
                }
                let Some(body) = cut(k) else { continue };
                if late.is_late() {
                    drop(body);
                    break;
                }
                let n_cells = body.cells.len();
                let mut one = [Some(body)];
                let stored = fit_and_store(&mut one, o, late, wave_cells, &memo.tables, k, on_body_done).pop().flatten();
                drop(one);
                if let Some(s) = stored {
                    *slots[k].lock().unwrap() = Some(s);
                }
                let prev = dropped_cells.fetch_add(n_cells, std::sync::atomic::Ordering::Relaxed);
                if prev + n_cells >= 524_288
                    && dropped_cells.compare_exchange(prev + n_cells, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_ok()
                {
                    crate::load::release_freed();
                }
            }
        });
        crate::load::release_freed();
        return slots.into_iter().map(|m| m.into_inner().unwrap()).collect();
    }
    let mut out: Vec<Option<Stored>> = (0..n).map(|_| None).collect();
    let min_bodies = if batch_cells >= 1e4 && n > 4 { 3 } else { 1 };
    let batch = |at: usize| {
        let mut end = at;
        let mut w = 0.0;
        while end < n && (end == at || (end - at < min_bodies && w < batch_cells * 1.5) || w + weight(end) <= batch_cells) {
            w += weight(end);
            end += 1;
        }
        at..end
    };
    let cut_batch = |r: std::ops::Range<usize>| -> Vec<Option<BodyIn>> { r.into_par_iter().map(cut).collect() };
    let mut now = batch(0);
    let mut bodies = cut_batch(now.clone());
    let mut dropped_cells = 0usize;
    while !now.is_empty() && !late.is_late() {
        let after = batch(now.end);
        let batch_start = now.start;
        let (stored, next) = rayon::join(|| fit_and_store(&mut bodies, o, late, wave_cells, &memo.tables, batch_start, on_body_done), || cut_batch(after.clone()));
        for (k, r) in stored.into_iter().enumerate() {
            out[now.start + k] = r;
        }
        now = after;
        let prev = std::mem::replace(&mut bodies, next);
        dropped_cells += prev.iter().flatten().map(|b| b.cells.len()).sum::<usize>();
        // (Any unfinished bodies left on cancellation let go of on every thread.)
        prev.into_par_iter().for_each(drop);
        if dropped_cells >= 262_144 || out[batch_start..now.start].iter().flatten().map(|s| s.cells).sum::<usize>() >= 262_144 {
            dropped_cells = 0;
            crate::load::release_freed();
        }
    }
    bodies.into_par_iter().for_each(drop);
    crate::load::release_freed();
    out
}

#[allow(clippy::too_many_arguments)]
fn fit_and_store(
    bodies: &mut [Option<BodyIn>],
    o: &Options,
    late: &Late,
    wave_cells: usize,
    tables: &tree::Tables,
    batch_start: usize,
    on_body_done: Option<&(dyn Fn(usize) + Sync)>,
) -> Vec<Option<Stored>> {
    let body_cells: Vec<usize> = bodies.iter().map(|b| b.as_ref().map_or(0, |b| b.cells.len())).collect();
    let mut stores: Vec<Option<Store>> = bodies.iter().map(|b| b.as_ref().map(Store::new)).collect();
    let mut counts = vec![(0usize, 0usize); bodies.len()];
    // Number already-exact-fitted boxes directly into each body's `Store` in parallel (zero
    // `Built::clone()`, zero `OwnedRun` overhead), then drop `body.fitted` before leaf waves run.
    let fitted_boxes: Vec<(usize, usize)> = bodies
        .par_iter_mut()
        .zip(stores.par_iter_mut())
        .map(|(body, store)| {
            let (Some(body), Some(store)) = (body.as_mut(), store.as_mut()) else { return (0, 0) };
            let n_fit = body.fitted.len();
            if n_fit == 0 {
                return (0, 0);
            }
            let boxes = store.push_fitted(&body.fitted);
            body.fitted = Vec::new();
            (n_fit, boxes)
        })
        .collect();
    let mut out: Vec<Option<Stored>> = (0..bodies.len()).map(|_| None).collect();
    // A body's store written out, its cells and its boxes counted, and its end told.
    let finish = |b: usize, s: Store, cells: usize, (boxes, refused): (usize, usize)| {
        let stored = Stored { store: s.finish(), cells, boxes, refused };
        if let Some(cb) = on_body_done {
            cb(batch_start + b);
        }
        Some(stored)
    };
    for (b, &(n_fit, boxes)) in fitted_boxes.iter().enumerate() {
        counts[b].0 += boxes;
        if n_fit > 0
            && n_fit == body_cells[b]
            && let Some(s) = stores[b].take()
        {
            out[b] = finish(b, s, body_cells[b], counts[b]);
            bodies[b] = None;
        }
    }
    let remaining = body_cells.iter().zip(&fitted_boxes).map(|(cells, (fit, _))| cells - fit).sum::<usize>();
    let (chunk, target_runs) = run_size(remaining, rayon::current_num_threads());
    let runs: Vec<(usize, usize, usize)> = bodies
        .iter()
        .enumerate()
        .flat_map(|(b, body)| {
            let start = fitted_boxes[b].0;
            body.iter().flat_map(move |body| (start..body.cells.len()).step_by(chunk).map(move |c| (b, c, (c + chunk).min(body.cells.len()))))
        })
        .collect();
    let prog_axes: Vec<Vec<u8>> = bodies.iter().map(|b| b.as_ref().map_or_else(Vec::new, |b| b.programs.iter().map(|p| boxes::active_axes(p)).collect())).collect();
    let mut memos: Vec<Option<AxisMemo>> =
        bodies.iter().enumerate().map(|(b, body)| body.as_ref().and_then(|body| (fitted_boxes[b].0 < body.cells.len()).then(AxisMemo::new))).collect();
    let empty_memo = AxisMemo::new();
    let mut at = 0;
    while at < runs.len() {
        let (first, mut size) = (at, 0);
        while at < runs.len() && (at == first || size + runs[at].2 - runs[at].1 <= wave_cells) {
            size += runs[at].2 - runs[at].1;
            at += 1;
        }
        let wave = &runs[first..at];
        let done: Vec<Option<OwnedRun>> = wave_jobs(wave, target_runs)
            .map_init(
                || (tables.lend(), boxes::ShortScratch::default(), HashMap::<u64, u32, MixHash>::default()),
                |(t, short_sc, at), &(b, c0, c1)| {
                    if late.is_late() {
                        return None;
                    }
                    let memo = memos[b].as_ref().unwrap_or(&empty_memo);
                    fit_chunk(bodies[b].as_ref().unwrap(), c0, c1, o, t, &prog_axes[b], memo, short_sc, at, late)
                },
            )
            .collect();
        let Some(mut gathered) = done.into_iter().collect::<Option<Vec<_>>>() else { break };
        for (&(b, ..), r) in wave.iter().zip(&gathered) {
            counts[b].0 += r.boxes;
            counts[b].1 += r.refused;
        }
        // (A body's runs are numbered in order, each body's on its own thread: a wave's runs are
        // its bodies', each body's together.)
        let mut ends: Vec<(usize, usize)> = Vec::new();
        for (k, &(b, ..)) in wave.iter().enumerate() {
            match ends.last_mut() {
                Some((last, end)) if *last == b => *end = k + 1,
                _ => ends.push((b, k + 1)),
            }
        }
        let mut stored: Vec<(&mut Option<Store>, std::ops::Range<usize>)> = Vec::with_capacity(ends.len());
        let (mut rest, mut at_body, mut start) = (&mut stores[..], 0, 0);
        for &(b, end) in &ends {
            let (_, after) = std::mem::take(&mut rest).split_at_mut(b - at_body);
            let (store, after) = after.split_first_mut().unwrap();
            stored.push((store, start..end));
            (rest, at_body, start) = (after, b + 1, end);
        }
        let maps: Vec<Vec<u32>> = stored
            .into_par_iter()
            .flat_map_iter(|(store, runs)| {
                let maps: Vec<Vec<u32>> = gathered[runs].iter().map(|r| store.as_mut().map_or_else(Vec::new, |s| s.number(r.items.iter().map(OwnedItem::keyed)))).collect();
                maps
            })
            .collect();
        // Renumber cells in place (avoiding a full Vec<Cell> allocation and copy per chunk).
        gathered.par_iter_mut().zip(&maps).for_each(|(r, map)| {
            if !map.is_empty() {
                for c in &mut r.cells {
                    c.program = map[c.program as usize];
                }
            }
            r.items.clear();
        });
        let mut finished_bodies = Vec::new();
        for (&(b, _, c1), mut r) in wave.iter().zip(gathered) {
            stores[b].as_mut().unwrap().cells.append(&mut r.cells);
            if c1 == body_cells[b] {
                memos[b] = None;
                out[b] = finish(b, stores[b].take().unwrap(), body_cells[b], counts[b]);
                finished_bodies.push(b);
            }
        }
        // Release completed bodies' `BodyIn` immediately instead of holding them across later waves.
        for b in finished_bodies {
            bodies[b] = None;
        }
    }
    for (b, body) in bodies.iter_mut().enumerate() {
        if let Some(s) = stores[b].take()
            && body_cells[b] == 0
        {
            out[b] = finish(b, s, 0, (0, 0));
            *body = None;
        }
    }
    out
}
