use super::{FillPolyline, FillSeg};
use crate::contour::hypot2;
use std::collections::HashMap;

pub(super) fn marching_square_cell(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    v00: f64,
    v10: f64,
    v11: f64,
    v01: f64,
    iso: f64,
) -> ([([f64; 2], [f64; 2]); 2], usize) {
    let empty = ([([0.0; 2], [0.0; 2]); 2], 0);
    let mask = ((v00 <= iso) as u8)
        | (((v10 <= iso) as u8) << 1)
        | (((v11 <= iso) as u8) << 2)
        | (((v01 <= iso) as u8) << 3);
    if mask == 0 || mask == 15 {
        return empty;
    }

    let lerp = |a: [f64; 2], b: [f64; 2], va: f64, vb: f64| -> [f64; 2] {
        let denom = vb - va;
        let t = if denom.abs() > 1e-15 {
            ((iso - va) / denom).clamp(0.0, 1.0)
        } else {
            0.5
        };
        [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
    };

    let p00 = [x0, y0];
    let p10 = [x1, y0];
    let p11 = [x1, y1];
    let p01 = [x0, y1];

    let e0 = || lerp(p00, p10, v00, v10); // bottom
    let e1 = || lerp(p10, p11, v10, v11); // right
    let e2 = || lerp(p01, p11, v01, v11); // top
    let e3 = || lerp(p00, p01, v00, v01); // left

    let one = |s: ([f64; 2], [f64; 2])| ([s, ([0.0; 2], [0.0; 2])], 1);
    match mask {
        1 | 14 => one((e3(), e0())),
        2 | 13 => one((e0(), e1())),
        3 | 12 => one((e3(), e1())),
        4 | 11 => one((e1(), e2())),
        5 => {
            let vc = 0.25 * (v00 + v10 + v11 + v01);
            if vc <= iso {
                ([(e0(), e1()), (e2(), e3())], 2)
            } else {
                ([(e3(), e0()), (e1(), e2())], 2)
            }
        }
        6 | 9 => one((e0(), e2())),
        7 | 8 => one((e3(), e2())),
        10 => {
            let vc = 0.25 * (v00 + v10 + v11 + v01);
            if vc <= iso {
                ([(e3(), e0()), (e1(), e2())], 2)
            } else {
                ([(e0(), e1()), (e2(), e3())], 2)
            }
        }
        _ => empty,
    }
}

pub(super) fn clip_segment_to_predicate<F: Fn([f64; 2]) -> bool>(
    a: [f64; 2],
    b: [f64; 2],
    pred: &F,
) -> Option<([f64; 2], [f64; 2])> {
    let a_in = pred(a);
    let b_in = pred(b);
    match (a_in, b_in) {
        (true, true) => Some((a, b)),
        (true, false) => Some((a, bisect_predicate(a, b, true, pred))),
        (false, true) => Some((bisect_predicate(a, b, false, pred), b)),
        (false, false) => {
            let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            if pred(m) {
                Some((
                    bisect_predicate(a, m, false, pred),
                    bisect_predicate(m, b, true, pred),
                ))
            } else {
                None
            }
        }
    }
}

pub(super) fn bisect_predicate<F: Fn([f64; 2]) -> bool>(
    mut a: [f64; 2],
    mut b: [f64; 2],
    a_in: bool,
    pred: &F,
) -> [f64; 2] {
    for _ in 0..8 {
        let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        if pred(m) == a_in {
            a = m;
        } else {
            b = m;
        }
    }
    if a_in { a } else { b }
}

/// Project the 2D XY bounding box `[blo, bhi]` onto orthonormal frame `(dir, perp)`,
/// returning `(u_min, u_max, v_min, v_max)`.
pub(super) fn project_box_uv(
    blo: [f64; 3],
    bhi: [f64; 3],
    dir: [f64; 2],
    perp: [f64; 2],
) -> (f64, f64, f64, f64) {
    let corners = [
        [blo[0], blo[1]],
        [bhi[0], blo[1]],
        [bhi[0], bhi[1]],
        [blo[0], bhi[1]],
    ];
    let (mut u_min, mut u_max) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut v_min, mut v_max) = (f64::INFINITY, f64::NEG_INFINITY);
    for c in corners {
        let u = c[0] * dir[0] + c[1] * dir[1];
        let v = c[0] * perp[0] + c[1] * perp[1];
        u_min = u_min.min(u);
        u_max = u_max.max(u);
        v_min = v_min.min(v);
        v_max = v_max.max(v);
    }
    (u_min, u_max, v_min, v_max)
}

