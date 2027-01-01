//! Exact substrate-step distance field and boundary contours for trimming planar layers under a
//! conformal non-planar skin.
//!
//! Rasterises the lowest conformal pass's underside (`z_mid - h`) onto a fine XY grid once, then
//! for each planar layer `z_l` computes the exact 2D Euclidean distance transform to lower-ground
//! skin cells (`underside < z_l`). This lets `trim_planar_plan`:
//! 1. Clip every planar bead by its full bead width (`half_width`), so planar beads never overhang
//!    past a substrate step into lower-ground skin.
//! 2. Trace the exact eroded step boundary (`dist_to_lower == 0.5 * w_skin`) via marching squares
//!    and emit a continuous `InternalSolid` ledge bead, eliminating sawtooth gaps between clipped
//!    45-degree rectilinear beads.

use super::super::skin::NonPlanarSkin;
use crate::plan::{PathRole, PathSegment, ToolPath};
use crate::sdf::SdfField;
use std::collections::HashMap;

/// Matches `HeightField::from_moves`'s `0.25 * 0.1 mm` capsule raster radius slack so the trimmed
/// planar boundary lines up with the verifier's as-printed height field.
const HEIGHT_FIELD_SLACK_MM: f64 = 0.025;

/// Underside height field of the lowest conformal pass, shared read-only across all planar layers.
pub(super) struct UndersideGrid {
    x0: f64,
    y0: f64,
    pitch: f64,
    nx: usize,
    ny: usize,
    /// Highest `z_sub = z_mid - h` of any lowest-pass skin bead covering each cell (`-inf` outside).
    under_z: Vec<f32>,
    pub(super) min_z: f64,
    pub(super) skin_width_mm: f64,
}

