//! Per-layer Z-focused SDF slice with an interval-proven 2D sign/tile grid for fast,
//! 100%-sound independent geometric verification.

use crate::sdf::SdfField;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad, eval_point};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use std::sync::Arc;

const SIGN_UNKNOWN: u8 = 0;
const SIGN_AIR: u8 = 1;
const SIGN_SOLID: u8 = 2;

/// Common exact 2D slice evaluation interface shared by [`SliceVerifyField`] and
/// box-narrowed [`LocalSlice`] views.
pub(in crate::verify) trait SliceEval {
    fn eval(&self, p: [f64; 2]) -> f64;
    fn eval_interval_xy(&self, lo: [f64; 2], hi: [f64; 2]) -> I;
    fn box_is_solid(&self, lo: [f64; 2], hi: [f64; 2]) -> bool;
    fn lip_xy(&self) -> f64;
}

enum LocalTape<'a> {
    Borrowed(&'a Tape),
    Owned(Arc<Tape>),
}

impl LocalTape<'_> {
    #[inline]
    fn as_tape(&self) -> &Tape {
        match self {
            Self::Borrowed(t) => t,
            Self::Owned(t) => t,
        }
    }
}

/// Tape narrowed once to a local XY box `[lo, hi]` on the slice plane (e.g. a hole probe's
/// `±probe_r` neighborhood). Every point and sub-box strictly inside `[lo, hi]` evaluates
/// bit-for-bit identically to [`SliceVerifyField`] without tile-boundary fallback to the full
/// slice tape.
pub(in crate::verify) struct LocalSlice<'a> {
    slice: &'a SliceVerifyField<'a>,
    tape: LocalTape<'a>,
}

impl SliceEval for SliceVerifyField<'_> {
    #[inline]
    fn eval(&self, p: [f64; 2]) -> f64 {
        SliceVerifyField::eval(self, p)
    }

    #[inline]
    fn eval_interval_xy(&self, lo: [f64; 2], hi: [f64; 2]) -> I {
        SliceVerifyField::eval_interval_xy(self, lo, hi)
    }

    #[inline]
    fn box_is_solid(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        SliceVerifyField::box_is_solid(self, lo, hi)
    }

    #[inline]
    fn lip_xy(&self) -> f64 {
        self.lip_xy
    }
}

impl SliceEval for LocalSlice<'_> {
    #[inline]
    fn eval(&self, p: [f64; 2]) -> f64 {
        let pm = [
            p[0] - self.slice.off[0],
            p[1] - self.slice.off[1],
            self.slice.z_model,
        ];
        eval_point(self.tape.as_tape(), self.slice.placed.ctx(), pm)
    }

    #[inline]
    fn eval_interval_xy(&self, lo: [f64; 2], hi: [f64; 2]) -> I {
        let box_i = [
            I::new(lo[0] - self.slice.off[0], hi[0] - self.slice.off[0]),
            I::new(lo[1] - self.slice.off[1], hi[1] - self.slice.off[1]),
            I::point(self.slice.z_model),
        ];
        eval_interval(self.tape.as_tape(), self.slice.placed.ctx(), box_i, None)
    }

    #[inline]
    fn box_is_solid(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        self.slice.box_is_solid(lo, hi)
    }

    #[inline]
    fn lip_xy(&self) -> f64 {
        self.slice.lip_xy
    }
}

/// Exact Z-slice view of `placed` at height `z_bed`, combining:
/// - a Z-focused tape (`focus_slice`) pruning all CSG branches dead at `z_bed`,
/// - a sound 2D horizontal Lipschitz bound `lip_xy` on the slice plane, and
/// - a coarse 2D interval-proven sign grid (`SIGN_AIR` / `SIGN_SOLID` / `SIGN_UNKNOWN`)
///   carrying per-tile narrowed tapes (`tile_tapes`) on boundary tiles.
pub(in crate::verify) struct SliceVerifyField<'a> {
    pub(in crate::verify) placed: &'a SdfField,
    pub(in crate::verify) z_bed: f64,
    z_model: f64,
    off: V3,
    box_lo: [f64; 2],
    box_hi: [f64; 2],
    tape: Arc<Tape>,
    pub(in crate::verify) lip_xy: f64,
    grid_lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    signs: Vec<u8>,
    tile_idx: Vec<u32>,
    tile_tapes: Vec<Arc<Tape>>,
}

