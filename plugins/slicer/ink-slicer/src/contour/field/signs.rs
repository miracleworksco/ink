//! Interval-proven sign cells and per-cell nearest-primitive caches for [`SliceField2D`].

use super::SliceField2D;
use ink_core::eval::eval_interval;
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use std::sync::{Arc, OnceLock};

/// Sign of the slice tape over a whole cell, proven by interval bounds.
pub(super) const UNKNOWN: u8 = 0;
pub(super) const AIR: u8 = 1;
pub(super) const SOLID: u8 = 2;

/// Cells of part of the slice plane where interval bounds of the slice tape prove the sign
/// (`> 0` air, `<= 0` solid) over the whole cell, so [`SliceField2D::is_inside`] answers there
/// without evaluating the SDF. Coarse cells the proof leaves undecided (those the boundary
/// crosses) are refined, on the first query that lands in one, into `FINE x FINE` sub-cells
/// proven the same way, using the tile's narrowed tape.
pub(super) struct SignCells {
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    sign: Vec<u8>,
    /// Per coarse cell: its slot in `fine` when undecided, else `u32::MAX`.
    fine_slot: Vec<u32>,
    /// Per coarse cell: narrowed tile tape index when undecided, else `u32::MAX`.
    tile_idx: Vec<u32>,
    tile_tapes: Vec<Arc<Tape>>,
    fine: Vec<OnceLock<Box<[u8]>>>,
}

impl SignCells {
    /// Coarse cell side (mm), the most coarse cells a grid may hold, and sub-cells per side.
    const CELL_MM: f64 = 1.0;
    const MAX_CELLS: usize = 1 << 20;
    const FINE: usize = 16;

    pub(super) fn build(field: &SliceField2D, lo: [f64; 2], hi: [f64; 2]) -> Self {
        let span = [hi[0] - lo[0], hi[1] - lo[1]];
        let area = span[0].max(0.0) * span[1].max(0.0);
        let cell = Self::CELL_MM
            .max((area / Self::MAX_CELLS as f64).sqrt())
            .max(span[0].max(span[1]) / Self::MAX_CELLS as f64);
        let n = |s: f64| {
            if s.is_finite() && s >= 0.0 {
                (s / cell).ceil() as usize + 1
            } else {
                0
            }
        };
        let (nx, ny) = (n(span[0]), n(span[1]));
        let mut sign = vec![UNKNOWN; nx * ny];
        let mut tile_idx = vec![u32::MAX; nx * ny];
        let mut tile_tapes = Vec::new();
        if nx > 0 && ny > 0 {
            let mut ch = Vec::new();
            mark_coarse(
                field,
                &field.slice_tape,
                None,
                lo,
                cell,
                nx,
                &mut sign,
                &mut tile_idx,
                &mut tile_tapes,
                &mut ch,
                [0, nx],
                [0, ny],
            );
        }
        let mut fine_slot = vec![u32::MAX; nx * ny];
        let mut slots = 0u32;
        for (slot, &s) in fine_slot.iter_mut().zip(&sign) {
            if s == UNKNOWN {
                *slot = slots;
                slots += 1;
            }
        }
        Self {
            lo,
            cell,
            nx,
            ny,
            sign,
            fine_slot,
            tile_idx,
            tile_tapes,
            fine: (0..slots).map(|_| OnceLock::new()).collect(),
        }
    }

    /// The coarse cell holding `p`, if on the grid.
    #[inline]
    pub(super) fn cell_of(&self, p: [f64; 2]) -> Option<usize> {
        let u = ((p[0] - self.lo[0]) / self.cell).floor();
        let v = ((p[1] - self.lo[1]) / self.cell).floor();
        (u >= 0.0 && v >= 0.0 && (u as usize) < self.nx && (v as usize) < self.ny)
            .then(|| v as usize * self.nx + u as usize)
    }

    /// Narrowed tile tape covering `p`, if `p` falls in an undecided coarse cell.
    #[inline]
    pub(super) fn tape_at(&self, p: [f64; 2]) -> Option<&Tape> {
        let k = self.cell_of(p)?;
        let ti = self.tile_idx[k];
        (ti != u32::MAX).then(|| self.tile_tapes[ti as usize].as_ref())
    }

    /// The proven sign at `p`, refining its coarse cell on first use.
    #[inline]
    pub(super) fn sign(&self, field: &SliceField2D, p: [f64; 2]) -> u8 {
        let Some(k) = self.cell_of(p) else {
            return UNKNOWN;
        };
        if self.sign[k] != UNKNOWN {
            return self.sign[k];
        }
        let (u, v) = (k % self.nx, k / self.nx);
        let f = Self::FINE;
        let fcell = self.cell / f as f64;
        let clo = [
            self.lo[0] + u as f64 * self.cell,
            self.lo[1] + v as f64 * self.cell,
        ];
        let tile_tape: &Tape = if self.tile_idx[k] != u32::MAX {
            &self.tile_tapes[self.tile_idx[k] as usize]
        } else {
            &field.slice_tape
        };
        let sub = self.fine[self.fine_slot[k] as usize].get_or_init(|| {
            let mut s = vec![UNKNOWN; f * f];
            mark_fine(field, tile_tape, clo, fcell, f, &mut s, [0, f], [0, f]);
            s.into_boxed_slice()
        });
        // A point that rounds into this coarse cell lies within the padding of the sub-cell
        // it is clamped to.
        let fi = (((p[0] - clo[0]) / fcell).floor().max(0.0) as usize).min(f - 1);
        let fj = (((p[1] - clo[1]) / fcell).floor().max(0.0) as usize).min(f - 1);
        sub[fj * f + fi]
    }
}