impl UndersideGrid {
    pub(super) fn from_skin(skin: &NonPlanarSkin, default_width_mm: f64) -> Option<Self> {
        let base_paths = if !skin.leveling_paths.is_empty() {
            &skin.leveling_paths
        } else {
            &skin.paths
        };
        if base_paths.is_empty() {
            return None;
        }
        let (bbox_lo, bbox_hi) = skin.region.bed_xy_bounds()?;
        let skin_width_mm = base_paths
            .iter()
            .flat_map(|p| p.widths_mm.iter().copied())
            .find(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(default_width_mm);
        let pad = skin_width_mm + 0.5;
        let x0 = bbox_lo[0] - pad;
        let y0 = bbox_lo[1] - pad;
        let span_x = (bbox_hi[0] + pad) - x0;
        let span_y = (bbox_hi[1] + pad) - y0;
        let area = span_x.max(0.1) * span_y.max(0.1);
        // 0.05 mm pitch up to 60x60 mm (~1.44M cells), smoothly scaling up to 0.10 mm on large parts.
        let pitch = (area / 1_440_000.0).sqrt().clamp(0.05, 0.10);
        let nx = (span_x / pitch).ceil().max(2.0) as usize;
        let ny = (span_y / pitch).ceil().max(2.0) as usize;
        let mut under_z = vec![f32::NEG_INFINITY; nx * ny];
        let mut min_z = f64::INFINITY;

        for path in base_paths {
            for (seg_idx, win) in path.points.windows(2).enumerate() {
                let a = win[0];
                let b = win[1];
                let w = path
                    .widths_mm
                    .get(seg_idx)
                    .copied()
                    .unwrap_or(skin_width_mm);
                let h = path.heights_mm.get(seg_idx).copied().unwrap_or(0.0);
                let z_sub = 0.5 * (a[2] + b[2]) - h;
                if !z_sub.is_finite() {
                    continue;
                }
                min_z = min_z.min(z_sub);
                let z_sub_f = z_sub as f32;
                let r = 0.5 * w + HEIGHT_FIELD_SLACK_MM;
                let r2 = r * r;
                let i0 =
                    (((a[0].min(b[0]) - r - x0) / pitch).floor().max(0.0) as usize).min(nx - 1);
                let i1 = (((a[0].max(b[0]) + r - x0) / pitch).ceil().max(0.0) as usize).min(nx - 1);
                let j0 =
                    (((a[1].min(b[1]) - r - y0) / pitch).floor().max(0.0) as usize).min(ny - 1);
                let j1 = (((a[1].max(b[1]) + r - y0) / pitch).ceil().max(0.0) as usize).min(ny - 1);
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let len2 = dx * dx + dy * dy;
                let inv_len2 = if len2 > 1e-18 { 1.0 / len2 } else { 0.0 };
                for j in j0..=j1 {
                    let cy = y0 + (j as f64 + 0.5) * pitch;
                    let py = cy - a[1];
                    let row = j * nx;
                    for i in i0..=i1 {
                        let cx = x0 + (i as f64 + 0.5) * pitch;
                        let px = cx - a[0];
                        let t = if len2 > 1e-18 {
                            ((px * dx + py * dy) * inv_len2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let rx = px - t * dx;
                        let ry = py - t * dy;
                        if rx * rx + ry * ry <= r2 {
                            let k = row + i;
                            if z_sub_f > under_z[k] {
                                under_z[k] = z_sub_f;
                            }
                        }
                    }
                }
            }
        }
        if !min_z.is_finite() {
            return None;
        }
        Some(Self {
            x0,
            y0,
            pitch,
            nx,
            ny,
            under_z,
            min_z,
            skin_width_mm,
        })
    }

    /// Build the exact per-layer distance field to lower-ground skin cells (`under_z < z_l - 0.02`).
    /// Returns `None` if no skin cell sits below `z_l`.
    pub(super) fn for_layer(&self, z_l: f64) -> Option<LayerSubstrateCut<'_>> {
        if z_l <= self.min_z + 0.02 {
            return None;
        }
        let thresh = (z_l - 0.02) as f32;
        let len = self.nx * self.ny;
        let mut grid = vec![f32::INFINITY; len];
        let mut any_lt = false;
        let mut any_ge = false;
        for (k, &uz) in self.under_z.iter().enumerate() {
            if uz.is_finite() {
                if uz < thresh {
                    grid[k] = 0.0;
                    any_lt = true;
                } else {
                    any_ge = true;
                }
            }
        }
        if !any_lt {
            return None;
        }

        // Exact 2D Euclidean distance transform (Felzenszwalb-Huttenlocher): rows then columns.
        let max_dim = self.nx.max(self.ny);
        let mut f_buf = vec![0.0f32; max_dim];
        let mut d_buf = vec![0.0f32; max_dim];
        let mut v_buf = vec![0usize; max_dim];
        let mut z_buf = vec![0.0f32; max_dim + 1];

        for j in 0..self.ny {
            let row = j * self.nx;
            f_buf[..self.nx].copy_from_slice(&grid[row..row + self.nx]);
            edt_1d(
                &f_buf[..self.nx],
                &mut d_buf[..self.nx],
                &mut v_buf,
                &mut z_buf,
            );
            grid[row..row + self.nx].copy_from_slice(&d_buf[..self.nx]);
        }
        for i in 0..self.nx {
            for j in 0..self.ny {
                f_buf[j] = grid[j * self.nx + i];
            }
            edt_1d(
                &f_buf[..self.ny],
                &mut d_buf[..self.ny],
                &mut v_buf,
                &mut z_buf,
            );
            let p = self.pitch as f32;
            for j in 0..self.ny {
                grid[j * self.nx + i] = d_buf[j].sqrt() * p;
            }
        }

        Some(LayerSubstrateCut {
            parent: self,
            dist_mm: grid,
            z_l,
            has_ge: any_ge,
        })
    }
}

pub(super) struct LayerSubstrateCut<'a> {
    parent: &'a UndersideGrid,
    /// Exact Euclidean distance (mm) from each cell centre to the nearest lower-ground skin cell.
    dist_mm: Vec<f32>,
    z_l: f64,
    has_ge: bool,
}

impl<'a> LayerSubstrateCut<'a> {
    /// Bilinearly interpolated Euclidean distance from `p` to the nearest lower-ground skin cell.
    pub(super) fn dist_to_lower(&self, p: [f64; 2]) -> f64 {
        let g = self.parent;
        let fx = (p[0] - g.x0) / g.pitch - 0.5;
        let fy = (p[1] - g.y0) / g.pitch - 0.5;
        if fx < 0.0 || fy < 0.0 || fx > (g.nx - 1) as f64 || fy > (g.ny - 1) as f64 {
            return f64::INFINITY;
        }
        let i0 = (fx.floor() as usize).min(g.nx - 2);
        let j0 = (fy.floor() as usize).min(g.ny - 2);
        let tx = (fx - i0 as f64).clamp(0.0, 1.0);
        let ty = (fy - j0 as f64).clamp(0.0, 1.0);
        let row0 = j0 * g.nx;
        let row1 = (j0 + 1) * g.nx;
        let d00 = f64::from(self.dist_mm[row0 + i0]);
        let d10 = f64::from(self.dist_mm[row0 + i0 + 1]);
        let d01 = f64::from(self.dist_mm[row1 + i0]);
        let d11 = f64::from(self.dist_mm[row1 + i0 + 1]);
        let d0 = d00 + tx * (d10 - d00);
        let d1 = d01 + tx * (d11 - d01);
        d0 + ty * (d1 - d0)
    }

