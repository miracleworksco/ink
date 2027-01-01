//! The exact 2D slice distance field built from the 0-level cross-section, and its queries.

mod build;
mod medial;
pub(crate) use medial::MedialGraph;
mod bvh;
mod signs;

pub(super) use bvh::{PrimBbox, PrimBvh, PrimGeom, Which};

use self::bvh::nearest_in;
use self::signs::{AIR, SOLID, SignCells, UNKNOWN};
use super::ContourLoop;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_point};
use ink_core::tape::Tape;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Exact 2D horizontal signed distance field `d_2d(x, y)` on a slice plane `z_bed`,
/// built directly from Ink's exact 0-level cross-section `C_0(z_bed)` (exact lines + SDF-verified arcs)
/// and Ink's exact inside/outside sign `f_3d(x, y, z_bed) <= 0`.
///
/// Unlike raw 3D SDF evaluation on a slice plane—which clamps to `-|z - z_face|` near flat top/bottom
/// faces and stretches by `1/cos(theta)` on sloped walls—`SliceField2D` is an exact 1-Lipschitz
/// horizontal Euclidean signed distance field everywhere on the slice plane, including layer 0,
/// the top layer, horizontal ledges, and steep slopes.
/// Pure-2D lazy per-cell cache over `C_0` primitives: caches the small list of primitives that
/// can be nearest to any point in the cell plus the exact 1-Lipschitz `C_0` inside/outside sign
/// whenever `C_0` stays clear of the cell. Zero SDF evaluations.
const C0_MIXED: u8 = 0;
const C0_AIR: u8 = 1;
const C0_SOLID: u8 = 2;

struct C0Cell {
    sign: u8,
    near: Box<[u32]>,
}

impl C0Cell {
    #[inline]
    fn nearest(&self, prims: &[PrimBbox], p: [f64; 2], max_d2: f64) -> Option<(f64, [f64; 2])> {
        nearest_in(prims, self.near.iter().map(|&i| i as usize), p, max_d2)
            .map(|(d2, q, _)| (d2.sqrt(), q))
    }
}

pub(super) struct C0Grid {
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    cells: Vec<OnceLock<C0Cell>>,
}

impl C0Grid {
    const CELL_MM: f64 = 1.0;
    const MAX_CELLS: usize = 1 << 16;

    pub(super) fn new(blo: [f64; 2], bhi: [f64; 2], prim_count: usize) -> Self {
        if prim_count == 0 || !blo[0].is_finite() || !bhi[0].is_finite() {
            return Self {
                lo: [0.0; 2],
                cell: 1.0,
                nx: 0,
                ny: 0,
                cells: Vec::new(),
            };
        }
        let pad = 2.0;
        let lo = [blo[0] - pad, blo[1] - pad];
        let span = [
            (bhi[0] - blo[0] + 2.0 * pad).max(0.0),
            (bhi[1] - blo[1] + 2.0 * pad).max(0.0),
        ];
        let area = span[0] * span[1];
        let cell = Self::CELL_MM
            .max((area / Self::MAX_CELLS as f64).sqrt())
            .max(span[0].max(span[1]) / Self::MAX_CELLS as f64);
        let nx = (span[0] / cell).ceil() as usize + 1;
        let ny = (span[1] / cell).ceil() as usize + 1;
        let mut cells = Vec::with_capacity(nx * ny);
        cells.resize_with(nx * ny, OnceLock::new);
        Self {
            lo,
            cell,
            nx,
            ny,
            cells,
        }
    }

    #[inline]
    fn cell_of(&self, p: [f64; 2]) -> Option<usize> {
        let u = ((p[0] - self.lo[0]) / self.cell).floor();
        let v = ((p[1] - self.lo[1]) / self.cell).floor();
        (u >= 0.0 && v >= 0.0 && (u as usize) < self.nx && (v as usize) < self.ny)
            .then(|| v as usize * self.nx + u as usize)
    }

