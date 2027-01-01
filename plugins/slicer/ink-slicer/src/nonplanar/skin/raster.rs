//! Raster direction, connected footprints, and run ordering along the finished surface.

use crate::nonplanar::scan::{surface_slope, top_surface_z};
use crate::sdf::SdfField;
use rayon::prelude::*;

/// Direction (radians) along which the finishable surface slopes most, from the structure
/// tensor of its height gradient on a coarse scan. Zero when the slope has no preferred
/// direction.
pub(in crate::nonplanar) fn dominant_slope_direction(
    sdf: &SdfField,
    blo: [f64; 3],
    bhi: [f64; 3],
    z_top: f64,
    theta_max: f64,
    min_slope: f64,
) -> f64 {
    let step = (((bhi[0] - blo[0]) * (bhi[1] - blo[1])).sqrt() / 60.0).max(0.5);
    let nx = ((bhi[0] - blo[0]) / step).ceil() as usize;
    let ny = ((bhi[1] - blo[1]) / step).ceil() as usize;
    let tensors: Vec<(f64, f64, f64)> = (0..nx * ny)
        .into_par_iter()
        .map(|k| {
            let x = blo[0] + ((k % nx) as f64 + 0.5) * step;
            let y = blo[1] + ((k / nx) as f64 + 0.5) * step;
            let Some(z) = top_surface_z(sdf, x, y, z_top) else {
                return (0.0, 0.0, 0.0);
            };
            let (slope, g) = surface_slope(sdf, [x, y, z]);
            if slope > theta_max || slope < min_slope {
                return (0.0, 0.0, 0.0);
            }
            (g[0] * g[0], g[0] * g[1], g[1] * g[1])
        })
        .collect();
    // Sum in scan order: a parallel sum rounds by how the threads split it, and the angle's last
    // bit turns the whole raster.
    let (sxx, sxy, syy) = tensors
        .into_iter()
        .fold((0.0, 0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2));
    let trace = sxx + syy;
    let aniso = (sxx - syy).hypot(2.0 * sxy);
    if trace <= 1e-12 || aniso < 0.05 * trace {
        return 0.0;
    }
    0.5 * (2.0 * sxy).atan2(sxx - syy)
}

