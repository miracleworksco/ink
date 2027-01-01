//! Surface sampling along vertical SDF columns: cusp normals, shelves and surface quality.

use super::{
    BED_FACE_MM, COLUMN_LEAF_MM, CUSP_SAMPLING_TOLERANCE, EPS, FLAT_NZ, LATTICE_MM, MAX_COLUMNS,
    MAX_LAYER_HEIGHT_STEP_MM, MIN_SHELF_COLUMNS, REFINE_DEPTH, SHEET_GAP_MM, SHELF_CLUSTER_MM,
    ShelfLanding, SurfaceQuality,
};
use crate::profile::MachineSpec;
use crate::sdf::SdfField;
use rayon::prelude::*;

/// One solid/air crossing of a vertical column.
#[derive(Clone, Copy)]
pub(super) struct SurfaceSample {
    pub(super) z: f64,
    pub(super) abs_nz: f64,
    /// Solid below and air above.
    up: bool,
    /// On the base column grid, where each sample stands for one cell of plan-view area.
    base: bool,
}

/// Find every solid/air crossing of the vertical line through `p` inside `spans` (disjoint,
/// ascending), in ascending order. Interval arithmetic proves whole Z spans empty or solid, so
/// only spans that may hold a crossing are subdivided.
fn trace_column(
    placed: &SdfField,
    p: [f64; 2],
    spans: &[(f64, f64)],
    base: bool,
) -> Vec<SurfaceSample> {
    let mut out = Vec::new();
    let mut stack: Vec<(f64, f64)> = spans.iter().rev().copied().collect();
    while let Some((a, b)) = stack.pop() {
        let iv = placed.eval_interval_box([p[0], p[1], a], [p[0], p[1], b]);
        if iv.lo > 0.0 || iv.hi < 0.0 {
            continue;
        }
        if b - a > COLUMN_LEAF_MM {
            let m = 0.5 * (a + b);
            stack.push((m, b));
            stack.push((a, m));
            continue;
        }
        let solid_a = placed.eval([p[0], p[1], a]) <= 0.0;
        if solid_a == (placed.eval([p[0], p[1], b]) <= 0.0) {
            continue;
        }
        let (mut lo, mut hi) = (a, b);
        for _ in 0..24 {
            let m = 0.5 * (lo + hi);
            if (placed.eval([p[0], p[1], m]) <= 0.0) == solid_a {
                lo = m;
            } else {
                hi = m;
            }
        }
        let z = 0.5 * (lo + hi);
        if z < BED_FACE_MM {
            continue;
        }
        let (_, g) = placed.eval_grad([p[0], p[1], z]);
        let norm = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
        if norm.is_finite() && norm > 1e-9 {
            out.push(SurfaceSample {
                z,
                abs_nz: (g[2] / norm).abs(),
                up: solid_a,
                base,
            });
        }
    }
    out
}

/// Whether two neighbouring columns cross the same surface sheets at nearly the same heights.
fn same_sheets(a: &[SurfaceSample], b: &[SurfaceSample]) -> bool {
    let within = |from: &[SurfaceSample], to: &[SurfaceSample]| {
        from.iter().all(|s| {
            to.iter()
                .any(|t| t.up == s.up && (t.z - s.z).abs() <= SHEET_GAP_MM)
        })
    };
    within(a, b) && within(b, a)
}

/// Where a column between two neighbours can cross the surface. Neighbours that cross the same
/// sheets in the same order bracket each crossing between them; otherwise a wall or an edge
/// lies between them and the whole column is searched.
fn spans_between(a: &[SurfaceSample], b: &[SurfaceSample], whole: (f64, f64)) -> Vec<(f64, f64)> {
    if a.len() != b.len() || a.iter().zip(b).any(|(s, t)| s.up != t.up) {
        return vec![whole];
    }
    let mut spans: Vec<(f64, f64)> = Vec::with_capacity(a.len());
    for (s, t) in a.iter().zip(b) {
        let lo = (s.z.min(t.z) - SHEET_GAP_MM).max(whole.0);
        let hi = (s.z.max(t.z) + SHEET_GAP_MM).min(whole.1);
        match spans.last_mut() {
            Some(last) if lo <= last.1 => last.1 = last.1.max(hi),
            _ => spans.push((lo, hi)),
        }
    }
    spans
}

