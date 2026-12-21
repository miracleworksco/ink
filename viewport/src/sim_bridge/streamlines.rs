//! Evenly spaced 3D streamlines through a solved velocity grid.

use super::{cell_center, dist2, finite3, norm3};
use crate::overlay::{Colormap, PolylineOverlay};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// A streamline seed candidate: its wall distance (cells), speed (mm/s), and point (mm).
type TileSeed = (u16, f64, [f64; 3]);

/// The 8 cells around `p` (mm), clamped to the grid, with their trilinear weights (z outermost, x innermost).
fn trilinear(origin: [f64; 3], h: f64, [nx, ny, nz]: [usize; 3], p: [f64; 3]) -> [(usize, f64); 8] {
    let u = |k: usize, n: usize| ((p[k] - origin[k]) / h - 0.5).clamp(0.0, (n - 1) as f64);
    let (ux, uy, uz) = (u(0, nx), u(1, ny), u(2, nz));
    let (ix0, iy0, iz0) = (ux.floor() as usize, uy.floor() as usize, uz.floor() as usize);
    let (ix1, iy1, iz1) = ((ix0 + 1).min(nx - 1), (iy0 + 1).min(ny - 1), (iz0 + 1).min(nz - 1));
    let (fx, fy, fz) = (ux - ix0 as f64, uy - iy0 as f64, uz - iz0 as f64);
    std::array::from_fn(|c| {
        let (dx, dy, dz) = (c & 1, (c >> 1) & 1, c >> 2);
        let (wx, ix) = if dx == 0 { (1.0 - fx, ix0) } else { (fx, ix1) };
        let (wy, iy) = if dy == 0 { (1.0 - fy, iy0) } else { (fy, iy1) };
        let (wz, iz) = if dz == 0 { (1.0 - fz, iz0) } else { (fz, iz1) };
        (ix + nx * (iy + ny * iz), wx * wy * wz)
    })
}

fn along(p: [f64; 3], s: f64, k: [f64; 3]) -> [f64; 3] {
    [p[0] + s * k[0], p[1] + s * k[1], p[2] + s * k[2]]
}