/// March a scanline at fixed `v` from `u_min` to `u_max` in steps of `sample_step`, bisecting
/// every transition of `pred` and invoking `emit(lo, hi)` for each inside interval.
#[allow(clippy::too_many_arguments)]
pub(super) fn scan_row_intervals<F: Fn([f64; 2]) -> bool, E: FnMut([f64; 2], [f64; 2])>(
    u_min: f64,
    u_max: f64,
    v: f64,
    sample_step: f64,
    dir: [f64; 2],
    perp: [f64; 2],
    pred: &F,
    mut emit: E,
) {
    let at = |u: f64| [u * dir[0] + v * perp[0], u * dir[1] + v * perp[1]];
    let mut u = u_min;
    let mut prev_p = at(u);
    let mut inside = pred(prev_p);
    let mut seg_start = prev_p;
    while u < u_max {
        u = (u + sample_step).min(u_max);
        let cur_p = at(u);
        let cur_in = pred(cur_p);
        if cur_in != inside {
            let boundary = bisect_predicate(prev_p, cur_p, inside, pred);
            if cur_in {
                seg_start = boundary;
            } else {
                emit(seg_start, boundary);
            }
            inside = cur_in;
        }
        prev_p = cur_p;
    }
    if inside {
        emit(seg_start, prev_p);
    }
}

/// Cut `polys` where `state` turns from one side to the other along them (sampled every
/// `step` mm, each crossing refined by bisection), into polylines marked `exposed_top` by it.
/// Points `state` puts on neither side (`None`, as where a turnaround grazes the region's edge)
/// keep the current side. Geometry and widths are kept.
pub(super) fn split_polylines<F: Fn([f64; 2]) -> Option<bool>>(
    polys: Vec<FillPolyline>,
    step: f64,
    state: F,
) -> Vec<FillPolyline> {
    let mut out = Vec::with_capacity(polys.len());
    for poly in polys {
        // The side so far; `None` until a sample along the polyline settles it.
        let mut on: Option<bool> = None;
        let mut cur = FillPolyline {
            pts: vec![poly.pts[0]],
            widths: Vec::new(),
            exposed_top: false,
        };
        let mut prev = poly.pts[0];
        for (i, &w) in poly.widths.iter().enumerate() {
            let (a, b) = (poly.pts[i], poly.pts[i + 1]);
            let n = ((hypot2(a, b) / step).ceil() as usize).max(1);
            for k in 0..=n {
                let p = [
                    a[0] + k as f64 / n as f64 * (b[0] - a[0]),
                    a[1] + k as f64 / n as f64 * (b[1] - a[1]),
                ];
                match (on, state(p)) {
                    (None, Some(v)) => {
                        on = Some(v);
                        cur.exposed_top = v;
                    }
                    (Some(side), Some(v)) if v != side => {
                        // Last point still on this side, refined towards the first beyond it.
                        let cut = bisect_predicate(prev, p, true, &|q| state(q) != Some(v));
                        cur.pts.push(cut);
                        cur.widths.push(w);
                        on = Some(v);
                        let next = FillPolyline {
                            pts: vec![cut],
                            widths: Vec::new(),
                            exposed_top: v,
                        };
                        out.push(std::mem::replace(&mut cur, next));
                    }
                    _ => {}
                }
                prev = p;
            }
            cur.pts.push(b);
            cur.widths.push(w);
        }
        out.push(cur);
    }
    out.retain(|p| !p.widths.is_empty() && p.widths.len() + 1 == p.pts.len());
    out
}

