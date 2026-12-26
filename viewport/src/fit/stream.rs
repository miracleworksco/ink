//! Bodies fitted a few at a time, each stored and handed over as it is done.

use super::cut::{self, Late, Source};
use super::store::{Item, Store};
use super::tree::{Built, Tables};
use super::{Memo, Options};
use crate::scene::{self, Dump};
use ink_core::hash::MixHash;
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::HashMap;

enum OwnedItem {
    Tree(Built, u64),
    Refused,
}

impl OwnedItem {
    fn keyed(&self) -> (Item<'_>, u64) {
        match self {
            OwnedItem::Tree(b, h) => (Item::Tree(b), *h),
            OwnedItem::Refused => (Item::Refused, 0),
        }
    }
}

/// Boxes, each with the number in `items` of what it is fitted by.
#[derive(Default)]
struct Run {
    items: Vec<OwnedItem>,
    cells: Vec<scene::Cell>,
}

/// The boxes a run is closed at, to be numbered as one.
const RUN: usize = 4096;

/// Fitted boxes in the cut's order, each tree of a run kept once.
#[derive(Default)]
pub(super) struct Fits {
    runs: Vec<Run>,
    now: Run,
    /// Each tree of `now` by its hash.
    at: HashMap<u64, u32, MixHash>,
    refused: Option<u32>,
    /// The cells and the boxes above them that were fitted.
    pub count: usize,
}

impl Fits {
    /// A box fitted by `built` (`hash` its `built_hash`), or refused, `slope` its formula's bound.
    pub fn push(&mut self, lo: [f32; 3], hi: [f32; 3], built: &Built, hash: u64, slope: f32) {
        if built.state == 2 {
            return;
        }
        let program = if built.state == 0 { self.nothing() } else { self.tree(Cow::Borrowed(built), hash) };
        self.now.cells.push(scene::Cell { lo, hi, program, lipschitz: slope });
        self.close(RUN);
    }

    fn nothing(&mut self) -> u32 {
        let items = &mut self.now.items;
        *self.refused.get_or_insert_with(|| {
            items.push(OwnedItem::Refused);
            items.len() as u32 - 1
        })
    }

    fn tree(&mut self, t: Cow<Built>, hash: u64) -> u32 {
        let items = &mut self.now.items;
        let same = |it: &OwnedItem| matches!(it, OwnedItem::Tree(b, h) if *h == hash && Item::Tree(b) == Item::Tree(&t));
        if let Some(&id) = self.at.get(&hash) {
            if same(&items[id as usize]) {
                return id;
            }
            if let Some(k) = items.iter().position(same) {
                return k as u32;
            }
        }
        items.push(OwnedItem::Tree(t.into_owned(), hash));
        let id = items.len() as u32 - 1;
        self.at.entry(hash).or_insert(id);
        id
    }

    /// Ends the run where it has `most` boxes.
    fn close(&mut self, most: usize) {
        if self.now.cells.len() >= most {
            self.runs.push(std::mem::take(&mut self.now));
            self.at.clear();
            self.refused = None;
        }
    }

    pub fn append(&mut self, mut o: Fits) {
        self.count += o.count;
        if !o.runs.is_empty() || o.now.cells.len() * 4 >= RUN {
            self.close(1);
            self.runs.append(&mut o.runs);
            if self.now.cells.is_empty() {
                (self.now, self.at, self.refused) = (o.now, o.at, o.refused);
                return;
            }
        }
        let map: Vec<u32> = (o.now.items.into_iter())
            .map(|it| match it {
                OwnedItem::Refused => self.nothing(),
                OwnedItem::Tree(b, h) => self.tree(Cow::Owned(b), h),
            })
            .collect();
        self.now.cells.extend(o.now.cells.into_iter().map(|c| scene::Cell { program: map[c.program as usize], ..c }));
        self.close(RUN);
    }

    /// Adds each box again where `to` moves it along `axis`; none (false) where one has no place there.
    pub fn mirror(&mut self, axis: usize, to: impl Fn(f32, f32) -> Option<(f32, f32)>) -> bool {
        let of = |r: &Run| -> Option<Vec<scene::Cell>> {
            let place = |c: &scene::Cell| {
                let mut c = *c;
                (c.lo[axis], c.hi[axis]) = to(c.lo[axis], c.hi[axis])?;
                Some(c)
            };
            r.cells.iter().map(place).collect()
        };
        let Some(more) = self.runs.iter().chain([&self.now]).map(of).collect::<Option<Vec<_>>>() else { return false };
        for (r, mut more) in self.runs.iter_mut().chain([&mut self.now]).zip(more) {
            r.cells.append(&mut more);
        }
        self.count *= 2;
        true
    }
}

pub struct Stored {
    pub store: Dump,
    pub cells: usize,
    pub boxes: usize,
    pub refused: usize,
}

/// Fits `n` bodies, each what `body` makes of the number `next` gives (none: no more), and hands
/// each to `done` as it is stored, on the thread that stored it. A few bodies at a time, so every
/// thread is busy through one body's ends that run on one thread, with at most that many bodies'
/// fits in memory (a stand-in's are few: one to a thread).
pub fn fit_each(
    n: usize,
    next: &(dyn Fn() -> Option<usize> + Sync),
    fit: &(dyn Fn(usize) -> Option<Stored> + Sync),
    o: &Options,
    late: &Late,
    done: &(dyn Fn(usize, Stored) + Sync),
) {
    let dropped = std::sync::atomic::AtomicUsize::new(0);
    let threads = rayon::current_num_threads();
    let at_once = if o.rough { threads } else { threads.clamp(2, 6) };
    (0..at_once.min(n)).into_par_iter().for_each(|_| {
        while !late.is_late()
            && let Some(k) = next()
        {
            let Some(s) = fit(k) else { continue };
            let cells = s.cells;
            done(k, s);
            let prev = dropped.fetch_add(cells, std::sync::atomic::Ordering::Relaxed);
            if prev + cells >= 524_288 && dropped.compare_exchange(prev + cells, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed).is_ok() {
                crate::load::release_freed();
            }
        }
    });
    crate::load::release_freed();
}

/// A body fitted in cells `s` wide and stored: none where stopped.
pub fn fit_body(body: &Source, s: f64, o: &Options, late: &Late, memo: &Memo) -> Option<Stored> {
    fit_in(body, s, o, late, &memo.tables)
}

pub(super) fn fit_in(body: &Source, s: f64, o: &Options, late: &Late, tables: &Tables) -> Option<Stored> {
    let mut fits = cut::cut(body, s, o, late, tables)?;
    fits.close(1);
    let mut store = Store::new(body.lo.map(|v| v as f32), body.hi.map(|v| v as f32));
    // (Numbered in order, on one thread: the store is the same however the runs were shared out.)
    let maps: Vec<Vec<u32>> = fits.runs.iter().map(|r| store.number(r.items.iter().map(OwnedItem::keyed))).collect();
    let refused: usize = (fits.runs.par_iter_mut().zip(&maps))
        .map(|(r, map)| {
            let none = r.items.iter().position(|it| matches!(it, OwnedItem::Refused)).map_or(u32::MAX, |k| k as u32);
            let refused = r.cells.iter().filter(|c| c.program == none).count();
            r.cells.iter_mut().for_each(|c| c.program = map[c.program as usize]);
            r.items = Vec::new();
            refused
        })
        .sum();
    for mut r in fits.runs {
        store.cells.append(&mut r.cells);
    }
    let store = store.finish();
    Some(Stored { cells: fits.count, boxes: store.cells.len(), refused, store })
}
