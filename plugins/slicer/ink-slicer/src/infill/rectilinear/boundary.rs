//! Boundary loop extraction (`Gamma_0`), corner snapping, narrow-channel trimming, and
//! parallel-wall detection for monotonic rectilinear skin/infill regions.

use super::super::segments::bisect_predicate;
use super::RowSeg;
use crate::contour::{hypot2, shoelace_area};
use std::collections::HashMap;

/// Oriented perimeter path extracted from `Gamma_0 = partial Omega_0` (either a complete closed
/// outer/hole loop, or an open wide-end segment after collapsing narrow channels `< 1.12 p`).
pub(super) struct PerimeterPath {
    pub(super) pts: Vec<[f64; 2]>,
    pub(super) closed: bool,
    pub(super) is_hole: bool,
}

/// A long straight run of `Gamma_0` parallel to `dir` (`|sin(theta)| < 0.03`, length `>= 1.5 mm`).
#[derive(Clone, Copy)]
pub(super) struct ParallelWall {
    pub(super) v: f64,
    pub(super) u_lo: f64,
    pub(super) u_hi: f64,
    /// `+1.0` if interior (`in_region`) is on the `+v` side, `-1.0` if on the `-v` side.
    pub(super) in_sign: f64,
}

/// Extract closed, consistently oriented boundary loops of `in_region` (`in_region == true` on the
/// left: CCW outer loops, CW hole loops) via Marching Squares on a `(u, v)` grid restricted to
/// cells near occupied scanlines, followed by exact sharp-corner apex snapping and subdivision.
#[allow(clippy::too_many_arguments)]
pub(super) fn extract_boundary_loops<F: Fn([f64; 2]) -> bool>(
    u_lo: f64,
    u_hi: f64,
    v_lo: f64,
    v_hi: f64,
    u_anchor: f64,
    v_anchor: f64,
    v_min: f64,
    spacing: f64,
    segs: &[RowSeg],
    row_start: &[usize],
    dir: [f64; 2],
    perp: [f64; 2],
    step: f64,
    simplify_tol: f64,
    max_seg_len: f64,
    in_region: &F,
) -> Vec<Vec<[f64; 2]>> {
    let at = |u: f64, v: f64| [u * dir[0] + v * perp[0], u * dir[1] + v * perp[1]];
    let u0 = u_anchor + (((u_lo - u_anchor) / step).floor() - 1.0) * step;
    let v0 = v_anchor + (((v_lo - v_anchor) / step).floor() - 1.0) * step;
    let nu = (((u_hi - u0) / step).ceil() as usize + 2).max(3);
    let nv = (((v_hi - v0) / step).ceil() as usize + 2).max(3);
    let n_rows = row_start.len().saturating_sub(1);
    let (u_margin, inner_margin) = (1.2 * spacing, 0.85 * spacing);

    let mut grid = vec![false; nu * nv];
    let mut any_in = false;
    let mut row_spans: Vec<(f64, f64)> = Vec::new();
    for j in 1..nv - 1 {
        let v = v0 + j as f64 * step;
        row_spans.clear();
        let rf = (v - v_min) / spacing - 0.5;
        let r0 = (rf - 1.5).floor().max(0.0) as usize;
        let r1 = ((rf + 1.5).ceil().max(0.0) as usize + 1).min(n_rows);
        for r in r0..r1 {
            for s in &segs[row_start[r]..row_start[r + 1]] {
                row_spans.push((s.u_lo - u_margin, s.u_hi + u_margin));
            }
        }
        if row_spans.is_empty() {
            continue;
        }
        // Sort and merge overlapping U spans so we visit only occupied `i` ranges directly.
        row_spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged_len = 0usize;
        for idx in 0..row_spans.len() {
            let (a, b) = row_spans[idx];
            if merged_len > 0 && a <= row_spans[merged_len - 1].1 {
                row_spans[merged_len - 1].1 = row_spans[merged_len - 1].1.max(b);
            } else {
                row_spans[merged_len] = (a, b);
                merged_len += 1;
            }
        }
        row_spans.truncate(merged_len);

        let r_lo = (rf.floor() as isize).clamp(0, n_rows as isize - 1) as usize;
        let r_hi = (rf.ceil() as isize).clamp(0, n_rows as isize - 1) as usize;
        let bracket_ok = rf >= 0.0 && rf <= (n_rows.saturating_sub(1)) as f64;
        let segs_lo = &segs[row_start[r_lo]..row_start[r_lo + 1]];
        let segs_hi = &segs[row_start[r_hi]..row_start[r_hi + 1]];
        let row_off = j * nu;
        for &(sa, sb) in &row_spans {
            let i_start = (((sa - u0) / step).ceil().max(1.0) as usize).min(nu - 1);
            let i_end = (((sb - u0) / step).floor().max(0.0) as usize).min(nu - 2);
            if i_start > i_end {
                continue;
            }
            for i in i_start..=i_end {
                let u = u0 + i as f64 * step;
                let deep_in = bracket_ok
                    && segs_lo
                        .iter()
                        .any(|s| u >= s.u_lo + inner_margin && u <= s.u_hi - inner_margin)
                    && segs_hi
                        .iter()
                        .any(|s| u >= s.u_lo + inner_margin && u <= s.u_hi - inner_margin);
                let inside = deep_in || in_region(at(u, v));
                grid[row_off + i] = inside;
                any_in |= inside;
            }
        }
    }
    if !any_in {
        return Vec::new();
    }

    let mut h_pts: HashMap<(usize, usize), [f64; 2]> = HashMap::new();
    let mut v_pts: HashMap<(usize, usize), [f64; 2]> = HashMap::new();
    let mut horiz = |ix: usize, iy: usize| -> [f64; 2] {
        *h_pts.entry((ix, iy)).or_insert_with(|| {
            let v = v0 + iy as f64 * step;
            let (pa, pb) = (
                at(u0 + ix as f64 * step, v),
                at(u0 + (ix + 1) as f64 * step, v),
            );
            bisect_predicate(pa, pb, grid[iy * nu + ix], in_region)
        })
    };
    let mut vert = |ix: usize, iy: usize| -> [f64; 2] {
        *v_pts.entry((ix, iy)).or_insert_with(|| {
            let u = u0 + ix as f64 * step;
            let (pa, pb) = (
                at(u, v0 + iy as f64 * step),
                at(u, v0 + (iy + 1) as f64 * step),
            );
            bisect_predicate(pa, pb, grid[iy * nu + ix], in_region)
        })
    };

    let mut dir_segs: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for j in 0..nv - 1 {
        for i in 0..nu - 1 {
            let mask = (grid[j * nu + i] as u8)
                | ((grid[j * nu + i + 1] as u8) << 1)
                | ((grid[(j + 1) * nu + i + 1] as u8) << 2)
                | ((grid[(j + 1) * nu + i] as u8) << 3);
            match mask {
                1 => dir_segs.push((horiz(i, j), vert(i, j))),
                14 => dir_segs.push((vert(i, j), horiz(i, j))),
                2 => dir_segs.push((vert(i + 1, j), horiz(i, j))),
                13 => dir_segs.push((horiz(i, j), vert(i + 1, j))),
                3 => dir_segs.push((vert(i + 1, j), vert(i, j))),
                12 => dir_segs.push((vert(i, j), vert(i + 1, j))),
                4 => dir_segs.push((horiz(i, j + 1), vert(i + 1, j))),
                11 => dir_segs.push((vert(i + 1, j), horiz(i, j + 1))),
                6 => dir_segs.push((horiz(i, j + 1), horiz(i, j))),
                9 => dir_segs.push((horiz(i, j), horiz(i, j + 1))),
                7 => dir_segs.push((horiz(i, j + 1), vert(i, j))),
                8 => dir_segs.push((vert(i, j), horiz(i, j + 1))),
                5 => {
                    let mid = at(u0 + (i as f64 + 0.5) * step, v0 + (j as f64 + 0.5) * step);
                    if in_region(mid) {
                        dir_segs.push((horiz(i, j + 1), vert(i, j)));
                        dir_segs.push((horiz(i, j), vert(i + 1, j)));
                    } else {
                        dir_segs.push((horiz(i, j), vert(i, j)));
                        dir_segs.push((horiz(i, j + 1), vert(i + 1, j)));
                    }
                }
                10 => {
                    let mid = at(u0 + (i as f64 + 0.5) * step, v0 + (j as f64 + 0.5) * step);
                    if in_region(mid) {
                        dir_segs.push((vert(i + 1, j), horiz(i, j + 1)));
                        dir_segs.push((vert(i, j), horiz(i, j)));
                    } else {
                        dir_segs.push((vert(i + 1, j), horiz(i, j)));
                        dir_segs.push((vert(i, j), horiz(i, j + 1)));
                    }
                }
                _ => {}
            }
        }
    }

    let key = |p: [f64; 2]| [p[0].to_bits(), p[1].to_bits()];
    let mut adj: HashMap<[u64; 2], Vec<usize>> = HashMap::with_capacity(dir_segs.len());
    for (idx, &(a, _)) in dir_segs.iter().enumerate() {
        adj.entry(key(a)).or_default().push(idx);
    }
    let mut used = vec![false; dir_segs.len()];
    let mut loops = Vec::new();
    for start_idx in 0..dir_segs.len() {
        if used[start_idx] {
            continue;
        }
        used[start_idx] = true;
        let (s0, mut cur) = dir_segs[start_idx];
        let mut pts = vec![s0];
        if hypot2(s0, cur) > 1e-6 {
            pts.push(cur);
        }
        let start_key = key(s0);
        while key(cur) != start_key {
            let Some(j) = adj
                .get(&key(cur))
                .and_then(|list| list.iter().copied().find(|&j| !used[j]))
            else {
                break;
            };
            used[j] = true;
            cur = dir_segs[j].1;
            if key(cur) != start_key && hypot2(*pts.last().unwrap(), cur) > 1e-6 {
                pts.push(cur);
            }
        }
        if pts.len() >= 3 {
            let snapped = snap_sharp_corners(&pts, step, in_region);
            let simplified = simplify_and_subdivide_loop(&snapped, simplify_tol, max_seg_len);
            if simplified.len() >= 3 {
                loops.push(simplified);
            }
        }
    }
    loops
}