/// Trace columns between two neighbours until consecutive columns agree in height. A slope then
/// carries a sample at least every `SHEET_GAP_MM` of height along each grid line, however it is
/// turned; at a vertical wall the columns close in on the wall and stop at `depth` halvings.
fn refine_between(
    placed: &SdfField,
    whole: (f64, f64),
    (pa, a): ([f64; 2], &[SurfaceSample]),
    (pb, b): ([f64; 2], &[SurfaceSample]),
    depth: u32,
    out: &mut Vec<SurfaceSample>,
) {
    if depth == 0 || same_sheets(a, b) {
        return;
    }
    let pm = [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])];
    let m = trace_column(placed, pm, &spans_between(a, b, whole), false);
    refine_between(placed, whole, (pa, a), (pm, &m), depth - 1, out);
    refine_between(placed, whole, (pm, &m), (pb, b), depth - 1, out);
    out.extend(m);
}

/// Surface samples of a part on a column grid, with its horizontal planar faces.
pub(super) struct SurfaceScan {
    pub(super) samples: Vec<SurfaceSample>,
    /// For each sample, the shelf it lies on.
    pub(super) on_shelf: Vec<Option<usize>>,
    /// `(z, plan-view area)` of each shelf, ascending in Z.
    pub(super) shelves: Vec<(f64, f64)>,
    pub(super) top_z: f64,
}

/// Sample the surface on columns `step_mm` apart, refined wherever neighbours disagree in
/// height. `phase` shifts the grid inside one cell, so the planner and the verifier look at
/// different columns.
pub(super) fn scan_surface(placed: &SdfField, step_mm: f64, phase: [f64; 2]) -> SurfaceScan {
    let (blo, bhi) = placed.bed_bounds();
    let (sx, sy) = (bhi[0] - blo[0], bhi[1] - blo[1]);
    let step = step_mm.max((sx * sy / MAX_COLUMNS).sqrt());
    let nx = ((sx / step).ceil() as usize).max(1);
    let ny = ((sy / step).ceil() as usize).max(1);
    let whole = (-COLUMN_LEAF_MM, bhi[2] + COLUMN_LEAF_MM);
    let column = |k: usize| {
        [
            blo[0] + ((k % nx) as f64 + phase[0]) * step,
            blo[1] + ((k / nx) as f64 + phase[1]) * step,
        ]
    };
    let base: Vec<Vec<SurfaceSample>> = (0..nx * ny)
        .into_par_iter()
        .map(|k| trace_column(placed, column(k), &[whole], true))
        .collect();
    let refined: Vec<SurfaceSample> = (0..nx * ny)
        .into_par_iter()
        .flat_map_iter(|k| {
            let mut extra = Vec::new();
            let here = (column(k), base[k].as_slice());
            let right = (k % nx + 1 < nx).then_some(k + 1);
            let above = (k + nx < nx * ny).then_some(k + nx);
            for next in right.into_iter().chain(above) {
                let there = (column(next), base[next].as_slice());
                refine_between(placed, whole, here, there, REFINE_DEPTH, &mut extra);
            }
            extra
        })
        .collect();
    let mut samples: Vec<SurfaceSample> = base.into_iter().flatten().chain(refined).collect();
    samples.sort_by(|a, b| a.z.total_cmp(&b.z));

    let mut on_shelf = vec![None; samples.len()];
    let mut shelves = Vec::new();
    let mut i = 0;
    while i < samples.len() {
        if samples[i].abs_nz < FLAT_NZ {
            i += 1;
            continue;
        }
        let z0 = samples[i].z;
        let members: Vec<usize> = (i..samples.len())
            .take_while(|&k| samples[k].z - z0 <= SHELF_CLUSTER_MM)
            .filter(|&k| samples[k].abs_nz >= FLAT_NZ)
            .collect();
        let end = i + samples[i..].partition_point(|s| s.z - z0 <= SHELF_CLUSTER_MM);
        let columns = members.iter().filter(|&&k| samples[k].base).count();
        if columns >= MIN_SHELF_COLUMNS {
            let z = members.iter().map(|&k| samples[k].z).sum::<f64>() / members.len() as f64;
            for &k in &members {
                on_shelf[k] = Some(shelves.len());
            }
            shelves.push((z, columns as f64 * step * step));
        }
        i = end;
    }

    // The bounding box top is only good to half a micron, which would thicken the last layer.
    // Close it down onto the solid, or take a flat top face where there is one.
    let (mut below, mut above) = (samples.last().map_or(0.0, |s| s.z), bhi[2]);
    for _ in 0..24 {
        let m = 0.5 * (below + above);
        if placed
            .eval_interval_box([blo[0], blo[1], m], [bhi[0], bhi[1], bhi[2] + 1e-3])
            .lo
            > 0.0
        {
            above = m;
        } else {
            below = m;
        }
    }
    let top_z = shelves
        .last()
        .map(|&(z, _)| z)
        .filter(|z| (above - z).abs() <= 2.0 * SHELF_CLUSTER_MM)
        .unwrap_or(above);
    SurfaceScan {
        samples,
        on_shelf,
        shelves,
        top_z,
    }
}

