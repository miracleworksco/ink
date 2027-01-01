//! Height fields of the as-printed top, rebuilt from parsed moves for the verifier.

use super::Move;
use super::footprint::dist3;
use super::scan::bead_width_from_area;
use crate::error::{Result, SlicerError};
use crate::sdf::SdfField;
use rayon::prelude::*;

/// The top of the print as laid down by a G-code program: for every cell of an XY grid, the
/// height of the highest bead whose footprint covers it. A bead's top is taken flat across its
/// width at the nozzle height, which is how a flat nozzle face leaves it.
pub(super) struct HeightField {
    x0: f64,
    y0: f64,
    pub(super) pitch: f64,
    pub(super) nx: usize,
    ny: usize,
    pub(super) top: Vec<f64>,
    /// Cells covered by a true 3D (non-planar) bead.
    pub(super) skin: Vec<bool>,
    /// Generation-tagged per-bead scratch so `stamp_bead` resolves each cell in O(1) without
    /// per-chain allocation or sorting.
    stamp_gen: Vec<u32>,
    stamp_beside: Vec<bool>,
    stamp_z: Vec<f64>,
    stamp_epoch: u32,
    touched: Vec<usize>,
}

/// Maximum cells allowed in a single [`HeightField`] tile. Larger footprints are tiled so
/// coverage checks never silently truncate a wide build volume.
const MAX_FIELD_CELLS: usize = 16_000_000;
/// Width/height of one verification tile in mm (`2000 x 2000` cells at 0.1 mm pitch).
pub(super) const VERIFY_TILE_SPAN_MM: f64 = 200.0;

impl HeightField {
    /// An empty field over the XY box `lo..hi`. Fails explicitly if the box exceeds capacity
    /// instead of silently truncating it.
    pub(super) fn new(lo: [f64; 2], hi: [f64; 2]) -> Result<Self> {
        let pitch = 0.1;
        let nx = ((hi[0] - lo[0]) / pitch).ceil().max(1.0) as usize;
        let ny = ((hi[1] - lo[1]) / pitch).ceil().max(1.0) as usize;
        if nx.saturating_mul(ny) > MAX_FIELD_CELLS {
            return Err(SlicerError::VerificationFailed(format!(
                "height field grid {nx}x{ny} exceeds cell limit {MAX_FIELD_CELLS}"
            )));
        }
        let len = nx * ny;
        Ok(Self {
            x0: lo[0],
            y0: lo[1],
            pitch,
            nx,
            ny,
            top: vec![f64::NEG_INFINITY; len],
            skin: vec![false; len],
            stamp_gen: vec![0; len],
            stamp_beside: vec![false; len],
            stamp_z: vec![f64::NEG_INFINITY; len],
            stamp_epoch: 0,
            touched: Vec::new(),
        })
    }

