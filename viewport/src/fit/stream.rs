//! Bodies cut, fitted and stored a few at a time, each handed over as it is stored; a body's cells
//! fitted in chunks across threads, a wave at a time.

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
        if late.is_late() {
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

const WAVE_CELLS: usize = 16 * 4096;

/// Fits `n` bodies, each cut by `cut` in the order `next` gives them (none: no more), and hands each
/// to `done` as it is stored, on the thread that stored it. A few bodies at a time, each from cut to
/// stored and let go of, so every thread is busy through one body's ends that run on one thread,
/// with at most that many bodies' cells in memory.
pub fn fit_each(
    n: usize,
    next: &(dyn Fn() -> Option<usize> + Sync),
    cut: &(dyn Fn(usize) -> Option<BodyIn> + Sync),
    o: &Options,
    late: &Late,
    memo: &Memo,
    done: &(dyn Fn(usize, Stored) + Sync),
) {
    let dropped_cells = std::sync::atomic::AtomicUsize::new(0);
    (0..rayon::current_num_threads().clamp(2, 6).min(n)).into_par_iter().for_each(|_| {
        while !late.is_late()
            && let Some(k) = next()
        {
            let Some(body) = cut(k) else { continue };
            if late.is_late() {
                break;
            }
            let n_cells = body.cells.len();
            if let Some(s) = fit_and_store(body, o, late, WAVE_CELLS, &memo.tables) {
                done(k, s);
            }
            let prev = dropped_cells.fetch_add(n_cells, std::sync::atomic::Ordering::Relaxed);
            if prev + n_cells >= 524_288 && dropped_cells.compare_exchange(prev + n_cells, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_ok() {
                crate::load::release_freed();
            }
        }
    });
    crate::load::release_freed();
}

/// A body fitted and stored: its boxes fitted above the cell, then its cells in chunks across
/// threads, a wave at a time. None where stopped.
pub(super) fn fit_and_store(mut body: BodyIn, o: &Options, late: &Late, wave_cells: usize, tables: &tree::Tables) -> Option<Stored> {
    let mut store = Store::new(&body);
    // The boxes already fitted are numbered straight from the cut's, and let go of before the rest are fitted.
    let fitted = std::mem::take(&mut body.fitted);
    let (mut boxes, mut refused) = (if fitted.is_empty() { 0 } else { store.push_fitted(&fitted) }, 0);
    let (first, cells) = (fitted.len(), body.cells.len());
    drop(fitted);
    let (chunk, target_runs) = run_size(cells - first, rayon::current_num_threads());
    let runs: Vec<(usize, usize)> = (first..cells).step_by(chunk).map(|c| (c, (c + chunk).min(cells))).collect();
    let prog_axes: Vec<u8> = body.programs.iter().map(|p| boxes::active_axes(p)).collect();
    let memo = AxisMemo::new();
    for wave in runs.chunks((wave_cells / chunk).max(1)) {
        let done: Vec<Option<OwnedRun>> = wave_jobs(wave, target_runs)
            .map_init(
                || (tables.lend(), boxes::ShortScratch::default(), HashMap::<u64, u32, MixHash>::default()),
                |(t, short_sc, at), &(c0, c1)| if late.is_late() { None } else { fit_chunk(&body, c0, c1, o, t, &prog_axes, &memo, short_sc, at, late) },
            )
            .collect();
        let mut gathered = done.into_iter().collect::<Option<Vec<_>>>()?;
        // (Numbered in order, on one thread: the store is the same however the runs were shared out.)
        let maps: Vec<Vec<u32>> = gathered.iter().map(|r| store.number(r.items.iter().map(OwnedItem::keyed))).collect();
        gathered.par_iter_mut().zip(&maps).for_each(|(r, map)| {
            for c in &mut r.cells {
                c.program = map[c.program as usize];
            }
            r.items.clear();
        });
        for mut r in gathered {
            (boxes, refused) = (boxes + r.boxes, refused + r.refused);
            store.cells.append(&mut r.cells);
        }
    }
    drop(body);
    Some(Stored { store: store.finish(), cells, boxes, refused })
}