/// Recover exact sharp corners that Marching Squares chamfered across a single cell by
/// intersecting adjacent incoming/outgoing tangents whenever a short chamfer edge bridges a
/// turn `> 55°`, clamping the apex onto `in_region` via bisection so wall clearance is preserved.
fn snap_sharp_corners<F: Fn([f64; 2]) -> bool>(
    pts: &[[f64; 2]],
    ms_step: f64,
    in_region: &F,
) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n < 4 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(n + 8);
    let (max_chamfer, max_reach) = (1.6 * ms_step, 1.3 * ms_step);
    for i in 0..n {
        let (p_prev, p0, p1, p_next) = (
            pts[(i + n - 1) % n],
            pts[i],
            pts[(i + 1) % n],
            pts[(i + 2) % n],
        );
        out.push(p0);
        let seg_len = hypot2(p0, p1);
        let (l1, l2) = (hypot2(p_prev, p0), hypot2(p1, p_next));
        if seg_len < 1e-4 || seg_len > max_chamfer || l1 < 0.15 * ms_step || l2 < 0.15 * ms_step {
            continue;
        }
        let t1 = [(p0[0] - p_prev[0]) / l1, (p0[1] - p_prev[1]) / l1];
        let t2 = [(p_next[0] - p1[0]) / l2, (p_next[1] - p1[1]) / l2];
        let denom = t1[0] * t2[1] - t1[1] * t2[0];
        if t1[0] * t2[0] + t1[1] * t2[1] < 0.55 && denom.abs() > 0.25 {
            let s = ((p1[0] - p0[0]) * t2[1] - (p1[1] - p0[1]) * t2[0]) / denom;
            let u = ((p1[0] - p0[0]) * t1[1] - (p1[1] - p0[1]) * t1[0]) / denom;
            if s > 0.0 && u < 0.0 && s <= max_reach && (-u) <= max_reach {
                let mut apex = [p0[0] + s * t1[0], p0[1] + s * t1[1]];
                if !in_region(apex) {
                    let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
                    if in_region(mid) {
                        apex = bisect_predicate(mid, apex, true, in_region);
                    }
                }
                if in_region(apex)
                    && (1e-4..=max_reach).contains(&hypot2(p0, apex))
                    && (1e-4..=max_reach).contains(&hypot2(apex, p1))
                {
                    out.push(apex);
                }
            }
        }
    }
    out
}