/// Chain contiguous fill segments into continuous polylines, then order those nearest first
/// (reversing any whose tail is nearer), so the nozzle hops between neighbours instead of
/// back across the layer in scan order.
pub(super) fn chain_fill_segments(segs: Vec<FillSeg>) -> Vec<FillPolyline> {
    order_nearest_first(chain_segments(&segs))
}

/// Join segments whose ends meet (within 0.05 mm) into polylines. Each polyline grows from
/// its seed segment's tail, then its head, always taking the nearest free end (lowest segment
/// index, `a` before `b`, on a tie). Ends are bucketed by cell, so each step looks at a handful.
fn chain_segments(segs: &[FillSeg]) -> Vec<FillPolyline> {
    const EPS: f64 = 0.05;
    let cell_of = |p: [f64; 2]| ((p[0] / EPS).floor() as i64, (p[1] / EPS).floor() as i64);
    // End `2 j` is `segs[j].a`, end `2 j + 1` is `segs[j].b`.
    let mut cells: HashMap<(i64, i64), Vec<u32>> = HashMap::with_capacity(2 * segs.len());
    for (j, s) in segs.iter().enumerate() {
        cells.entry(cell_of(s.a)).or_default().push(2 * j as u32);
        cells
            .entry(cell_of(s.b))
            .or_default()
            .push(2 * j as u32 + 1);
    }
    let mut used = vec![false; segs.len()];
    // The free end nearest `p` within `EPS`, as `(segment, ends at b)`.
    let nearest = |p: [f64; 2], used: &[bool]| -> Option<(usize, bool)> {
        let (cx, cy) = cell_of(p);
        let mut best: Option<(f64, u32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &e in cells.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let j = (e / 2) as usize;
                    if used[j] {
                        continue;
                    }
                    let q = if e.is_multiple_of(2) {
                        segs[j].a
                    } else {
                        segs[j].b
                    };
                    let d = hypot2(p, q);
                    let better = match best {
                        None => d < EPS,
                        Some((bd, be)) => d < bd || (d == bd && e < be),
                    };
                    if better {
                        best = Some((d, e));
                    }
                }
            }
        }
        best.map(|(_, e)| ((e / 2) as usize, e % 2 == 1))
    };

    let mut out = Vec::new();
    for i in 0..segs.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut pts = vec![segs[i].a, segs[i].b];
        let mut widths = vec![segs[i].width];
        // Grow forward from the tail, then (reversed) from the head.
        for pass in 0..2 {
            if pass == 1 {
                pts.reverse();
                widths.reverse();
            }
            while let Some((j, at_b)) = nearest(pts[pts.len() - 1], &used) {
                used[j] = true;
                let tail = pts[pts.len() - 1];
                let next_pt = if at_b { segs[j].a } else { segs[j].b };
                if hypot2(tail, next_pt) > 1e-5 {
                    pts.push(next_pt);
                    widths.push(segs[j].width);
                }
            }
        }
        if pts.len() >= 2 && widths.len() == pts.len() - 1 {
            out.push(FillPolyline {
                pts,
                widths,
                exposed_top: false,
            });
        }
    }
    out
}

/// Order polylines greedily nearest first: from the first one's tail, repeatedly the free
/// polyline with an end nearest the nozzle (lowest index, head before tail, on a tie), reversed
/// when that end is its tail. Ends sit on a grid searched ring by ring from the nozzle.
fn order_nearest_first(mut polys: Vec<FillPolyline>) -> Vec<FillPolyline> {
    let n = polys.len();
    if n <= 2 {
        return polys;
    }
    let mut taken = vec![false; n];
    let mut order: Vec<(usize, bool)> = Vec::with_capacity(n);
    order.push((0, false));
    taken[0] = true;
    let mut cursor = *polys[0].pts.last().unwrap();
    let mut grid = EndGrid::build(&polys, &taken);
    while order.len() < n {
        // Rebuild on the free ends once half are gone, so rings stay dense.
        if 2 * (n - order.len()) < grid.live {
            grid = EndGrid::build(&polys, &taken);
        }
        let (k, rev) = grid
            .nearest(&polys, &taken, cursor)
            .expect("a free polyline remains");
        taken[k] = true;
        order.push((k, rev));
        let p = &polys[k].pts;
        cursor = if rev { p[0] } else { p[p.len() - 1] };
    }
    let mut slots: Vec<Option<FillPolyline>> = polys.drain(..).map(Some).collect();
    order
        .into_iter()
        .map(|(k, rev)| {
            let mut poly = slots[k].take().unwrap();
            if rev {
                poly.pts.reverse();
                poly.widths.reverse();
            }
            poly
        })
        .collect()
}