    /// True if a planar bead centred at `p` with `half_width` reaches into lower-ground skin
    /// (where `underside < z_l`). Never clips a bead whose centreline sits directly under a
    /// `z_l`-substrate skin bead (`dist_to_lower >= 0.5 * skin_width_mm + HEIGHT_FIELD_SLACK_MM`).
    pub(super) fn clips_bead(&self, p: [f64; 2], half_width: f64) -> bool {
        let clip_r = half_width.min(0.5 * self.parent.skin_width_mm) + HEIGHT_FIELD_SLACK_MM;
        self.dist_to_lower(p) < clip_r
    }

    /// True when `p` sits inside the skin's rasterized footprint on this grid.
    pub(super) fn covered_by_skin(&self, p: [f64; 2]) -> bool {
        let g = self.parent;
        let ix = ((p[0] - g.x0) / g.pitch).floor();
        let iy = ((p[1] - g.y0) / g.pitch).floor();
        if ix < 0.0 || iy < 0.0 || ix >= g.nx as f64 || iy >= g.ny as f64 {
            return false;
        }
        g.under_z[iy as usize * g.nx + ix as usize].is_finite()
    }

    /// Trace exact eroded substrate-step boundary contours (`dist_to_lower == 0.5 * w + slack`)
    /// where this planar layer `z_l` meets lower-ground skin, returning clean `InternalSolid`
    /// boundary paths that close sawtooth gaps between clipped rectilinear beads without ever
    /// overhanging past the substrate step.
    pub(super) fn step_contour_paths(
        &self,
        placed: &SdfField,
        z_s: f64,
        width_mm: f64,
        feed_mm_s: f64,
        existing_outer_walls: &[([f64; 2], [f64; 2])],
    ) -> Vec<ToolPath> {
        if !self.has_ge {
            return Vec::new();
        }
        let g = self.parent;
        let iso = (0.5 * width_mm + HEIGHT_FIELD_SLACK_MM + 0.25 * g.pitch) as f32;
        let thresh = (self.z_l - 0.02) as f32;
        let cell_xy = |i: f64, j: f64| [g.x0 + (i + 0.5) * g.pitch, g.y0 + (j + 0.5) * g.pitch];
        let near_ge = |p: [f64; 2]| -> bool {
            let ic = ((p[0] - g.x0) / g.pitch).floor() as isize;
            let jc = ((p[1] - g.y0) / g.pitch).floor() as isize;
            for dj in -1..=1 {
                let jj = jc + dj;
                if jj < 0 || jj >= g.ny as isize {
                    continue;
                }
                let row = jj as usize * g.nx;
                for di in -1..=1 {
                    let ii = ic + di;
                    if ii < 0 || ii >= g.nx as isize {
                        continue;
                    }
                    let uz = g.under_z[row + ii as usize];
                    if uz.is_finite() && uz >= thresh {
                        return true;
                    }
                }
            }
            false
        };
        // Keep the full horizontal footprint (`radius = 0.5 * width_mm`) of every substrate-step
        // ledge bead strictly inside the part solid at `z_s`, and never double-extrude right on
        // top of a surviving `OuterWall` / `HoleOuterWall` bead on the same layer.
        let half_w = 0.5 * width_mm;
        let bead_inside_part = |p: [f64; 2]| -> bool {
            if placed.eval([p[0], p[1], z_s]) > -0.02 {
                return false;
            }
            super::RING_DIRS_8
                .iter()
                .all(|&[ca, sa]| placed.eval([p[0] + half_w * ca, p[1] + half_w * sa, z_s]) <= 0.0)
        };
        let min_wall_clear = 0.75 * width_mm;
        let min_wall_clear2 = min_wall_clear * min_wall_clear;
        let clear_of_outer_walls = |p: [f64; 2]| -> bool {
            !existing_outer_walls.iter().any(|&(a, b)| {
                if p[0] < a[0].min(b[0]) - min_wall_clear
                    || p[0] > a[0].max(b[0]) + min_wall_clear
                    || p[1] < a[1].min(b[1]) - min_wall_clear
                    || p[1] > a[1].max(b[1]) + min_wall_clear
                {
                    return false;
                }
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 1e-18 {
                    (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let rx = p[0] - (a[0] + t * dx);
                let ry = p[1] - (a[1] + t * dy);
                rx * rx + ry * ry < min_wall_clear2
            })
        };

        // Marching squares at `dist_mm == iso` (keeping higher-ground `dist >= iso` on the left).
        let mut segs: Vec<([f64; 2], [f64; 2])> = Vec::new();
        let interp = |va: f32, vb: f32| -> f64 {
            let denom = vb - va;
            if denom.abs() < 1e-12 {
                0.5
            } else {
                f64::from(((iso - va) / denom).clamp(0.0, 1.0))
            }
        };
        for j in 0..g.ny - 1 {
            let row0 = j * g.nx;
            let row1 = (j + 1) * g.nx;
            for i in 0..g.nx - 1 {
                let v0 = self.dist_mm[row0 + i];
                let v1 = self.dist_mm[row0 + i + 1];
                let v2 = self.dist_mm[row1 + i + 1];
                let v3 = self.dist_mm[row1 + i];
                let m = u8::from(v0 >= iso)
                    | (u8::from(v1 >= iso) << 1)
                    | (u8::from(v2 >= iso) << 2)
                    | (u8::from(v3 >= iso) << 3);
                if m == 0 || m == 15 {
                    continue;
                }
                let fi = i as f64;
                let fj = j as f64;
                let bot = || cell_xy(fi + interp(v0, v1), fj);
                let right = || cell_xy(fi + 1.0, fj + interp(v1, v2));
                let top = || cell_xy(fi + interp(v3, v2), fj + 1.0);
                let left = || cell_xy(fi, fj + interp(v0, v3));
                let mut emit = |a: [f64; 2], b: [f64; 2]| {
                    let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                    if near_ge(mid)
                        && bead_inside_part(a)
                        && bead_inside_part(mid)
                        && bead_inside_part(b)
                        && clear_of_outer_walls(mid)
                    {
                        segs.push((a, b));
                    }
                };
                match m {
                    1 => emit(left(), bot()),
                    2 => emit(bot(), right()),
                    3 => emit(left(), right()),
                    4 => emit(right(), top()),
                    5 => {
                        let center = 0.25 * (v0 + v1 + v2 + v3);
                        if center >= iso {
                            emit(left(), top());
                            emit(right(), bot());
                        } else {
                            emit(left(), bot());
                            emit(right(), top());
                        }
                    }
                    6 => emit(bot(), top()),
                    7 => emit(left(), top()),
                    8 => emit(top(), left()),
                    9 => emit(top(), bot()),
                    10 => {
                        let center = 0.25 * (v0 + v1 + v2 + v3);
                        if center >= iso {
                            emit(bot(), left());
                            emit(top(), right());
                        } else {
                            emit(bot(), right());
                            emit(top(), left());
                        }
                    }
                    11 => emit(top(), right()),
                    12 => emit(right(), left()),
                    13 => emit(right(), bot()),
                    14 => emit(bot(), left()),
                    _ => {}
                }
            }
        }
        if segs.is_empty() {
            return Vec::new();
        }
        let chains = chain_segments(segs);
        let mut out = Vec::new();
        for (pts, closed) in chains {
            let simp = simplify_chain(&pts, closed, 0.02);
            let total_len: f64 = simp
                .windows(2)
                .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
                .sum::<f64>()
                + if closed && simp.len() >= 3 {
                    let a = simp[simp.len() - 1];
                    let b = simp[0];
                    (b[0] - a[0]).hypot(b[1] - a[1])
                } else {
                    0.0
                };
            if total_len < 0.2 {
                continue;
            }
            let mut segments = Vec::with_capacity(simp.len());
            for w in simp.windows(2) {
                if (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) > 1e-4 {
                    segments.push(PathSegment::Line {
                        start: w[0],
                        end: w[1],
                        width_mm,
                        feed_mm_s,
                    });
                }
            }
            if closed && simp.len() >= 3 {
                let a = simp[simp.len() - 1];
                let b = simp[0];
                if (b[0] - a[0]).hypot(b[1] - a[1]) > 1e-4 {
                    segments.push(PathSegment::Line {
                        start: a,
                        end: b,
                        width_mm,
                        feed_mm_s,
                    });
                }
            }
            if !segments.is_empty() {
                out.push(ToolPath {
                    role: PathRole::InternalSolid,
                    closed: closed && segments.len() >= 3,
                    target_iso_level_mm: None,
                    segments,
                });
            }
        }
        out
    }
}

/// Exact O(n) 1D squared Euclidean distance transform (Felzenszwalb & Huttenlocher, 2012).
fn edt_1d(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        let fq = f[q];
        if !fq.is_finite() {
            continue;
        }
        loop {
            let vk = v[k];
            let fvk = f[vk];
            if !fvk.is_finite() {
                v[k] = q;
                z[k] = f32::NEG_INFINITY;
                z[k + 1] = f32::INFINITY;
                break;
            }
            let s =
                ((fq + (q * q) as f32) - (fvk + (vk * vk) as f32)) / (2.0 * (q as f32 - vk as f32));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }
    if !f[v[0]].is_finite() {
        d.fill(f32::INFINITY);
        return;
    }
    let mut k = 0usize;
    for q in 0..n {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let diff = q as f32 - v[k] as f32;
        d[q] = diff * diff + f[v[k]];
    }
}

/// Stitch directed marching-squares segments into maximal open polylines and closed loops.
fn chain_segments(segs: Vec<([f64; 2], [f64; 2])>) -> Vec<(Vec<[f64; 2]>, bool)> {
    let key =
        |p: [f64; 2]| -> (i64, i64) { ((p[0] * 1e4).round() as i64, (p[1] * 1e4).round() as i64) };
    let mut next_map: HashMap<(i64, i64), Vec<usize>> = HashMap::with_capacity(segs.len());
    let mut in_deg: HashMap<(i64, i64), usize> = HashMap::with_capacity(segs.len());
    for (idx, &(a, b)) in segs.iter().enumerate() {
        next_map.entry(key(a)).or_default().push(idx);
        *in_deg.entry(key(b)).or_insert(0) += 1;
    }
    let mut used = vec![false; segs.len()];
    let mut chains = Vec::new();

    // First walk open chains starting from vertices with in-degree 0.
    for start_idx in 0..segs.len() {
        if used[start_idx] || in_deg.get(&key(segs[start_idx].0)).copied().unwrap_or(0) > 0 {
            continue;
        }
        let mut pts = vec![segs[start_idx].0, segs[start_idx].1];
        used[start_idx] = true;
        let mut cur = segs[start_idx].1;
        while let Some(cands) = next_map.get(&key(cur)) {
            let Some(&ni) = cands.iter().find(|&&ci| !used[ci]) else {
                break;
            };
            used[ni] = true;
            cur = segs[ni].1;
            pts.push(cur);
        }
        let closed = pts.len() >= 4 && (pts[0][0] - cur[0]).hypot(pts[0][1] - cur[1]) < 1e-3;
        if closed {
            pts.pop();
        }
        chains.push((pts, closed));
    }

    // Remaining unused segments form closed loops (or cycles).
    for start_idx in 0..segs.len() {
        if used[start_idx] {
            continue;
        }
        let mut pts = vec![segs[start_idx].0, segs[start_idx].1];
        used[start_idx] = true;
        let mut cur = segs[start_idx].1;
        while let Some(cands) = next_map.get(&key(cur)) {
            let Some(&ni) = cands.iter().find(|&&ci| !used[ci]) else {
                break;
            };
            used[ni] = true;
            cur = segs[ni].1;
            pts.push(cur);
        }
        let closed = pts.len() >= 4 && (pts[0][0] - cur[0]).hypot(pts[0][1] - cur[1]) < 1e-3;
        if closed {
            pts.pop();
        }
        chains.push((pts, closed));
    }
    chains
}

/// Ramer-Douglas-Peucker simplification for open polylines and closed loops.
fn simplify_chain(pts: &[[f64; 2]], closed: bool, tol: f64) -> Vec<[f64; 2]> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    if closed {
        let mut ring = pts.to_vec();
        ring.push(pts[0]);
        let mut simp = rdp(&ring, tol);
        if simp.len() >= 2 {
            simp.pop();
        }
        if simp.len() < 3 { pts.to_vec() } else { simp }
    } else {
        rdp(pts, tol)
    }
}

fn rdp(pts: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let a = pts[0];
    let b = pts[pts.len() - 1];
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = dx.hypot(dy);
    let mut best_d = -1.0f64;
    let mut best_i = 0usize;
    for (i, &p) in pts.iter().enumerate().skip(1).take(pts.len() - 2) {
        let d = if len > 1e-12 {
            ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
        } else {
            (p[0] - a[0]).hypot(p[1] - a[1])
        };
        if d > best_d {
            best_d = d;
            best_i = i;
        }
    }
    if best_d > tol {
        let mut left = rdp(&pts[..=best_i], tol);
        let right = rdp(&pts[best_i..], tol);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![a, b]
    }
}