    /// Rasterise the beads of `moves` over the XY box `lo..hi`; beads outside it, or lower than
    /// `z_floor`, are skipped.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_moves(
        moves: &[Move],
        lo: [f64; 2],
        hi: [f64; 2],
        z_floor: f64,
        layer_height_at: &(impl Fn(f64) -> f64 + Sync),
        fil_area: f64,
        flow_ratio: f64,
        skin_width: f64,
    ) -> Result<Self> {
        let mut field = Self::new(lo, hi)?;
        let pitch = field.pitch;
        // Pre-pass for planar moves: sum cross-sectional areas of co-located same-layer straight
        // segments (e.g. complementary scarf ramp-up/down or open-run scarf overlap passes) so
        // their reconstructed bead width reflects their true combined deposited volume rather than
        // a single half-flow wedge.
        let mut combined_planar_area: Vec<Option<(f64, f64)>> = vec![None; moves.len()];
        {
            let seg_key = |a: [f64; 2], b: [f64; 2]| -> ((i64, i64), (i64, i64)) {
                let ka = ((a[0] * 1e3).round() as i64, (a[1] * 1e3).round() as i64);
                let kb = ((b[0] * 1e3).round() as i64, (b[1] * 1e3).round() as i64);
                if ka <= kb { (ka, kb) } else { (kb, ka) }
            };
            let mut planar_by_key: std::collections::HashMap<
                ((i64, i64), (i64, i64)),
                Vec<(usize, f64, bool, f64)>,
            > = std::collections::HashMap::new();
            for (idx, mv) in moves.iter().enumerate() {
                let is_skin = mv.z_word && mv.arc.is_none() && !mv.scarf_ramp;
                if is_skin
                    || mv.arc.is_some()
                    || !mv.extrudes()
                    || mv.from[2].max(mv.to[2]) < z_floor
                {
                    continue;
                }
                let len = mv.length();
                if len <= 1e-6 {
                    continue;
                }
                let area = (mv.e * fil_area / len) / flow_ratio;
                let z = mv.from[2].max(mv.to[2]);
                let key = seg_key([mv.from[0], mv.from[1]], [mv.to[0], mv.to[1]]);
                let bucket = planar_by_key.entry(key).or_default();
                let mut merged = false;
                for &mut (prev_idx, ref mut prev_z, ref mut prev_ramp, ref mut prev_area) in
                    bucket.iter_mut()
                {
                    let same_layer = if !*prev_ramp && !mv.scarf_ramp {
                        (*prev_z - z).abs() < 1e-3
                    } else if *prev_ramp && !mv.scarf_ramp {
                        z >= *prev_z - 1e-3 && z - *prev_z < layer_height_at(z) - 1e-3
                    } else if !*prev_ramp && mv.scarf_ramp {
                        *prev_z >= z - 1e-3 && *prev_z - z < layer_height_at(*prev_z) - 1e-3
                    } else {
                        false
                    };
                    if same_layer {
                        let new_area = *prev_area + area;
                        let new_z = prev_z.max(z);
                        *prev_area = new_area;
                        *prev_z = new_z;
                        *prev_ramp = false;
                        combined_planar_area[prev_idx] = Some((new_area, new_z));
                        combined_planar_area[idx] = Some((new_area, new_z));
                        merged = true;
                        break;
                    }
                }
                if !merged {
                    bucket.push((idx, z, mv.scarf_ramp, area));
                }
            }
        }
        // Consecutive connected moves of one kind form a single bead.
        let mut chain: Vec<([f64; 3], f64)> = Vec::new();
        let mut chain_skin = false;
        for (idx, mv) in moves.iter().enumerate() {
            let is_skin = mv.z_word && mv.arc.is_none() && !mv.scarf_ramp;
            let joins = mv.extrudes()
                && is_skin == chain_skin
                && chain.last().is_some_and(|(p, _)| dist3(*p, mv.from) < 1e-6);
            if !joins {
                field.stamp_bead(&chain, chain_skin);
                chain.clear();
            }
            if !mv.extrudes() || mv.from[2].max(mv.to[2]) < z_floor {
                continue;
            }
            let (area_override, z_override) = match combined_planar_area[idx] {
                Some((a, z)) => (Some(a), Some(z)),
                None => (None, None),
            };
            let half_width =
                0.5 * if is_skin {
                    skin_width
                } else {
                    let area = area_override
                        .unwrap_or_else(|| (mv.e * fil_area / mv.length()) / flow_ratio);
                    bead_width_from_area(layer_height_at(z_override.unwrap_or(mv.to[2])), area)
                        .clamp(0.0, 2.0)
                } + 0.25 * pitch;
            chain_skin = is_skin;
            let mut pts = mv.polyline(if mv.arc.is_some() { 0.2 } else { 2.0 });
            if let Some(zo) = z_override {
                for p in &mut pts {
                    p[2] = zo;
                }
            }
            if chain.is_empty() {
                chain.push((pts[0], half_width));
            }
            chain.extend(pts[1..].iter().map(|&p| (p, half_width)));
        }
        field.stamp_bead(&chain, chain_skin);
        Ok(field)
    }

    /// Raise the field under one bead given as points with the half-width of the segment ending
    /// at each. Beside the bead a cell takes the nozzle height there; cells reached only by a
    /// rounded end or the outside of a corner take that end's height.
    pub(super) fn stamp_bead(&mut self, chain: &[([f64; 3], f64)], is_skin: bool) {
        if chain.len() < 2 {
            return;
        }
        self.stamp_epoch = self.stamp_epoch.wrapping_add(1);
        if self.stamp_epoch == 0 {
            self.stamp_gen.fill(0);
            self.stamp_epoch = 1;
        }
        let epoch = self.stamp_epoch;
        self.touched.clear();
        let (x1, y1) = (
            self.x0 + self.nx as f64 * self.pitch,
            self.y0 + self.ny as f64 * self.pitch,
        );
        let nx = self.nx;
        let ny = self.ny;
        let pitch = self.pitch;
        let x0 = self.x0;
        let y0 = self.y0;
        for w in chain.windows(2) {
            let (a, b, half_width) = (w[0].0, w[1].0, w[1].1);
            if a[0].max(b[0]) + half_width < x0
                || a[0].min(b[0]) - half_width > x1
                || a[1].max(b[1]) + half_width < y0
                || a[1].min(b[1]) - half_width > y1
            {
                continue;
            }
            let cell = |v: f64, origin: f64, n: usize| -> usize {
                (((v - origin) / pitch).floor().max(0.0) as usize).min(n.saturating_sub(1))
            };
            let (i0, i1) = (
                cell(a[0].min(b[0]) - half_width, x0, nx),
                cell(a[0].max(b[0]) + half_width, x0, nx),
            );
            let (j0, j1) = (
                cell(a[1].min(b[1]) - half_width, y0, ny),
                cell(a[1].max(b[1]) + half_width, y0, ny),
            );
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let dz = b[2] - a[2];
            let len2 = dx * dx + dy * dy;
            let inv_len2 = if len2 > 1e-18 { 1.0 / len2 } else { 0.0 };
            let hw2 = half_width * half_width;
            for j in j0..=j1 {
                let cy = y0 + (j as f64 + 0.5) * pitch;
                let py = cy - a[1];
                let row = j * nx;
                for i in i0..=i1 {
                    let cx = x0 + (i as f64 + 0.5) * pitch;
                    let px = cx - a[0];
                    let along = if len2 > 1e-18 {
                        (px * dx + py * dy) * inv_len2
                    } else {
                        0.0
                    };
                    let t = along.clamp(0.0, 1.0);
                    let rx = px - t * dx;
                    let ry = py - t * dy;
                    if rx * rx + ry * ry > hw2 {
                        continue;
                    }
                    let k = row + i;
                    let beside = (0.0..=1.0).contains(&along);
                    let z = a[2] + t * dz;
                    if self.stamp_gen[k] != epoch {
                        self.stamp_gen[k] = epoch;
                        self.stamp_beside[k] = beside;
                        self.stamp_z[k] = z;
                        self.touched.push(k);
                    } else {
                        let prev_beside = self.stamp_beside[k];
                        if (beside && !prev_beside)
                            || (beside == prev_beside && z > self.stamp_z[k])
                        {
                            self.stamp_beside[k] = beside;
                            self.stamp_z[k] = z;
                        }
                    }
                }
            }
        }
        // Per cell: the highest height beside the bead, else the highest end height.
        for &k in &self.touched {
            let z = self.stamp_z[k];
            if z > self.top[k] {
                self.top[k] = z;
            }
            self.skin[k] |= is_skin;
        }
    }

    pub(super) fn center(&self, i: usize, j: usize) -> (f64, f64) {
        (
            self.x0 + (i as f64 + 0.5) * self.pitch,
            self.y0 + (j as f64 + 0.5) * self.pitch,
        )
    }

    /// `|f|` of the exact SDF at the as-printed top over the given cells:
    /// `(max_abs, sum_abs, sum_sq, cells_measured)`.
    pub(super) fn surface_error_stats(
        &self,
        sdf: &SdfField,
        cells: &[usize],
    ) -> (f64, f64, f64, usize) {
        let pts: Vec<[f64; 3]> = cells
            .iter()
            .filter(|&&k| self.top[k].is_finite())
            .map(|&k| {
                let (x, y) = self.center(k % self.nx, k / self.nx);
                [x, y, self.top[k]]
            })
            .collect();
        if pts.is_empty() {
            return (0.0, 0.0, 0.0, 0);
        }
        // Evaluate chunks in parallel, then fold in fixed chunk order so `sum_abs`/`sum_sq` are
        // bit-deterministic across runs.
        let chunk_stats: Vec<(f64, f64, f64)> = pts
            .par_chunks(4096)
            .map(|chunk| {
                let vals = sdf.eval_batch(chunk);
                let mut m = 0.0f64;
                let mut sa = 0.0f64;
                let mut sq = 0.0f64;
                for v in vals {
                    let av = v.abs();
                    m = m.max(av);
                    sa += av;
                    sq += v * v;
                }
                (m, sa, sq)
            })
            .collect();
        let (max, sum_abs, sum_sq) = chunk_stats
            .into_iter()
            .fold((0.0f64, 0.0f64, 0.0f64), |a, b| {
                (a.0.max(b.0), a.1 + b.1, a.2 + b.2)
            });
        (max, sum_abs, sum_sq, pts.len())
    }
}

