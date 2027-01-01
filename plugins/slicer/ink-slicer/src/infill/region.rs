//! Wall-clearance spatial grid and SDF Z-slab probes for classifying layer interior regions.

use crate::contour::{ContourLoop, SliceField2D, point_to_segment_distance};
use crate::profile::{DerivedSettings, bead_pair_spacing_mm};
use crate::sdf::SdfField;
use ink_core::eval::{eval_interval, eval_point};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use ink_kernel::query::focus;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum InteriorKind {
    /// Air (or the bed) within the bottom skin thickness below.
    BottomSkin,
    /// Air directly above: the visible top surface.
    ExposedTopSkin,
    /// Air within the top skin thickness above, but not directly above: backing under a top
    /// surface (or over a horizontal bore or slot). Also under a feature too narrow to hold
    /// anything but walls (a pin or a rib on a boss), which would otherwise start over infill.
    InternalSolid,
    SparseInfill,
}

/// How close fill centrelines may come to the walls: the field level they must stay below, and
/// their clearance from the edge of each deposited wall bead.
#[derive(Clone, Copy)]
pub(super) struct FillClearance {
    pub(super) edge: f64,
    pub(super) r: f64,
}

impl FillClearance {
    /// Fill overlaps the wall it meets by `overlap` of its width: a bead of width `w_fill` fuses
    /// with a wall bead of width `w_wall` at `bead_pair_spacing_mm`, and comes `overlap * w_fill`
    /// closer than that, never past the wall's centreline.
    pub(super) fn overlap(settings: &DerivedSettings, w_fill: f64, overlap: f64, efc: f64) -> Self {
        let lh = settings.layer_height_mm;
        let r = |w_wall: f64| {
            (bead_pair_spacing_mm(w_wall, w_fill, lh) - overlap * w_fill).max(0.5 * w_wall)
        };
        let w_out = settings.outer_wall_width_mm;
        Self {
            // Where wall 0 is the only wall, its centreline sits half a bead inside the
            // (elephant-foot compensated) surface.
            edge: -efc - (0.5 * w_out + r(w_out)),
            r: r(w_out) - 0.5 * w_out,
        }
    }
}

/// Wall centreline segments bucketed on a uniform grid, answering "is any wall centreline
/// within its clearance of `p`" by looking at one cell.
pub(super) struct WallGrid {
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    /// Cell `k` holds `idx[start[k]..start[k + 1]]`.
    start: Vec<u32>,
    idx: Vec<u32>,
    segs: Vec<WallSeg>,
}

#[derive(Clone, Copy)]
struct WallSeg {
    a: [f64; 2],
    b: [f64; 2],
    half: f64,
}