/// Simplify nearly-collinear vertices on a closed loop while keeping chord deviation `<= tol`,
/// preserving sharp corners, and subdividing every edge to `<= max_seg_len` so scanline-pitch
/// checks (`len > 1.0`) measure only true scanlines.
fn simplify_and_subdivide_loop(pts: &[[f64; 2]], tol: f64, max_seg_len: f64) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n < 3 {
        return pts.to_vec();
    }
    let mut simp = Vec::with_capacity(n);
    simp.push(pts[0]);
    let mut anchor = 0usize;
    for i in 1..n {
        let (a, b, next) = (pts[anchor], pts[i], pts[(i + 1) % n]);
        let ab = hypot2(a, next);
        let can_drop = ab <= max_seg_len
            && ab >= 1e-9
            && (anchor + 1..=i).all(|k| {
                let p = pts[k];
                ((p[0] - a[0]) * (next[1] - a[1]) - (p[1] - a[1]) * (next[0] - a[0])).abs() / ab
                    <= tol
            });
        if !can_drop {
            if hypot2(*simp.last().unwrap(), b) > 1e-4 {
                simp.push(b);
            }
            anchor = i;
        }
    }
    while simp.len() > 2 && hypot2(*simp.last().unwrap(), simp[0]) <= 1e-4 {
        simp.pop();
    }
    if simp.len() < 3 {
        return simp;
    }
    let m = simp.len();
    let mut out = Vec::with_capacity(m);
    for i in 0..m {
        let (a, b) = (simp[i], simp[(i + 1) % m]);
        out.push(a);
        let d = hypot2(a, b);
        if d > max_seg_len {
            let steps = (d / max_seg_len).ceil() as usize;
            for k in 1..steps {
                let t = k as f64 / steps as f64;
                out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
    }
    out
}

/// Collapse narrow channels (`W < 1.12 p`, e.g. 2.5–3.0 mm strips and tapered wedge tips) out of
/// `Gamma_0` so they are filled by a single variable-width medial bead instead of doubled loops.
/// Returns `(kept_perimeters, per_loop_kept_edge_flags)` so scanlines never emit stubs inside
/// trimmed narrow channels.
pub(super) fn trim_narrow_channels<F: Fn([f64; 2]) -> bool>(
    raw_loops: &[Vec<[f64; 2]>],
    spacing: f64,
    in_region: &F,
) -> (Vec<PerimeterPath>, Vec<Vec<bool>>) {
    let (narrow_thresh, min_open_len) = (1.12 * spacing, 3.0 * spacing);
    let mut out = Vec::with_capacity(raw_loops.len());
    let mut edge_kept_all = Vec::with_capacity(raw_loops.len());

    for lp in raw_loops {
        let m = lp.len();
        if m < 3 {
            edge_kept_all.push(Vec::new());
            continue;
        }
        if shoelace_area(lp) < 0.0 {
            edge_kept_all.push(vec![true; m]);
            out.push(PerimeterPath {
                pts: lp.clone(),
                closed: true,
                is_hole: true,
            });
            continue;
        }
        let keep_edge: Vec<bool> = (0..m)
            .map(|i| {
                let (a, b) = (lp[i], lp[(i + 1) % m]);
                let len = hypot2(a, b);
                if len < 1e-6 {
                    return false;
                }
                let n_in = [-(b[1] - a[1]) / len, (b[0] - a[0]) / len];
                let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                [0.30, 0.60, 0.90, 1.0].iter().all(|&f| {
                    let d = f * narrow_thresh;
                    in_region([mid[0] + d * n_in[0], mid[1] + d * n_in[1]])
                })
            })
            .collect();

        let Some(start_false) = keep_edge.iter().position(|&k| !k) else {
            edge_kept_all.push(keep_edge);
            out.push(PerimeterPath {
                pts: lp.clone(),
                closed: true,
                is_hole: false,
            });
            continue;
        };
        let mut final_kept = vec![false; m];
        let mut k = 0usize;
        while k < m {
            if !keep_edge[(start_false + k) % m] {
                k += 1;
                continue;
            }
            let mut run_end = k + 1;
            while run_end < m && keep_edge[(start_false + run_end) % m] {
                run_end += 1;
            }
            let mut pts = vec![lp[(start_false + k) % m]];
            let mut arc_len = 0.0;
            for pos in k..run_end {
                let nxt = lp[(start_false + pos + 1) % m];
                arc_len += hypot2(*pts.last().unwrap(), nxt);
                pts.push(nxt);
            }
            if pts.len() >= 2 && arc_len >= min_open_len {
                for pos in k..run_end {
                    final_kept[(start_false + pos) % m] = true;
                }
                out.push(PerimeterPath {
                    pts,
                    closed: false,
                    is_hole: false,
                });
            }
            k = run_end;
        }
        edge_kept_all.push(final_kept);
    }
    (out, edge_kept_all)
}

/// Extract long straight runs (`length >= 1.5 mm`, `|sin(theta)| < 0.03`, sagitta `<= 0.025 mm`)
/// of kept `Gamma_0` perimeter paths parallel to `dir` for parallel-wall clipping and exact
/// Voronoi width sizing. Tight straightness keeps curved dome/disc tangents out of `par_walls`.
pub(super) fn extract_parallel_walls(
    perims: &[PerimeterPath],
    dir: [f64; 2],
    perp: [f64; 2],
) -> Vec<ParallelWall> {
    let u_of = |p: [f64; 2]| p[0] * dir[0] + p[1] * dir[1];
    let v_of = |p: [f64; 2]| p[0] * perp[0] + p[1] * perp[1];
    let mut walls = Vec::new();
    for perim in perims {
        let n = perim.pts.len();
        let n_edges = if perim.closed { n } else { n.saturating_sub(1) };
        let edge_par = |i: usize| -> Option<(f64, f64, f64, f64)> {
            let (a, b) = (perim.pts[i], perim.pts[(i + 1) % n]);
            let len = hypot2(a, b);
            if len < 1e-6
                || (((b[0] - a[0]) * perp[0] + (b[1] - a[1]) * perp[1]) / len).abs() >= 0.03
            {
                return None;
            }
            let n_in = [-(b[1] - a[1]) / len, (b[0] - a[0]) / len];
            let in_sign = if n_in[0] * perp[0] + n_in[1] * perp[1] >= 0.0 {
                1.0
            } else {
                -1.0
            };
            let (ua, ub) = (u_of(a), u_of(b));
            Some((0.5 * (v_of(a) + v_of(b)), ua.min(ub), ua.max(ub), in_sign))
        };
        let start = if perim.closed {
            (0..n_edges).find(|&i| edge_par(i).is_none()).unwrap_or(0)
        } else {
            0
        };
        let mut k = 0usize;
        while k < n_edges {
            let Some((v0, mut u_lo, mut u_hi, sign0)) = edge_par((start + k) % n_edges) else {
                k += 1;
                continue;
            };
            let (mut v_sum, mut len_sum, mut v_min_run, mut v_max_run) =
                (v0 * (u_hi - u_lo), u_hi - u_lo, v0, v0);
            let mut run = k + 1;
            while run < n_edges {
                if let Some((vj, uj0, uj1, signj)) = edge_par((start + run) % n_edges)
                    && signj == sign0
                    && v_max_run.max(vj) - v_min_run.min(vj) <= 0.025
                {
                    let seg_l = uj1 - uj0;
                    u_lo = u_lo.min(uj0);
                    u_hi = u_hi.max(uj1);
                    v_sum += vj * seg_l;
                    len_sum += seg_l;
                    v_min_run = v_min_run.min(vj);
                    v_max_run = v_max_run.max(vj);
                    run += 1;
                } else {
                    break;
                }
            }
            if u_hi - u_lo >= 1.5 && len_sum > 1e-6 {
                walls.push(ParallelWall {
                    v: v_sum / len_sum,
                    u_lo,
                    u_hi,
                    in_sign: sign0,
                });
            }
            k = run;
        }
    }
    walls
}