/// Trace evenly-spaced, full-length 3D streamlines through a converged velocity grid using
/// arc-length 4th-order Runge-Kutta (RK4) integration and tile-balanced Jobard-Lefer seeding.
///
/// - `origin` (mm) is the minimum corner of cell `(0, 0, 0)` (cell centers at `origin + (i + 0.5) * h`).
/// - `velocity_mm_s` is x-fastest (`ix + nx * (iy + ny * iz)`) with `NaN` in solid cells.
/// - `scalar_values` is the matching x-fastest scalar field mapped onto each streamline vertex.
#[allow(clippy::too_many_arguments)]
pub fn trace_velocity_streamlines(
    origin: [f64; 3],
    h: f64,
    dims: [usize; 3],
    velocity_mm_s: &[[f64; 3]],
    scalar_values: &[f32],
    min_val: f32,
    max_val: f32,
    colormap: Colormap,
    max_streamlines: usize,
    radius_override: Option<f32>,
) -> Vec<PolylineOverlay> {
    let [nx, ny, nz] = dims;
    let Some(n) = nx.checked_mul(ny).and_then(|v| v.checked_mul(nz)) else { return Vec::new() };
    if n == 0 || velocity_mm_s.len() != n || scalar_values.len() != n || !(h.is_finite() && h > 0.0) || max_streamlines == 0 {
        return Vec::new();
    }
    let is_fluid = |idx: usize| finite3(velocity_mm_s[idx]);
    let center = |ix: usize, iy: usize, iz: usize| cell_center(origin, h, [ix, iy, iz]);

    // 1. Multi-source BFS distance transform from solid walls inside the fluid domain,
    //    plus fluid bounding box and peak speed.
    let mut wall_dist = vec![0u16; n];
    let mut queue = VecDeque::new();
    let mut max_speed = 0.0f64;
    let mut fluid_lo = [f64::INFINITY; 3];
    let mut fluid_hi = [f64::NEG_INFINITY; 3];
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                if !is_fluid(idx) {
                    continue;
                }
                max_speed = max_speed.max(norm3(velocity_mm_s[idx]));
                let p = center(ix, iy, iz);
                for k in 0..3 {
                    fluid_lo[k] = fluid_lo[k].min(p[k]);
                    fluid_hi[k] = fluid_hi[k].max(p[k]);
                }
                let touches_solid = (ix > 0 && !is_fluid(idx - 1))
                    || (ix + 1 < nx && !is_fluid(idx + 1))
                    || (iy > 0 && !is_fluid(idx - nx))
                    || (iy + 1 < ny && !is_fluid(idx + nx))
                    || (iz > 0 && !is_fluid(idx - nx * ny))
                    || (iz + 1 < nz && !is_fluid(idx + nx * ny));
                if touches_solid {
                    wall_dist[idx] = 1;
                    queue.push_back((ix, iy, iz));
                } else {
                    wall_dist[idx] = u16::MAX;
                }
            }
        }
    }
    if !(max_speed > 1e-9 && fluid_lo[0].is_finite()) {
        return Vec::new();
    }

    // If the entire grid is fluid (no solid walls inside box), seed distance from box faces.
    if queue.is_empty() {
        for iz in 0..nz {
            for iy in 0..ny {
                for ix in 0..nx {
                    let idx = ix + nx * (iy + ny * iz);
                    if wall_dist[idx] == u16::MAX && (ix == 0 || ix + 1 == nx || iy == 0 || iy + 1 == ny || iz == 0 || iz + 1 == nz) {
                        wall_dist[idx] = 1;
                        queue.push_back((ix, iy, iz));
                    }
                }
            }
        }
    }
    while let Some((ix, iy, iz)) = queue.pop_front() {
        let next = wall_dist[ix + nx * (iy + ny * iz)].saturating_add(1);
        let nbrs = [
            (ix.wrapping_sub(1), iy, iz, ix > 0),
            (ix + 1, iy, iz, ix + 1 < nx),
            (ix, iy.wrapping_sub(1), iz, iy > 0),
            (ix, iy + 1, iz, iy + 1 < ny),
            (ix, iy, iz.wrapping_sub(1), iz > 0),
            (ix, iy, iz + 1, iz + 1 < nz),
        ];
        for (qx, qy, qz, _) in nbrs.into_iter().filter(|n| n.3) {
            let qidx = qx + nx * (qy + ny * qz);
            if wall_dist[qidx] > next {
                wall_dist[qidx] = next;
                queue.push_back((qx, qy, qz));
            }
        }
    }

    let max_wall_cells = wall_dist.iter().copied().filter(|&d| d < u16::MAX).max().unwrap_or(1) as f64;
    let fluid_diag = dist2(fluid_hi, fluid_lo).sqrt().max(h);
    let r_char = (max_wall_cells * h).max(h);
    let d_sep = (0.34 * r_char).clamp(1.10 * h, (0.048 * fluid_diag).max(1.10 * h));
    let radius_mm = radius_override.unwrap_or_else(|| (0.048 * r_char as f32).clamp(0.06, 0.30));
    let speed_floor = (max_speed * 0.008).max(1e-6);
    let ds = 0.35 * h;
    let max_arc = (2.4 * fluid_diag).max(18.0 * r_char);
    let min_arc = (2.0 * r_char).max(5.0 * h);

    // 2. Smooth trilinear samplers (solid corners act as no-slip zero velocity so curves hug walls cleanly).
    let sample_vel = |p: [f64; 3]| -> Option<[f64; 3]> {
        let r = |k: usize| (p[k] - origin[k]) / h - 0.5;
        if (0..3).any(|k| r(k) < -0.5 || r(k) > dims[k] as f64 - 0.5) {
            return None;
        }
        let mut v = [0.0f64; 3];
        let mut fluid_w = 0.0f64;
        for (idx, w) in trilinear(origin, h, dims, p) {
            let u = velocity_mm_s[idx];
            if finite3(u) {
                v[0] += w * u[0];
                v[1] += w * u[1];
                v[2] += w * u[2];
                fluid_w += w;
            }
        }
        (fluid_w >= 0.25).then_some(v)
    };
    let sample_scalar = |p: [f64; 3]| -> f32 {
        let (mut sum_v, mut sum_w) = (0.0f64, 0.0f64);
        for (idx, w) in trilinear(origin, h, dims, p) {
            let s = scalar_values[idx];
            if s.is_finite() {
                sum_v += f64::from(s) * w;
                sum_w += w;
            }
        }
        if sum_w > 1e-6 { (sum_v / sum_w) as f32 } else { min_val }
    };

    // 3. Arc-length RK4 integrator in one direction (`dir_sign` = +1 forward, -1 backward).
    let integrate_dir = |seed: [f64; 3], dir_sign: f64| -> Vec<[f64; 3]> {
        let unit_dir = |q: [f64; 3]| -> Option<[f64; 3]> {
            let v = sample_vel(q)?;
            let spd = norm3(v);
            (spd >= speed_floor && spd.is_finite()).then(|| [dir_sign * v[0] / spd, dir_sign * v[1] / spd, dir_sign * v[2] / spd])
        };
        let mut pts = Vec::with_capacity(256);
        let mut p = seed;
        let mut arc = 0.0f64;
        let max_steps = ((max_arc / ds).ceil() as usize).clamp(64, 1800);
        for step in 0..max_steps {
            let Some(k1) = unit_dir(p) else { break };
            let Some(k2) = unit_dir(along(p, 0.5 * ds, k1)) else { break };
            let Some(k3) = unit_dir(along(p, 0.5 * ds, k2)) else { break };
            let Some(k4) = unit_dir(along(p, ds, k3)) else { break };
            let next: [f64; 3] = std::array::from_fn(|k| p[k] + (ds / 6.0) * (k1[k] + 2.0 * k2[k] + 2.0 * k3[k] + k4[k]));
            if sample_vel(next).is_none() {
                break;
            }
            let seg = dist2(next, p).sqrt();
            if !(seg > 1e-6 && seg.is_finite()) {
                break;
            }
            arc += seg;
            p = next;
            pts.push(p);
            if arc >= max_arc {
                break;
            }
            // Terminate tight vortex recirculation once displacement stalls over 24 steps.
            if step >= 24 && dist2(p, pts[pts.len() - 25]) < (1.4 * h).powi(2) {
                break;
            }
        }
        pts
    };

    // 4. Spatial-tile-balanced candidate seeding so every branch and cross-section ring is covered cleanly.
    let tile_size = (2.2 * r_char).max(4.0 * h);
    let cell_of = |p: [f64; 3], size: f64| -> (i32, i32, i32) {
        let c = |k: usize| ((p[k] - fluid_lo[k]) / size).floor() as i32;
        (c(0), c(1), c(2))
    };
    let mut tiles: BTreeMap<(i32, i32, i32), Vec<TileSeed>> = BTreeMap::new();
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                let wd = wall_dist[idx];
                if wd == 0 || wd == u16::MAX {
                    continue;
                }
                let spd = norm3(velocity_mm_s[idx]);
                if !(spd >= max_speed * 0.05 && spd.is_finite()) {
                    continue;
                }
                let p = center(ix, iy, iz);
                tiles.entry(cell_of(p, tile_size)).or_default().push((wd, spd, p));
            }
        }
    }

    // Within each spatial tile, start at the highest-clearance centerline cell and use
    // farthest-point sampling so seeds distribute symmetrically across every cross-section ring.
    // Cap low-speed dead-end recirculation tiles to at most 2 subtle eddy streamlines so eddies
    // complement the main flow without turning into a dense purple nest.
    let mut tile_lists: Vec<(f64, usize, Vec<[f64; 3]>)> = Vec::with_capacity(tiles.len());
    let min_cand_d2 = (0.76 * d_sep).powi(2);
    for mut cands in tiles.into_values() {
        cands.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
        let tile_peak_spd = cands.iter().map(|c| c.1).fold(0.0f64, f64::max);
        let tile_budget = if tile_peak_spd < 0.24 * max_speed { 2 } else { 5 };
        let mut picked: Vec<[f64; 3]> = vec![cands[0].2];
        // Filter out wall-hugging 1-cell skin when the local channel is wide enough to have interior cells.
        let min_wd = if cands[0].0 >= 3 { 2 } else { 1 };
        let pool: Vec<[f64; 3]> = cands.iter().filter(|c| c.0 >= min_wd).map(|c| c.2).collect();
        while picked.len() < 16 {
            let mut best: Option<(f64, [f64; 3])> = None;
            for &p in &pool {
                let d2_min = picked.iter().map(|&q| dist2(p, q)).fold(f64::INFINITY, f64::min);
                if d2_min >= min_cand_d2 && best.is_none_or(|(bd, _)| d2_min > bd) {
                    best = Some((d2_min, p));
                }
            }
            match best {
                Some((_, p)) => picked.push(p),
                None => break,
            }
        }
        tile_lists.push((tile_peak_spd, tile_budget, picked));
    }
    // Sort tiles by peak speed descending so main supply jets seed first, then every side branch.
    tile_lists.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut tile_accepted = vec![0usize; tile_lists.len()];

    // O(1) spatial hash grid for accepted streamline sample points (cell size = d_sep).
    let mut occ: HashMap<(i32, i32, i32), Vec<[f64; 3]>> = HashMap::new();
    let is_near_existing = |occ: &HashMap<(i32, i32, i32), Vec<[f64; 3]>>, p: [f64; 3], thresh2: f64| -> bool {
        let (cx, cy, cz) = cell_of(p, d_sep);
        (-1..=1).any(|dz| (-1..=1).any(|dy| (-1..=1).any(|dx| occ.get(&(cx + dx, cy + dy, cz + dz)).is_some_and(|pts| pts.iter().any(|&q| dist2(p, q) < thresh2)))))
    };

    let seed_sep2 = (0.90 * d_sep).powi(2);
    let overlap_sep2 = (0.55 * d_sep).powi(2);
    let mut polylines = Vec::new();
    let max_rounds = tile_lists.iter().map(|(_, _, v)| v.len()).max().unwrap_or(0);
    'outer: for round in 0..max_rounds {
        for (ti, (_, budget, cands)) in tile_lists.iter().enumerate() {
            if tile_accepted[ti] >= *budget {
                continue;
            }
            let Some(&seed) = cands.get(round) else { continue };
            if is_near_existing(&occ, seed, seed_sep2) {
                continue;
            }
            let mut raw = integrate_dir(seed, -1.0);
            raw.reverse();
            raw.push(seed);
            raw.extend(integrate_dir(seed, 1.0));
            if raw.len() < 4 {
                continue;
            }
            let total_len: f64 = raw.windows(2).map(|w| dist2(w[1], w[0]).sqrt()).sum();
            if total_len < min_arc {
                continue;
            }
            // Reject candidate if most of its trajectory duplicates an already-accepted streamline.
            let near_count = raw.iter().filter(|&&p| is_near_existing(&occ, p, overlap_sep2)).count();
            if !polylines.is_empty() && near_count * 100 > raw.len() * 64 {
                continue;
            }
            tile_accepted[ti] += 1;
            // Record every second sample in spatial occupancy hash.
            for (k, &p) in raw.iter().enumerate() {
                if k % 2 == 0 || k + 1 == raw.len() {
                    occ.entry(cell_of(p, d_sep)).or_default().push(p);
                }
            }
            // Curvature-aware decimation: dense around bends, lean along straight segments.
            let thinned = decimate_streamline(&raw, 0.75 * h, 2.5_f64.to_radians().cos());
            polylines.push(PolylineOverlay {
                points_mm: thinned.iter().map(|p| p.map(|c| c as f32)).collect(),
                values: thinned.iter().map(|&p| sample_scalar(p)).collect(),
                colormap,
                min: min_val,
                max: max_val,
                color: [0.16, 0.68, 0.82],
                radius_mm,
                directed: true,
                animated: false,
            });
            if polylines.len() >= max_streamlines {
                break 'outer;
            }
        }
    }
    polylines
}