impl<'a> SliceVerifyField<'a> {
    const FOCUS_PAD_MM: f64 = 5.0;
    const CELL_MM: f64 = 2.0;
    const MAX_CELLS: usize = 1 << 16;

    pub(in crate::verify) fn new(placed: &'a SdfField, z_bed: f64) -> Self {
        let off = placed.bed_offset();
        let z_model = z_bed - off[2];
        let (blo, bhi) = placed.bed_bounds();
        let box_lo = [blo[0] - Self::FOCUS_PAD_MM, blo[1] - Self::FOCUS_PAD_MM];
        let box_hi = [bhi[0] + Self::FOCUS_PAD_MM, bhi[1] + Self::FOCUS_PAD_MM];
        let tape = placed.focus_slice(z_bed, Self::FOCUS_PAD_MM);

        let g = eval_interval_grad(
            &tape,
            placed.ctx(),
            [
                I::new(box_lo[0] - off[0], box_hi[0] - off[0]),
                I::new(box_lo[1] - off[1], box_hi[1] - off[1]),
                I::point(z_model),
            ],
        );
        let gx = g.d[0].lo.abs().max(g.d[0].hi.abs());
        let gy = g.d[1].lo.abs().max(g.d[1].hi.abs());
        let l_xy = gx.hypot(gy);
        let lip_xy = if l_xy.is_finite() {
            l_xy.min(placed.lipschitz())
        } else {
            placed.lipschitz()
        };

        let grid_lo = [blo[0] - 1.0, blo[1] - 1.0];
        let span = [
            (bhi[0] - blo[0] + 2.0).max(0.0),
            (bhi[1] - blo[1] + 2.0).max(0.0),
        ];
        let area = span[0] * span[1];
        let cell = Self::CELL_MM
            .max((area / Self::MAX_CELLS as f64).sqrt())
            .max(span[0].max(span[1]) / Self::MAX_CELLS as f64);
        let nx = if span[0].is_finite() {
            (span[0] / cell).ceil() as usize + 1
        } else {
            0
        };
        let ny = if span[1].is_finite() {
            (span[1] / cell).ceil() as usize + 1
        } else {
            0
        };
        let mut signs = vec![SIGN_UNKNOWN; nx * ny];
        let mut tile_idx = vec![u32::MAX; nx * ny];
        let mut tile_tapes = Vec::new();
        if nx > 0 && ny > 0 {
            let mut builder = TileBuilder {
                ctx: placed.ctx(),
                off,
                z_model,
                grid_lo,
                cell,
                nx,
                signs: &mut signs,
                tile_idx: &mut tile_idx,
                tile_tapes: &mut tile_tapes,
                ch: Vec::new(),
            };
            builder.fill(&tape, None, [0, nx], [0, ny]);
        }

        Self {
            placed,
            z_bed,
            z_model,
            off,
            box_lo,
            box_hi,
            tape,
            lip_xy,
            grid_lo,
            cell,
            nx,
            ny,
            signs,
            tile_idx,
            tile_tapes,
        }
    }

    #[inline]
    fn cell_of(&self, p: [f64; 2]) -> Option<usize> {
        let u = ((p[0] - self.grid_lo[0]) / self.cell).floor();
        let v = ((p[1] - self.grid_lo[1]) / self.cell).floor();
        (u >= 0.0 && v >= 0.0 && (u as usize) < self.nx && (v as usize) < self.ny)
            .then(|| v as usize * self.nx + u as usize)
    }

    #[inline]
    pub(in crate::verify) fn eval(&self, p: [f64; 2]) -> f64 {
        let pm = [p[0] - self.off[0], p[1] - self.off[1], self.z_model];
        if let Some(k) = self.cell_of(p) {
            let ti = self.tile_idx[k];
            if ti != u32::MAX {
                return eval_point(&self.tile_tapes[ti as usize], self.placed.ctx(), pm);
            }
        }
        if p[0] >= self.box_lo[0]
            && p[0] <= self.box_hi[0]
            && p[1] >= self.box_lo[1]
            && p[1] <= self.box_hi[1]
        {
            eval_point(&self.tape, self.placed.ctx(), pm)
        } else {
            self.placed.eval([p[0], p[1], self.z_bed])
        }
    }