impl WallGrid {
    /// The fused stand-off is additive in half-width for stadium beads.
    pub(super) fn build<'a>(
        settings: &DerivedSettings,
        outer: impl Iterator<Item = &'a ContourLoop>,
        inner: impl Iterator<Item = &'a ContourLoop>,
        variable: impl Iterator<Item = crate::ops::Operation>,
        reach: f64,
    ) -> Self {
        let mut segs = Vec::new();
        let mut add = |lp: &ContourLoop, width: f64| {
            for (i, &a) in lp.pts.iter().enumerate() {
                segs.push(WallSeg {
                    a,
                    b: lp.pts[(i + 1) % lp.pts.len()],
                    half: 0.5 * width,
                });
            }
        };
        for lp in outer {
            add(lp, settings.outer_wall_width_mm)
        }
        for lp in inner {
            add(lp, settings.inner_wall_width_mm)
        }
        for op in variable {
            let crate::ops::Geometry::Line3(a, b) = op.geometry else {
                unreachable!("variable walls are linear between width samples")
            };
            segs.push(WallSeg {
                a: [a[0], a[1]],
                b: [b[0], b[1]],
                half: 0.5 * op.section.width(),
            });
        }
        let reach = reach + segs.iter().map(|s| s.half).fold(0., f64::max);
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for &WallSeg { a, b, .. } in &segs {
            for k in 0..2 {
                lo[k] = lo[k].min(a[k].min(b[k]) - reach);
                hi[k] = hi[k].max(a[k].max(b[k]) + reach);
            }
        }
        if segs.is_empty() || !(lo[0].is_finite() && lo[1].is_finite()) {
            return Self {
                lo: [0.0; 2],
                cell: 1.0,
                nx: 0,
                ny: 0,
                start: vec![0],
                idx: Vec::new(),
                segs,
            };
        }
        let area = (hi[0] - lo[0]) * (hi[1] - lo[1]);
        let cell = (2.0 * reach).max(0.25).max((area / 4e6).sqrt());
        let nx = ((hi[0] - lo[0]) / cell).floor() as usize + 1;
        let ny = ((hi[1] - lo[1]) / cell).floor() as usize + 1;
        let cells_of = |a: [f64; 2], b: [f64; 2]| {
            let c =
                |v: f64, l: f64, n: usize| (((v - l) / cell).floor().max(0.0) as usize).min(n - 1);
            (
                c(a[0].min(b[0]) - reach, lo[0], nx)..=c(a[0].max(b[0]) + reach, lo[0], nx),
                c(a[1].min(b[1]) - reach, lo[1], ny)..=c(a[1].max(b[1]) + reach, lo[1], ny),
            )
        };
        let mut start = vec![0u32; nx * ny + 1];
        for &WallSeg { a, b, .. } in &segs {
            let (xs, ys) = cells_of(a, b);
            for j in ys {
                for i in xs.clone() {
                    start[j * nx + i + 1] += 1;
                }
            }
        }
        for k in 0..nx * ny {
            start[k + 1] += start[k];
        }
        let mut fill = start.clone();
        let mut idx = vec![0u32; start[nx * ny] as usize];
        for (s, &WallSeg { a, b, .. }) in segs.iter().enumerate() {
            let (xs, ys) = cells_of(a, b);
            for j in ys {
                for i in xs.clone() {
                    let k = j * nx + i;
                    idx[fill[k] as usize] = s as u32;
                    fill[k] += 1;
                }
            }
        }
        Self {
            lo,
            cell,
            nx,
            ny,
            start,
            idx,
            segs,
        }
    }

    #[inline]
    fn cell_of(&self, p: [f64; 2]) -> Option<usize> {
        let u = ((p[0] - self.lo[0]) / self.cell).floor();
        let v = ((p[1] - self.lo[1]) / self.cell).floor();
        (u >= 0.0 && v >= 0.0 && (u as usize) < self.nx && (v as usize) < self.ny)
            .then(|| v as usize * self.nx + u as usize)
    }

    /// Signed clearance from the actual deposited wall envelopes.
    pub(super) fn clearance(&self, p: [f64; 2]) -> f64 {
        let Some(k) = self.cell_of(p) else {
            return f64::INFINITY;
        };
        self.idx[self.start[k] as usize..self.start[k + 1] as usize]
            .iter()
            .map(|&i| {
                let w = self.segs[i as usize];
                point_to_segment_distance(p, w.a, w.b) - w.half
            })
            .fold(f64::INFINITY, f64::min)
    }
}

/// Interval-proven cell classification for [`SkinProbes`].
const CELL_AIR: u8 = 0;
const CELL_BOTTOM: u8 = 1;
const CELL_EXPOSED_TOP: u8 = 2;
const CELL_INTERNAL_SOLID: u8 = 3;
const CELL_SPARSE: u8 = 4;
const CELL_MIXED: u8 = 5;

/// Which region kind a scanline / lattice pass is looking for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SkinQuery {
    Bottom,
    TopAny,
    Sparse,
}

/// A tile's narrowed tapes: over its own column, and over the probes above it out to the two
/// wall depths round it that `SkinProbes::narrow_above` looks across.
#[derive(Clone)]
struct TileTapes {
    column: Arc<Tape>,
    wide: Arc<Tape>,
}

