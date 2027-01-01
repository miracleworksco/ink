//! Trace boundary loops on the footprint grid and collapse their tiny bevels.

use super::{Footprint, dist2};
use std::collections::HashMap;

/// Grid-edge crossing offset from the `true` vertex toward the `false` vertex (in cell units):
/// the staircase runs essentially through the outermost reachable cell centres (`0.001` cells =
/// ~0.0004 mm), the innermost a perimeter vertex is ever placed.
const ISO_OFFSET: f64 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum GridEdge {
    H(usize, usize),
    V(usize, usize),
}

/// Closed 2D `(u, v)` boundary staircases (outer perimeters counter-clockwise and any hole
/// perimeters clockwise, the footprint always on the left) through the outermost samples of
/// every connected component of `fp.runs`.
pub(super) fn staircase_loops(fp: &Footprint) -> Vec<Vec<[f64; 2]>> {
    let mut run_mask = vec![false; fp.nu * fp.nv];
    let mut any = false;
    for (j, row_runs) in fp.runs.iter().enumerate() {
        for &(a, b) in row_runs {
            for i in a..=b {
                run_mask[j * fp.nu + i] = true;
                any = true;
            }
        }
    }
    if !any {
        return Vec::new();
    }

    let pnu = fp.nu + 2;
    let pnv = fp.nv + 2;
    let inside = |pi: usize, pj: usize| -> bool {
        pi >= 1 && pi <= fp.nu && pj >= 1 && pj <= fp.nv && run_mask[(pj - 1) * fp.nu + (pi - 1)]
    };

    // Build directed edge graph keeping `inside == true` on the left of every segment
    // (outer boundaries CCW, internal hole boundaries CW).
    let mut next_edge: HashMap<GridEdge, GridEdge> = HashMap::new();
    for pj in 0..pnv - 1 {
        for pi in 0..pnu - 1 {
            let c0 = inside(pi, pj);
            let c1 = inside(pi + 1, pj);
            let c2 = inside(pi + 1, pj + 1);
            let c3 = inside(pi, pj + 1);
            let mask =
                (u8::from(c0)) | (u8::from(c1) << 1) | (u8::from(c2) << 2) | (u8::from(c3) << 3);
            let bottom = GridEdge::H(pi, pj);
            let right = GridEdge::V(pi + 1, pj);
            let top = GridEdge::H(pi, pj + 1);
            let left = GridEdge::V(pi, pj);
            match mask {
                0 | 15 => {}
                1 => {
                    next_edge.insert(bottom, left);
                }
                2 => {
                    next_edge.insert(right, bottom);
                }
                3 => {
                    next_edge.insert(right, left);
                }
                4 => {
                    next_edge.insert(top, right);
                }
                5 => {
                    next_edge.insert(bottom, left);
                    next_edge.insert(top, right);
                }
                6 => {
                    next_edge.insert(top, bottom);
                }
                7 => {
                    next_edge.insert(top, left);
                }
                8 => {
                    next_edge.insert(left, top);
                }
                9 => {
                    next_edge.insert(bottom, top);
                }
                10 => {
                    next_edge.insert(right, bottom);
                    next_edge.insert(left, top);
                }
                11 => {
                    next_edge.insert(right, top);
                }
                12 => {
                    next_edge.insert(left, right);
                }
                13 => {
                    next_edge.insert(bottom, right);
                }
                14 => {
                    next_edge.insert(left, bottom);
                }
                _ => unreachable!(),
            }
        }
    }

    let edge_uv = |e: GridEdge| -> [f64; 2] {
        let (px, py) = match e {
            GridEdge::H(pi, pj) => {
                let x = if inside(pi, pj) {
                    pi as f64 + ISO_OFFSET
                } else {
                    pi as f64 + 1.0 - ISO_OFFSET
                };
                (x, pj as f64)
            }
            GridEdge::V(pi, pj) => {
                let y = if inside(pi, pj) {
                    pj as f64 + ISO_OFFSET
                } else {
                    pj as f64 + 1.0 - ISO_OFFSET
                };
                (pi as f64, y)
            }
        };
        [
            fp.u_lo + (px - 1.0) * fp.du,
            fp.v_lo + (py - 1.0 + 0.5) * fp.dv,
        ]
    };

    // Stitch every directed edge into closed loops in deterministic order.
    let mut keys: Vec<GridEdge> = next_edge.keys().copied().collect();
    keys.sort_by_key(|e| match *e {
        GridEdge::H(i, j) => (0u8, j, i),
        GridEdge::V(i, j) => (1u8, j, i),
    });

    let mut visited: HashMap<GridEdge, bool> = HashMap::with_capacity(next_edge.len());
    let mut loops = Vec::new();
    for start in keys {
        if visited.get(&start).copied().unwrap_or(false) {
            continue;
        }
        let mut raw = Vec::new();
        let mut cur = start;
        loop {
            if visited.insert(cur, true).unwrap_or(false) {
                break;
            }
            raw.push(edge_uv(cur));
            let Some(&nxt) = next_edge.get(&cur) else {
                break;
            };
            cur = nxt;
            if cur == start {
                break;
            }
        }
        if raw.len() < 3 {
            continue;
        }
        let collapsed = collapse_micro_edges(&raw, 0.25 * fp.du.min(fp.dv));
        if collapsed.len() < 3 {
            continue;
        }
        // Reject degenerate 1-row-wide / needle loops whose opposite edges sit nearly on top of
        // each other (would double-extrude out-and-back over the same line); leave those thin
        // strips to single-pass raster fill.
        let area = polygon_abs_area(&collapsed);
        let perim: f64 = (0..collapsed.len())
            .map(|k| dist2(collapsed[k], collapsed[(k + 1) % collapsed.len()]))
            .sum();
        if perim <= 1e-6 || area < 0.25 * fp.dv * perim {
            continue;
        }
        loops.push(collapsed);
    }

    loops.sort_by(|a, b| {
        let ka = loop_sort_key(a);
        let kb = loop_sort_key(b);
        ka.0.total_cmp(&kb.0).then_with(|| ka.1.total_cmp(&kb.1))
    });
    loops
}

fn loop_sort_key(pts: &[[f64; 2]]) -> (f64, f64) {
    pts.iter()
        .fold((f64::INFINITY, f64::INFINITY), |(mu, mv), p| {
            (mu.min(p[0]), mv.min(p[1]))
        })
}

fn polygon_abs_area(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum.abs()
}

/// Collapse consecutive vertices closer than `min_edge` into their midpoint so 90-degree grid
/// corner micro-bevels become single crisp corner vertices.
fn collapse_micro_edges(pts: &[[f64; 2]], min_edge: f64) -> Vec<[f64; 2]> {
    let mut out = pts.to_vec();
    loop {
        let n = out.len();
        if n <= 3 {
            break;
        }
        let mut next = Vec::with_capacity(n);
        let mut i = 0;
        let mut merged_any = false;
        while i < n {
            if i + 1 < n && dist2(out[i], out[i + 1]) < min_edge {
                next.push([
                    0.5 * (out[i][0] + out[i + 1][0]),
                    0.5 * (out[i][1] + out[i + 1][1]),
                ]);
                i += 2;
                merged_any = true;
            } else {
                next.push(out[i]);
                i += 1;
            }
        }
        if next.len() > 3 && dist2(next[next.len() - 1], next[0]) < min_edge {
            let last = next.pop().unwrap();
            next[0] = [0.5 * (next[0][0] + last[0]), 0.5 * (next[0][1] + last[1])];
            merged_any = true;
        }
        out = next;
        if !merged_any {
            break;
        }
    }
    out
}