impl SurfaceScan {
    /// Which shelves a legal layer boundary can land on: at least `h_min` from the bed, the top
    /// and every larger shelf. The top face itself is always reachable.
    pub(super) fn reachable_shelves(&self, h_min: f64) -> Vec<bool> {
        let mut order: Vec<usize> = (0..self.shelves.len()).collect();
        order.sort_by(|&a, &b| self.shelves[b].1.total_cmp(&self.shelves[a].1));
        let mut planes = vec![0.0, self.top_z];
        let mut reachable = vec![false; self.shelves.len()];
        for k in order {
            let z = self.shelves[k].0;
            if (z - self.top_z).abs() <= EPS {
                reachable[k] = true;
            } else if planes.iter().all(|p| (z - p).abs() >= h_min - EPS) {
                reachable[k] = true;
                planes.push(z);
            }
        }
        reachable
    }

    /// Measure cusp and shelf landing for layer boundaries `bounds` (ascending, starting at the
    /// bed). Faces on a shelf have no stair-step; their error is the shelf's Z error instead.
    pub(super) fn quality(&self, bounds: &[f64], h_min: f64, target: f64) -> SurfaceQuality {
        let reachable = self.reachable_shelves(h_min);
        let shelves: Vec<ShelfLanding> = self
            .shelves
            .iter()
            .zip(&reachable)
            .map(|(&(z, area), &reachable)| {
                let nearest = bounds
                    .iter()
                    .copied()
                    .min_by(|a, b| (a - z).abs().total_cmp(&(b - z).abs()))
                    .unwrap_or(0.0);
                ShelfLanding {
                    z_mm: z,
                    area_mm2: area,
                    nearest_layer_z_mm: nearest,
                    z_error_mm: (nearest - z).abs(),
                    reachable,
                }
            })
            .collect();

        let layer_count = bounds.len().saturating_sub(1);
        let first_h = bounds.get(1).map_or(0.0, |top| top - bounds[0]);
        let mut max_cusp = 0.0f64;
        let mut cusp_sum = 0.0;
        let mut sloped = 0usize;
        let mut violations = 0usize;
        for (s, shelf) in self.samples.iter().zip(&self.on_shelf) {
            if shelf.is_some() || layer_count == 0 {
                continue;
            }
            let k = bounds
                .partition_point(|&b| b <= s.z)
                .saturating_sub(1)
                .min(layer_count - 1);
            let h = bounds[k + 1] - bounds[k];
            let cusp = h * s.abs_nz;
            max_cusp = max_cusp.max(cusp);
            if s.base {
                cusp_sum += cusp;
                sloped += 1;
            }
            // A layer cannot be thinner than the nozzle minimum, nor while it is still stepping
            // down from the first layer.
            let thinnest =
                (h_min + LATTICE_MM).max(first_h - k as f64 * MAX_LAYER_HEIGHT_STEP_MM) + 1e-3;
            if k > 0 && cusp > target * (1.0 + CUSP_SAMPLING_TOLERANCE) && h > thinnest {
                violations += 1;
            }
        }
        SurfaceQuality {
            surface_sample_count: self.samples.len(),
            max_surface_cusp_mm: max_cusp,
            mean_surface_cusp_mm: if sloped > 0 {
                cusp_sum / sloped as f64
            } else {
                0.0
            },
            cusp_target_violations: violations,
            max_shelf_z_error_mm: shelves
                .iter()
                .filter(|s| s.reachable)
                .map(|s| s.z_error_mm)
                .fold(0.0, f64::max),
            unreachable_shelf_count: shelves.iter().filter(|s| !s.reachable).count(),
            shelves,
        }
    }
}

pub(super) fn bounds_from_tops(layer_tops_mm: &[f64]) -> Vec<f64> {
    std::iter::once(0.0)
        .chain(layer_tops_mm.iter().copied())
        .collect()
}

/// The verifier samples a different, slightly denser column grid than the planner.
pub(super) fn verifier_scan(placed: &SdfField, machine: &MachineSpec) -> SurfaceScan {
    scan_surface(placed, 0.93 * machine.nozzle_diameter_mm, [0.730, 0.213])
}
