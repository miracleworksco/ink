use crate::gaps::Gap;
use crate::laminate::Laminate;
use crate::occupancy::Classified;
use crate::octree::Grid;
use crate::tape::Tape;
use ink_core::{V3, grid, interval};
use std::sync::Arc;

mod chords;
mod numbering;
#[cfg(test)]
mod tests;

pub use chords::variation_resolved;
pub(crate) use chords::{
    AIR, MATERIAL, PROPERTY, PROPERTY_ROUNDING, PROPERTY_SHRINK, PROPERTY_STEEP, PROPERTY_UNSEEN, SLAB, THIN, narrow_over, sample_chords, sample_chords_with_grads,
    thin_and_resolved,
};
use numbering::sample_at;
pub(crate) use numbering::{MAX_DEPTH, Numbering, masked, meet_by_an_edge, nearest_piece, number, number_with_barriers, pieces, touch, touching};

/// Samples per axis in a cut cell: K^3 = 64 is one u64 mask and one SIMD batch.
pub(crate) const K: usize = 4;
/// Void stiffness relative to solid (finite cell method), keeping nearly-empty cells' K nonsingular.
pub(crate) const ALPHA: f64 = 1e-6;
pub(crate) const MIN_FRACTION: f64 = 0.03;
pub(crate) const LEND: f64 = 0.5;
pub const VOID_SHARE: f64 = ALPHA * (1.0 - MIN_FRACTION) / MIN_FRACTION;

pub(crate) fn void_stiffness(frac: f64) -> f64 {
    if frac < MIN_FRACTION { VOID_SHARE * frac } else { ALPHA }
}

const _: () = assert!(K * K * K == 64);
pub(crate) const ALL: u64 = u64::MAX;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct SimCell {
    pub(crate) idx: [i64; 3],
    pub(crate) nodes: [u32; 8],
    pub(crate) frac: f64,
    pub(crate) coef: f64,
    /// Index into the cut-cell matrices, or u32::MAX for a full cell.
    pub(crate) cut: u32,
    #[serde(skip)]
    pub(crate) tape: Option<Arc<Tape>>,
    pub(crate) mult: f64,
    pub(crate) nu: f64,
    #[serde(skip)]
    pub(crate) mat: u32,
    pub(crate) material: Option<Box<[f64; 27]>>,
    #[serde(default = "all_samples")]
    pub(crate) mask: u64,
    #[serde(default)]
    pub(crate) level: u8,
    #[serde(default)]
    pub(crate) sub: [u16; 3],
    #[serde(default)]
    pub(crate) lam: Option<Box<Laminate>>,
}

fn all_samples() -> u64 {
    ALL
}

pub(crate) trait Placed {
    fn idx(&self) -> [i64; 3];
    fn level(&self) -> u8;
    fn sub(&self) -> [u16; 3];
    fn mask(&self) -> u64;
    /// What of the material about it a gap holds apart (`gaps`).
    fn gap(&self) -> &Option<Arc<Gap>> {
        &None
    }
}

macro_rules! placed {
    ($($t:ty $(, $gap:ident)?;)*) => {$(
        impl Placed for $t {
            fn idx(&self) -> [i64; 3] { self.idx }
            fn level(&self) -> u8 { self.level }
            fn sub(&self) -> [u16; 3] { self.sub }
            fn mask(&self) -> u64 { self.mask }
            $(fn gap(&self) -> &Option<Arc<Gap>> { &self.$gap })?
        }
    )*};
}
placed!(SimCell; Classified, gap;);

pub(crate) fn place(grid: &Grid, c: &impl Placed) -> (V3, f64) {
    let size = grid.h / (1u64 << c.level()) as f64;
    let lo = grid.pos(c.idx());
    (std::array::from_fn(|a| lo[a] + size * (c.sub()[a] as f64 + 0.5)), size)
}

pub(crate) fn cell_box(ctr: V3, size: f64) -> [interval::I; 3] {
    std::array::from_fn(|a| interval::I::new(ctr[a] - 0.5 * size, ctr[a] + 0.5 * size))
}

pub(crate) fn rounded(p: V3) -> V3 {
    p.map(|v| (v * 1000.0).round() / 1000.0)
}

