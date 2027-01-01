//! Resumable 4D space-time branch-and-bound proof loop for one `(segment, mover, obstacle)` pair.

use super::body::Work;
use super::pair::{Hit, Outcome, Pair, Verdict};
use super::shortcuts::{Column, LOOKAHEAD_AFTER_EVALS};
use crate::types::Aabb;
use ink_core::interval::I;
use ink_core::v3::{add, scale};
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, Ordering};

/// A space-time cell; the heap yields the earliest start first, newest first among equals.
#[derive(Clone, Copy)]
struct Cell {
    s0: f64,
    s1: f64,
    x: Aabb,
    seq: u64,
}

impl PartialEq for Cell {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Cell {}
impl PartialOrd for Cell {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Cell {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.s0.total_cmp(&self.s0).then(self.seq.cmp(&other.seq))
    }
}

impl<'a> Pair<'a> {
    pub(super) fn prove_with_budget(&self, max_evals: usize, shared_cutoff: Option<&AtomicU64>) -> Outcome {
        self.proof().run(max_evals, shared_cutoff)
    }

    /// The proof of this pair, not yet started; [`Proof::run`] takes it as far as a budget goes.
    pub(super) fn proof(&self) -> Proof<'_, 'a> {
        let mut heap = BinaryHeap::new();
        heap.push(Cell { s0: 0.0, s1: self.seg.length, x: self.root, seq: 0 });
        Proof {
            pair: self,
            heap,
            seq: 0,
            work: Work::default(),
            hit: None,
            local_blocked_at: f64::INFINITY,
            near_block: f64::INFINITY,
            stuck: f64::INFINITY,
            tol_clear: f64::INFINITY,
            paused_at: None,
            looked_ahead: false,
            column: self.tool.then(|| self.column()).flatten(),
            finished: false,
        }
    }
}

/// One pair's branch and bound, resumable: a run that spends its budget leaves its cells where
/// they are, and the next run with a larger budget carries on from them.
pub(super) struct Proof<'p, 'a> {
    pair: &'p Pair<'a>,
    heap: BinaryHeap<Cell>,
    seq: u64,
    work: Work,
    hit: Option<Hit>,
    local_blocked_at: f64,
    /// Earliest travel left unproven: just before a proven block, and with no block to explain
    /// it (a cell at the tolerance).
    near_block: f64,
    stuck: f64,
    tol_clear: f64,
    /// Where the last run's budget ran out.
    paused_at: Option<f64>,
    looked_ahead: bool,
    /// What is left to prove of the column a tool sweeps; none once that cannot settle the pair.
    column: Option<Column>,
    /// Proven for the whole segment, whatever cells are left.
    finished: bool,
}

impl Proof<'_, '_> {
    /// Carry the proof on until `max_evals` evaluations in all (or it is settled), and say where
    /// it stands.
    pub(super) fn run(&mut self, max_evals: usize, shared_cutoff: Option<&AtomicU64>) -> Outcome {
        let pair = self.pair;
        let work = &mut self.work;
        let shared_limit = || shared_cutoff.map_or(f64::INFINITY, |c| f64::from_bits(c.load(Ordering::Relaxed)));
        let publish_hit = |s: f64| {
            if let Some(c) = shared_cutoff {
                let _ = c.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| (s < f64::from_bits(cur)).then_some(s.to_bits()));
            }
        };
        self.paused_at = None;
        let mut asked_column = false;
        while !self.finished
            && let Some(cell) = self.heap.pop()
        {
            let limit = self.local_blocked_at.min(shared_limit());
            if cell.s0 >= limit {
                self.heap.push(cell);
                break;
            }
            // A pair the proof does not settle quickly looks ahead once for a block, so the
            // travel past it is never proven and the travel before it only to its tolerance.
            if !self.looked_ahead && work.n_evals >= LOOKAHEAD_AFTER_EVALS {
                self.looked_ahead = true;
                if let Some(found) = pair.lookahead(limit, max_evals.saturating_sub(work.n_evals), work)
                    && found.s < self.local_blocked_at
                {
                    self.local_blocked_at = found.s;
                    self.hit = Some(found);
                    publish_hit(found.s);
                    if cell.s0 >= self.local_blocked_at {
                        self.heap.push(cell);
                        break;
                    }
                } else if self.hit.is_none()
                    && let Some(strict) = pair.separated(work)
                {
                    // The whole segment is proven: nothing the cells left open matters.
                    (self.stuck, self.near_block) = (f64::INFINITY, f64::INFINITY);
                    self.tol_clear = if strict { f64::INFINITY } else { 0.0 };
                    self.finished = true;
                    break;
                }
            }
            // Half of what this run has left goes to a tool's column, the rest to the cells.
            if self.looked_ahead
                && !asked_column
                && self.hit.is_none()
                && let Some(column) = &mut self.column
            {
                asked_column = true;
                match pair.clear_column(column, max_evals.saturating_sub(work.n_evals) / 2, work) {
                    Some(true) => {
                        // Strictly clear for the whole segment, whatever the cells had come to.
                        (self.stuck, self.near_block, self.tol_clear) = (f64::INFINITY, f64::INFINITY, f64::INFINITY);
                        self.finished = true;
                        break;
                    }
                    Some(false) => self.column = None,
                    None => {}
                }
            }
            if work.n_evals >= max_evals {
                self.paused_at = Some(cell.s0);
                self.heap.push(cell);
                break;
            }
            let s1 = cell.s1.min(limit);
            let (x, short, engulfed) = match pair.assess(I::new(cell.s0, s1), &cell.x, true, work) {
                Verdict::Clear => continue,
                Verdict::ClearByTolerance => {
                    self.tol_clear = self.tol_clear.min(cell.s0);
                    continue;
                }
                Verdict::Open { x, short, engulfed } => (x, short, engulfed),
            };
            if engulfed && let Some(found) = pair.engulfed_hit(&x, cell.s0, work) {
                self.local_blocked_at = cell.s0;
                self.hit = Some(found);
                publish_hit(found.s);
                continue;
            }
            if let Some((w, probe)) = pair.witness(&x, cell.s0, s1, work) {
                let found = pair.earliest(w, cell.s0, probe, work);
                if found.s < self.local_blocked_at {
                    self.local_blocked_at = found.s;
                    self.hit = Some(found);
                    publish_hit(found.s);
                }
            }
            let limit = self.local_blocked_at.min(shared_limit());
            if cell.s0 >= limit {
                continue;
            }
            let s1 = s1.min(limit);
            if self.local_blocked_at - cell.s0 <= pair.tol.travel {
                self.near_block = self.near_block.min(cell.s0);
                continue;
            }
            let s = I::new(cell.s0, s1);
            let Some(axis) = pair.split_axis(s, &x, short, work) else {
                self.stuck = self.stuck.min(cell.s0);
                continue;
            };
            let (mut a, mut b) = (Cell { s0: cell.s0, s1, x, seq: 0 }, Cell { s0: cell.s0, s1, x, seq: 0 });
            if axis == 3 {
                let mid = s.lo + 0.5 * (s.hi - s.lo);
                if !(s.lo < mid && mid < s.hi) {
                    self.stuck = self.stuck.min(cell.s0);
                    continue;
                }
                (a.s1, b.s0) = (mid, mid);
            } else {
                let mid = x.lo[axis] + 0.5 * (x.hi[axis] - x.lo[axis]);
                if !(x.lo[axis] < mid && mid < x.hi[axis]) {
                    self.stuck = self.stuck.min(cell.s0);
                    continue;
                }
                (a.x.hi[axis], b.x.lo[axis]) = (mid, mid);
            }
            // The later or upper half first, so the earlier one is popped first among equals.
            for mut child in [b, a] {
                self.seq += 1;
                child.seq = self.seq;
                self.heap.push(child);
            }
        }

        let unproven = self.stuck.min(self.paused_at.unwrap_or(f64::INFINITY));
        let certified = pair.seg.length.min(self.local_blocked_at.min(shared_limit())).min(self.near_block).min(unproven);
        let hit = self.hit.map(|h| Hit { point: add(pair.search.apply_point(h.point), scale(pair.carry, h.s)), ..h });
        let exhausted = self.paused_at.is_some();
        Outcome { certified, strict_clear: certified.min(self.tol_clear), hit, unresolved: unproven.is_finite(), exhausted, n_evals: work.n_evals }
    }
}
