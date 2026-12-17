use super::brick::B;
use crate::octree::{Cell, Grid};
use ink_core::V3;
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::sync::Arc;

mod region;
mod slab;
#[cfg(test)]
mod tests;
mod triangulate;

pub(super) use region::{Blocks, certify_disc, disc, regions, rim_cell};
pub(super) use slab::flat;

pub type Even<'a> = dyn Fn([I; 3]) -> bool + Sync + 'a;

pub(super) const FLAT_MOST: i64 = 64 * B;

/// Over the slab (grown half a cell across `axis`) the rate along `axis` is never 0 and its faces
/// have opposite signs: the surface is a height field crossing each line along `axis` once.
pub(super) struct Flat {
    pub(super) cell: Cell,
    pub(super) axis: usize,
    pub(super) lo: i64,
    pub(super) hi: i64,
    span: (f64, f64),
    /// The block's sides (grown half a cell), across the axis.
    foot: [I; 2],
    pub(super) plain: bool,
    /// Bent along one direction only: joined only with blocks bent the same way, each triangle bounded apart (`bent_stray`).
    pub(super) bent: bool,
    /// A bent block's straight way where it runs across the grid's axes (`slab::turned`): its foot across `axis`
    /// a unit vector, its rise along `axis` the sheet's slope that way. Its slopes are then read square to it and
    /// along it (less that rise). None: read along the axes across `axis`.
    line: Option<V3>,
    slopes: [I; 2],
    rate: f64,
    way: f64,
    pub(super) tape: Arc<Tape>,
}

/// Whether `c` touches block `q`'s sides across `a`, or its faces along `a` where `open` (a sheet held past them).
pub(super) fn rim(c: Cell, q: Cell, a: usize, open: [bool; 2]) -> bool {
    (0..3).filter(|&k| k != a).any(|k| c.i[k] == q.i[k] || c.i[k] + c.size == q.i[k] + q.size) || open[0] && c.i[a] == q.i[a] || open[1] && c.i[a] + c.size == q.i[a] + q.size
}

/// Block `q`'s faces along its axis a sheet of its slabs passes: held past them (`reach`), each slab owning only its block's cells.
pub(super) fn open(grid: &Grid, flats: &[Flat], slabs: &[u32], q: Cell) -> [bool; 2] {
    let (lo, hi) = (grid.pos(q.i), grid.pos(q.i.map(|x| x + q.size)));
    slabs.iter().map(|&k| &flats[k as usize]).filter(|f| !f.plain).fold([false; 2], |o, f| [o[0] || f.span.0 < lo[f.axis], o[1] || f.span.1 > hi[f.axis]])
}