    #[inline]
    fn get_cell(&self, field: &SliceField2D, p: [f64; 2]) -> Option<&C0Cell> {
        let k = self.cell_of(p)?;
        Some(self.cells[k].get_or_init(|| {
            let (u, v) = (k % self.nx, k / self.nx);
            let pad = 1e-6 * self.cell;
            let lo = [
                self.lo[0] + u as f64 * self.cell - pad,
                self.lo[1] + v as f64 * self.cell - pad,
            ];
            let hi = [lo[0] + self.cell + 2.0 * pad, lo[1] + self.cell + 2.0 * pad];
            let c = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
            let half_diag = 0.5 * (hi[0] - lo[0]).hypot(hi[1] - lo[1]);
            let d_center = field
                .bvh
                .nearest(&field.prims, c, Which::Any, &|_| true, f64::INFINITY)
                .map_or(f64::INFINITY, |(d2, _, _)| d2.sqrt());
            let reach = (d_center + half_diag) * (1.0 + 1e-9) + 1e-9;
            let mut list = field.bvh.within_box(&field.prims, lo, hi, reach * reach);
            list.sort_unstable();
            let sign = if d_center > half_diag + 1e-7 {
                if field.bvh.ray_inside(&field.prims, c) {
                    C0_SOLID
                } else {
                    C0_AIR
                }
            } else {
                C0_MIXED
            };
            C0Cell {
                sign,
                near: list.into_boxed_slice(),
            }
        }))
    }
}

pub struct SliceField2D {
    pub z_bed: f64,
    pub blo: [f64; 2],
    pub bhi: [f64; 2],
    pub c0_loops: Vec<ContourLoop>,
    pub(super) prims: Vec<PrimBbox>,
    /// Bounding-volume tree over `prims`, so distance and crossing queries visit only the
    /// primitives near the query instead of all of them.
    bvh: PrimBvh,
    /// Pure-2D lazy cell cache for fast `C_0` nearest-primitive and inside/outside queries.
    c0_grid: C0Grid,
    slice_tape: Arc<Tape>,
    ctx: Ctx,
    bed_offset: V3,
    /// Cells of the slice plane whose sign interval bounds prove, built once the field has
    /// been asked for enough signs to pay for them.
    signs: OnceLock<SignCells>,
    /// Sign queries made before `signs` was built.
    sign_queries: AtomicUsize,
}

impl SliceField2D {
    /// Queries a field answers without cells before it builds them, so fields that only ever
    /// see a few queries never pay for cells.
    const SIGN_CELLS_AFTER: usize = 512;

    pub fn is_empty(&self) -> bool {
        self.prims.is_empty()
    }

    /// Exact inside/outside predicate on the slice plane directly from the Ink 3D SDF
    /// (`f <= 0`). Once a field has answered [`Self::SIGN_CELLS_AFTER`] queries it proves the
    /// sign over cells around the part by interval bounds and answers from those where it can,
    /// and keeps per cell the few primitives distance queries there need to look at.
    #[inline]
    pub fn is_inside(&self, p: [f64; 2]) -> bool {
        let cells = self.cells();
        match cells.map_or(UNKNOWN, |c| c.sign(self, p)) {
            AIR => false,
            SOLID => true,
            _ => {
                let pm = [
                    p[0] - self.bed_offset[0],
                    p[1] - self.bed_offset[1],
                    self.z_bed - self.bed_offset[2],
                ];
                let tape = cells
                    .and_then(|c| c.tape_at(p))
                    .unwrap_or(self.slice_tape.as_ref());
                eval_point(tape, &self.ctx, pm) <= 0.0
            }
        }
    }

    /// The field's cells, once it has answered enough queries to pay for them.
    #[inline]
    fn cells(&self) -> Option<&SignCells> {
        if let Some(c) = self.signs.get() {
            return Some(c);
        }
        if self.sign_queries.fetch_add(1, Ordering::Relaxed) < Self::SIGN_CELLS_AFTER {
            return None;
        }
        Some(self.signs.get_or_init(|| {
            let (lo, hi) = self.scan_square();
            SignCells::build(self, lo, hi)
        }))
    }