pub(crate) fn in_cell(cells: &[Classified], dims: [i64; 3], idx: [i64; 3]) -> std::ops::Range<usize> {
    if (0..3).any(|a| idx[a] < 0 || idx[a] >= dims[a]) {
        return 0..0;
    }
    let lin = |i: [i64; 3]| grid::index(i.map(|v| v as usize), dims.map(|v| v as usize));
    let l = lin(idx);
    let a = cells.partition_point(|c| lin(c.idx) < l);
    // Hundreds of refined children can share one parent. Its entries are contiguous.
    let tail = &cells[a..];
    let count = if tail.get(1).is_some_and(|c| c.idx == idx) { tail.partition_point(|c| c.idx == idx) } else { usize::from(tail.first().is_some_and(|c| c.idx == idx)) };
    a..a + count
}

pub(crate) fn lattice(c: &impl Placed, depth: u8) -> ([i64; 3], i64) {
    let side = 1i64 << (depth - c.level());
    (std::array::from_fn(|a| (c.idx()[a] << depth) + c.sub()[a] as i64 * side), side)
}

pub(crate) fn face_neighbours<'a>(cells: &'a [Classified], cell: &Classified, at: impl Fn([i64; 3]) -> std::ops::Range<usize> + 'a) -> impl Iterator<Item = usize> + 'a {
    let (lo, side) = lattice(cell, MAX_DEPTH);
    let hi = lo.map(|v| v + side);
    let parent_side = 1i64 << MAX_DEPTH;
    (0..6).flat_map(move |face| {
        let (axis, upper) = (face / 2, face % 2 == 1);
        let plane = if upper { hi[axis] } else { lo[axis] };
        let mut parent = lo.map(|v| v.div_euclid(parent_side));
        parent[axis] = (if upper { plane } else { plane - 1 }).div_euclid(parent_side);
        at(parent).filter(move |&i| {
            let (nb, size) = lattice(&cells[i], MAX_DEPTH);
            let on_plane = if upper { nb[axis] == plane } else { nb[axis] + size == plane };
            on_plane && (0..3).all(|a| a == axis || (nb[a] < hi[a] && lo[a] < nb[a] + size))
        })
    })
}

fn window(mask: u64, lo: [i64; 3], side: i64, at: [i64; 3], unit: i64) -> u64 {
    let k = K as i64;
    let mut out = 0u64;
    for i in 0..64i64 {
        let p = sample_at(i);
        let s: [i64; 3] = std::array::from_fn(|a| (at[a] + p[a] * unit - lo[a] * k).div_euclid(side));
        if s.iter().all(|&v| (0..k).contains(&v)) && mask >> (s[0] + k * s[1] + k * k * s[2]) & 1 == 1 {
            out |= 1 << i;
        }
    }
    out
}

pub(crate) fn locate<T: Placed>(cells: &[T], range: std::ops::Range<usize>, grid: &Grid, q: V3) -> Option<(usize, V3)> {
    let lo = grid.pos(cells.get(range.start)?.idx());
    let mut levels = [false; MAX_DEPTH as usize + 1];
    for i in range.clone() {
        *levels.get_mut(cells[i].level() as usize)? = true;
    }
    (0..=MAX_DEPTH).filter(|&level| levels[level as usize]).find_map(|level| {
        let size = grid.h / (1u64 << level) as f64;
        let n = 1i64 << level;
        let s0: [i64; 3] = std::array::from_fn(|a| (((q[a] - lo[a]) / size).floor() as i64).clamp(0, n - 1));
        let below: [bool; 3] = std::array::from_fn(|a| s0[a] > 0 && q[a] - lo[a] == size * s0[a] as f64);
        (0..8).filter(|&m: &usize| (0..3).all(|a| m >> a & 1 == 0 || below[a])).find_map(|m| {
            let sub: [u16; 3] = std::array::from_fn(|a| (s0[a] - (m >> a & 1) as i64) as u16);
            let xi: V3 = std::array::from_fn(|a| (q[a] - lo[a] - size * (sub[a] as f64 + 0.5)) * 2.0 / size);
            let mut at = range.clone().filter(|&i| cells[i].level() == level && cells[i].sub() == sub);
            let first = at.next()?;
            let Some(second) = at.next() else { return Some((first, xi)) };
            let pieces = [first, second].into_iter().chain(at);
            let near = nearest_piece(pieces.clone().map(|i| cells[i].mask()), xi.map(|v| v.clamp(-1.0, 1.0)));
            pieces.into_iter().nth(near).map(|i| (i, xi))
        })
    })
}

#[cfg(test)]
pub(crate) fn xorshift(mut state: u64) -> impl FnMut() -> u64 {
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    }
}