    #[inline]
    pub(in crate::verify) fn eval_interval_xy(&self, lo: [f64; 2], hi: [f64; 2]) -> I {
        let box_i = [
            I::new(lo[0] - self.off[0], hi[0] - self.off[0]),
            I::new(lo[1] - self.off[1], hi[1] - self.off[1]),
            I::point(self.z_model),
        ];
        if let (Some(k0), Some(k1)) = (self.cell_of(lo), self.cell_of(hi)) {
            let t0 = self.tile_idx[k0];
            if t0 != u32::MAX && t0 == self.tile_idx[k1] {
                return eval_interval(
                    &self.tile_tapes[t0 as usize],
                    self.placed.ctx(),
                    box_i,
                    None,
                );
            }
        }
        if lo[0] >= self.box_lo[0]
            && hi[0] <= self.box_hi[0]
            && lo[1] >= self.box_lo[1]
            && hi[1] <= self.box_hi[1]
        {
            eval_interval(&self.tape, self.placed.ctx(), box_i, None)
        } else {
            self.placed
                .eval_interval_box([lo[0], lo[1], self.z_bed], [hi[0], hi[1], self.z_bed])
        }
    }

    /// Narrow the slice tape once to a local XY box `[lo, hi]` for multi-ray queries that stay
    /// inside `[lo, hi]`.
    pub(in crate::verify) fn narrow_box(&'a self, lo: [f64; 2], hi: [f64; 2]) -> LocalSlice<'a> {
        let base: &Arc<Tape> = if let (Some(k0), Some(k1)) = (self.cell_of(lo), self.cell_of(hi)) {
            let t0 = self.tile_idx[k0];
            if t0 != u32::MAX && t0 == self.tile_idx[k1] {
                &self.tile_tapes[t0 as usize]
            } else if lo[0] >= self.box_lo[0]
                && hi[0] <= self.box_hi[0]
                && lo[1] >= self.box_lo[1]
                && hi[1] <= self.box_hi[1]
            {
                &self.tape
            } else {
                self.placed.tape()
            }
        } else if lo[0] >= self.box_lo[0]
            && hi[0] <= self.box_hi[0]
            && lo[1] >= self.box_lo[1]
            && hi[1] <= self.box_hi[1]
        {
            &self.tape
        } else {
            self.placed.tape()
        };
        let tape = if base.len() > 24 {
            let box_i = [
                I::new(lo[0] - self.off[0], hi[0] - self.off[0]),
                I::new(lo[1] - self.off[1], hi[1] - self.off[1]),
                I::point(self.z_model),
            ];
            let mut ch = vec![BOTH; base.len()];
            let _ = eval_interval(base, self.placed.ctx(), box_i, Some(&mut ch));
            LocalTape::Owned(base.narrowed(&ch))
        } else {
            LocalTape::Borrowed(base)
        };
        LocalSlice { slice: self, tape }
    }

    #[inline]
    pub(in crate::verify) fn point_is_solid(&self, p: [f64; 2]) -> bool {
        if let Some(k) = self.cell_of(p) {
            match self.signs[k] {
                SIGN_SOLID => return true,
                SIGN_AIR => return false,
                _ => {}
            }
        }
        self.eval(p) <= 0.0
    }

    /// True only when interval arithmetic proves `f(x, y, z_bed) <= 0.0` everywhere in `[lo, hi]`.
    #[inline]
    pub(in crate::verify) fn box_is_solid(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        self.box_all_sign(lo, hi, SIGN_SOLID)
    }

    /// True only when interval arithmetic proves `f(x, y, z_bed) > 0.0` everywhere in `[lo, hi]`.
    #[inline]
    pub(in crate::verify) fn box_is_air(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        self.box_all_sign(lo, hi, SIGN_AIR)
    }

    #[inline]
    fn box_all_sign(&self, lo: [f64; 2], hi: [f64; 2], wanted: u8) -> bool {
        if self.nx == 0 || self.ny == 0 {
            return false;
        }
        let i0 = ((lo[0] - self.grid_lo[0]) / self.cell).floor() as isize;
        let i1 = ((hi[0] - self.grid_lo[0]) / self.cell).floor() as isize;
        let j0 = ((lo[1] - self.grid_lo[1]) / self.cell).floor() as isize;
        let j1 = ((hi[1] - self.grid_lo[1]) / self.cell).floor() as isize;
        if i0 < 0 || j0 < 0 || i1 >= self.nx as isize || j1 >= self.ny as isize {
            return false;
        }
        for j in j0 as usize..=j1 as usize {
            let row = j * self.nx;
            for i in i0 as usize..=i1 as usize {
                if self.signs[row + i] != wanted {
                    return false;
                }
            }
        }
        true
    }
}

struct TileBuilder<'a> {
    ctx: &'a Ctx,
    off: V3,
    z_model: f64,
    grid_lo: [f64; 2],
    cell: f64,
    nx: usize,
    signs: &'a mut [u8],
    tile_idx: &'a mut [u32],
    tile_tapes: &'a mut Vec<Arc<Tape>>,
    ch: Vec<u8>,
}