    /// The square any scanline across the part sweeps at any angle: the slice box's centre,
    /// out by `sqrt 2` times its half-diagonal plus 1 mm.
    pub fn scan_square(&self) -> ([f64; 2], [f64; 2]) {
        let centre = [
            0.5 * (self.blo[0] + self.bhi[0]),
            0.5 * (self.blo[1] + self.bhi[1]),
        ];
        let reach = std::f64::consts::SQRT_2
            * (self.bhi[0] - self.blo[0]).hypot(self.bhi[1] - self.blo[1])
            * 0.5
            + 1.0;
        (
            [centre[0] - reach, centre[1] - reach],
            [centre[0] + reach, centre[1] + reach],
        )
    }

    /// Exact unsigned distance, closest point, and loop id on `C_0(z_bed)` over the primitives
    /// of kind `which` that also pass `pred`: the nearest one, the lowest index on a tie.
    #[inline]
    fn closest_on_boundary_matching<P: Fn(&PrimBbox) -> bool>(
        &self,
        p: [f64; 2],
        which: Which,
        pred: P,
    ) -> (f64, [f64; 2], Option<usize>) {
        match self
            .bvh
            .nearest(&self.prims, p, which, &pred, f64::INFINITY)
        {
            Some((d2, q, i)) => (d2.sqrt(), q, Some(self.prims[i].loop_id)),
            None => (f64::INFINITY, p, None),
        }
    }

    /// Exact unsigned distance to `C_0(z_bed)` when it is at most about `r` (any primitive with
    /// distance `<= r` is found), else `None`: a bounded search that stays near `p`.
    #[inline]
    pub(crate) fn boundary_distance_within(&self, p: [f64; 2], r: f64) -> Option<f64> {
        // Widened by a relative 1e-9 so rounding in the squared distances never hides a
        // primitive whose distance rounds to `r` or below.
        let r2 = r * r * (1.0 + 1e-9);
        // Reuse the cell's complete nearest-site list during subdivision.
        // A bounded query alone needn't populate a cell far from the contour.
        if let Some(k) = self.c0_grid.cell_of(p)
            && let Some(cell) = self.c0_grid.cells[k].get()
        {
            return cell.nearest(&self.prims, p, r2).map(|(d, _)| d);
        }
        self.bvh
            .nearest(&self.prims, p, Which::Any, &|_| true, r2)
            .map(|(d2, _, _)| d2.sqrt())
    }

    #[inline]
    pub(crate) fn hole_distance_within(&self, p: [f64; 2], r: f64) -> Option<f64> {
        let r2 = r * r * (1.0 + 1e-9);
        self.bvh
            .nearest(&self.prims, p, Which::Holes, &|_| true, r2)
            .map(|(d2, _, _)| d2.sqrt())
    }

    #[inline]
    pub(in crate::contour) fn bvh_nearest_outer_loop(
        &self,
        p: [f64; 2],
        loop_id: usize,
        max_d2: f64,
    ) -> Option<(f64, [f64; 2])> {
        self.bvh
            .nearest(
                &self.prims,
                p,
                Which::Outers,
                &|pb| pb.loop_id == loop_id,
                max_d2,
            )
            .map(|(d2, q, _)| (d2, q))
    }

    #[inline]
    pub(in crate::contour) fn bvh_ray_inside_loop(&self, p: [f64; 2], loop_id: usize) -> bool {
        self.bvh.ray_inside_loop(&self.prims, p, loop_id)
    }

    /// Exact unsigned distance and closest point on `C_0(z_bed)`.
    #[inline]
    fn closest_on_boundary(&self, p: [f64; 2]) -> (f64, [f64; 2]) {
        if let Some(cell) = self.c0_grid.get_cell(self, p) {
            return cell
                .nearest(&self.prims, p, f64::INFINITY)
                .unwrap_or((f64::INFINITY, p));
        }
        let (d, q, _) = self.closest_on_boundary_matching(p, Which::Any, |_| true);
        (d, q)
    }