/// Solid-skin Z probes at one `(x, y)`: the layer mid-planes within the top and bottom skin
/// thickness, accelerated by an exact interval-proven 2D quadtree with per-tile narrowed tapes.
pub(super) struct SkinProbes<'a> {
    /// The SDF narrowed to `box_lo..box_hi` (model XY), exact there.
    tape: Arc<Tape>,
    box_lo: [f64; 2],
    box_hi: [f64; 2],
    sdf: &'a SdfField,
    /// Probe heights above / below the layer (model Z), nearest first.
    above: Vec<f64>,
    below: Vec<f64>,
    /// How deep the walls reach in from a side. A feature under twice this wide is all walls.
    wall_depth: f64,
    /// The SDF over the probes above, exact two wall depths round `box_lo..box_hi`.
    wide: Arc<Tape>,
    force_bottom: bool,
    /// Interval-proven cell grid over `[grid_lo, grid_lo + (nx, ny) * cell]` in bed XY.
    grid_lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    cells: Vec<u8>,
    /// For `CELL_MIXED` cells, index into `tile_tapes`; `u32::MAX` otherwise.
    tile_idx: Vec<u32>,
    tile_tapes: Vec<TileTapes>,
    /// Tight bed-XY bounding boxes of cells that can possibly match each query kind.
    bottom_bounds: Option<([f64; 2], [f64; 2])>,
    top_bounds: Option<([f64; 2], [f64; 2])>,
    sparse_bounds: Option<([f64; 2], [f64; 2])>,
}

impl<'a> SkinProbes<'a> {
    const CELL_MM: f64 = 1.0;
    const AIR_STEP_MM: f64 = 0.1;
    const MAX_CELLS: usize = 1 << 18;