/// Order the clipped raster runs of every row (each running towards increasing `u` along the
/// raster direction `angle`) into monotonic zigzags, lobe by lobe, as planar monotonic infill
/// does: a run on the next row is linked to one it overlaps in `u`, or whose nearest end is
/// within `max_hop`; within a connected lobe no run is printed before every run linked under it,
/// so split lobes never ping-pong; each strip climbs to the linked run nearest its turnaround;
/// the next strip or lobe starts nearest the nozzle, which starts at `start`. Returns each run
/// in print direction, flagged when it climbs from the run printed just before it.
pub(super) fn zigzag_order(
    rows: Vec<Vec<Vec<[f64; 3]>>>,
    angle: f64,
    max_hop: f64,
    start: Option<[f64; 3]>,
) -> Vec<(Vec<[f64; 3]>, bool)> {
    let (sn, cs) = angle.sin_cos();
    let u_of = |p: [f64; 3]| cs * p[0] + sn * p[1];
    let d2 = |a: [f64; 3], b: [f64; 3]| (b[0] - a[0]).hypot(b[1] - a[1]);
    let mut row_start = vec![0usize];
    let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
    for row in rows {
        runs.extend(row.into_iter().filter(|r| r.len() >= 2));
        row_start.push(runs.len());
    }
    let n = runs.len();
    let lo = |i: usize| runs[i][0];
    let hi = |i: usize| runs[i][runs[i].len() - 1];
    let span = |i: usize| {
        let (a, b) = (u_of(lo(i)), u_of(hi(i)));
        (a.min(b), a.max(b))
    };

    // Row adjacency and lobes (connected components).
    let mut up: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut below = vec![0usize; n];
    let mut parent: Vec<usize> = (0..n).collect();
    for r in 0..row_start.len().saturating_sub(2) {
        for a in row_start[r]..row_start[r + 1] {
            for b in row_start[r + 1]..row_start[r + 2] {
                let ((a0, a1), (b0, b1)) = (span(a), span(b));
                let linked = (a0 <= b1 && b0 <= a1)
                    || d2(lo(a), lo(b)) <= max_hop
                    || d2(hi(a), hi(b)) <= max_hop;
                if linked {
                    up[a].push(b);
                    below[b] += 1;
                    crate::contour::union_join(&mut parent, a, b);
                }
            }
        }
    }
    let mut lobe_of = vec![usize::MAX; n];
    let mut lobes: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        let root = crate::contour::union_root(&mut parent, i);
        if lobe_of[root] == usize::MAX {
            lobe_of[root] = lobes.len();
            lobes.push(Vec::new());
        }
        lobes[lobe_of[root]].push(i);
    }

    // Distance from `p` to the nearer end of run `i`, and whether it is entered at its far end.
    let entry = |i: usize, p: [f64; 3]| -> (f64, bool) {
        let (dl, dh) = (d2(p, lo(i)), d2(p, hi(i)));
        if dh < dl { (dh, true) } else { (dl, false) }
    };
    let starts: Vec<Vec<usize>> = lobes
        .iter()
        .map(|l| l.iter().copied().filter(|&i| below[i] == 0).collect())
        .collect();
    let mut pending = below;
    let mut lobe_done = vec![false; lobes.len()];
    let mut order: Vec<(usize, bool, bool)> = Vec::with_capacity(n);
    let mut cursor = start;
    for _ in 0..lobes.len() {
        let next = match cursor {
            None => (0..lobes.len()).find(|&k| !lobe_done[k]).unwrap_or(0),
            Some(p) => (0..lobes.len())
                .filter(|&k| !lobe_done[k])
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
        lobe_done[next] = true;
        let mut ready = starts[next].clone();
        while !ready.is_empty() {
            let k = match cursor {
                None => 0,
                Some(p) => (0..ready.len())
                    .min_by(|&a, &b| entry(ready[a], p).0.total_cmp(&entry(ready[b], p).0))
                    .unwrap_or(0),
            };
            let mut i = ready.swap_remove(k);
            let mut climbed = false;
            loop {
                let reversed = cursor.is_some_and(|p| entry(i, p).1);
                order.push((i, reversed, climbed));
                cursor = Some(if reversed { lo(i) } else { hi(i) });
                for &j in &up[i] {
                    pending[j] -= 1;
                    if pending[j] == 0 {
                        ready.push(j);
                    }
                }
                let turn = cursor.unwrap_or(hi(i));
                let Some(k) = (0..ready.len())
                    .filter(|&k| up[i].contains(&ready[k]))
                    .min_by(|&x, &y| entry(ready[x], turn).0.total_cmp(&entry(ready[y], turn).0))
                else {
                    break;
                };
                i = ready.swap_remove(k);
                climbed = true;
            }
        }
    }
    let mut runs: Vec<Option<Vec<[f64; 3]>>> = runs.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|(i, reversed, climbed)| {
            let mut pts = runs[i].take()?;
            if reversed {
                pts.reverse();
            }
            Some((pts, climbed))
        })
        .collect()
}

/// Keep only the 4-connected components of `mask` for which `keep` returns true.
pub(in crate::nonplanar) fn keep_components(
    mask: &[bool],
    nu: usize,
    nv: usize,
    keep: impl Fn(&[usize]) -> bool,
) -> Vec<bool> {
    let mut out = vec![false; mask.len()];
    let mut seen = vec![false; mask.len()];
    let mut stack = Vec::new();
    let mut cells = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        cells.clear();
        stack.push(start);
        seen[start] = true;
        while let Some(k) = stack.pop() {
            cells.push(k);
            let (i, j) = (k % nu, k / nu);
            let mut visit = |kk: usize| {
                if mask[kk] && !seen[kk] {
                    seen[kk] = true;
                    stack.push(kk);
                }
            };
            if i > 0 {
                visit(k - 1);
            }
            if i + 1 < nu {
                visit(k + 1);
            }
            if j > 0 {
                visit(k - nu);
            }
            if j + 1 < nv {
                visit(k + nu);
            }
        }
        if keep(&cells) {
            for &k in &cells {
                out[k] = true;
            }
        }
    }
    out
}