    /// Exact signed distance to hole `C_0` boundaries only (negative inside solid).
    #[inline]
    pub fn eval_holes_only(&self, p: [f64; 2]) -> f64 {
        let (d, _, _) = self.closest_on_boundary_matching(p, Which::Holes, |_| true);
        if !d.is_finite() {
            return if self.is_inside(p) {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        }
        if self.is_inside(p) { -d } else { d }
    }

    /// Unsigned distance to outer (non-hole) `C_0` boundaries.
    #[inline]
    pub fn dist_to_outer_c0(&self, p: [f64; 2]) -> f64 {
        self.closest_on_boundary_matching(p, Which::Outers, |_| true)
            .0
    }

    /// Exact inside/outside predicate of the extracted `C_0` boundary primitives (`self.prims`):
    /// `+X` ray parity through `PrimBvh` using exact `Line` and Y-monotonic-split `Arc`
    /// crossings. Unlike [`Self::is_inside`], its boundary is identically `self.prims`, so
    /// [`Self::eval_c0`] is strictly 1-Lipschitz everywhere in `R^2` even when the 3D SDF has
    /// sub-grid grazing pinholes or micro-slivers below the `C_0` grid resolution.
    #[inline]
    pub fn is_inside_c0(&self, p: [f64; 2]) -> bool {
        if self.prims.is_empty()
            || p[0] < self.blo[0] - 1e-9
            || p[0] > self.bhi[0] + 1e-9
            || p[1] < self.blo[1] - 1e-9
            || p[1] > self.bhi[1] + 1e-9
        {
            return false;
        }
        if let Some(cell) = self.c0_grid.get_cell(self, p) {
            match cell.sign {
                C0_AIR => return false,
                C0_SOLID => return true,
                _ => {}
            }
        }
        self.bvh.ray_inside(&self.prims, p)
    }

    /// Exact 1-Lipschitz 2D signed distance to `C_0` (`self.prims`): negative inside `C_0`,
    /// positive outside `C_0`. Guaranteed continuous and 1-Lipschitz everywhere in `R^2`.
    #[inline]
    pub fn eval_c0(&self, p: [f64; 2]) -> f64 {
        if self.prims.is_empty() {
            return f64::INFINITY;
        }
        if let Some(cell) = self.c0_grid.get_cell(self, p) {
            let d = cell
                .nearest(&self.prims, p, f64::INFINITY)
                .map_or(f64::INFINITY, |(d, _)| d);
            let inside = match cell.sign {
                C0_AIR => false,
                C0_SOLID => true,
                _ => {
                    p[0] >= self.blo[0] - 1e-9
                        && p[0] <= self.bhi[0] + 1e-9
                        && p[1] >= self.blo[1] - 1e-9
                        && p[1] <= self.bhi[1] + 1e-9
                        && self.bvh.ray_inside(&self.prims, p)
                }
            };
            return if inside { -d } else { d };
        }
        let (d, _) = self.closest_on_boundary(p);
        if self.is_inside_c0(p) { -d } else { d }
    }

    /// Exact `-dist(p, C_0)` for a point `p` already proven strictly inside `C_0`
    /// (skips `is_inside_c0` ray cast completely).
    #[inline]
    pub(in crate::contour) fn eval_c0_known_inside(&self, p: [f64; 2]) -> f64 {
        if self.prims.is_empty() {
            return f64::INFINITY;
        }
        -self.closest_on_boundary(p).0
    }

    /// Exact `(-dist(p, C_0), outward_unit_normal_2d)` for a point `p` already proven
    /// strictly inside `C_0` (skips `is_inside_c0` ray cast completely).
    #[inline]
    pub(in crate::contour) fn eval_grad_c0_known_inside(&self, p: [f64; 2]) -> (f64, [f64; 2]) {
        if self.prims.is_empty() {
            return (f64::INFINITY, [1.0, 0.0]);
        }
        self.eval_grad_with(p, true, |q| self.eval_c0_known_inside(q))
    }

    /// Exact `(d_c0(p), outward_unit_normal_2d)` for [`Self::eval_c0`].
    #[inline]
    pub fn eval_grad_c0(&self, p: [f64; 2]) -> (f64, [f64; 2]) {
        if self.prims.is_empty() {
            return (f64::INFINITY, [1.0, 0.0]);
        }
        if let Some(cell) = self.c0_grid.get_cell(self, p) {
            let (d, q) = cell
                .nearest(&self.prims, p, f64::INFINITY)
                .unwrap_or((f64::INFINITY, p));
            let inside = match cell.sign {
                C0_AIR => false,
                C0_SOLID => true,
                _ => {
                    p[0] >= self.blo[0] - 1e-9
                        && p[0] <= self.bhi[0] + 1e-9
                        && p[1] >= self.blo[1] - 1e-9
                        && p[1] <= self.bhi[1] + 1e-9
                        && self.bvh.ray_inside(&self.prims, p)
                }
            };
            let vx = p[0] - q[0];
            let vy = p[1] - q[1];
            let len = vx.hypot(vy);
            if len > 1e-10 {
                let s = if inside { -1.0 / len } else { 1.0 / len };
                return (if inside { -d } else { d }, [vx * s, vy * s]);
            }
            return self.eval_grad_with(p, inside, |r| self.eval_c0(r));
        }
        self.eval_grad_with(p, self.is_inside_c0(p), |q| self.eval_c0(q))
    }

    /// Exact 2D horizontal signed distance `d_2d(p)` (< 0 inside solid, > 0 outside air).
    #[inline]
    pub fn eval(&self, p: [f64; 2]) -> f64 {
        if self.prims.is_empty() {
            return f64::INFINITY;
        }
        let (d, _) = self.closest_on_boundary(p);
        if self.is_inside(p) { -d } else { d }
    }

    /// Whether `self.eval(p) > level`, without measuring the distance where the sign decides it:
    /// a point in air is at distance `>= 0`, above any negative level.
    #[inline]
    pub fn eval_exceeds(&self, p: [f64; 2], level: f64) -> bool {
        if self.prims.is_empty() {
            return f64::INFINITY > level;
        }
        let inside = self.is_inside(p);
        match (inside, level < 0.0) {
            // Air is at distance >= 0, above any negative level.
            (false, true) => true,
            // Solid is at distance <= 0, never above a level >= 0.
            (true, false) => false,
            // `-d > level` (or `d > level` in air) only hinges on boundary within `|level|`.
            _ => match self.boundary_distance_within(p, level.abs()) {
                Some(d) => (if inside { -d } else { d }) > level,
                None => !inside,
            },
        }
    }

    /// `self.eval(p)` exactly where `-max_depth <= eval(p) <= 0`; `+inf` in air and `-inf` deeper
    /// than `max_depth` inside the solid. Every comparison a caller makes against a value in
    /// `[-max_depth, 0)` comes out as it would against the exact value, at a fraction of the
    /// cost: air needs no distance, and deep solid only a bounded search.
    #[inline]
    pub fn eval_shallow(&self, p: [f64; 2], max_depth: f64) -> f64 {
        if self.prims.is_empty() || !self.is_inside(p) {
            return f64::INFINITY;
        }
        match self.boundary_distance_within(p, max_depth) {
            Some(d) => -d,
            None => f64::NEG_INFINITY,
        }
    }

    /// Exact `(d_2d(p), outward_unit_normal_2d)` at `p`.
    #[inline]
    pub fn eval_grad(&self, p: [f64; 2]) -> (f64, [f64; 2]) {
        if self.prims.is_empty() {
            return (f64::INFINITY, [1.0, 0.0]);
        }
        self.eval_grad_with(p, self.is_inside(p), |q| self.eval(q))
    }

    #[inline]
    fn eval_grad_with(
        &self,
        p: [f64; 2],
        inside: bool,
        eval_fn: impl Fn([f64; 2]) -> f64,
    ) -> (f64, [f64; 2]) {
        let (d, q) = self.closest_on_boundary(p);
        let vx = p[0] - q[0];
        let vy = p[1] - q[1];
        let len = vx.hypot(vy);
        if len > 1e-10 {
            let s = if inside { -1.0 / len } else { 1.0 / len };
            return (if inside { -d } else { d }, [vx * s, vy * s]);
        }
        let eps = 1e-5;
        let gx = eval_fn([p[0] + eps, p[1]]) - eval_fn([p[0] - eps, p[1]]);
        let gy = eval_fn([p[0], p[1] + eps]) - eval_fn([p[0], p[1] - eps]);
        let gl = gx.hypot(gy);
        let n = if gl > 1e-12 {
            [gx / gl, gy / gl]
        } else {
            [1.0, 0.0]
        };
        (if inside { -d } else { d }, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdf::SdfField;
    use std::path::Path;

    /// The linear scan the tree replaces: the nearest matching primitive, lowest index on ties.
    fn brute(f: &SliceField2D, p: [f64; 2], which: Which) -> (f64, [f64; 2], Option<usize>) {
        let mut best = (f64::INFINITY, p, None);
        for pb in &f.prims {
            let ok = match which {
                Which::Any => true,
                Which::Holes => pb.is_hole,
                Which::Outers => !pb.is_hole,
            };
            if !ok {
                continue;
            }
            let (d2, q) = pb.prim.closest_sq(p);
            if d2 < best.0 {
                best = (d2, q, Some(pb.loop_id));
            }
        }
        (best.0.sqrt(), best.1, best.2)
    }

    #[test]
    fn tree_queries_match_the_linear_scan_exactly() {
        let src = r#"
(import "std")
(def plate (subtract (move (box 30 20 4) 0 0 2) (move (cylinder-z 3 20) -6 0 0)
  (move (box 4 4 20) 7 3 0)))
(body p (shape (min plate (move (cylinder-z 4 4) 30 0 2))))
(assembly root (instance p p))
"#;
        let sdf = SdfField::from_ink_str(src, "bvh.ink", Path::new("."), None).unwrap();
        let sdf = sdf.placed_on_bed(&crate::MachineSpec::bambu_x1()).unwrap();
        let tape = sdf.focus_slice(2.0, 3.0);
        let f = SliceField2D::from_slice(&sdf, tape, 2.0, 0.1);
        let holes = f.prims.iter().filter(|p| p.is_hole).count();
        assert!(
            f.prims.len() >= 10 && holes >= 4,
            "{} prims, {holes} holes",
            f.prims.len()
        );
        // Enough queries to build the cells, so most below are answered from them.
        for _ in 0..=SliceField2D::SIGN_CELLS_AFTER {
            f.is_inside(f.blo);
        }
        assert!(f.signs.get().is_some());
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for n in 0..8000 {
            // Half across the box, half within 0.3 mm of a boundary vertex.
            let p = if n % 2 == 0 {
                [
                    f.blo[0] - 5.0 + rnd() * (f.bhi[0] - f.blo[0] + 10.0),
                    f.blo[1] - 5.0 + rnd() * (f.bhi[1] - f.blo[1] + 10.0),
                ]
            } else {
                let lp = &f.c0_loops[n % f.c0_loops.len()];
                let v = lp.pts[(rnd() * lp.pts.len() as f64) as usize % lp.pts.len()];
                [v[0] + 0.6 * rnd() - 0.3, v[1] + 0.6 * rnd() - 0.3]
            };
            for which in [Which::Any, Which::Holes, Which::Outers] {
                let (d, q, l) = f.closest_on_boundary_matching(p, which, |_| true);
                let (bd, bq, bl) = brute(&f, p, which);
                assert_eq!((d.to_bits(), q, l), (bd.to_bits(), bq, bl), "{p:?}");
            }
            let parity = f.prims.iter().fold(false, |inside, pb| {
                inside ^ pb.prim.ray_toggles(p[0], p[1])
            });
            assert_eq!(f.is_inside_c0(p), parity, "{p:?}");
            let e = f.eval(p);
            let pm = [
                p[0] - f.bed_offset[0],
                p[1] - f.bed_offset[1],
                f.z_bed - f.bed_offset[2],
            ];
            let inside = eval_point(&f.slice_tape, &f.ctx, pm) <= 0.0;
            assert_eq!(f.is_inside(p), inside, "{p:?}");
            let bd = brute(&f, p, Which::Any).0;
            assert_eq!(
                e.to_bits(),
                (if inside { -bd } else { bd }).to_bits(),
                "{p:?}"
            );
            for level in [-1.5, -0.4, -0.01, 0.0, 0.3] {
                assert_eq!(f.eval_exceeds(p, level), e > level, "{p:?} {level}");
            }
            let s = f.eval_shallow(p, 0.6);
            if e > 0.0 || (e == 0.0 && !f.is_inside(p)) {
                assert_eq!(s, f64::INFINITY);
            } else if -e <= 0.6 {
                assert_eq!(s.to_bits(), e.to_bits(), "{p:?}");
            } else {
                assert_eq!(s, f64::NEG_INFINITY);
            }
        }
    }
}