    pub(super) fn new(
        sdf: &'a SdfField,
        field2d: &SliceField2D,
        settings: &DerivedSettings,
        z_bed: f64,
    ) -> Self {
        let lh = settings.layer_height_mm;
        // Every layer mid-plane up to the skin thickness, the last one exactly at it.
        let heights = |thick: f64| -> Vec<f64> {
            let n = (thick / lh - 1e-9).ceil().max(1.0) as usize;
            (1..=n).map(|k| (k as f64 * lh).min(thick)).collect()
        };
        let off = sdf.bed_offset();
        let z_m = z_bed - off[2];
        let above: Vec<f64> = heights(settings.top_skin_thickness_mm)
            .into_iter()
            .map(|d| z_m + d)
            .collect();
        let below: Vec<f64> = heights(settings.bottom_skin_thickness_mm)
            .into_iter()
            .map(|d| z_m - d)
            .collect();
        let (lo, hi) = field2d.scan_square();
        let z_lo = below.iter().copied().fold(z_m, f64::min);
        let z_hi = above.iter().copied().fold(z_m, f64::max);
        let (box_lo, box_hi) = (
            [lo[0] - off[0], lo[1] - off[1]],
            [hi[0] - off[0], hi[1] - off[1]],
        );
        let tape = focus(
            sdf.tape(),
            sdf.ctx(),
            [box_lo[0], box_lo[1], z_lo],
            [box_hi[0], box_hi[1], z_hi],
        );
        let wall_depth = settings.total_wall_depth_mm();
        let near = 2.0 * wall_depth + Self::CELL_MM;
        let wide = focus(
            sdf.tape(),
            sdf.ctx(),
            [box_lo[0] - near, box_lo[1] - near, above[0]],
            [box_hi[0] + near, box_hi[1] + near, above[above.len() - 1]],
        );
        let force_bottom = z_bed <= settings.bottom_skin_thickness_mm + 1e-6;

        // Build exact interval-proven 2D grid over `[field2d.blo, field2d.bhi]`.
        let grid_lo = field2d.blo;
        let span = [
            (field2d.bhi[0] - field2d.blo[0]).max(0.0),
            (field2d.bhi[1] - field2d.blo[1]).max(0.0),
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
        let mut cells = vec![CELL_MIXED; nx * ny];
        let mut tile_idx = vec![u32::MAX; nx * ny];
        let mut tile_tapes: Vec<TileTapes> = Vec::new();

        if nx > 0 && ny > 0 {
            let below_iv = I::new(
                below.iter().copied().fold(f64::INFINITY, f64::min),
                below.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            );
            let above_iv = I::new(
                above.iter().copied().fold(f64::INFINITY, f64::min),
                above.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            );
            let mut build = SkinGridBuilder {
                ctx: sdf.ctx(),
                off,
                grid_lo,
                cell,
                nx,
                z_m,
                slab_z: I::new(z_lo, z_hi),
                below_iv,
                above_iv,
                above0_iv: I::point(above[0]),
                wall_depth,
                force_bottom,
                cells: &mut cells,
                tile_idx: &mut tile_idx,
                tile_tapes: &mut tile_tapes,
                ch: Vec::new(),
            };
            let tapes = TileTapes {
                column: tape.clone(),
                wide: wide.clone(),
            };
            build.fill(&tapes, None, [0, nx], [0, ny]);
        }

        let mut bottom_bounds: Option<([f64; 2], [f64; 2])> = None;
        let mut top_bounds: Option<([f64; 2], [f64; 2])> = None;
        let mut sparse_bounds: Option<([f64; 2], [f64; 2])> = None;
        let expand =
            |b: &mut Option<([f64; 2], [f64; 2])>, x0: f64, y0: f64, x1: f64, y1: f64| match b {
                Some((lo, hi)) => {
                    lo[0] = lo[0].min(x0);
                    lo[1] = lo[1].min(y0);
                    hi[0] = hi[0].max(x1);
                    hi[1] = hi[1].max(y1);
                }
                None => *b = Some(([x0, y0], [x1, y1])),
            };
        for j in 0..ny {
            let y0 = grid_lo[1] + j as f64 * cell;
            let y1 = y0 + cell;
            let row = j * nx;
            for i in 0..nx {
                let c = cells[row + i];
                if c == CELL_AIR {
                    continue;
                }
                let x0 = grid_lo[0] + i as f64 * cell;
                let x1 = x0 + cell;
                match c {
                    CELL_BOTTOM => expand(&mut bottom_bounds, x0, y0, x1, y1),
                    CELL_EXPOSED_TOP | CELL_INTERNAL_SOLID => {
                        expand(&mut top_bounds, x0, y0, x1, y1)
                    }
                    CELL_SPARSE => expand(&mut sparse_bounds, x0, y0, x1, y1),
                    _ => {
                        expand(&mut bottom_bounds, x0, y0, x1, y1);
                        expand(&mut top_bounds, x0, y0, x1, y1);
                        expand(&mut sparse_bounds, x0, y0, x1, y1);
                    }
                }
            }
        }

        Self {
            tape,
            box_lo,
            box_hi,
            sdf,
            above,
            below,
            wall_depth,
            wide,
            force_bottom,
            grid_lo,
            cell,
            nx,
            ny,
            cells,
            tile_idx,
            tile_tapes,
            bottom_bounds,
            top_bounds,
            sparse_bounds,
        }
    }

    #[inline]
    pub(super) fn bounds_for(&self, q: SkinQuery) -> Option<([f64; 2], [f64; 2])> {
        match q {
            SkinQuery::Bottom => self.bottom_bounds,
            SkinQuery::TopAny => self.top_bounds,
            SkinQuery::Sparse => self.sparse_bounds,
        }
    }

    #[inline]
    fn cell_of(&self, p: [f64; 2]) -> Option<usize> {
        let u = ((p[0] - self.grid_lo[0]) / self.cell).floor();
        let v = ((p[1] - self.grid_lo[1]) / self.cell).floor();
        (u >= 0.0 && v >= 0.0 && (u as usize) < self.nx && (v as usize) < self.ny)
            .then(|| v as usize * self.nx + u as usize)
    }

    /// Sound fast check: returns `false` only when `p` is guaranteed NOT to match `q`
    /// (including provably outside the part at `z_bed`).
    #[inline]
    pub(super) fn may_match(&self, p: [f64; 2], q: SkinQuery) -> bool {
        let Some(k) = self.cell_of(p) else {
            return false;
        };
        let c = self.cells[k];
        match q {
            SkinQuery::Bottom => c == CELL_BOTTOM || c == CELL_MIXED,
            SkinQuery::TopAny => {
                c == CELL_EXPOSED_TOP || c == CELL_INTERNAL_SOLID || c == CELL_MIXED
            }
            SkinQuery::Sparse => c == CELL_SPARSE || c == CELL_MIXED,
        }
    }

    /// Sound fast check for an axis-aligned box `[lo, hi]` (bed XY): returns `false` only when
    /// every cell overlapping `[lo, hi]` is proven incapable of containing `SparseInfill`.
    #[inline]
    pub(super) fn box_may_be_sparse(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        if self.nx == 0 || self.ny == 0 {
            return false;
        }
        let i0 = ((lo[0] - self.grid_lo[0]) / self.cell).floor() as isize;
        let i1 = ((hi[0] - self.grid_lo[0]) / self.cell).floor() as isize;
        let j0 = ((lo[1] - self.grid_lo[1]) / self.cell).floor() as isize;
        let j1 = ((hi[1] - self.grid_lo[1]) / self.cell).floor() as isize;
        if i1 < 0 || j1 < 0 || i0 >= self.nx as isize || j0 >= self.ny as isize {
            return false;
        }
        let (i0, i1) = (i0.max(0) as usize, (i1 as usize).min(self.nx - 1));
        let (j0, j1) = (j0.max(0) as usize, (j1 as usize).min(self.ny - 1));
        for j in j0..=j1 {
            let row = j * self.nx;
            for i in i0..=i1 {
                let c = self.cells[row + i];
                if c == CELL_SPARSE || c == CELL_MIXED {
                    return true;
                }
            }
        }
        false
    }

    /// Index of the first probe height in `zs` (nearest first) that is air at model `(x, y)`.
    /// One interval bound over the whole column settles the common all-solid case.
    fn first_air_on(&self, tape: &Tape, x: f64, y: f64, zs: &[f64]) -> Option<usize> {
        let (z0, z1) = zs
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &z| {
                (a.min(z), b.max(z))
            });
        let ctx = self.sdf.ctx();
        let column = [I::new(x, x), I::new(y, y), I::new(z0, z1)];
        if eval_interval(tape, ctx, column, None).hi <= 0.0 {
            return None;
        }
        zs.iter()
            .position(|&z| eval_point(tape, ctx, [x, y, z]) > 0.0)
    }