#[allow(clippy::too_many_arguments)]
fn mark_coarse(
    field: &SliceField2D,
    tape: &Arc<Tape>,
    tile_id: Option<u32>,
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    sign: &mut [u8],
    tile_idx: &mut [u32],
    tile_tapes: &mut Vec<Arc<Tape>>,
    ch: &mut Vec<u8>,
    [i0, i1]: [usize; 2],
    [j0, j1]: [usize; 2],
) {
    let pad = 1e-6 * cell;
    let x = [
        lo[0] + i0 as f64 * cell - pad - field.bed_offset[0],
        lo[0] + i1 as f64 * cell + pad - field.bed_offset[0],
    ];
    let y = [
        lo[1] + j0 as f64 * cell - pad - field.bed_offset[1],
        lo[1] + j1 as f64 * cell + pad - field.bed_offset[1],
    ];
    let z = field.z_bed - field.bed_offset[2];
    let b = [I::new(x[0], x[1]), I::new(y[0], y[1]), I::new(z, z)];
    let span = (i1 - i0).max(j1 - j0);
    let do_narrow = span >= 4 && tape.len() > 64;
    let bound = if do_narrow {
        ch.clear();
        ch.resize(tape.len(), BOTH);
        eval_interval(tape, &field.ctx, b, Some(ch))
    } else {
        eval_interval(tape, &field.ctx, b, None)
    };
    let proven = if bound.lo > 0.0 {
        AIR
    } else if bound.hi <= 0.0 {
        SOLID
    } else {
        UNKNOWN
    };
    if proven != UNKNOWN {
        for j in j0..j1 {
            sign[j * nx + i0..j * nx + i1].fill(proven);
        }
        return;
    }
    let narrowed_holder: Option<Arc<Tape>>;
    let active_tape: &Arc<Tape>;
    let mut active_tile_id = tile_id;
    if do_narrow {
        narrowed_holder = Some(tape.narrowed(ch));
        active_tape = narrowed_holder.as_ref().unwrap();
        active_tile_id = None;
    } else {
        active_tape = tape;
    }
    if span <= 1 {
        let id = match active_tile_id {
            Some(id) => id,
            None => {
                let id = tile_tapes.len() as u32;
                tile_tapes.push(active_tape.clone());
                id
            }
        };
        tile_idx[j0 * nx + i0] = id;
        return;
    }
    if span <= 4 && active_tile_id.is_none() {
        let id = tile_tapes.len() as u32;
        tile_tapes.push(active_tape.clone());
        active_tile_id = Some(id);
    }
    if i1 - i0 >= j1 - j0 && i1 - i0 > 1 {
        let m = (i0 + i1) / 2;
        mark_coarse(
            field,
            active_tape,
            active_tile_id,
            lo,
            cell,
            nx,
            sign,
            tile_idx,
            tile_tapes,
            ch,
            [i0, m],
            [j0, j1],
        );
        mark_coarse(
            field,
            active_tape,
            active_tile_id,
            lo,
            cell,
            nx,
            sign,
            tile_idx,
            tile_tapes,
            ch,
            [m, i1],
            [j0, j1],
        );
    } else {
        let m = (j0 + j1) / 2;
        mark_coarse(
            field,
            active_tape,
            active_tile_id,
            lo,
            cell,
            nx,
            sign,
            tile_idx,
            tile_tapes,
            ch,
            [i0, i1],
            [j0, m],
        );
        mark_coarse(
            field,
            active_tape,
            active_tile_id,
            lo,
            cell,
            nx,
            sign,
            tile_idx,
            tile_tapes,
            ch,
            [i0, i1],
            [m, j1],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn mark_fine(
    field: &SliceField2D,
    tape: &Tape,
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    sign: &mut [u8],
    [i0, i1]: [usize; 2],
    [j0, j1]: [usize; 2],
) {
    let pad = 1e-6 * cell;
    let x = [
        lo[0] + i0 as f64 * cell - pad - field.bed_offset[0],
        lo[0] + i1 as f64 * cell + pad - field.bed_offset[0],
    ];
    let y = [
        lo[1] + j0 as f64 * cell - pad - field.bed_offset[1],
        lo[1] + j1 as f64 * cell + pad - field.bed_offset[1],
    ];
    let z = field.z_bed - field.bed_offset[2];
    let b = [I::new(x[0], x[1]), I::new(y[0], y[1]), I::new(z, z)];
    let bound = eval_interval(tape, &field.ctx, b, None);
    let proven = if bound.lo > 0.0 {
        AIR
    } else if bound.hi <= 0.0 {
        SOLID
    } else {
        UNKNOWN
    };
    if proven != UNKNOWN {
        for j in j0..j1 {
            sign[j * nx + i0..j * nx + i1].fill(proven);
        }
    } else if i1 - i0 >= j1 - j0 && i1 - i0 > 1 {
        let m = (i0 + i1) / 2;
        mark_fine(field, tape, lo, cell, nx, sign, [i0, m], [j0, j1]);
        mark_fine(field, tape, lo, cell, nx, sign, [m, i1], [j0, j1]);
    } else if j1 - j0 > 1 {
        let m = (j0 + j1) / 2;
        mark_fine(field, tape, lo, cell, nx, sign, [i0, i1], [j0, m]);
        mark_fine(field, tape, lo, cell, nx, sign, [i0, i1], [m, j1]);
    }
}
