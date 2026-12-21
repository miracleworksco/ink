//! Material thinner than a cell's sample spacing that the samples miss, and what it joins.

use crate::eval::{Ctx, eval_interval};
use crate::tape::Tape;
use ink_core::{V3, interval};
use std::sync::Arc;

pub(super) use ink_core::hash::FxMap;

mod follow;
mod found;
mod joins;
mod missed;
mod near;
#[cfg(test)]
mod tests;
mod walk;

pub(crate) use follow::Follow;
pub(crate) use found::{Found, material_at, material_found};
#[cfg(test)]
pub(crate) use joins::joins;
pub(crate) use joins::{changes_connection, joins_with};
#[cfg(test)]
pub(crate) use missed::missed_in_cell;
pub(crate) use missed::{Missed, missed_in_cell_with_monotone};
pub(crate) use near::Planes;
pub(crate) use walk::convex_below;

pub(crate) struct Lattice<'a> {
    pub o: V3,
    pub s: f64,
    pub cell: &'a (dyn Fn([i64; 3]) -> u64 + Sync),
    pub shape: &'a Arc<Tape>,
    pub local: Option<&'a crate::octree::Local<'a>>,
    pub planes: Planes,
}

impl Lattice<'_> {
    fn centre(&self, k: [i64; 3]) -> V3 {
        std::array::from_fn(|a| self.o[a] + (k[a] as f64 + 0.5) * self.s)
    }
    pub(super) fn narrow_tape(&self, base: &Arc<Tape>, ctx: &Ctx, b: &[interval::I; 3], thresh: usize) -> Option<Arc<Tape>> {
        if base.len() <= thresh || !b.iter().all(|i| i.lo.is_finite() && i.hi.is_finite()) {
            return None;
        }
        thread_local! {
            static CH: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
        }
        let mut ch = CH.try_with(std::cell::Cell::take).unwrap_or_default();
        ch.clear();
        ch.resize(base.len(), ink_core::tape::BOTH);
        eval_interval(base, ctx, *b, Some(&mut ch));
        let t = base.narrowed(&ch);
        if ch.capacity() <= 65536 {
            let _ = CH.try_with(|c| c.set(ch));
        }
        Some(t)
    }
    pub(super) fn narrow_from(&self, base: &Arc<Tape>, ctx: &Ctx, b: &[interval::I; 3], thresh: usize) -> Arc<Tape> {
        self.narrow_tape(base, ctx, b, thresh).unwrap_or_else(|| base.clone())
    }
    fn tape_over_thresh(&self, ctx: &Ctx, b: &[interval::I; 3], thresh: usize) -> Arc<Tape> {
        let base = self.local.map_or_else(|| self.shape.clone(), |l| l.tape_over(b));
        self.narrow_from(&base, ctx, b, thresh)
    }
    fn tape_over(&self, ctx: &Ctx, b: &[interval::I; 3]) -> Arc<Tape> {
        self.tape_over_thresh(ctx, b, 32)
    }
    fn tape_around(&self, ctx: &Ctx, c: V3, r: f64) -> Arc<Tape> {
        self.tape_over(ctx, &c.map(|v| interval::I::new(v - r, v + r)))
    }
}