    /// Solid skin kind at bed `p` from air above and below (or the bed), ignoring walls.
    #[inline]
    pub(super) fn kind(&self, p: [f64; 2]) -> InteriorKind {
        if self.force_bottom {
            return InteriorKind::BottomSkin;
        }
        if let Some(k) = self.cell_of(p) {
            match self.cells[k] {
                CELL_BOTTOM => return InteriorKind::BottomSkin,
                CELL_EXPOSED_TOP => return InteriorKind::ExposedTopSkin,
                CELL_INTERNAL_SOLID => return InteriorKind::InternalSolid,
                CELL_SPARSE => return InteriorKind::SparseInfill,
                CELL_MIXED => {
                    let ti = self.tile_idx[k];
                    let (tape, wide) = match self.tile_tapes.get(ti as usize) {
                        Some(t) => (&t.column, &t.wide),
                        None => (&self.tape, &self.wide),
                    };
                    let off = self.sdf.bed_offset();
                    let (x, y) = (p[0] - off[0], p[1] - off[1]);
                    if self.first_air_on(tape, x, y, &self.below).is_some() {
                        return InteriorKind::BottomSkin;
                    }
                    return match self.first_air_on(tape, x, y, &self.above) {
                        Some(0) => InteriorKind::ExposedTopSkin,
                        Some(_) => InteriorKind::InternalSolid,
                        None if self.narrow_above(wide, x, y) => InteriorKind::InternalSolid,
                        None => InteriorKind::SparseInfill,
                    };
                }
                _ => {}
            }
        }
        let off = self.sdf.bed_offset();
        let (x, y) = (p[0] - off[0], p[1] - off[1]);
        let in_box = x >= self.box_lo[0]
            && x <= self.box_hi[0]
            && y >= self.box_lo[1]
            && y <= self.box_hi[1];
        let tape: &Tape = if in_box { &self.tape } else { self.sdf.tape() };
        if self.first_air_on(tape, x, y, &self.below).is_some() {
            return InteriorKind::BottomSkin;
        }
        match self.first_air_on(tape, x, y, &self.above) {
            Some(0) => InteriorKind::ExposedTopSkin,
            Some(_) => InteriorKind::InternalSolid,
            None if self.narrow_above(&self.wide, x, y) => InteriorKind::InternalSolid,
            None => InteriorKind::SparseInfill,
        }
    }

