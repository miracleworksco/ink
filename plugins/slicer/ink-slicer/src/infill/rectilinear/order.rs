//! Connected-island grouping, monotonic DAG construction, and nearest-first emission of
//! `Gamma_0` perimeters and interior scanlines.

use super::super::FillPolyline;
use super::boundary::PerimeterPath;
use crate::contour::{hypot2, point_to_segment_distance, union_join, union_root};

/// One eroded interior scanline segment ready for monotonic lobe-by-lobe emission.
pub(super) struct ScanSeg {
    pub(super) row: usize,
    pub(super) u_lo: f64,
    pub(super) u_hi: f64,
    pub(super) lo: [f64; 2],
    pub(super) hi: [f64; 2],
    pub(super) width: f64,
}

/// Group interior scanlines into connected monotonic islands, assign each `Gamma_0` perimeter path
/// to its nearest island, and emit island-by-island (nearest-first): outer `Gamma_0` rotated to
/// touch the first scanline, then unconnected monotonic scanlines (lobe-by-lobe, alternating
/// direction), emitting each hole `Gamma_0` inline when the cursor arrives within `1.0 mm`.
pub(super) fn emit_monotonic_islands<F: Fn([f64; 2]) -> bool>(
    scan_segs: &[ScanSeg],
    perims: &[PerimeterPath],
    n_raw_rows: usize,
    spacing: f64,
    bead_width_mm: f64,
    in_region: &F,
) -> Vec<FillPolyline> {
    let n = scan_segs.len();
    let mut up: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut below = vec![0usize; n];
    let mut parent: Vec<usize> = (0..n).collect();
    let mut by_row: Vec<Vec<usize>> = vec![Vec::new(); n_raw_rows];
    for (idx, s) in scan_segs.iter().enumerate() {
        by_row[s.row].push(idx);
    }
    let max_step_hop = 2.2 * spacing;
    for r in 0..n_raw_rows.saturating_sub(1) {
        for &a in &by_row[r] {
            for &b in &by_row[r + 1] {
                let (sa, sb) = (&scan_segs[a], &scan_segs[b]);
                let overlap = sa.u_lo <= sb.u_hi && sb.u_lo <= sa.u_hi;
                let close_end = !overlap
                    && (hypot2(sa.hi, sb.hi) <= max_step_hop
                        || hypot2(sa.lo, sb.lo) <= max_step_hop)
                    && (in_region([0.5 * (sa.hi[0] + sb.hi[0]), 0.5 * (sa.hi[1] + sb.hi[1])])
                        || in_region([0.5 * (sa.lo[0] + sb.lo[0]), 0.5 * (sa.lo[1] + sb.lo[1])]));
                if overlap || close_end {
                    up[a].push(b);
                    below[b] += 1;
                    union_join(&mut parent, a, b);
                }
            }
        }
    }

    let mut island_of = vec![usize::MAX; n];
    let mut islands: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        let root = union_root(&mut parent, i);
        if island_of[root] == usize::MAX {
            island_of[root] = islands.len();
            islands.push(Vec::new());
        }
        islands[island_of[root]].push(i);
    }

    // Assign every `PerimeterPath` to its nearest scanline island using per-island AABB pruning.
    let island_boxes: Vec<([f64; 2], [f64; 2])> = islands
        .iter()
        .map(|isl| {
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            for &si in isl {
                let s = &scan_segs[si];
                for p in [s.lo, s.hi] {
                    lo[0] = lo[0].min(p[0]);
                    lo[1] = lo[1].min(p[1]);
                    hi[0] = hi[0].max(p[0]);
                    hi[1] = hi[1].max(p[1]);
                }
            }
            (lo, hi)
        })
        .collect();
    let mut island_outers: Vec<Vec<usize>> = vec![Vec::new(); islands.len()];
    let mut island_holes: Vec<Vec<usize>> = vec![Vec::new(); islands.len()];
    let mut extra_perims: Vec<usize> = Vec::new();
    let max_assign_dist = 4.0 * spacing;
    for (pi, perim) in perims.iter().enumerate() {
        let stride = (perim.pts.len() / 16).max(1);
        let mut plo = [f64::INFINITY; 2];
        let mut phi = [f64::NEG_INFINITY; 2];
        for &p in perim.pts.iter().step_by(stride) {
            plo[0] = plo[0].min(p[0]);
            plo[1] = plo[1].min(p[1]);
            phi[0] = phi[0].max(p[0]);
            phi[1] = phi[1].max(p[1]);
        }
        let mut best: Option<(f64, usize)> = None;
        for (isl_id, isl) in islands.iter().enumerate() {
            let (ilo, ihi) = island_boxes[isl_id];
            let dx = (ilo[0] - phi[0]).max(plo[0] - ihi[0]).max(0.0);
            let dy = (ilo[1] - phi[1]).max(plo[1] - ihi[1]).max(0.0);
            let lb = dx.hypot(dy);
            let cap = best.map_or(max_assign_dist, |(bd, _)| bd);
            if lb > cap {
                continue;
            }
            let d = isl
                .iter()
                .flat_map(|&si| {
                    let s = &scan_segs[si];
                    perim
                        .pts
                        .iter()
                        .step_by(stride)
                        .map(move |&p| point_to_segment_distance(p, s.lo, s.hi))
                })
                .fold(f64::INFINITY, f64::min);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, isl_id));
            }
        }
        match best {
            Some((d, isl_id)) if d <= max_assign_dist => {
                if perim.is_hole {
                    island_holes[isl_id].push(pi);
                } else {
                    island_outers[isl_id].push(pi);
                }
            }
            _ => extra_perims.push(pi),
        }
    }

    let entry = |i: usize, p: [f64; 2]| -> (f64, [f64; 2], [f64; 2]) {
        let s = &scan_segs[i];
        let (dl, dh) = (hypot2(p, s.lo), hypot2(p, s.hi));
        if dh < dl {
            (dh, s.hi, s.lo)
        } else {
            (dl, s.lo, s.hi)
        }
    };
    let emit_perim = |out: &mut Vec<FillPolyline>,
                      perim: &PerimeterPath,
                      anchor: Option<[f64; 2]>|
     -> [f64; 2] {
        let mut pts = perim.pts.clone();
        if perim.closed {
            if let Some(a) = anchor {
                let best_k = (0..pts.len())
                    .min_by(|&i, &j| hypot2(pts[i], a).total_cmp(&hypot2(pts[j], a)))
                    .unwrap_or(0);
                pts.rotate_left(best_k);
            }
            pts.push(pts[0]);
        } else if let Some(a) = anchor
            && hypot2(*pts.last().unwrap(), a) < hypot2(pts[0], a)
        {
            pts.reverse();
        }
        let end = *pts.last().unwrap();
        let widths = vec![bead_width_mm; pts.len() - 1];
        out.push(FillPolyline {
            pts,
            widths,
            exposed_top: false,
        });
        end
    };

    let mut out: Vec<FillPolyline> = Vec::with_capacity(n + perims.len());
    let mut pending = below.clone();
    let starts: Vec<Vec<usize>> = islands
        .iter()
        .map(|isl| isl.iter().copied().filter(|&i| below[i] == 0).collect())
        .collect();
    let mut island_done = vec![false; islands.len()];
    let mut cursor: Option<[f64; 2]> = None;

    for _ in 0..islands.len() {
        let next = match cursor {
            None => 0,
            Some(p) => (0..islands.len())
                .filter(|&k| !island_done[k])
                .min_by(|&a, &b| {
                    let d = |k: usize| {
                        starts[k]
                            .iter()
                            .map(|&i| entry(i, p).0)
                            .fold(f64::INFINITY, f64::min)
                    };
                    d(a).total_cmp(&d(b))
                })
                .unwrap_or(0),
        };
        island_done[next] = true;

        let nearest_ready = |ready: &[usize], cursor: Option<[f64; 2]>| {
            cursor.map_or(0, |p| {
                (0..ready.len())
                    .min_by(|&a, &b| entry(ready[a], p).0.total_cmp(&entry(ready[b], p).0))
                    .unwrap_or(0)
            })
        };
        let mut ready = starts[next].clone();
        let first_scan_pt = if ready.is_empty() {
            cursor
        } else {
            let k0 = nearest_ready(&ready, cursor);
            Some(cursor.map_or(scan_segs[ready[k0]].lo, |p| entry(ready[k0], p).1))
        };

        for &pi in &island_outers[next] {
            cursor = Some(emit_perim(&mut out, &perims[pi], first_scan_pt));
        }
        let mut unemitted_holes = island_holes[next].clone();

        while !ready.is_empty() {
            let k = nearest_ready(&ready, cursor);
            let mut i = ready.swap_remove(k);
            loop {
                if let Some(c) = cursor
                    && !unemitted_holes.is_empty()
                {
                    let mut h = 0;
                    while h < unemitted_holes.len() {
                        let pi = unemitted_holes[h];
                        let d_hole = perims[pi]
                            .pts
                            .iter()
                            .map(|&pt| hypot2(pt, c))
                            .fold(f64::INFINITY, f64::min);
                        if d_hole <= 1.0 {
                            unemitted_holes.swap_remove(h);
                            cursor = Some(emit_perim(&mut out, &perims[pi], Some(c)));
                        } else {
                            h += 1;
                        }
                    }
                }
                let (a, b) = cursor.map_or((scan_segs[i].lo, scan_segs[i].hi), |p| {
                    let (_, a, b) = entry(i, p);
                    (a, b)
                });
                out.push(FillPolyline {
                    pts: vec![a, b],
                    widths: vec![scan_segs[i].width],
                    exposed_top: false,
                });
                cursor = Some(b);

                for &j in &up[i] {
                    pending[j] -= 1;
                    if pending[j] == 0 {
                        ready.push(j);
                    }
                }
                let Some(k) = (0..ready.len())
                    .filter(|&k| up[i].contains(&ready[k]))
                    .min_by(|&x, &y| entry(ready[x], b).0.total_cmp(&entry(ready[y], b).0))
                else {
                    break;
                };
                i = ready.swap_remove(k);
            }
        }

        for pi in unemitted_holes {
            cursor = Some(emit_perim(&mut out, &perims[pi], cursor));
        }
    }

    for pi in extra_perims {
        cursor = Some(emit_perim(&mut out, &perims[pi], cursor));
    }
    out
}