/// Exact 2D spatial index of printed planar beads (with their true reconstructed half-widths, no
/// raster widening or minimum-width floor) so skin underside samples are verified against actual
/// deposited plastic at each sample coordinate.
pub(super) struct PlanarBeadGrid {
    segs: Vec<([f64; 2], [f64; 2], f64, f64)>, // (a, b, z_top, half_width)
    cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
}

impl PlanarBeadGrid {
    pub(super) fn from_moves<F: Fn(f64) -> f64>(
        moves: &[Move],
        z_floor: f64,
        layer_height_at: &F,
        fil_area: f64,
        flow_ratio: f64,
    ) -> Self {
        struct RawSeg {
            a: [f64; 2],
            b: [f64; 2],
            z: f64,
            h: f64,
            area: f64,
            is_ramp: bool,
        }
        let mut raw: Vec<RawSeg> = Vec::new();
        let mut by_key: std::collections::HashMap<((i64, i64), (i64, i64)), Vec<usize>> =
            std::collections::HashMap::new();
        let seg_key = |a: [f64; 2], b: [f64; 2]| -> ((i64, i64), (i64, i64)) {
            let ka = ((a[0] * 1e3).round() as i64, (a[1] * 1e3).round() as i64);
            let kb = ((b[0] * 1e3).round() as i64, (b[1] * 1e3).round() as i64);
            if ka <= kb { (ka, kb) } else { (kb, ka) }
        };
        for mv in moves {
            if !mv.extrudes() || mv.from[2].max(mv.to[2]) < z_floor {
                continue;
            }
            let len = mv.length();
            if len <= 1e-6 {
                continue;
            }
            let h = layer_height_at(mv.to[2]);
            let area = (mv.e * fil_area / len) / flow_ratio;
            if !area.is_finite() || area <= 0.0 {
                continue;
            }
            let pts = mv.polyline(if mv.arc.is_some() { 0.2 } else { 1e9 });
            for w in pts.windows(2) {
                let a = [w[0][0], w[0][1]];
                let b = [w[1][0], w[1][1]];
                let z = w[0][2].max(w[1][2]);
                if mv.arc.is_none() {
                    let key = seg_key(a, b);
                    let bucket = by_key.entry(key).or_default();
                    let mut merged = false;
                    for &ri in bucket.iter() {
                        let s = &mut raw[ri];
                        let same_layer = if !s.is_ramp && !mv.scarf_ramp {
                            (s.z - z).abs() < 1e-3
                        } else if s.is_ramp && !mv.scarf_ramp {
                            z >= s.z - 1e-3 && z - s.z < h - 1e-3
                        } else if !s.is_ramp && mv.scarf_ramp {
                            s.z >= z - 1e-3 && s.z - z < h - 1e-3
                        } else {
                            false
                        };
                        if same_layer {
                            s.area += area;
                            s.z = s.z.max(z);
                            s.h = layer_height_at(s.z);
                            s.is_ramp = false;
                            merged = true;
                            break;
                        }
                    }
                    if merged {
                        continue;
                    }
                    let ri = raw.len();
                    raw.push(RawSeg {
                        a,
                        b,
                        z,
                        h,
                        area,
                        is_ramp: mv.scarf_ramp,
                    });
                    bucket.push(ri);
                } else {
                    raw.push(RawSeg {
                        a,
                        b,
                        z,
                        h,
                        area,
                        is_ramp: false,
                    });
                }
            }
        }
        let mut segs = Vec::with_capacity(raw.len());
        let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> =
            std::collections::HashMap::new();
        for s in raw {
            let hw = 0.5 * bead_width_from_area(s.h, s.area);
            if !hw.is_finite() || hw <= 0.0 {
                continue;
            }
            let idx = segs.len();
            segs.push((s.a, s.b, s.z, hw));
            let i0 = (s.a[0].min(s.b[0]) - hw - 1e-3).floor() as i64;
            let i1 = (s.a[0].max(s.b[0]) + hw + 1e-3).floor() as i64;
            let j0 = (s.a[1].min(s.b[1]) - hw - 1e-3).floor() as i64;
            let j1 = (s.a[1].max(s.b[1]) + hw + 1e-3).floor() as i64;
            for j in j0..=j1 {
                for i in i0..=i1 {
                    cells.entry((i, j)).or_default().push(idx);
                }
            }
        }
        Self { segs, cells }
    }

    pub(super) fn top_at(&self, p: [f64; 2]) -> f64 {
        self.top_below_within(p, 1e-3, f64::INFINITY)
    }

    /// Highest printed planar bead at or below `z_max` whose footprint reaches within `pad` mm
    /// of `p` (`-inf` when none).
    pub(super) fn top_below_within(&self, p: [f64; 2], pad: f64, z_max: f64) -> f64 {
        let reach = (pad.ceil() as i64).max(0);
        let ci = p[0].floor() as i64;
        let cj = p[1].floor() as i64;
        let mut best = f64::NEG_INFINITY;
        for dj in -reach..=reach {
            for di in -reach..=reach {
                let Some(indices) = self.cells.get(&(ci + di, cj + dj)) else {
                    continue;
                };
                for &idx in indices {
                    let (a, b, z, hw) = self.segs[idx];
                    if z > z_max || z <= best {
                        continue;
                    }
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let l2 = dx * dx + dy * dy;
                    let t = if l2 > 1e-18 {
                        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let dist = (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy));
                    if dist <= hw + pad {
                        best = z;
                    }
                }
            }
        }
        best
    }
}