    /// Whether model `(x, y)`, solid all the way up the top skin, lies under a feature so
    /// narrow that it is walls right through: air on both sides within two wall depths.
    /// The nearest probe finds a root on the next layer, the highest one further up.
    fn narrow_above(&self, wide: &Tape, x: f64, y: f64) -> bool {
        let (ctx, depth) = (self.sdf.ctx(), self.wall_depth);
        let solid = |xs: I, ys: I, z: f64| {
            eval_interval(wide, ctx, [xs, ys, I::point(z)], None).hi <= 0.0
        };
        // How far off air starts at height `z`, within `limit`, by even steps and halving: a
        // field may change faster than distance. Only a gap under a step goes unseen.
        let to_air = |z: f64, [dx, dy]: [f64; 2], limit: f64| {
            let reach = |v: f64, d: f64| I::new(v.min(v + limit * d), v.max(v + limit * d));
            if solid(reach(x, dx), reach(y, dy), z) {
                return None;
            }
            let air = |t: f64| eval_point(wide, ctx, [x + t * dx, y + t * dy, z]) > 0.0;
            let steps = (limit / Self::AIR_STEP_MM).ceil();
            let k = (1..=steps as usize).find(|&k| air(limit * k as f64 / steps))?;
            let mut span = [k - 1, k].map(|k| limit * k as f64 / steps);
            // To far under a micron, or points across one rib would not agree on its width.
            for _ in 0..20 {
                let mid = 0.5 * (span[0] + span[1]);
                span[usize::from(air(mid))] = mid;
            }
            Some(span[1])
        };
        let d = std::f64::consts::FRAC_1_SQRT_2;
        let around = |v: f64| I::new(v - depth, v + depth);
        [self.above[0], self.above[self.above.len() - 1]].into_iter().any(|z| {
            // Air on both sides within two depths is air on one side within one.
            !solid(around(x), around(y), z)
                && [[1.0, 0.0], [0.0, 1.0], [d, d], [d, -d]].into_iter().any(|way| {
                    let back = way.map(|v| -v);
                    let across = |near, far| {
                        to_air(z, near, depth)
                            .and_then(|a| {
                                let b = to_air(z, far, 2.0 * depth - a + Self::AIR_STEP_MM)?;
                                Some(a + b <= 2.0 * depth)
                            })
                            .unwrap_or(false)
                    };
                    across(way, back) || across(back, way)
                })
        })
    }
}

struct SkinGridBuilder<'a> {
    ctx: &'a ink_core::eval::Ctx,
    off: [f64; 3],
    grid_lo: [f64; 2],
    cell: f64,
    nx: usize,
    z_m: f64,
    slab_z: I,
    below_iv: I,
    above_iv: I,
    above0_iv: I,
    wall_depth: f64,
    force_bottom: bool,
    cells: &'a mut [u8],
    tile_idx: &'a mut [u32],
    tile_tapes: &'a mut Vec<TileTapes>,
    ch: Vec<u8>,
}