/// Polyline ends (head `2 k`, tail `2 k + 1`) bucketed on a uniform grid.
struct EndGrid {
    lo: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    start: Vec<u32>,
    ends: Vec<u32>,
    /// Free polylines when built.
    live: usize,
}

impl EndGrid {
    fn end(polys: &[FillPolyline], e: u32) -> [f64; 2] {
        let p = &polys[(e / 2) as usize].pts;
        if e.is_multiple_of(2) {
            p[0]
        } else {
            p[p.len() - 1]
        }
    }

    fn build(polys: &[FillPolyline], taken: &[bool]) -> Self {
        let free: Vec<u32> = (0..polys.len() as u32)
            .filter(|&k| !taken[k as usize])
            .flat_map(|k| [2 * k, 2 * k + 1])
            .collect();
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for &e in &free {
            let p = Self::end(polys, e);
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let span = [(hi[0] - lo[0]).max(0.0), (hi[1] - lo[1]).max(0.0)];
        // About one end per cell.
        let cell = ((span[0] * span[1]) / free.len().max(1) as f64)
            .sqrt()
            .max(span[0].max(span[1]) / 4096.0)
            .max(0.05);
        let nx = (span[0] / cell).floor() as usize + 1;
        let ny = (span[1] / cell).floor() as usize + 1;
        let index = |p: [f64; 2]| {
            let i = (((p[0] - lo[0]) / cell).floor() as usize).min(nx - 1);
            let j = (((p[1] - lo[1]) / cell).floor() as usize).min(ny - 1);
            j * nx + i
        };
        let mut start = vec![0u32; nx * ny + 1];
        for &e in &free {
            start[index(Self::end(polys, e)) + 1] += 1;
        }
        for k in 0..nx * ny {
            start[k + 1] += start[k];
        }
        let mut fill = start.clone();
        let mut ends = vec![0u32; free.len()];
        for &e in &free {
            let k = index(Self::end(polys, e));
            ends[fill[k] as usize] = e;
            fill[k] += 1;
        }
        Self {
            lo,
            cell,
            nx,
            ny,
            start,
            ends,
            live: free.len() / 2,
        }
    }

    /// The free polyline end nearest `p`: `(polyline, is its tail)`.
    fn nearest(
        &self,
        polys: &[FillPolyline],
        taken: &[bool],
        p: [f64; 2],
    ) -> Option<(usize, bool)> {
        let c = |v: f64, l: f64, n: usize| {
            ((((v - l) / self.cell).floor()).max(0.0) as usize).min(n - 1)
        };
        let (ci, cj) = (c(p[0], self.lo[0], self.nx), c(p[1], self.lo[1], self.ny));
        // Distance from `p` to the nearest point outside the block of cells within `r` rings
        // of its own: every unvisited end is at least this far.
        let beyond = |r: usize| {
            let (i0, j0) = (ci.saturating_sub(r), cj.saturating_sub(r));
            let (i1, j1) = ((ci + r + 1).min(self.nx), (cj + r + 1).min(self.ny));
            let mut d = f64::INFINITY;
            if i0 > 0 {
                d = d.min(p[0] - (self.lo[0] + i0 as f64 * self.cell));
            }
            if j0 > 0 {
                d = d.min(p[1] - (self.lo[1] + j0 as f64 * self.cell));
            }
            if i1 < self.nx {
                d = d.min(self.lo[0] + i1 as f64 * self.cell - p[0]);
            }
            if j1 < self.ny {
                d = d.min(self.lo[1] + j1 as f64 * self.cell - p[1]);
            }
            d.max(0.0)
        };
        let mut best: Option<(f64, u32)> = None;
        let visit = |i: usize, j: usize, best: &mut Option<(f64, u32)>| {
            let k = j * self.nx + i;
            for &e in &self.ends[self.start[k] as usize..self.start[k + 1] as usize] {
                if taken[(e / 2) as usize] {
                    continue;
                }
                let d = hypot2(p, Self::end(polys, e));
                if best.is_none_or(|(bd, be)| d < bd || (d == bd && e < be)) {
                    *best = Some((d, e));
                }
            }
        };
        for r in 0..self.nx.max(self.ny) {
            // The ring of cells exactly `r` from `(ci, cj)`, clipped to the grid.
            let (i0, j0) = (ci as isize - r as isize, cj as isize - r as isize);
            let (i1, j1) = (ci + r, cj + r);
            for j in j0.max(0) as usize..=j1.min(self.ny - 1) {
                if j as isize == j0 || j == j1 {
                    for i in i0.max(0) as usize..=i1.min(self.nx - 1) {
                        visit(i, j, &mut best);
                    }
                } else {
                    if i0 >= 0 {
                        visit(i0 as usize, j, &mut best);
                    }
                    if i1 < self.nx {
                        visit(i1, j, &mut best);
                    }
                }
            }
            // Strictly nearer than anything unvisited: no tie can hide beyond.
            if best.is_some_and(|(bd, _)| bd < beyond(r)) {
                break;
            }
        }
        best.map(|(_, e)| ((e / 2) as usize, e % 2 == 1))
    }
}

#[cfg(test)]
mod tests {
    use super::super::lattice::generate_gyroid_segments;
    use super::*;