fn decimate_streamline(raw: &[[f64; 3]], max_step: f64, cos_turn: f64) -> Vec<[f64; 3]> {
    if raw.len() <= 2 {
        return raw.to_vec();
    }
    let mut out = Vec::with_capacity(raw.len() / 2 + 2);
    out.push(raw[0]);
    let mut prev_dir: Option<[f64; 3]> = None;
    let mut acc = 0.0f64;
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    for i in 1..raw.len() - 1 {
        let a = *out.last().unwrap();
        let (b, c) = (raw[i], raw[i + 1]);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let bc = [c[0] - b[0], c[1] - b[1], c[2] - b[2]];
        let (lab, lbc) = (norm3(ab), norm3(bc));
        acc += lab;
        let turned = lab > 1e-6 && lbc > 1e-6 && {
            let d_ab = ab.map(|v| v / lab);
            let d_bc = bc.map(|v| v / lbc);
            dot(d_ab, d_bc) < cos_turn || prev_dir.map_or(1.0, |pd| dot(pd, d_bc)) < cos_turn
        };
        if acc >= max_step || (turned && lab >= 0.25 * max_step) {
            out.push(b);
            if lab > 1e-6 {
                prev_dir = Some(ab.map(|v| v / lab));
            }
            acc = 0.0;
        }
    }
    let last = *raw.last().unwrap();
    if dist2(last, *out.last().unwrap()) > 1e-6 {
        out.push(last);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dims whose cell count overflows `usize` trace nothing, as dims that disagree with the fields do.
    #[test]
    fn overflowing_dims_trace_nothing() {
        let lines = trace_velocity_streamlines([0.0; 3], 1.0, [usize::MAX, 2, 1], &[], &[], 0.0, 1.0, Colormap::Viridis, 4, None);
        assert!(lines.is_empty());
    }

    #[test]
    fn flow_streamlines_trace_poiseuille_and_stay_inside_walls() {
        // Synthetic 3D Hagen-Poiseuille pipe along +X: x in [-10, 10], r = 2.0 mm, h = 0.25 mm.
        let origin = [-10.0, -2.5, -2.5];
        let h = 0.25;
        let dims = [80usize, 20, 20];
        let [nx, ny, nz] = dims;
        let r_pipe = 2.0;
        let u_max_mm_s = 320.0; // 0.32 m/s
        let mut vel = vec![[f64::NAN; 3]; nx * ny * nz];
        let mut speed_m_s = vec![f32::NAN; nx * ny * nz];
        for iz in 0..nz {
            let z = origin[2] + (iz as f64 + 0.5) * h;
            for iy in 0..ny {
                let y = origin[1] + (iy as f64 + 0.5) * h;
                let r2 = y * y + z * z;
                if r2 < r_pipe * r_pipe {
                    let vx = u_max_mm_s * (1.0 - r2 / (r_pipe * r_pipe));
                    for ix in 0..nx {
                        let idx = ix + nx * (iy + ny * iz);
                        vel[idx] = [vx, 0.0, 0.0];
                        speed_m_s[idx] = (vx * 1e-3) as f32;
                    }
                }
            }
        }
        let lines = trace_velocity_streamlines(origin, h, dims, &vel, &speed_m_s, 0.0, 0.32, Colormap::Viridis, 24, None);
        assert!(lines.len() >= 8, "expected a multi-ring 3D streamline bundle, got {}", lines.len());

        let mut saw_fast_core = false;
        let mut saw_slower_ring = false;
        for line in &lines {
            assert!(line.directed);
            assert_eq!(line.points_mm.len(), line.values.len());
            assert!(line.points_mm.len() >= 4);
            let first = line.points_mm.first().unwrap();
            let last = line.points_mm.last().unwrap();
            assert!(last[0] > first[0] + 10.0, "streamline must advance downstream in +x: {first:?} -> {last:?}");
            for (&pt, &val) in line.points_mm.iter().zip(&line.values) {
                let r = (pt[1] * pt[1] + pt[2] * pt[2]).sqrt();
                assert!(r <= r_pipe as f32 + 0.2, "streamline escaped pipe wall at r={r} (pt={pt:?})");
                assert!(val.is_finite() && (0.0..=0.33).contains(&val));
            }
            let mid_v = line.values[line.values.len() / 2];
            if mid_v > 0.27 {
                saw_fast_core = true;
            }
            if mid_v < 0.20 {
                saw_slower_ring = true;
            }
        }
        assert!(saw_fast_core && saw_slower_ring, "streamlines should span both high-speed core and slower outer ring");
    }

    #[test]
    fn flow_streamlines_cover_multiple_manifold_branches() {
        // Synthetic manifold: main pipe along +X (x in [0, 24], |y|,|z| < 2),
        // plus two side branches along +Y at x = 8 and x = 18 (y in [0, 12], |x-x0|,|z| < 1.6).
        let origin = [0.0, -2.4, -2.4];
        let h = 0.4;
        let dims = [60usize, 36, 12];
        let [nx, ny, nz] = dims;
        let mut vel = vec![[f64::NAN; 3]; nx * ny * nz];
        let mut spd = vec![f32::NAN; nx * ny * nz];
        for iz in 0..nz {
            let z = origin[2] + (iz as f64 + 0.5) * h;
            for iy in 0..ny {
                let y = origin[1] + (iy as f64 + 0.5) * h;
                for ix in 0..nx {
                    let x = origin[0] + (ix as f64 + 0.5) * h;
                    let in_main = y.hypot(z) < 2.0 && x < 22.0;
                    let in_b1 = (x - 8.0).hypot(z) < 1.5 && (0.0..=12.0).contains(&y);
                    let in_b2 = (x - 18.0).hypot(z) < 1.6 && (0.0..=12.0).contains(&y);
                    if !(in_main || in_b1 || in_b2) {
                        continue;
                    }
                    let u = if in_b1 && y > 1.2 {
                        [0.0, 90.0, 0.0]
                    } else if in_b2 && y > 1.2 {
                        [0.0, 140.0, 0.0]
                    } else if in_b1 {
                        [60.0, 80.0, 0.0]
                    } else if in_b2 {
                        [40.0, 120.0, 0.0]
                    } else {
                        [150.0, 0.0, 0.0]
                    };
                    let idx = ix + nx * (iy + ny * iz);
                    vel[idx] = u;
                    spd[idx] = ((u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt() * 1e-3) as f32;
                }
            }
        }
        let lines = trace_velocity_streamlines(origin, h, dims, &vel, &spd, 0.0, 0.16, Colormap::Viridis, 24, None);
        let hits_b1 = lines.iter().any(|l| l.points_mm.iter().any(|p| (p[0] - 8.0).abs() < 2.0 && p[1] > 6.0));
        let hits_b2 = lines.iter().any(|l| l.points_mm.iter().any(|p| (p[0] - 18.0).abs() < 2.0 && p[1] > 6.0));
        assert!(hits_b1, "expected streamlines inside branch 1");
        assert!(hits_b2, "expected streamlines inside branch 2");
    }
}
