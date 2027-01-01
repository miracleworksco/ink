//! Deferred geometry checks and the ordered reduction of their results.

use super::GcodeScan;
use crate::verify::offset::{
    HoleProbe, exact_horizontal_offset_error, finish_hole_offset_error, probe_hole_rays,
    ray_distance_to_air,
};
use crate::verify::slice::SliceVerifyField;
use crate::verify::topology::LayerTopoCache;
use rayon::prelude::*;
use std::collections::HashMap;

impl GcodeScan<'_> {
    /// Run every deferred SDF check and fold the results into the statistics in parse order,
    /// so the report is the same, bit for bit, as checking each move as it is read.
    ///
    /// Builds one Z-focused [`SliceVerifyField`] per unique layer Z in parallel across all cores,
    /// then runs every wall, corner, bridge, inner-wall, interior and hole ray-probe check in
    /// parallel against its layer's narrowed slice tape + interval sign/tile grid.
    pub(in crate::verify) fn measure(
        &mut self,
        plan: &crate::PrintPlan,
        skin: Option<&[crate::toolhead::DepositedBead]>,
    ) {
        let placed = self.placed;
        let mut outer_checks = std::mem::take(&mut self.outer_checks);
        let mut hole_checks = std::mem::take(&mut self.hole_checks);
        if plan.layers.iter().any(|l| !l.wall_tapers.is_empty()) {
            apply_tapers(plan, &mut outer_checks, crate::PathRole::OuterWall);
            apply_tapers(plan, &mut hole_checks, crate::PathRole::HoleOuterWall);
        }
        let hole_runs = std::mem::take(&mut self.hole_runs);
        let corner_checks = std::mem::take(&mut self.corner_checks);
        let bridge_checks = std::mem::take(&mut self.bridge_checks);
        let layer_outer_segs = std::mem::take(&mut self.layer_outer_segs);
        let inner_wall_checks = std::mem::take(&mut self.inner_wall_checks);
        let interior_checks = std::mem::take(&mut self.interior_checks);
        let outer_w = self.outer_wall_width;
        let inner_max_search = self.inner_wall_max_search;
        let interior_min_clear = self.interior_min_clear;
        let interior_eval_tol = self.interior_eval_tol;

        // Collect all unique slice Z heights referenced by any deferred check and build
        // Z-focused, tile-narrowed `SliceVerifyField` instances in parallel.
        let mut z_bits_list: Vec<u64> = Vec::with_capacity(plan.layers.len() + 4);
        for z in outer_checks
            .iter()
            .map(|s| s.z_s)
            .chain(hole_checks.iter().map(|s| s.z_s))
            .chain(corner_checks.iter().map(|c| c.z_s))
            .chain(bridge_checks.iter().map(|b| b.z_s))
            .chain(inner_wall_checks.iter().map(|ic| ic.z_s))
            .chain(interior_checks.iter().map(|ic| ic.z_s))
        {
            z_bits_list.push(z.to_bits());
        }
        z_bits_list.sort_unstable();
        z_bits_list.dedup();

        let slices: Vec<SliceVerifyField<'_>> = z_bits_list
            .par_iter()
            .map(|&zb| SliceVerifyField::new(placed, f64::from_bits(zb)))
            .collect();
        let slice_index: HashMap<u64, usize> = z_bits_list
            .iter()
            .enumerate()
            .map(|(i, &zb)| (zb, i))
            .collect();
        let slice_of = |z: f64| -> &SliceVerifyField<'_> { &slices[slice_index[&z.to_bits()]] };

        // Deduplicate bit-identical wall and hole samples (shared segment endpoints and scarf
        // overlap passes) before SDF ray-probing, then scatter the exact results back in parse
        // order so every reported statistic stays bit-for-bit identical while avoiding redundant
        // 36-ray probes.
        let outer_errs: Vec<f64> = {
            let mut key_to_uniq: HashMap<[u64; 6], usize> =
                HashMap::with_capacity(outer_checks.len());
            let mut uniq_idx: Vec<usize> = Vec::with_capacity(outer_checks.len());
            let mut map_back: Vec<usize> = Vec::with_capacity(outer_checks.len());
            for (i, s) in outer_checks.iter().enumerate() {
                let key = [
                    s.p[0].to_bits(),
                    s.p[1].to_bits(),
                    s.n_out[0].to_bits(),
                    s.n_out[1].to_bits(),
                    s.z_s.to_bits(),
                    s.bead_offset.to_bits(),
                ];
                let uid = *key_to_uniq.entry(key).or_insert_with(|| {
                    let id = uniq_idx.len();
                    uniq_idx.push(i);
                    id
                });
                map_back.push(uid);
            }
            let uniq_errs: Vec<f64> = uniq_idx
                .par_iter()
                .map(|&i| {
                    let s = &outer_checks[i];
                    exact_horizontal_offset_error(slice_of(s.z_s), s.p, s.n_out, s.bead_offset)
                })
                .collect();
            map_back.into_iter().map(|uid| uniq_errs[uid]).collect()
        };

        let ends = hole_runs.iter().skip(1).copied().chain([hole_checks.len()]);
        let runs: Vec<(usize, usize)> = hole_runs.iter().copied().zip(ends).collect();
        let hole_errs = {
            // Stage A: run the 36-ray + refinement + closer_air search across ALL unique hole
            // samples in parallel on all cores (eliminating duplicate endpoint / scarf probes
            // and per-layer load imbalance on dense lattice layers).
            let mut key_to_uniq: HashMap<[u64; 7], usize> =
                HashMap::with_capacity(hole_checks.len());
            let mut uniq_idx: Vec<usize> = Vec::with_capacity(hole_checks.len());
            let mut map_back: Vec<usize> = Vec::with_capacity(hole_checks.len());
            for (i, s) in hole_checks.iter().enumerate() {
                let key = [
                    s.p[0].to_bits(),
                    s.p[1].to_bits(),
                    s.n_out[0].to_bits(),
                    s.n_out[1].to_bits(),
                    s.z_s.to_bits(),
                    s.bead_offset.to_bits(),
                    s.outer_wall_offset.to_bits(),
                ];
                let uid = *key_to_uniq.entry(key).or_insert_with(|| {
                    let id = uniq_idx.len();
                    uniq_idx.push(i);
                    id
                });
                map_back.push(uid);
            }
            let uniq_probes: Vec<HoleProbe> = uniq_idx
                .par_iter()
                .map(|&i| {
                    let s = &hole_checks[i];
                    probe_hole_rays(
                        slice_of(s.z_s),
                        s.p,
                        s.n_out,
                        s.bead_offset,
                        s.outer_wall_offset,
                    )
                })
                .collect();
            // Stage B: resolve compensated hole boundary topology per layer (sharing each layer's
            // `LayerTopoCache`) while running layers in parallel, memoizing identical probes
            // within each layer run.
            let chunks: Vec<Vec<(usize, usize)>> = runs
                .iter()
                .map(|&(start, end)| (start..end).map(|idx| (idx, map_back[idx])).collect())
                .collect();
            chunks
                .into_par_iter()
                .map(|chunk| {
                    let mut cache = LayerTopoCache::new();
                    let mut local_done: HashMap<usize, crate::verify::offset::HoleError> =
                        HashMap::new();
                    chunk
                        .into_iter()
                        .map(|(idx, uid)| {
                            if let Some(&err) = local_done.get(&uid) {
                                return err;
                            }
                            let z_s = hole_checks[idx].z_s;
                            let err = finish_hole_offset_error(
                                slice_of(z_s),
                                &mut cache,
                                uniq_probes[uid].clone(),
                            );
                            local_done.insert(uid, err);
                            err
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
                .into_iter()
                .flatten()
        };

        let corner_errs: Vec<f64> = corner_checks
            .par_iter()
            .map(|c| {
                let sl = slice_of(c.z_s);
                let d_air = ray_distance_to_air(sl, c.pb, c.dir, 2.5 * c.miter_len);
                if d_air >= c.miter_len - 1e-3 {
                    return (d_air - c.miter_len).abs();
                }
                // Air short of the mitre: something cuts the part's corner off (a lattice pocket
                // at a box corner), so the vertex is right if it is a bead offset from its
                // nearest air, as every wall vertex must be.
                exact_horizontal_offset_error(sl, c.pb, c.dir, c.bead_offset)
            })
            .collect();

        let bridge_viols: usize = bridge_checks
            .par_iter()
            .filter(|b| radial_sample_outside(slice_of(b.z_s), b.p, b.outer_clear, 0.02))
            .count();
        self.bridge_clearance_violations += bridge_viols;

        let missing_outer_viols: usize = inner_wall_checks
            .par_iter()
            .filter(|ic| {
                let sl = slice_of(ic.z_s);
                let d_air = ray_distance_to_air(sl, ic.p, ic.n_out, inner_max_search);
                if d_air >= inner_max_search - 1e-3 || d_air <= ic.outer_offset + 0.08 {
                    return false;
                }
                let q = [
                    ic.p[0] + (d_air - ic.outer_offset) * ic.n_out[0],
                    ic.p[1] + (d_air - ic.outer_offset) * ic.n_out[1],
                ];
                let tol = outer_w + 0.15;
                let tol2 = tol * tol;
                let segs = layer_outer_segs
                    .get(&ic.z_s.to_bits())
                    .map_or(&[][..], Vec::as_slice);
                if segs.iter().any(|&(a, b)| {
                    if q[0] < a[0].min(b[0]) - tol
                        || q[0] > a[0].max(b[0]) + tol
                        || q[1] < a[1].min(b[1]) - tol
                        || q[1] > a[1].max(b[1]) + tol
                    {
                        return false;
                    }
                    let dx = b[0] - a[0];
                    let dy = b[1] - a[1];
                    let l2 = dx * dx + dy * dy;
                    let t = if l2 > 1e-18 {
                        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let rx = q[0] - (a[0] + t * dx);
                    let ry = q[1] - (a[1] + t * dy);
                    rx * rx + ry * ry <= tol2
                }) {
                    return false;
                }
                // At a rib junction a ray can exit through a sub-bead ligament.
                // Require a physically realizable wall offset in this XY section.
                if exact_horizontal_offset_error(sl, q, ic.n_out, ic.outer_offset) > 0.02 {
                    return false;
                }
                let Some(layer) = plan
                    .layers
                    .iter()
                    .find(|l| (l.z_sample_mm - ic.z_s).abs() < 1e-4)
                else {
                    return true;
                };
                let removed = layer
                    .trimmed_wall_samples
                    .iter()
                    .any(|p| crate::contour::hypot2(q, *p) <= 0.5 * outer_w);
                if !removed {
                    return true;
                }
                // A standalone substrate is checked against the trim operation.
                // A complete job must also prove replacement by emitted plastic.
                skin.is_some_and(|beads| {
                    !beads.iter().any(|b| {
                        let (lo, hi) = b.aabb();
                        let r = 0.5 * outer_w;
                        lo[2] < layer.z_gcode_mm
                            && hi[2] > layer.z_gcode_mm - layer.layer_height_mm
                            && q[0] >= lo[0] - r
                            && q[0] <= hi[0] + r
                            && q[1] >= lo[1] - r
                            && q[1] <= hi[1] + r
                            && crate::contour::point_to_segment_distance(
                                q,
                                [b.from[0], b.from[1]],
                                [b.to[0], b.to[1]],
                            ) <= r + b.half_width_mm
                    })
                })
            })
            .count();
        self.missing_outer_wall_violations += missing_outer_viols;

        let interior_viols: usize = interior_checks
            .par_iter()
            .filter(|ic| {
                radial_sample_outside(
                    slice_of(ic.z_s),
                    ic.p,
                    interior_min_clear,
                    interior_eval_tol,
                )
            })
            .count();
        self.interior_protrusion_violations += interior_viols;

        for (s, err) in outer_checks.iter().zip(outer_errs) {
            self.outer_samples += 1;
            self.outer_err_sum += err;
            if err > self.outer_err_max {
                self.outer_err_max = err;
                self.outer_worst_pt = Some([s.p[0], s.p[1], s.z_s]);
            }
        }
        for (s, errors) in hole_checks.iter().zip(hole_errs) {
            let point = [s.p[0], s.p[1], s.z_s];
            if errors.constrained > self.constrained_hole_max {
                self.constrained_hole_max = errors.constrained;
                self.constrained_hole_worst = Some(point);
            }
            // A clearance violation still counts even if the bead hits the requested contour.
            let err = errors.requested.max(errors.constrained);
            self.hole_samples += 1;
            self.hole_err_sum += err;
            if err > self.hole_err_max {
                self.hole_err_max = err;
                self.hole_worst_pt = Some(point);
            }
        }
        for (c, cerr) in corner_checks.iter().zip(corner_errs) {
            self.sharp_corner_count += 1;
            if cerr > self.sharp_corner_max_err {
                self.sharp_corner_max_err = cerr;
                self.sharp_corner_worst_pt = Some([c.pb[0], c.pb[1], c.z_s]);
            }
        }
    }
}

#[inline]
fn radial_sample_outside(slice: &SliceVerifyField<'_>, p: [f64; 2], radius: f64, tol: f64) -> bool {
    let r = radius.max(0.0);
    if tol >= 0.0 && slice.box_is_solid([p[0] - r, p[1] - r], [p[0] + r, p[1] + r]) {
        return false;
    }
    if slice.eval(p) > tol {
        return true;
    }
    if radius > 1e-4 {
        const COS8: [f64; 8] = [
            1.0,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            -std::f64::consts::FRAC_1_SQRT_2,
            -1.0,
            -std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        ];
        const SIN8: [f64; 8] = [
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
            1.0,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            -std::f64::consts::FRAC_1_SQRT_2,
            -1.0,
            -std::f64::consts::FRAC_1_SQRT_2,
        ];
        for k in 0..8 {
            let q = [p[0] + radius * COS8[k], p[1] + radius * SIN8[k]];
            if slice.eval(q) > tol {
                return true;
            }
        }
    }
    false
}

/// Map each parsed sample to its intended section, including both visits
/// of a scarf and cut segments after trimming. The distance to air is
/// still measured independently on the original solid at the emitted XY.
fn apply_tapers(plan: &crate::PrintPlan, samples: &mut [super::WallSample], role: crate::PathRole) {
    use std::collections::HashMap;
    let cell = |p: [f64; 2]| (p[0].floor() as i32, p[1].floor() as i32);
    let mut by_cell = HashMap::<_, Vec<&crate::plan::WallTaper>>::new();
    let mut current = None;
    let mut efc = 0.;
    for s in samples {
        if current != Some(s.z_s) {
            current = Some(s.z_s);
            by_cell.clear();
            let i = plan
                .layers
                .partition_point(|l| l.z_sample_mm < s.z_s - 1e-4);
            let Some(l) = plan
                .layers
                .get(i)
                .filter(|l| (l.z_sample_mm - s.z_s).abs() < 1e-4)
            else {
                continue;
            };
            efc = if l.index == 0 {
                plan.motion_quality.elephant_foot_compensation_mm
            } else {
                0.
            };
            for t in l.wall_tapers.iter().filter(|t| t.role == role) {
                let (a, b) = (cell(t.start), cell(t.end));
                for x in a.0.min(b.0) - 1..=a.0.max(b.0) + 1 {
                    for y in a.1.min(b.1) - 1..=a.1.max(b.1) + 1 {
                        by_cell.entry((x, y)).or_default().push(t);
                    }
                }
            }
        }
        let Some(spans) = by_cell.get(&cell(s.p)) else {
            continue;
        };
        // A scarf can coalesce a sliver of at most 0.022 mm. Include
        // XY serialization error when matching the original section.
        let mut best = 0.0221;
        for t in spans {
            let d = [t.end[0] - t.start[0], t.end[1] - t.start[1]];
            let a = [s.p[0] - t.start[0], s.p[1] - t.start[1]];
            let u = ((a[0] * d[0] + a[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0., 1.);
            let dist = (a[0] - u * d[0]).hypot(a[1] - u * d[1]);
            if dist < best {
                best = dist;
                s.outer_wall_offset = 0.5 * (t.widths[0] + u * (t.widths[1] - t.widths[0]));
                s.bead_offset = efc + s.outer_wall_offset;
            }
        }
    }
}