    fn travel(polys: &[FillPolyline]) -> f64 {
        polys
            .windows(2)
            .map(|w| hypot2(*w[0].pts.last().unwrap(), w[1].pts[0]))
            .sum()
    }

    /// Every segment once, as an unordered pair of ends with its width, sorted.
    fn segment_set(polys: &[FillPolyline]) -> Vec<[u64; 5]> {
        let mut v: Vec<[u64; 5]> = polys
            .iter()
            .flat_map(|p| {
                p.pts.windows(2).zip(&p.widths).map(|(w, &width)| {
                    let (a, b) = if (w[0][0], w[0][1]) <= (w[1][0], w[1][1]) {
                        (w[0], w[1])
                    } else {
                        (w[1], w[0])
                    };
                    [a[0], a[1], b[0], b[1], width].map(f64::to_bits)
                })
            })
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn nearest_first_reorders_without_changing_a_bead() {
        // A gyroid over a plate pierced by a grid of bores, so polylines are many and scattered.
        let plate = |p: [f64; 2]| {
            let bore = |c: f64| (c / 6.0).round() * 6.0;
            (p[0] - bore(p[0])).hypot(p[1] - bore(p[1])) > 1.5
        };
        let mut settings = crate::SliceConfig::default().derive().unwrap();
        settings.infill_width_mm = 0.45;
        settings.infill_density = 0.2;
        let segs = generate_gyroid_segments(
            [-20.0, -20.0, 1.0],
            [20.0, 20.0, 1.0],
            1.0,
            &settings,
            &plate,
            &|_, _| true,
            &|_| 1.0,
        );
        let scan = chain_segments(&segs);
        let ordered = order_nearest_first(scan.clone());
        assert!(scan.len() > 50, "{}", scan.len());
        assert_eq!(segment_set(&scan), segment_set(&ordered));
        let volume = |ps: &[FillPolyline]| -> f64 {
            ps.iter()
                .flat_map(|p| {
                    p.pts
                        .windows(2)
                        .zip(&p.widths)
                        .map(|(w, &wd)| hypot2(w[0], w[1]) * wd)
                })
                .sum()
        };
        assert!((volume(&scan) - volume(&ordered)).abs() <= 1e-9 * volume(&scan));
        let (t_scan, t_near) = (travel(&scan), travel(&ordered));
        println!(
            "{} polylines: travel {t_scan:.0} mm in scan order, {t_near:.0} mm nearest first",
            scan.len()
        );
        assert!(t_near < 0.25 * t_scan, "{t_near} vs {t_scan}");
    }
}
