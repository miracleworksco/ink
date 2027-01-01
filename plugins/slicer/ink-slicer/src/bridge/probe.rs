//! Exact SDF probes of a layer pair, the unsupported-cell grid and the minimum-width disk test.

use crate::sdf::SdfField;
use ink_core::eval::{eval_interval, eval_point};
use ink_core::interval::I;
use ink_core::tape::Tape;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The SDF on one layer's mid-plane, narrowed to that plane.
pub(super) struct LayerProbe<'a> {
    sdf: &'a SdfField,
    tape: Arc<Tape>,
    z_model: f64,
    lo: [f64; 2],
    hi: [f64; 2],
}

/// Margin around the part inside which a narrowed slice tape is valid.
const PROBE_PAD_MM: f64 = 1.0;

impl<'a> LayerProbe<'a> {
    pub(super) fn new(sdf: &'a SdfField, z_bed: f64) -> Self {
        let (blo, bhi) = sdf.bed_bounds();
        Self {
            sdf,
            tape: sdf.focus_slice(z_bed, PROBE_PAD_MM),
            z_model: z_bed - sdf.bed_offset()[2],
            lo: [blo[0] - PROBE_PAD_MM, blo[1] - PROBE_PAD_MM],
            hi: [bhi[0] + PROBE_PAD_MM, bhi[1] + PROBE_PAD_MM],
        }
    }

    fn solid(&self, p: [f64; 2]) -> bool {
        if p[0] < self.lo[0] || p[0] > self.hi[0] || p[1] < self.lo[1] || p[1] > self.hi[1] {
            return false;
        }
        let off = self.sdf.bed_offset();
        eval_point(
            &self.tape,
            self.sdf.ctx(),
            [p[0] - off[0], p[1] - off[1], self.z_model],
        ) <= 0.0
    }

    fn contains_box(&self, lo: [f64; 2], hi: [f64; 2]) -> bool {
        lo[0] >= self.lo[0] && hi[0] <= self.hi[0] && lo[1] >= self.lo[1] && hi[1] <= self.hi[1]
    }

    fn interval(&self, lo: [f64; 2], hi: [f64; 2]) -> I {
        let off = self.sdf.bed_offset();
        eval_interval(
            &self.tape,
            self.sdf.ctx(),
            [
                I::new(lo[0] - off[0], hi[0] - off[0]),
                I::new(lo[1] - off[1], hi[1] - off[1]),
                I::new(self.z_model, self.z_model),
            ],
            None,
        )
    }
}

/// A layer and the layer below it.
pub(super) struct LayerPair<'a> {
    pub(super) cur: LayerProbe<'a>,
    pub(super) below: LayerProbe<'a>,
}

impl LayerPair<'_> {
    pub(super) fn unsupported(&self, p: [f64; 2]) -> bool {
        self.cur.solid(p) && !self.below.solid(p)
    }

    pub(super) fn supported(&self, p: [f64; 2]) -> bool {
        self.cur.solid(p) && self.below.solid(p)
    }
}

/// Square cells over the part's footprint.
pub(super) struct Grid {
    pub(super) origin: [f64; 2],
    pub(super) step: f64,
    pub(super) nx: i32,
    pub(super) ny: i32,
}

impl Grid {
    fn corner(&self, ix: i32, iy: i32) -> [f64; 2] {
        [
            self.origin[0] + ix as f64 * self.step,
            self.origin[1] + iy as f64 * self.step,
        ]
    }

    pub(super) fn center(&self, (ix, iy): (i32, i32)) -> [f64; 2] {
        self.corner(ix, iy).map(|c| c + 0.5 * self.step)
    }

    pub(super) fn cell_of(&self, p: [f64; 2]) -> (i32, i32) {
        (
            ((p[0] - self.origin[0]) / self.step).floor() as i32,
            ((p[1] - self.origin[1]) / self.step).floor() as i32,
        )
    }

    /// Collect the cells of the square `(ix, iy)..+size` whose centre is unsupported. Interval
    /// arithmetic discards squares that are all air on this layer or all solid on the one
    /// below, so only the neighbourhood of real unsupported material is sampled.
    pub(super) fn unsupported_cells(
        &self,
        pair: &LayerPair,
        ix: i32,
        iy: i32,
        size: i32,
        out: &mut Vec<(i32, i32)>,
    ) {
        if ix >= self.nx || iy >= self.ny {
            return;
        }
        let lo = self.corner(ix, iy);
        let hi = self.corner((ix + size).min(self.nx), (iy + size).min(self.ny));
        if pair.cur.interval(lo, hi).lo > 0.0 || pair.below.interval(lo, hi).hi <= 0.0 {
            return;
        }
        if size == 1 {
            if pair.unsupported(self.center((ix, iy))) {
                out.push((ix, iy));
            }
            return;
        }
        let half = size / 2;
        for (dx, dy) in [(0, 0), (half, 0), (0, half), (half, half)] {
            self.unsupported_cells(pair, ix + dx, iy + dy, half, out);
        }
    }
}

pub(super) const NEIGHBOURS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

/// Split cells into edge-connected regions, in a deterministic order.
pub(super) fn connected_regions(mut cells: Vec<(i32, i32)>) -> Vec<Vec<(i32, i32)>> {
    cells.sort_unstable();
    let mut unvisited: HashSet<(i32, i32)> = cells.iter().copied().collect();
    let mut regions = Vec::new();
    for seed in cells {
        if !unvisited.remove(&seed) {
            continue;
        }
        let mut region = vec![seed];
        let mut next = 0;
        while next < region.len() {
            let (x, y) = region[next];
            next += 1;
            for (dx, dy) in NEIGHBOURS {
                let n = (x + dx, y + dy);
                if unvisited.remove(&n) {
                    region.push(n);
                }
            }
        }
        regions.push(region);
    }
    regions
}

