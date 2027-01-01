//! The layer schedule: shortest-path search over candidate boundaries that lands on every shelf.

use super::surface::{SurfaceScan, bounds_from_tops, scan_surface, verifier_scan};
use super::{
    AdaptiveLayer, AdaptiveSchedule, EPS, LATTICE_MM, MAX_LAYER_HEIGHT_STEP_MM, SHEET_GAP_MM,
    SHELF_Z_TOLERANCE_MM, SurfaceQuality, layer_height_bounds_mm, target_cusp_mm,
};
use crate::error::{Result, SlicerError};
use crate::profile::SliceConfig;
use crate::sdf::SdfField;

/// Cost of a schedule, compared left to right: rule breaks that could not be avoided (first
/// layer off its height, a height step over the limit), squared avoidable cusp excess, layer
/// count, then squared height changes (so equal-count schedules prefer even heights).
type Cost = (u64, u64, u64, u64);

struct ScheduleProblem<'a> {
    scan: &'a SurfaceScan,
    h_min: f64,
    h_max: f64,
    first_h: f64,
    target: f64,
}

impl ScheduleProblem<'_> {
    /// Candidate boundaries: every plane the schedule must land on, and between two planes a
    /// lattice measured from each of them. When `shelf_tol > 0`, interior shelves expand into a
    /// narrow band `[-shelf_tol, +shelf_tol]` so strict step constraints can absorb tiny shelf
    /// shifts without exceeding `SHELF_Z_TOLERANCE_MM`. Returns `(z, index of the previous band's
    /// start)` ascending.
    fn nodes(&self, shelf_tol: f64) -> Vec<(f64, usize)> {
        let reachable = self.scan.reachable_shelves(self.h_min);
        let top = self.scan.top_z;
        let mut planes: Vec<f64> = vec![0.0, top];
        planes.extend(
            self.scan
                .shelves
                .iter()
                .zip(&reachable)
                .filter(|&(&(z, _), &r)| r && (z - top).abs() > EPS)
                .map(|(&(z, _), _)| z),
        );
        planes.sort_by(f64::total_cmp);
        planes.dedup_by(|a, b| (*a - *b).abs() < EPS);

        // Build one band of candidate Z values per plane: [0.0] and [top] stay exact; interior
        // shelves expand to 1 um-stepped offsets within `shelf_tol` when strict exact failed.
        let mut bands: Vec<Vec<f64>> = Vec::with_capacity(planes.len());
        for (idx, &p) in planes.iter().enumerate() {
            if idx == 0 || idx + 1 == planes.len() || shelf_tol <= 0.0 {
                bands.push(vec![p]);
            } else {
                let lo_cap = 0.5 * (planes[idx - 1] + p) + EPS;
                let hi_cap = 0.5 * (p + planes[idx + 1]) - EPS;
                let lo = (p - shelf_tol).max(lo_cap).max(self.h_min);
                let hi = (p + shelf_tol).min(hi_cap).min(top - self.h_min);
                let mut b = vec![p];
                if hi >= lo {
                    let step = 0.001;
                    let n_steps = ((hi - lo) / step).floor() as usize;
                    for k in 0..=n_steps {
                        b.push((lo + k as f64 * step).min(hi));
                    }
                    b.push(hi);
                }
                b.sort_by(f64::total_cmp);
                b.dedup_by(|a, c| (*a - *c).abs() < 1e-7);
                bands.push(b);
            }
        }

        let mut nodes = vec![(0.0, 0usize)];
        let mut prev_band_start = 0usize;
        for span_idx in 0..bands.len().saturating_sub(1) {
            let band_a = &bands[span_idx];
            let band_b = &bands[span_idx + 1];
            let a_min = band_a[0];
            let a_max = *band_a.last().unwrap();
            let b_min = band_b[0];
            let b_max = *band_b.last().unwrap();
            let a = planes[span_idx];
            let b = planes[span_idx + 1];
            let steps = ((b - a) / LATTICE_MM).floor() as usize;
            let mut inner: Vec<f64> = (1..=steps)
                .flat_map(|m| [a + m as f64 * LATTICE_MM, b - m as f64 * LATTICE_MM])
                .filter(|&z| {
                    z > a_max + EPS
                        && z < b_min - EPS
                        && z - a_min >= self.h_min - EPS
                        && b_max - z >= self.h_min - EPS
                })
                .collect();
            // Offer the preferred first-layer height as an optional boundary in the first span
            // (never as a hard plane) so close low shelves can adjust layer 0 and keep steps strict.
            if span_idx == 0
                && self.first_h > a_max + EPS
                && self.first_h < b_min - EPS
                && self.first_h >= self.h_min - EPS
                && b_max - self.first_h >= self.h_min - EPS
            {
                inner.push(self.first_h);
            }
            inner.sort_by(f64::total_cmp);
            inner.dedup_by(|p, q| (*p - *q).abs() < 1e-7);
            nodes.extend(inner.into_iter().map(|z| (z, prev_band_start)));
            let next_band_start = nodes.len();
            nodes.extend(band_b.iter().map(|&z| (z, prev_band_start)));
            prev_band_start = next_band_start;
        }
        nodes
    }

    /// Shortest-path search over `nodes`. A state is a layer `(i -> j)`; `soft` allows height
    /// steps over the limit at a cost, for shelves too close together to ramp between.
    fn solve(&self, nodes: &[(f64, usize)], soft: bool) -> Option<Vec<usize>> {
        let n = nodes.len();
        // Steepest surface in each gap between consecutive nodes. Faces on a shelf the
        // schedule lands on have no stair-step.
        let landed: Vec<bool> = self
            .scan
            .shelves
            .iter()
            .map(|&(z, _)| {
                let k = nodes.partition_point(|&(nz, _)| nz < z - EPS);
                k < n && (nodes[k].0 - z).abs() < EPS
            })
            .collect();
        let mut steepest = vec![0.0f64; n.saturating_sub(1)];
        for (s, shelf) in self.scan.samples.iter().zip(&self.scan.on_shelf) {
            if shelf.is_some_and(|k| landed[k]) || n < 2 {
                continue;
            }
            let t = nodes
                .partition_point(|&(z, _)| z <= s.z)
                .saturating_sub(1)
                .min(n - 2);
            steepest[t] = steepest[t].max(s.abs_nz);
        }
        // Widen each gap's steepness to its neighbours within reach, inside one shelf-to-shelf
        // span (`nodes[k + 1].1` names the span of gap `k`).
        let sampled = steepest.clone();
        for t in 0..sampled.len() {
            let span = nodes[t + 1].1;
            let above = (t + 1..sampled.len()).take_while(|&k| {
                nodes[k + 1].1 == span && nodes[k].0 - nodes[t + 1].0 < SHEET_GAP_MM
            });
            let below = (0..t).rev().take_while(|&k| {
                nodes[k + 1].1 == span && nodes[t].0 - nodes[k + 1].0 < SHEET_GAP_MM
            });
            steepest[t] = above
                .chain(below)
                .fold(sampled[t], |m, k| m.max(sampled[k]));
        }

        // Layers that may end at node j start at nodes pred_lo[j]..pred_hi[j].
        let mut pred_lo = vec![0usize; n];
        let mut pred_hi = vec![0usize; n];
        let mut base = vec![0usize; n + 1];
        for j in 0..n {
            let (zj, start) = nodes[j];
            let lo = start.max(nodes.partition_point(|&(z, _)| z < zj - self.h_max - EPS));
            let hi = nodes
                .partition_point(|&(z, _)| z <= zj - self.h_min + EPS)
                .max(lo);
            pred_lo[j] = lo;
            pred_hi[j] = if j == 0 { lo } else { hi.min(j) };
            base[j + 1] = base[j] + (pred_hi[j] - pred_lo[j]);
        }
        let mut cost: Vec<Option<Cost>> = vec![None; base[n]];
        let mut back = vec![usize::MAX; base[n]];

        for j in 1..n {
            let zj = nodes[j].0;
            let mut steep = 0.0f64;
            for i in (pred_lo[j]..j).rev() {
                steep = steep.max(steepest[i]);
                if i >= pred_hi[j] {
                    continue;
                }
                let h = zj - nodes[i].0;
                let state = base[j] + (i - pred_lo[j]);
                if i == 0 {
                    let off = ((h - self.first_h).abs() * 1e6).round() as u64;
                    cost[state] = Some((off, 0, 1, 0));
                    continue;
                }
                // Cusp this layer adds beyond what its steepest surface allows: the target, or
                // on slopes too flat for it, what the thinnest layer would leave.
                let excess = if steep > 0.0 {
                    let allowed = (self.target / steep).max(self.h_min);
                    ((steep * (h - allowed)).max(0.0) * 1e5).round() as u64
                } else {
                    0
                };
                let mut best: Option<(Cost, usize)> = None;
                for g in pred_lo[i]..pred_hi[i] {
                    let Some(prev) = cost[base[i] + (g - pred_lo[i])] else {
                        continue;
                    };
                    let step = (h - (nodes[i].0 - nodes[g].0)).abs();
                    let over = (step - MAX_LAYER_HEIGHT_STEP_MM).max(0.0);
                    if over > EPS && !soft {
                        continue;
                    }
                    let rough = (step * 1e4).round() as u64;
                    let c = (
                        prev.0 + (over * 1e6).round() as u64,
                        prev.1 + excess * excess,
                        prev.2 + 1,
                        prev.3 + rough * rough,
                    );
                    if best.is_none_or(|(b, _)| c < b) {
                        best = Some((c, g));
                    }
                }
                if let Some((c, g)) = best {
                    cost[state] = Some(c);
                    back[state] = g;
                }
            }
        }

        let last = n - 1;
        let (_, mut i) = (pred_lo[last]..pred_hi[last])
            .filter_map(|i| cost[base[last] + (i - pred_lo[last])].map(|c| (c, i)))
            .min()?;
        let mut path = vec![last, i];
        let mut j = last;
        while i != 0 {
            let g = back[base[j] + (i - pred_lo[j])];
            path.push(g);
            (j, i) = (i, g);
        }
        path.reverse();
        Some(path)
    }
}

