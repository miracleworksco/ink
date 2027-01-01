use super::slice::SliceVerifyField;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) struct TracedLoop {
    pts: Vec<[f64; 2]>,
    lo: [f64; 2],
    hi: [f64; 2],
    is_hole: bool,
    cell: f64,
    /// Optional spatial index for loops with many staircase edges.
    index: Option<LoopIndex>,
}

struct LoopIndex {
    grid_cell: f64,
    cells: HashMap<(i32, i32), Vec<u32>>,
    y_lo: f64,
    y_step: f64,
    y_buckets: Vec<Vec<u32>>,
}

impl TracedLoop {
    fn new(pts: Vec<[f64; 2]>, lo: [f64; 2], hi: [f64; 2], is_hole: bool, cell: f64) -> Self {
        let n = pts.len();
        let index = if n > 48 {
            let grid_cell = (4.0 * cell).max(0.25);
            let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::with_capacity(n / 2);
            let y_span = (hi[1] - lo[1]).max(grid_cell);
            let n_yb = ((y_span / grid_cell).ceil() as usize).clamp(1, 2048);
            let y_step = y_span / n_yb as f64;
            let mut y_buckets = vec![Vec::new(); n_yb];
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                let ix0 = (a[0].min(b[0]) / grid_cell).floor() as i32;
                let ix1 = (a[0].max(b[0]) / grid_cell).floor() as i32;
                let iy0 = (a[1].min(b[1]) / grid_cell).floor() as i32;
                let iy1 = (a[1].max(b[1]) / grid_cell).floor() as i32;
                for iy in iy0..=iy1 {
                    for ix in ix0..=ix1 {
                        cells.entry((ix, iy)).or_default().push(i as u32);
                    }
                }
                let by0 =
                    (((a[1].min(b[1]) - lo[1]) / y_step).floor().max(0.0) as usize).min(n_yb - 1);
                let by1 =
                    (((a[1].max(b[1]) - lo[1]) / y_step).floor().max(0.0) as usize).min(n_yb - 1);
                for bucket in &mut y_buckets[by0..=by1] {
                    bucket.push(i as u32);
                }
            }
            Some(LoopIndex {
                grid_cell,
                cells,
                y_lo: lo[1],
                y_step,
                y_buckets,
            })
        } else {
            None
        };
        Self {
            pts,
            lo,
            hi,
            is_hole,
            cell,
            index,
        }
    }

    fn contains(&self, p: [f64; 2]) -> bool {
        if p[0] < self.lo[0] || p[0] > self.hi[0] || p[1] < self.lo[1] || p[1] > self.hi[1] {
            return false;
        }
        let Some(idx) = &self.index else {
            return crate::contour::point_in_loop(p, &self.pts);
        };
        let n = self.pts.len();
        let bi = (((p[1] - idx.y_lo) / idx.y_step).floor().max(0.0) as usize)
            .min(idx.y_buckets.len() - 1);
        let (px, py) = (p[0], p[1]);
        let mut inside = false;
        for &ei in &idx.y_buckets[bi] {
            let i = ei as usize;
            let a = self.pts[i];
            let b = self.pts[(i + 1) % n];
            if ((a[1] > py) != (b[1] > py))
                && (px < a[0] + (b[0] - a[0]) * (py - a[1]) / (b[1] - a[1]))
            {
                inside = !inside;
            }
        }
        inside
    }
}

/// One layer's traced boundary loops (see `GcodeScan::measure`).
pub(super) struct LayerTopoCache {
    pub(super) loops: Vec<Rc<TracedLoop>>,
    /// Every grid cell's solid/air sign read so far on this layer, keyed by
    /// `(cell size bits, cx, cy)`.
    solid: HashMap<(u64, i64, i64), bool>,
    /// Every directed crack a closed walk has crossed, keyed by `(cell size bits, vx, vy, d)`,
    /// pointing into `walks`. A walk from any of these cracks retraces that loop exactly.
    walked: HashMap<(u64, i64, i64, u8), u32>,
    walks: Vec<Rc<TracedLoop>>,
}