impl TileBuilder<'_> {
    fn fill(
        &mut self,
        tape: &Arc<Tape>,
        tile_id: Option<u32>,
        [i0, i1]: [usize; 2],
        [j0, j1]: [usize; 2],
    ) {
        let pad = 1e-5 * self.cell;
        let x_iv = I::new(
            self.grid_lo[0] + i0 as f64 * self.cell - pad - self.off[0],
            self.grid_lo[0] + i1 as f64 * self.cell + pad - self.off[0],
        );
        let y_iv = I::new(
            self.grid_lo[1] + j0 as f64 * self.cell - pad - self.off[1],
            self.grid_lo[1] + j1 as f64 * self.cell + pad - self.off[1],
        );
        let span = (i1 - i0).max(j1 - j0);
        let box_i = [x_iv, y_iv, I::point(self.z_model)];
        let do_narrow = span >= 2 && tape.len() > 48;
        let iv = if do_narrow {
            self.ch.clear();
            self.ch.resize(tape.len(), BOTH);
            eval_interval(tape, self.ctx, box_i, Some(&mut self.ch))
        } else {
            eval_interval(tape, self.ctx, box_i, None)
        };
        if iv.lo > 0.0 {
            for j in j0..j1 {
                self.signs[j * self.nx + i0..j * self.nx + i1].fill(SIGN_AIR);
            }
            return;
        }
        if iv.hi <= 0.0 {
            for j in j0..j1 {
                self.signs[j * self.nx + i0..j * self.nx + i1].fill(SIGN_SOLID);
            }
            return;
        }
        let narrowed_holder: Option<Arc<Tape>>;
        let active_tape: &Arc<Tape>;
        let mut active_tile_id = tile_id;
        if do_narrow {
            narrowed_holder = Some(tape.narrowed(&self.ch));
            active_tape = narrowed_holder.as_ref().unwrap();
            active_tile_id = None;
        } else {
            active_tape = tape;
        }

        if span <= 1 {
            let id = match active_tile_id {
                Some(id) => id,
                None => {
                    let id = self.tile_tapes.len() as u32;
                    self.tile_tapes.push(active_tape.clone());
                    id
                }
            };
            self.tile_idx[j0 * self.nx + i0] = id;
            return;
        }
        if span <= 4 && active_tile_id.is_none() {
            let id = self.tile_tapes.len() as u32;
            self.tile_tapes.push(active_tape.clone());
            active_tile_id = Some(id);
        }
        if i1 - i0 >= j1 - j0 && i1 - i0 > 1 {
            let m = (i0 + i1) / 2;
            self.fill(active_tape, active_tile_id, [i0, m], [j0, j1]);
            self.fill(active_tape, active_tile_id, [m, i1], [j0, j1]);
        } else {
            let m = (j0 + j1) / 2;
            self.fill(active_tape, active_tile_id, [i0, i1], [j0, m]);
            self.fill(active_tape, active_tile_id, [i0, i1], [m, j1]);
        }
    }
}