impl SkinGridBuilder<'_> {
    fn fill_rect(&mut self, [i0, i1]: [usize; 2], [j0, j1]: [usize; 2], val: u8) {
        for j in j0..j1 {
            self.cells[j * self.nx + i0..j * self.nx + i1].fill(val);
        }
    }

    fn fill(
        &mut self,
        tapes: &TileTapes,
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
        let tape = &tapes.column;
        let near = 2.0 * self.wall_depth;
        let round = |v: I| I::new(v.lo - near, v.hi + near);
        let around = [round(x_iv), round(y_iv), self.above_iv];
        let span = (i1 - i0).max(j1 - j0);
        let leaf = span <= 1;

        // First prune completely empty air at z_bed.
        let iv_z = eval_interval(tape, self.ctx, [x_iv, y_iv, I::point(self.z_m)], None);
        if iv_z.lo > 0.0 {
            self.fill_rect([i0, i1], [j0, j1], CELL_AIR);
            return;
        }

        // Narrow the tape to this XY tile over the full Z slab once we are down to medium/small boxes.
        let narrowed_holder: Option<TileTapes>;
        let active: &TileTapes;
        let mut active_tile_id = tile_id;
        if span >= 4 && tape.len().max(tapes.wide.len()) > 64 {
            let mut narrow = |tape: &Arc<Tape>, over: [I; 3]| {
                self.ch.clear();
                self.ch.resize(tape.len(), BOTH);
                eval_interval(tape, self.ctx, over, Some(&mut self.ch));
                tape.narrowed(&self.ch)
            };
            narrowed_holder = Some(TileTapes {
                column: narrow(tape, [x_iv, y_iv, self.slab_z]),
                wide: narrow(&tapes.wide, around),
            });
            active = narrowed_holder.as_ref().unwrap();
            active_tile_id = None;
        } else {
            active = tapes;
        }
        let active_tape = &active.column;

        // If `z_m` is strictly solid (or at a 1x1 leaf), check whether skin kind is homogeneous.
        let z_solid_or_leaf = iv_z.hi <= 0.0 || leaf;
        if self.force_bottom {
            if z_solid_or_leaf {
                self.fill_rect([i0, i1], [j0, j1], CELL_BOTTOM);
                return;
            }
        } else if z_solid_or_leaf {
            let iv_below = eval_interval(active_tape, self.ctx, [x_iv, y_iv, self.below_iv], None);
            if iv_below.lo > 0.0 {
                self.fill_rect([i0, i1], [j0, j1], CELL_BOTTOM);
                return;
            }
            if iv_below.hi <= 0.0 {
                let iv_above =
                    eval_interval(active_tape, self.ctx, [x_iv, y_iv, self.above_iv], None);
                // With air beside it up there, only the point query can tell a narrow
                // feature above from the edge of a wide one.
                if iv_above.hi <= 0.0
                    && eval_interval(&active.wide, self.ctx, around, None).hi <= 0.0
                {
                    self.fill_rect([i0, i1], [j0, j1], CELL_SPARSE);
                    return;
                }
                let iv_a0 =
                    eval_interval(active_tape, self.ctx, [x_iv, y_iv, self.above0_iv], None);
                if iv_a0.lo > 0.0 {
                    self.fill_rect([i0, i1], [j0, j1], CELL_EXPOSED_TOP);
                    return;
                }
                // The next plane is solid. Air at any later probe makes this
                // internal skin, even if the planes in between are solid too.
                // Try the last probe, leaving mixed tiles to the point queries.
                if iv_a0.hi <= 0.0
                    && eval_interval(
                        active_tape,
                        self.ctx,
                        [x_iv, y_iv, I::point(self.above_iv.hi)],
                        None,
                    )
                    .lo > 0.0
                {
                    self.fill_rect([i0, i1], [j0, j1], CELL_INTERNAL_SOLID);
                    return;
                }
            }
        }

        if leaf {
            let id = match active_tile_id {
                Some(id) => id,
                None => {
                    let id = self.tile_tapes.len() as u32;
                    self.tile_tapes.push(active.clone());
                    id
                }
            };
            let k = j0 * self.nx + i0;
            self.cells[k] = CELL_MIXED;
            self.tile_idx[k] = id;
            return;
        }

        // Share one tile_tape ID across all leaves inside a <= 4x4 mm tile.
        if span <= 4 && active_tile_id.is_none() {
            let id = self.tile_tapes.len() as u32;
            self.tile_tapes.push(active.clone());
            active_tile_id = Some(id);
        }

        if i1 - i0 >= j1 - j0 && i1 - i0 > 1 {
            let m = (i0 + i1) / 2;
            self.fill(active, active_tile_id, [i0, m], [j0, j1]);
            self.fill(active, active_tile_id, [m, i1], [j0, j1]);
        } else {
            let m = (j0 + j1) / 2;
            self.fill(active, active_tile_id, [i0, i1], [j0, m]);
            self.fill(active, active_tile_id, [i0, i1], [m, j1]);
        }
    }
}
