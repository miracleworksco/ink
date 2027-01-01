//! Interval lower-bound mipmaps and focused tapes on regular SDF grids.

use super::{printed_height_bound, sanitize_lb};
use crate::sdf::SdfField;
use ink_core::tape::Tape;
use ink_kernel::query::focus;
use rayon::prelude::*;
use std::sync::Arc;

/// Exact grid edge coordinate used identically at build time and query time so IEEE-754 rounding
/// can be checked explicitly before trusting any cell enclosure.
#[inline]
fn cell_edge(origin: f64, cell: f64, idx: usize) -> f64 {
    origin + idx as f64 * cell
}

/// 3D min-mipmap of interval-certified SDF lower bounds over `[origin, hi]`.
#[derive(Clone, Debug)]
pub(super) struct MinGridPyramid {
    pub(super) origin: [f64; 3],
    pub(super) hi: [f64; 3],
    cell: f64,
    n0: [usize; 3],
    /// Mip levels: level 0 has dims `n0`, level `l` has dims `ceil(n_{l-1} / 2)`.
    levels: Vec<([usize; 3], Vec<f64>)>,
}

impl MinGridPyramid {
    pub(super) fn build(
        sdf: &SdfField,
        lo: [f64; 3],
        hi: [f64; 3],
        max_printed_z: f64,
    ) -> Option<Self> {
        let (cell, n0) = grid_shape(lo, hi, 8192.0, 1.5, 16_384, 1.15)?;
        let grid_hi = std::array::from_fn(|a| cell_edge(lo[a], cell, n0[a]));
        let total = n0[0] * n0[1] * n0[2];
        let [nx, ny, _nz] = n0;
        let nxy = nx * ny;

        // Evaluate level 0 in parallel only when large enough to amortize rayon overhead.
        let eval_cell = |idx: usize| -> f64 {
            let (clo, chi) = cell_bounds(lo, cell, nx, nxy, idx);
            let z_lb = printed_height_bound(clo[2], max_printed_z);
            sanitize_lb(sdf.eval_interval_box(clo, chi).lo).max(z_lb)
        };
        let level0: Vec<f64> = if total >= 512 {
            (0..total).into_par_iter().map(eval_cell).collect()
        } else {
            (0..total).map(eval_cell).collect()
        };

        let mut levels = vec![(n0, level0)];
        loop {
            let (prev_n, prev) = levels.last().unwrap();
            if prev_n[0] <= 1 && prev_n[1] <= 1 && prev_n[2] <= 1 {
                break;
            }
            let next_n = [
                prev_n[0].div_ceil(2),
                prev_n[1].div_ceil(2),
                prev_n[2].div_ceil(2),
            ];
            let mut next = vec![f64::INFINITY; next_n[0] * next_n[1] * next_n[2]];
            let [pnx, pny, pnz] = *prev_n;
            let [nnx, nny, nnz] = next_n;
            for iz in 0..nnz {
                let z0 = iz * 2;
                let z1 = (z0 + 1).min(pnz - 1);
                for iy in 0..nny {
                    let y0 = iy * 2;
                    let y1 = (y0 + 1).min(pny - 1);
                    for ix in 0..nnx {
                        let x0 = ix * 2;
                        let x1 = (x0 + 1).min(pnx - 1);
                        let mut m = f64::INFINITY;
                        for z in z0..=z1 {
                            for y in y0..=y1 {
                                let row = (z * pny + y) * pnx;
                                for x in x0..=x1 {
                                    m = m.min(prev[row + x]);
                                }
                            }
                        }
                        next[(iz * nny + iy) * nnx + ix] = m;
                    }
                }
            }
            levels.push((next_n, next));
        }

        Some(Self {
            origin: lo,
            hi: grid_hi,
            cell,
            n0,
            levels,
        })
    }

    /// Sound lower bound over `[lo, hi]`, which MUST lie inside `[self.origin, self.hi]`.
    /// Returns `None` if IEEE-754 edge verification cannot prove complete coverage.
    #[inline]
    pub(super) fn query_inside(&self, lo: [f64; 3], hi: [f64; 3]) -> Option<f64> {
        let mut max_span_cells = 0.0f64;
        for a in 0..3 {
            max_span_cells = max_span_cells.max((hi[a] - lo[a]) / self.cell);
        }
        // Pick the coarsest mip level whose cells are at most ~half the query span so we visit
        // at most ~3x3x3 = 27 cells (typically 1..8) while keeping the bound tight.
        let mut lvl = 0usize;
        let mut scale = 1.0f64;
        while lvl + 1 < self.levels.len() && max_span_cells > 2.5 * scale {
            lvl += 1;
            scale *= 2.0;
        }
        let (dims, data) = &self.levels[lvl];
        let step = self.cell * scale;
        let mut i0 = [0usize; 3];
        let mut i1 = [0usize; 3];
        for a in 0..3 {
            let n_lvl = dims[a];
            let mut a0 = (((lo[a] - self.origin[a]) / step).floor() as isize)
                .clamp(0, n_lvl as isize - 1) as usize;
            while a0 > 0 && cell_edge(self.origin[a], self.cell, a0 << lvl) > lo[a] {
                a0 -= 1;
            }
            if cell_edge(self.origin[a], self.cell, a0 << lvl) > lo[a] {
                return None;
            }
            let mut a1 = (((hi[a] - self.origin[a]) / step).floor() as isize)
                .clamp(0, n_lvl as isize - 1) as usize;
            while a1 + 1 < n_lvl
                && cell_edge(self.origin[a], self.cell, ((a1 + 1) << lvl).min(self.n0[a])) < hi[a]
            {
                a1 += 1;
            }
            if cell_edge(self.origin[a], self.cell, ((a1 + 1) << lvl).min(self.n0[a])) < hi[a] {
                return None;
            }
            i0[a] = a0;
            i1[a] = a1;
        }
        let [nx, ny, _] = *dims;
        let mut best = f64::INFINITY;
        for iz in i0[2]..=i1[2] {
            for iy in i0[1]..=i1[1] {
                let row = (iz * ny + iy) * nx;
                for ix in i0[0]..=i1[0] {
                    let v = data[row + ix];
                    best = best.min(v);
                }
            }
        }
        Some(best)
    }
}