/// A point outside the unsupported region rules out the disk. Passing these
/// samples alone never establishes containment.
fn circle_blocker(pair: &LayerPair, p: [f64; 2], r: f64, n: i32) -> Option<[f64; 2]> {
    let step = std::f64::consts::TAU / n as f64;
    for k in 0..n {
        let (sin, cos) = (k as f64 * step).sin_cos();
        let q = [p[0] + r * cos, p[1] + r * sin];
        if !pair.unsupported(q) {
            return Some(q);
        }
    }
    None
}

/// Return a point outside the unsupported region, or None only when the
/// full disk passes the interval check. Cheap probes find blockers first.
fn disk_blocker(pair: &LayerPair, p: [f64; 2], r: f64, inner: f64) -> Option<[f64; 2]> {
    if !pair.unsupported(p) {
        return Some(p);
    }
    if inner > 0.0 && let Some(q) = circle_blocker(pair, p, inner, 64) {
        return Some(q);
    }
    if let Some(q) = circle_blocker(pair, p, r, 128) {
        return Some(q);
    }
    if inner > 0.0 {
        for k in -127..128 {
            let d = inner * k as f64 / 128.0;
            for q in [[p[0] + d, p[1]], [p[0], p[1] + d]] {
                if !pair.unsupported(q) {
                    return Some(q);
                }
            }
        }
    }

    fn rec(
        pair: &LayerPair,
        p: [f64; 2],
        r: f64,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    ) -> Result<(), [f64; 2]> {
        let near = [p[0].clamp(x0, x1), p[1].clamp(y0, y1)];
        if (near[0] - p[0]).hypot(near[1] - p[1]) >= r {
            return Ok(());
        }
        if !pair.unsupported(near) {
            return Err(near);
        }
        let lo = [x0, y0];
        let hi = [x1, y1];
        if pair.cur.contains_box(lo, hi) && pair.below.contains_box(lo, hi) {
            let ci = pair.cur.interval(lo, hi);
            let bi = pair.below.interval(lo, hi);
            if ci.hi <= 0.0 && bi.lo > 0.0 {
                return Ok(());
            }
            if ci.lo > 0.0 || bi.hi <= 0.0 {
                return Err(near);
            }
        }
        if (x1 - x0).max(y1 - y0) <= 0.00025 {
            for pt in [[x0, y0], [x1, y0], [x0, y1], [x1, y1]] {
                if (pt[0] - p[0]).hypot(pt[1] - p[1]) < r && !pair.unsupported(pt) {
                    return Err(pt);
                }
            }
            return Ok(());
        }
        let xm = 0.5 * (x0 + x1);
        let ym = 0.5 * (y0 + y1);
        rec(pair, p, r, x0, y0, xm, ym)?;
        rec(pair, p, r, xm, y0, x1, ym)?;
        rec(pair, p, r, x0, ym, xm, y1)?;
        rec(pair, p, r, xm, ym, x1, y1)
    }
    rec(pair, p, r, p[0] - r, p[1] - r, p[0] + r, p[1] + r).err()
}

/// Exact, grid-alignment- and rotation-invariant check whether any point in `cells` can centre a
/// disk of diameter `min_width_mm` inside the unsupported region. Uses breadth-first spatial
/// subdivision pruned by the triangle inequality (`disk(center, r - half_diag)` must fit).
pub(super) fn region_contains_disk(
    pair: &LayerPair,
    grid: &Grid,
    cells: &[(i32, i32)],
    min_width_mm: f64,
) -> bool {
    if cells.is_empty() {
        return false;
    }
    let r_req = 0.5 * min_width_mm;
    if r_req <= 0.0 {
        return true;
    }
    let mut frontier: Vec<([f64; 2], f64)> = cells
        .iter()
        .map(|&c| (grid.center(c), 0.5 * grid.step))
        .collect();
    // Keep counterexamples found inside disks. A thin diagonal rib may miss
    // both diameters of one disk but cut right through its neighbour.
    // Bin by radius so a long slot only checks nearby points.
    let bin = |x: f64| (x / r_req).floor() as i64;
    let bins = |x: f64| bin(x - r_req)..=bin(x + r_req);
    let mut blockers: HashMap<_, Vec<[f64; 2]>> = HashMap::new();
    while !frontier.is_empty() {
        let mut next: Vec<([f64; 2], f64)> = Vec::new();
        for &(center, half) in &frontier {
            let h_diag = half * std::f64::consts::SQRT_2;
            let inner = r_req - h_diag;
            // A point inside the disk at the farthest corner is inside
            // every disk centred in this square. Only reject on a strict
            // interior hit: a tangent point does not rule out an open disk.
            let blocked = |&[x, y]: &[f64; 2]| {
                let dx = (x - center[0]).abs() + half;
                let dy = (y - center[1]).abs() + half;
                dx * dx + dy * dy < r_req * r_req
            };
            if !blockers.is_empty() && bins(center[1]).any(|b| {
                bins(center[0]).any(|a| {
                    blockers.get(&[a, b]).is_some_and(|points| points.iter().any(blocked))
                })
            }) {
                continue;
            }
            let Some(q) = disk_blocker(pair, center, r_req, inner) else {
                return true;
            };
            blockers.entry(q.map(bin)).or_default().push(q);
            if blocked(&q) || h_diag < 0.0004 {
                continue;
            }
            let q = 0.5 * half;
            for (dx, dy) in [(-q, -q), (q, -q), (-q, q), (q, q)] {
                next.push(([center[0] + dx, center[1] + dy], q));
            }
        }
        frontier = next;
    }
    false
}