/// Compute the adaptive layer schedule of `sdf` for `config`'s machine and print intent.
pub fn adaptive_schedule(sdf: &SdfField, config: &SliceConfig) -> Result<AdaptiveSchedule> {
    config.derive()?;
    if config.layer_height_override_mm.is_some() {
        return Err(SlicerError::InvalidConfig(
            "adaptive layer height cannot be combined with layer_height_override_mm".into(),
        ));
    }
    let placed = sdf.placed_on_bed(&config.machine)?;
    let (h_min, h_max) = layer_height_bounds_mm(config.machine.nozzle_diameter_mm)?;
    let target = target_cusp_mm(config.intent);
    let scan = scan_surface(
        &placed,
        config.machine.nozzle_diameter_mm,
        [0.381_966, 0.618_034],
    );
    if scan.top_z < h_min {
        return Err(SlicerError::InvalidGeometry(format!(
            "part height ({:.4} mm) is below the minimum layer height ({h_min:.3} mm)",
            scan.top_z
        )));
    }
    let problem = ScheduleProblem {
        scan: &scan,
        h_min,
        h_max,
        first_h: (0.5 * config.machine.nozzle_diameter_mm).clamp(h_min, h_max),
        target,
    };
    let exact_nodes = problem.nodes(0.0);
    let (nodes, path) = if let Some(p) = problem.solve(&exact_nodes, false) {
        (exact_nodes, p)
    } else {
        // Before relaxing the step limit, allow shelves to move within `SHELF_Z_TOLERANCE_MM`
        // (leaving 0.1 um margin for 4-decimal G-code Z formatting).
        let tol_nodes = problem.nodes((SHELF_Z_TOLERANCE_MM - 0.0001).max(0.0));
        if let Some(p) = problem.solve(&tol_nodes, false) {
            (tol_nodes, p)
        } else if let Some(p) = problem.solve(&exact_nodes, true) {
            (exact_nodes, p)
        } else {
            return Err(SlicerError::SlicingFailed(format!(
                "no layer schedule in {h_min:.3}..{h_max:.3} mm reaches the part top at {:.4} mm",
                scan.top_z
            )));
        }
    };

    // Quantize layer Z boundaries to G-code precision (0.1 um) and derive each layer's mid-plane
    // as `z_top - 0.5 * h` so sliced contours and extruded volume match the exact Z moves read
    // back by the independent verifier, even when a curved grazing surface sits within 0.1 um of
    // a layer mid-plane.
    let bounds: Vec<f64> = path
        .iter()
        .map(|&k| crate::program::round4(nodes[k].0))
        .collect();
    let mut layers: Vec<AdaptiveLayer> = bounds
        .windows(2)
        .map(|w| {
            let h = w[1] - w[0];
            AdaptiveLayer {
                z_bottom: w[0],
                z_top: w[1],
                z_sample: if w[0] == 0. {
                    crate::profile::bed_section_mm(h)
                } else {
                    w[1] - 0.5 * h
                },
                layer_height_mm: h,
                max_surface_cusp_mm: 0.0,
            }
        })
        .collect();
    for (s, shelf) in scan.samples.iter().zip(&scan.on_shelf) {
        if shelf.is_none() {
            let k = bounds
                .partition_point(|&b| b <= s.z)
                .saturating_sub(1)
                .min(layers.len() - 1);
            let cusp = layers[k].layer_height_mm * s.abs_nz;
            layers[k].max_surface_cusp_mm = layers[k].max_surface_cusp_mm.max(cusp);
        }
    }
    let max_height_step_mm = layers
        .windows(2)
        .map(|w| (w[1].layer_height_mm - w[0].layer_height_mm).abs())
        .fold(0.0, f64::max);
    Ok(AdaptiveSchedule {
        quality: scan.quality(&bounds, h_min, target),
        layers,
        h_min_mm: h_min,
        h_max_mm: h_max,
        first_layer_height_mm: problem.first_h,
        target_cusp_mm: target,
        max_height_step_mm,
    })
}

/// Measure the surface finish any set of layer tops would give `sdf` (for example a uniform
/// schedule), on the same terms as the adaptive verifier.
pub fn measure_surface_quality(
    sdf: &SdfField,
    config: &SliceConfig,
    layer_tops_mm: &[f64],
) -> Result<SurfaceQuality> {
    let placed = sdf.placed_on_bed(&config.machine)?;
    let (h_min, _) = layer_height_bounds_mm(config.machine.nozzle_diameter_mm)?;
    Ok(verifier_scan(&placed, &config.machine).quality(
        &bounds_from_tops(layer_tops_mm),
        h_min,
        target_cusp_mm(config.intent),
    ))
}