impl LayerTopoCache {
    pub(super) fn new() -> Self {
        Self {
            loops: Vec::new(),
            solid: HashMap::new(),
            walked: HashMap::new(),
            walks: Vec::new(),
        }
    }

    /// How many boundary walks this layer has run.
    #[cfg(test)]
    pub(super) fn walk_count(&self) -> usize {
        self.walks.len()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BoundaryHit {
    Outer,
    Hole(usize),
    Graze,
}

/// Measure air gap along `dir` past `p + d_hit * dir` before re-entering solid.
/// Returns `Ok(None)` if the ray escapes the part bounding box without hitting solid again
/// (proved exterior air), `Ok(Some(gap))` if it re-enters solid after `gap >= 0.005 mm`,
/// or `Err(())` if the ray immediately re-entered solid within `0.005 mm` (a corner graze).
fn measure_air_gap(
    slice: &SliceVerifyField<'_>,
    p: [f64; 2],
    dir: [f64; 2],
    d_hit: f64,
) -> std::result::Result<Option<f64>, ()> {
    let (blo, bhi) = slice.placed.bed_bounds();
    let max_span = (bhi[0] - blo[0]).hypot(bhi[1] - blo[1]) + 1.0;
    let t0 = d_hit + 0.005;
    if slice.point_is_solid([p[0] + t0 * dir[0], p[1] + t0 * dir[1]]) {
        return Err(());
    }
    // Fast-path exterior escape: if the entire remaining ray to the bbox edge is provably air,
    // return `Ok(None)` in a single interval evaluation instead of marching across the plate.
    let mut t_exit = max_span;
    for (c, d, lo, hi) in [
        (p[0], dir[0], blo[0] - 0.5, bhi[0] + 0.5),
        (p[1], dir[1], blo[1] - 0.5, bhi[1] + 0.5),
    ] {
        if d > 1e-12 {
            t_exit = t_exit.min(((hi - c) / d).max(t0));
        } else if d < -1e-12 {
            t_exit = t_exit.min(((lo - c) / d).max(t0));
        }
    }
    let t_start = t0 + 0.02;
    if t_start > t_exit {
        return Ok(None);
    }
    let a = [p[0] + t_start * dir[0], p[1] + t_start * dir[1]];
    let b = [p[0] + t_exit * dir[0], p[1] + t_exit * dir[1]];
    if slice
        .eval_interval_xy(
            [a[0].min(b[0]), a[1].min(b[1])],
            [a[0].max(b[0]), a[1].max(b[1])],
        )
        .lo
        > 0.0
    {
        return Ok(None);
    }

    let mut t = t_start;
    while t <= t_exit {
        let qx = p[0] + t * dir[0];
        let qy = p[1] + t * dir[1];
        if qx < blo[0] - 0.5 || qx > bhi[0] + 0.5 || qy < blo[1] - 0.5 || qy > bhi[1] + 0.5 {
            return Ok(None);
        }
        // Jump across provably-air chunks cleanly.
        let chunk = if t - d_hit < 1.0 { 0.40 } else { 4.0 };
        let t_next = (t + chunk).min(t_exit);
        let nx = p[0] + t_next * dir[0];
        let ny = p[1] + t_next * dir[1];
        let clo = [qx.min(nx), qy.min(ny)];
        let chi = [qx.max(nx), qy.max(ny)];
        if slice.box_is_air(clo, chi) || slice.eval_interval_xy(clo, chi).lo > 0.0 {
            if t_next >= t_exit {
                return Ok(None);
            }
            t = t_next;
            continue;
        }
        let step = if t - d_hit < 1.0 { 0.02 } else { 0.25 };
        let mut s = t;
        while s <= t_next {
            let sx = p[0] + s * dir[0];
            let sy = p[1] + s * dir[1];
            if sx < blo[0] - 0.5 || sx > bhi[0] + 0.5 || sy < blo[1] - 0.5 || sy > bhi[1] + 0.5 {
                return Ok(None);
            }
            if slice.point_is_solid([sx, sy]) {
                return Ok(Some(s - d_hit));
            }
            s += step;
        }
        t = s;
    }
    Ok(None)
}

fn dist_to_traced_loop(p: [f64; 2], lp: &TracedLoop) -> f64 {
    let n = lp.pts.len();
    if n < 2 {
        return f64::INFINITY;
    }
    let dx = if p[0] < lp.lo[0] {
        lp.lo[0] - p[0]
    } else if p[0] > lp.hi[0] {
        p[0] - lp.hi[0]
    } else {
        0.0
    };
    let dy = if p[1] < lp.lo[1] {
        lp.lo[1] - p[1]
    } else if p[1] > lp.hi[1] {
        p[1] - lp.hi[1]
    } else {
        0.0
    };
    let lb = dx.hypot(dy);
    if lb > 2.0 * lp.cell {
        return lb;
    }
    if let Some(idx) = &lp.index {
        let cx = (p[0] / idx.grid_cell).floor() as i32;
        let cy = (p[1] / idx.grid_cell).floor() as i32;
        let mut best = f64::INFINITY;
        for dy in -1..=1 {
            for dx in -1..=1 {
                if let Some(list) = idx.cells.get(&(cx + dx, cy + dy)) {
                    for &ei in list {
                        let i = ei as usize;
                        let d = crate::contour::point_to_segment_distance(
                            p,
                            lp.pts[i],
                            lp.pts[(i + 1) % n],
                        );
                        if d < best {
                            best = d;
                        }
                    }
                }
            }
        }
        // Any segment outside the 3x3 grid_cell neighborhood is at least `grid_cell >= 4 * cell`
        // away, strictly larger than every caller's tolerance (`<= 2 * cell`).
        if best <= idx.grid_cell {
            return best;
        }
        return idx.grid_cell;
    }
    let mut best = f64::INFINITY;
    for i in 0..n {
        let a = lp.pts[i];
        let b = lp.pts[(i + 1) % n];
        let d = crate::contour::point_to_segment_distance(p, a, b);
        if d < best {
            best = d;
        }
    }
    best
}

/// Whether two traces at different cell sizes follow the same boundary: every sampled vertex of
/// one lies within both cells' staircase error of the other. Either way round, since a trace
/// shows a stretch of air narrower than its cell only where a cell centre happens to fall in it:
/// of a pocket 0.01 mm wide the finer trace can be the shorter one, and lie wholly along the
/// coarser.
fn same_boundary(a: &TracedLoop, b: &TracedLoop) -> bool {
    let tol = 1.5 * (a.cell + b.cell);
    let along = |x: &TracedLoop, y: &TracedLoop| {
        let n = x.pts.len();
        (0..n)
            .step_by((n / 24).max(1))
            .all(|i| dist_to_traced_loop(x.pts[i], y) <= tol)
    };
    along(a, b) || along(b, a)
}

/// The traced hole loop that boundary point `b` lies on, if one has been traced: the nearest
/// within its staircase error.
pub(super) fn hole_loop_through(cache: &LayerTopoCache, b: [f64; 2]) -> Option<usize> {
    cache
        .loops
        .iter()
        .enumerate()
        .filter(|(_, lp)| lp.is_hole)
        .map(|(i, lp)| (i, dist_to_traced_loop(b, lp), lp.cell))
        .filter(|&(_, d, cell)| d <= 1.5 * cell)
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map(|(i, _, _)| i)
}

/// Topologically classify a solid-to-air boundary hit `b_hit = p + d_hit * dir` directly from
/// `slice` by tracing its `{f <= 0}` grid-edge boundary loop (cached per layer).
pub(super) fn classify_boundary_hit(
    slice: &SliceVerifyField<'_>,
    cache: &mut LayerTopoCache,
    p: [f64; 2],
    dir: [f64; 2],
    d_hit: f64,
) -> BoundaryHit {
    let b_hit = [p[0] + d_hit * dir[0], p[1] + d_hit * dir[1]];
    // Fast path: if `b_hit` already lies on a cached traced loop and a short interval probe
    // past `b_hit` proves the air gap is wide enough for that loop's cell size (and not a graze),
    // return immediately without marching `measure_air_gap` across the hole/plate.
    if !cache.loops.is_empty() {
        let mut fast_match: Option<(usize, f64)> = None;
        for (idx, lp) in cache.loops.iter().enumerate() {
            let d = dist_to_traced_loop(b_hit, lp);
            if d <= 1.35 * lp.cell && fast_match.is_none_or(|(_, bd)| d < bd) {
                fast_match = Some((idx, d));
            }
        }
        if let Some((idx, _)) = fast_match {
            let lp = &cache.loops[idx];
            // Required air gap so `lp.cell <= req_cell * 1.25`:
            // `req_cell = (0.35 * air_gap).clamp(0.01, 0.035)`.
            let min_gap = (lp.cell / (0.35 * 1.25)).max(0.006);
            let a = [
                p[0] + (d_hit + 0.005) * dir[0],
                p[1] + (d_hit + 0.005) * dir[1],
            ];
            let b = [
                p[0] + (d_hit + min_gap) * dir[0],
                p[1] + (d_hit + min_gap) * dir[1],
            ];
            let clo = [a[0].min(b[0]), a[1].min(b[1])];
            let chi = [a[0].max(b[0]), a[1].max(b[1])];
            if slice.box_is_air(clo, chi) || slice.eval_interval_xy(clo, chi).lo > 0.0 {
                let air_step = (0.6 * lp.cell).min(0.4 * min_gap).max(0.004);
                let q_air = [b_hit[0] + air_step * dir[0], b_hit[1] + air_step * dir[1]];
                if lp.contains(q_air) == lp.is_hole {
                    return if lp.is_hole {
                        BoundaryHit::Hole(idx)
                    } else {
                        BoundaryHit::Outer
                    };
                }
            }
        }
    }
    let air_gap = match measure_air_gap(slice, p, dir, d_hit) {
        Ok(None) => return BoundaryHit::Outer,
        Ok(Some(g)) => g,
        Err(()) => return BoundaryHit::Graze,
    };
    let req_cell = (0.35 * air_gap).clamp(0.01, 0.035);
    let mut best_match: Option<(usize, f64)> = None;
    let mut coarser_match: Option<(usize, f64)> = None;
    for (idx, lp) in cache.loops.iter().enumerate() {
        let d = dist_to_traced_loop(b_hit, lp);
        if d <= 1.35 * lp.cell {
            // Confirm `q_air` past `b_hit` lies on the air side of `lp` (inside `lp` for a hole,
            // outside `lp` for an outer wall) so two nearby distinct bores cannot cross-match.
            let air_step = (0.6 * lp.cell).min(0.4 * air_gap).max(0.004);
            let q_air = [b_hit[0] + air_step * dir[0], b_hit[1] + air_step * dir[1]];
            let in_lp = lp.contains(q_air);
            if in_lp != lp.is_hole {
                continue;
            }
            if lp.cell <= req_cell * 1.25 {
                if best_match.is_none_or(|(_, bd)| d < bd) {
                    best_match = Some((idx, d));
                }
            } else if coarser_match.is_none_or(|(_, bd)| d < bd) {
                coarser_match = Some((idx, d));
            }
        }
    }
    if let Some((idx, _)) = best_match {
        return if cache.loops[idx].is_hole {
            BoundaryHit::Hole(idx)
        } else {
            BoundaryHit::Outer
        };
    }
    let Some(start) = start_crack(slice, &mut cache.solid, p, dir, d_hit, req_cell) else {
        return BoundaryHit::Graze;
    };
    let key = (req_cell.to_bits(), start.0, start.1, start.2 as u8);
    let walked = match cache.walked.get(&key) {
        Some(&w) => Some(cache.walks[w as usize].clone()),
        None => walk_boundary_loop(slice, cache, start, req_cell),
    };
    if let Some(traced) = walked {
        let is_hole = traced.is_hole;
        let same_bbox = |a: &TracedLoop, b: &TracedLoop| {
            let tol = 2.0 * a.cell.max(b.cell);
            (a.lo[0] - b.lo[0]).abs() <= tol
                && (a.hi[0] - b.hi[0]).abs() <= tol
                && (a.lo[1] - b.lo[1]).abs() <= tol
                && (a.hi[1] - b.hi[1]).abs() <= tol
        };
        let same = |a: &TracedLoop, b: &TracedLoop| {
            a.is_hole == b.is_hole && (same_bbox(a, b) || same_boundary(a, b))
        };
        let existing_same = coarser_match
            .map(|(cidx, _)| cidx)
            .filter(|&cidx| same(&cache.loops[cidx], &traced))
            .or_else(|| {
                cache
                    .loops
                    .iter()
                    .enumerate()
                    .find_map(|(i, lp)| same(lp, &traced).then_some(i))
            });
        let idx = if let Some(cidx) = existing_same {
            if traced.cell <= cache.loops[cidx].cell {
                cache.loops[cidx] = traced;
            }
            cidx
        } else {
            let idx = cache.loops.len();
            cache.loops.push(traced);
            idx
        };
        return if is_hole {
            BoundaryHit::Hole(idx)
        } else {
            BoundaryHit::Outer
        };
    }
    BoundaryHit::Graze
}

fn cell_is_solid(
    slice: &SliceVerifyField<'_>,
    solid: &mut HashMap<(u64, i64, i64), bool>,
    cell: f64,
    cx: i64,
    cy: i64,
) -> bool {
    *solid.entry((cell.to_bits(), cx, cy)).or_insert_with(|| {
        slice.point_is_solid([(cx as f64 + 0.5) * cell, (cy as f64 + 0.5) * cell])
    })
}

/// The directed grid crack `(vx, vy, d)` where the walk tracing the `{f(x, y, z_s) <= 0}`
/// boundary loop containing `p + d_hit * dir` starts: the 4-adjacent (solid, air) cell pair
/// straddling that point, solid on the left. Directions: 0 = +X, 1 = +Y, 2 = -X, 3 = -Y.
fn start_crack(
    slice: &SliceVerifyField<'_>,
    solid: &mut HashMap<(u64, i64, i64), bool>,
    p: [f64; 2],
    dir: [f64; 2],
    d_hit: f64,
    cell: f64,
) -> Option<(i64, i64, usize)> {
    let mut is_solid = |cx: i64, cy: i64| cell_is_solid(slice, solid, cell, cx, cy);
    let cell_of = |q: [f64; 2]| -> (i64, i64) {
        ((q[0] / cell).floor() as i64, (q[1] / cell).floor() as i64)
    };
    // Find a 4-adjacent (solid, air) cell pair straddling `p + d_hit * dir`.
    let mut last_solid = cell_of(p);
    if !is_solid(last_solid.0, last_solid.1) {
        return None;
    }
    let mut first_air = None;
    let step = 0.25 * cell;
    let max_t = d_hit + 2.0 * cell;
    let mut t = step;
    while t <= max_t {
        let q = [p[0] + t * dir[0], p[1] + t * dir[1]];
        let c = cell_of(q);
        if c != last_solid {
            if is_solid(c.0, c.1) {
                last_solid = c;
            } else {
                first_air = Some(c);
                break;
            }
        }
        t += step;
    }
    let mut air = first_air?;
    let mut sol = last_solid;
    if (air.0 - sol.0).abs() + (air.1 - sol.1).abs() > 1 {
        // Resolve diagonal transition into a 4-adjacent (solid, air) pair.
        let mid = (air.0, sol.1);
        if is_solid(mid.0, mid.1) {
            sol = mid;
        } else {
            air = mid;
        }
    }
    if (air.0 - sol.0).abs() + (air.1 - sol.1).abs() != 1 {
        return None;
    }
    // Initial directed crack (vx, vy, d) keeping `sol` on the left and `air` on the right.
    match (air.0 - sol.0, air.1 - sol.1) {
        (0, -1) => Some((sol.0, sol.1, 0usize)),
        (1, 0) => Some((sol.0 + 1, sol.1, 1usize)),
        (0, 1) => Some((sol.0 + 1, sol.1 + 1, 2usize)),
        (-1, 0) => Some((sol.0, sol.1 + 1, 3usize)),
        _ => None,
    }
}

/// Walk the closed boundary loop from directed crack `start` with an exact 4-connected integer
/// grid-crack walker (solid on the left, air on the right), recording every crack it crosses in
/// `cache.walked`. Positive signed area = CCW outer wall; negative signed area = CW internal hole.
fn walk_boundary_loop(
    slice: &SliceVerifyField<'_>,
    cache: &mut LayerTopoCache,
    (start_vx, start_vy, start_d): (i64, i64, usize),
    cell: f64,
) -> Option<Rc<TracedLoop>> {
    let solid = &mut cache.solid;
    let mut is_solid = |cx: i64, cy: i64| cell_is_solid(slice, solid, cell, cx, cy);
    const DX: [i64; 4] = [1, 0, -1, 0];
    const DY: [i64; 4] = [0, 1, 0, -1];
    let lr_cells = |vx: i64, vy: i64, d: usize| -> ((i64, i64), (i64, i64)) {
        match d {
            0 => ((vx, vy), (vx, vy - 1)),
            1 => ((vx - 1, vy), (vx, vy)),
            2 => ((vx - 1, vy - 1), (vx - 1, vy)),
            _ => ((vx, vy - 1), (vx - 1, vy - 1)),
        }
    };

    let mut vx = start_vx;
    let mut vy = start_vy;
    let mut d = start_d;
    let mut pts: Vec<[f64; 2]> = Vec::new();
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut closed = false;
    let mut cracks = vec![(start_vx, start_vy, start_d as u8)];
    for _ in 0..200_000 {
        vx += DX[d];
        vy += DY[d];
        let ((lx, ly), (rx, ry)) = lr_cells(vx, vy, d);
        let next_d = match (is_solid(lx, ly), is_solid(rx, ry)) {
            (true, false) => d,
            (true, true) => (d + 3) % 4,
            (false, false) | (false, true) => (d + 1) % 4,
        };
        if next_d != d {
            let pt = [vx as f64 * cell, vy as f64 * cell];
            lo[0] = lo[0].min(pt[0]);
            lo[1] = lo[1].min(pt[1]);
            hi[0] = hi[0].max(pt[0]);
            hi[1] = hi[1].max(pt[1]);
            pts.push(pt);
        }
        d = next_d;
        if vx == start_vx && vy == start_vy && d == start_d {
            closed = true;
            break;
        }
        cracks.push((vx, vy, d as u8));
    }
    if !closed || pts.len() < 3 {
        return None;
    }
    // Corners only, from the lowest: every walk of one loop, whatever crack it starts from,
    // gives the same `TracedLoop`.
    let first = (0..pts.len())
        .min_by(|&i, &j| pts[i][1].total_cmp(&pts[j][1]).then(pts[i][0].total_cmp(&pts[j][0])))
        .unwrap();
    pts.rotate_left(first);
    let area = crate::contour::shoelace_area(&pts);
    let traced = Rc::new(TracedLoop::new(pts, lo, hi, area < 0.0, cell));
    let w = cache.walks.len() as u32;
    cache.walks.push(traced.clone());
    let cell_bits = cell.to_bits();
    cache.walked.extend(
        cracks
            .into_iter()
            .map(|(vx, vy, d)| ((cell_bits, vx, vy, d), w)),
    );
    Some(traced)
}