/// Coarse 3D grid of narrowed (`focus`ed) tapes for complex CSG SDFs.
#[derive(Clone)]
pub(super) struct FocusedTiles {
    origin: [f64; 3],
    hi: [f64; 3],
    cell: f64,
    dims: [usize; 3],
    /// `Some(tape)` when `focus` pruned the tape by at least 20%.
    tapes: Vec<Option<Arc<Tape>>>,
}

impl FocusedTiles {
    pub(super) fn build(sdf: &SdfField, lo: [f64; 3], hi: [f64; 3]) -> Option<Self> {
        let full_len = sdf.tape().len();
        if full_len <= 40 {
            return None;
        }
        let (cell, dims) = grid_shape(lo, hi, 256.0, 6.0, 512, 1.2)?;
        let grid_hi = std::array::from_fn(|a| cell_edge(lo[a], cell, dims[a]));
        let [nx, ny, nz] = dims;
        let nxy = nx * ny;
        let total = nxy * nz;
        let tape = sdf.tape();
        let ctx = sdf.ctx();
        let tapes: Vec<Option<Arc<Tape>>> = (0..total)
            .into_par_iter()
            .map(|idx| {
                let (clo, chi) = cell_bounds(lo, cell, nx, nxy, idx);
                // Round outward in model coordinates so `to_model(p)` for any `p` in `[clo, chi]`
                // is guaranteed inside `[mlo, mhi]` even under IEEE-754 subtraction rounding.
                let mlo = sdf.to_model(clo).map(f64::next_down);
                let mhi = sdf.to_model(chi).map(f64::next_up);
                let focused = focus(tape, ctx, mlo, mhi);
                (focused.len() * 5 < full_len * 4).then_some(focused)
            })
            .collect();
        if tapes.iter().all(Option::is_none) {
            return None;
        }
        Some(Self {
            origin: lo,
            hi: grid_hi,
            cell,
            dims,
            tapes,
        })
    }

    #[inline]
    pub(super) fn tile_for_box(&self, lo: [f64; 3], hi: [f64; 3]) -> Option<&Arc<Tape>> {
        let mut idx = [0usize; 3];
        for a in 0..3 {
            if lo[a] < self.origin[a] || hi[a] > self.hi[a] {
                return None;
            }
            let i = ((lo[a] - self.origin[a]) / self.cell).floor() as isize;
            if i < 0 || i >= self.dims[a] as isize {
                return None;
            }
            let iu = i as usize;
            // Verify exact IEEE-754 containment inside this single tile.
            if cell_edge(self.origin[a], self.cell, iu) > lo[a]
                || cell_edge(self.origin[a], self.cell, iu + 1) < hi[a]
            {
                return None;
            }
            idx[a] = iu;
        }
        let flat = (idx[2] * self.dims[1] + idx[1]) * self.dims[0] + idx[0];
        self.tapes[flat].as_ref()
    }
}

fn grid_shape(
    lo: [f64; 3],
    hi: [f64; 3],
    target_cells: f64,
    min_cell: f64,
    max_cells: usize,
    growth: f64,
) -> Option<(f64, [usize; 3])> {
    let span = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    if span.iter().any(|&s| !s.is_finite() || s <= 0.0) {
        return None;
    }
    let vol = span[0] * span[1] * span[2];
    let mut cell = (vol / target_cells).cbrt().max(min_cell);
    loop {
        let dims = span.map(|s| ((s / cell).ceil() as usize).max(1));
        if dims[0].saturating_mul(dims[1]).saturating_mul(dims[2]) <= max_cells {
            return Some((cell, dims));
        }
        cell *= growth;
    }
}

fn cell_bounds(lo: [f64; 3], cell: f64, nx: usize, nxy: usize, idx: usize) -> ([f64; 3], [f64; 3]) {
    let iz = idx / nxy;
    let rem = idx % nxy;
    let iy = rem / nx;
    let ix = rem % nx;
    let axes = [ix, iy, iz];
    (
        std::array::from_fn(|a| cell_edge(lo[a], cell, axes[a])),
        std::array::from_fn(|a| cell_edge(lo[a], cell, axes[a] + 1)),
    )
}
