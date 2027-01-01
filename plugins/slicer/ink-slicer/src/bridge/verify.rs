//! Independent verification of bridge strands and region classification against the SDF.

use super::{BridgeAnalysis, BridgeConfig, BridgeRegionReport, UnsupportedKind};
use crate::error::Result;
use crate::plan::PrintPlan;
use crate::sdf::SdfField;
use serde::{Deserialize, Serialize};
use std::f64::consts::FRAC_PI_4;

/// Independent check of a [`BridgeAnalysis`] against the exact SDF.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BridgeVerificationReport {
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    pub bridge_region_count: usize,
    pub cantilever_region_count: usize,
    pub floating_island_count: usize,
    pub strand_count: usize,
    /// Strand ends that do not rest on solid material of the layer below.
    pub unanchored_strand_ends: usize,
    /// Strands that leave the solid of their own layer somewhere along their length.
    pub strands_outside_layer: usize,
    /// Shortest supported length measured at any strand end (mm).
    pub min_anchor_overlap_mm: f64,
    /// Longest unsupported length measured along any strand (mm).
    pub max_unsupported_span_mm: f64,
    /// Largest angle between an emitted direction and the shortest anchored span axis the
    /// verifier finds on its own (degrees).
    pub max_direction_error_deg: f64,
    /// Largest relative amount by which an emitted span exceeds that shortest span.
    pub max_span_excess_ratio: f64,
    /// Regions called a bridge that are not anchored at both ends.
    pub false_bridge_count: usize,
    /// Cantilevers or islands the verifier finds anchored all round, or islands that touch
    /// supported material.
    pub misclassified_overhang_count: usize,
    pub max_bridge_flow_mm3_s: f64,
}

/// Where a ray across an unsupported region ends.
enum RayEnd {
    /// On supported material with full anchor overlap, at this distance.
    Anchor(f64),
    /// At a free edge, or on support too shallow to anchor.
    Free,
    /// Beyond the longest printable span.
    TooFar,
}

/// The verifier's own view of a layer pair: the full SDF, no narrowed tapes or grid cells.
struct Checker<'a> {
    placed: &'a SdfField,
    z_cur: f64,
    z_below: f64,
    cfg: &'a BridgeConfig,
}

impl Checker<'_> {
    fn in_layer(&self, p: [f64; 2]) -> bool {
        self.placed.eval([p[0], p[1], self.z_cur]) <= 0.0
    }

    fn on_support(&self, p: [f64; 2]) -> bool {
        self.placed.eval([p[0], p[1], self.z_below]) <= 0.0
    }

    /// March from an unsupported point `p` along `dir` to where the gap ends.
    fn ray(&self, p: [f64; 2], dir: [f64; 2]) -> RayEnd {
        let at = |t: f64| [p[0] + t * dir[0], p[1] + t * dir[1]];
        let step = 0.2;
        let mut prev = 0.0;
        while prev <= self.cfg.max_bridge_span_mm + 1.0 {
            let t = prev + step;
            if !self.in_layer(at(t)) {
                return RayEnd::Free;
            }
            if self.on_support(at(t)) {
                let (mut lo, mut hi) = (prev, t);
                for _ in 0..24 {
                    let m = 0.5 * (lo + hi);
                    if self.on_support(at(m)) {
                        hi = m
                    } else {
                        lo = m
                    }
                }
                let anchor = at(hi + self.cfg.anchor_overlap_mm);
                return if self.in_layer(anchor) && self.on_support(anchor) {
                    RayEnd::Anchor(hi)
                } else {
                    RayEnd::Free
                };
            }
            prev = t;
        }
        RayEnd::TooFar
    }

    /// Anchor-to-anchor length of the line through `p` at `theta_deg`, if both ends anchor.
    fn chord(&self, p: [f64; 2], theta_deg: f64) -> Option<f64> {
        let (sin, cos) = theta_deg.to_radians().sin_cos();
        match (self.ray(p, [cos, sin]), self.ray(p, [-cos, -sin])) {
            (RayEnd::Anchor(a), RayEnd::Anchor(b)) => Some(a + b),
            _ => None,
        }
    }

    /// Longest chord at `theta_deg` through any of `points`; infinite if one fails to anchor.
    fn longest_chord(&self, points: &[[f64; 2]], theta_deg: f64) -> f64 {
        points
            .iter()
            .map(|&p| self.chord(p, theta_deg).unwrap_or(f64::INFINITY))
            .fold(0.0, f64::max)
    }
}

/// Exact union area (mm^2) of unsupported strand strips of width `pitch` aligned along `dir_deg`.
/// Duplicate or overlapping strands receive zero extra credit.
fn unique_strand_coverage_mm2(segments: &[([f64; 2], [f64; 2])], dir_deg: f64, pitch: f64) -> f64 {
    if segments.is_empty() || pitch <= 0.0 {
        return 0.0;
    }
    let (sin, cos) = dir_deg.to_radians().sin_cos();
    let half = 0.5 * pitch;
    let rects: Vec<(f64, f64, f64, f64)> = segments
        .iter()
        .map(|&(a, b)| {
            let ua = a[0] * cos + a[1] * sin;
            let ub = b[0] * cos + b[1] * sin;
            let va = -a[0] * sin + a[1] * cos;
            let vb = -b[0] * sin + b[1] * cos;
            let v_mid = 0.5 * (va + vb);
            (ua.min(ub), ua.max(ub), v_mid - half, v_mid + half)
        })
        .collect();
    let mut vs: Vec<f64> = rects.iter().flat_map(|r| [r.2, r.3]).collect();
    vs.sort_by(f64::total_cmp);
    vs.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let mut area = 0.0;
    let mut ivals: Vec<(f64, f64)> = Vec::new();
    for w in vs.windows(2) {
        let (v0, v1) = (w[0], w[1]);
        let vm = 0.5 * (v0 + v1);
        ivals.clear();
        for &(u0, u1, r_v0, r_v1) in &rects {
            if r_v0 <= vm && vm <= r_v1 && u1 > u0 {
                ivals.push((u0, u1));
            }
        }
        if ivals.is_empty() {
            continue;
        }
        ivals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cur_lo = ivals[0].0;
        let mut cur_hi = ivals[0].1;
        let mut u_sum = 0.0;
        for &(lo, hi) in &ivals[1..] {
            if lo <= cur_hi {
                cur_hi = cur_hi.max(hi);
            } else {
                u_sum += cur_hi - cur_lo;
                cur_lo = lo;
                cur_hi = hi;
            }
        }
        u_sum += cur_hi - cur_lo;
        area += (v1 - v0) * u_sum;
    }
    area
}

fn angle_between_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(180.0);
    d.min(180.0 - d)
}

/// Verify bridge paths and classifications directly against the SDF:
/// 1. every strand starts and ends on solid material of the layer below, rests on it for the
///    anchor overlap, stays inside its own layer, and crosses no more than the maximum span;
/// 2. no anchored direction more than 5 degrees away spans the region shorter;
/// 3. regions reported as cantilevers or islands really have a free side.
pub fn verify_bridges(
    sdf: &SdfField,
    plan: &PrintPlan,
    analysis: &BridgeAnalysis,
    cfg: &BridgeConfig,
) -> Result<BridgeVerificationReport> {
    cfg.validate()?;
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let count = |kind| analysis.regions.iter().filter(|r| r.kind == kind).count();
    let mut report = BridgeVerificationReport {
        passed: false,
        failure_reasons: Vec::new(),
        bridge_region_count: count(UnsupportedKind::Bridge),
        cantilever_region_count: count(UnsupportedKind::Cantilever),
        floating_island_count: count(UnsupportedKind::FloatingIsland),
        strand_count: 0,
        unanchored_strand_ends: 0,
        strands_outside_layer: 0,
        min_anchor_overlap_mm: f64::INFINITY,
        max_unsupported_span_mm: 0.0,
        max_direction_error_deg: 0.0,
        max_span_excess_ratio: 0.0,
        false_bridge_count: 0,
        misclassified_overhang_count: 0,
        max_bridge_flow_mm3_s: 0.0,
    };
    let mut failures = Vec::new();
    let sample = 0.05;

    // Require a one-to-one mapping between printable regions and non-empty bridge paths on each
    // layer, verified against the actual unsupported intervals crossed by each path's strands.
    let printable_regions: Vec<&BridgeRegionReport> =
        analysis.regions.iter().filter(|r| r.printable).collect();
    if analysis.paths.len() != printable_regions.len() {
        failures.push(format!(
            "bridge path count ({}) does not match printable bridge regions ({})",
            analysis.paths.len(),
            printable_regions.len()
        ));
    }

    struct CheckedPath {
        layer_index: usize,
        line_width_mm: f64,
        unique_area_mm2: f64,
        gap_segments: Vec<([f64; 2], [f64; 2])>,
    }
    let mut checked_paths: Vec<CheckedPath> = Vec::with_capacity(analysis.paths.len());

    for path in &analysis.paths {
        if path.strands.is_empty() {
            failures.push(format!(
                "layer {}: bridge path has zero strands",
                path.layer_index
            ));
            continue;
        }
        if path.layer_index == 0 || path.layer_index >= plan.layers.len() {
            failures.push(format!(
                "layer {}: bridge path layer index out of plan bounds (layers={})",
                path.layer_index,
                plan.layers.len()
            ));
            continue;
        }
        let plan_layer = &plan.layers[path.layer_index];
        let plan_below = &plan.layers[path.layer_index - 1];
        if (path.z_mm - plan_layer.z_gcode_mm).abs() > 1e-4
            || (path.z_sample_mm - plan_layer.z_sample_mm).abs() > 1e-4
            || (path.z_below_mm - plan_below.z_sample_mm).abs() > 1e-4
        {
            failures.push(format!(
                "layer {}: bridge path Z ({:.4}/{:.4}/{:.4}) does not match plan layer Z ({:.4}/{:.4}/{:.4})",
                path.layer_index,
                path.z_mm,
                path.z_sample_mm,
                path.z_below_mm,
                plan_layer.z_gcode_mm,
                plan_layer.z_sample_mm,
                plan_below.z_sample_mm
            ));
            continue;
        }
        let check = Checker {
            placed: &placed,
            z_cur: plan_layer.z_sample_mm,
            z_below: plan_below.z_sample_mm,
            cfg,
        };
        let flow =
            path.speed_mm_s * path.flow_ratio * FRAC_PI_4 * path.line_width_mm * path.line_width_mm;
        report.max_bridge_flow_mm3_s = report.max_bridge_flow_mm3_s.max(flow);
        let mut cloud: Vec<[f64; 2]> = Vec::new();
        let stride = path.strands.len().div_ceil(16).max(1);
        let mut unanchored = 0usize;
        let mut sin2_sum = 0.0f64;
        let mut cos2_sum = 0.0f64;
        let mut max_strand_dir_mismatch = 0.0f64;
        let mut zero_len_strands = 0usize;
        let mut no_gap_strands = 0usize;
        let mut gap_segments: Vec<([f64; 2], [f64; 2])> = Vec::with_capacity(path.strands.len());

        for (k, strand) in path.strands.iter().enumerate() {
            report.strand_count += 1;
            let (a, b) = (strand.start, strand.end);
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if !len.is_finite() || len <= 1e-6 {
                zero_len_strands += 1;
                continue;
            }
            let s_deg = dy.atan2(dx).to_degrees().rem_euclid(180.0);
            let mis = angle_between_deg(s_deg, path.direction_deg);
            max_strand_dir_mismatch = max_strand_dir_mismatch.max(mis);
            let two_rad = 2.0 * s_deg.to_radians();
            sin2_sum += len * two_rad.sin();
            cos2_sum += len * two_rad.cos();
            let steps = ((len / sample).ceil() as usize).max(1);
            let at = |i: usize| {
                let t = i as f64 / steps as f64;
                [a[0] + t * dx, a[1] + t * dy]
            };
            let supported: Vec<bool> = (0..=steps).map(|i| check.on_support(at(i))).collect();
            if (0..=steps).any(|i| !check.in_layer(at(i))) {
                report.strands_outside_layer += 1;
            }
            unanchored += usize::from(!supported[0]) + usize::from(!supported[steps]);
            let (Some(first), Some(last)) = (
                supported.iter().position(|s| !s),
                supported.iter().rposition(|s| !s),
            ) else {
                no_gap_strands += 1;
                continue;
            };
            let dt = len / steps as f64;
            let anchor = first.min(steps - last) as f64 * dt;
            let gap_len = (last - first + 1) as f64 * dt;
            report.min_anchor_overlap_mm = report.min_anchor_overlap_mm.min(anchor);
            report.max_unsupported_span_mm = report.max_unsupported_span_mm.max(gap_len);
            gap_segments.push((at(first), at(last)));
            if k % stride == 0 {
                cloud.extend([1, 2, 3].map(|q| at(first + (last - first) * q / 4)));
            }
        }
        report.unanchored_strand_ends += unanchored;

        if zero_len_strands > 0 {
            failures.push(format!(
                "layer {}: bridge path has {zero_len_strands} zero-length strand(s)",
                path.layer_index
            ));
        }
        if no_gap_strands > 0 {
            failures.push(format!(
                "layer {}: bridge path has {no_gap_strands} strand(s) that cross no unsupported gap",
                path.layer_index
            ));
        }
        if cloud.is_empty() {
            report.false_bridge_count += 1;
            failures.push(format!(
                "layer {}: bridge path crosses no unsupported region",
                path.layer_index
            ));
            continue;
        }

        let measured_deg = if sin2_sum.hypot(cos2_sum) > 1e-9 {
            (0.5 * sin2_sum.atan2(cos2_sum).to_degrees()).rem_euclid(180.0)
        } else {
            path.direction_deg
        };
        let pitch = cfg.line_spacing_mm.max(path.line_width_mm);
        let unique_area_mm2 = unique_strand_coverage_mm2(&gap_segments, measured_deg, pitch);

        checked_paths.push(CheckedPath {
            layer_index: path.layer_index,
            line_width_mm: path.line_width_mm,
            unique_area_mm2,
            gap_segments,
        });

        if max_strand_dir_mismatch > 1.0 {
            failures.push(format!(
                "layer {}: strand endpoints disagree with declared direction {:.1} deg by {:.2} deg",
                path.layer_index, path.direction_deg, max_strand_dir_mismatch
            ));
        }

        // Search every direction for a shorter anchored span through the same gap points,
        // comparing against the actual strand direction derived from endpoints.
        let emitted = check.longest_chord(&cloud, measured_deg);
        if unanchored > 0 || !emitted.is_finite() {
            report.false_bridge_count += 1;
            failures.push(format!(
                "layer {}: bridge at {:.1} deg is not anchored at both ends ({unanchored} loose strand ends)",
                path.layer_index, measured_deg
            ));
            continue;
        }
        let mut best = (emitted, measured_deg);
        let consider = |theta: f64, best: &mut (f64, f64)| {
            let span = check.longest_chord(&cloud, theta);
            if span < best.0 - 1e-7 {
                *best = (span, theta);
            }
        };
        for k in 0..36 {
            consider(5.0 * k as f64, &mut best);
        }
        let centre = best.1;
        for k in -10..=10 {
            consider(centre + 0.5 * k as f64, &mut best);
        }
        let error = angle_between_deg(best.1, measured_deg);
        let excess = if best.0 > 0.0 {
            emitted / best.0 - 1.0
        } else {
            0.0
        };
        report.max_direction_error_deg = report.max_direction_error_deg.max(error);
        report.max_span_excess_ratio = report.max_span_excess_ratio.max(excess);
        // 1 / cos(5 deg) - 1: a direction 5 degrees off a straight gap spans 0.38% longer.
        if error > 5.0 && excess > 0.0038 {
            failures.push(format!(
                "layer {}: bridge runs at {:.1} deg spanning {emitted:.3} mm, but {:.1} deg spans {:.3} mm",
                path.layer_index, measured_deg, best.1, best.0
            ));
        }
    }

    // One-to-one bipartite matching between printable regions and checked paths per layer:
    // a path matches a region iff its unsupported strand intervals pass near and connect through
    // unsupported material to the region's probe point, and cover at least half its area.
    let mut layers_with_bridges: Vec<usize> = printable_regions
        .iter()
        .map(|r| r.layer_index)
        .chain(checked_paths.iter().map(|p| p.layer_index))
        .collect();
    layers_with_bridges.sort_unstable();
    layers_with_bridges.dedup();
    for layer_index in layers_with_bridges {
        let regs: Vec<&BridgeRegionReport> = printable_regions
            .iter()
            .copied()
            .filter(|r| r.layer_index == layer_index)
            .collect();
        let pths: Vec<&CheckedPath> = checked_paths
            .iter()
            .filter(|p| p.layer_index == layer_index)
            .collect();
        if regs.len() != pths.len() {
            failures.push(format!(
                "layer {layer_index}: {} printable bridge region(s) but {} valid bridge path(s)",
                regs.len(),
                pths.len()
            ));
            continue;
        }
        if regs.is_empty() || layer_index == 0 || layer_index >= plan.layers.len() {
            continue;
        }
        let check = Checker {
            placed: &placed,
            z_cur: plan.layers[layer_index].z_sample_mm,
            z_below: plan.layers[layer_index - 1].z_sample_mm,
            cfg,
        };
        let adj: Vec<Vec<usize>> = regs
            .iter()
            .map(|r| {
                let probe = r.probe_xy_mm;
                pths.iter()
                    .enumerate()
                    .filter_map(|(pi, p)| {
                        if p.unique_area_mm2 < 0.5 * r.area_mm2 {
                            return None;
                        }
                        let tol = p
                            .line_width_mm
                            .max(cfg.line_spacing_mm)
                            .max(cfg.grid_step_mm)
                            * 1.5;
                        let mut best_d2 = f64::INFINITY;
                        let mut best_q = [0.0, 0.0];
                        for &(a, b) in &p.gap_segments {
                            let vx = b[0] - a[0];
                            let vy = b[1] - a[1];
                            let l2 = vx * vx + vy * vy;
                            let t = if l2 > 1e-12 {
                                (((probe[0] - a[0]) * vx + (probe[1] - a[1]) * vy) / l2)
                                    .clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let q = [a[0] + t * vx, a[1] + t * vy];
                            let d2 = (q[0] - probe[0]).powi(2) + (q[1] - probe[1]).powi(2);
                            if d2 < best_d2 {
                                best_d2 = d2;
                                best_q = q;
                            }
                        }
                        let dist = best_d2.sqrt();
                        if dist > tol {
                            return None;
                        }
                        let n = ((dist / sample).ceil() as usize).max(1);
                        let connected = (0..=n).all(|i| {
                            let t = i as f64 / n as f64;
                            let x = [
                                best_q[0] + t * (probe[0] - best_q[0]),
                                best_q[1] + t * (probe[1] - best_q[1]),
                            ];
                            check.in_layer(x) && !check.on_support(x)
                        });
                        connected.then_some(pi)
                    })
                    .collect()
            })
            .collect();
        // Exact maximum bipartite matching (Kuhn's augmenting path).
        let mut match_path: Vec<Option<usize>> = vec![None; pths.len()];
        fn augment(
            ri: usize,
            adj: &[Vec<usize>],
            seen: &mut [bool],
            match_path: &mut [Option<usize>],
        ) -> bool {
            for &pi in &adj[ri] {
                if seen[pi] {
                    continue;
                }
                seen[pi] = true;
                if match_path[pi].is_none_or(|prev| augment(prev, adj, seen, match_path)) {
                    match_path[pi] = Some(ri);
                    return true;
                }
            }
            false
        }
        let mut matched = 0usize;
        for ri in 0..regs.len() {
            let mut seen = vec![false; pths.len()];
            if augment(ri, &adj, &mut seen, &mut match_path) {
                matched += 1;
            }
        }
        if matched < regs.len() {
            failures.push(format!(
                "layer {layer_index}: only {matched}/{} printable bridge regions are covered by distinct matching bridge paths",
                regs.len()
            ));
        }
    }
    if report.strand_count == 0 {
        report.min_anchor_overlap_mm = 0.0;
    }

    for region in analysis
        .regions
        .iter()
        .filter(|r| r.kind != UnsupportedKind::Bridge)
    {
        let check = Checker {
            placed: &placed,
            z_cur: region.z_sample_mm,
            z_below: region.z_below_mm,
            cfg,
        };
        let ends: Vec<RayEnd> = (0..72)
            .map(|k| {
                let (sin, cos) = (5.0 * k as f64).to_radians().sin_cos();
                check.ray(region.probe_xy_mm, [cos, sin])
            })
            .collect();
        let anchored = ends
            .iter()
            .filter(|e| matches!(e, RayEnd::Anchor(_)))
            .count();
        let wrong = match region.kind {
            UnsupportedKind::FloatingIsland => anchored > 0,
            _ => anchored == ends.len(),
        };
        if wrong {
            report.misclassified_overhang_count += 1;
            failures.push(format!(
                "layer {}: region at ({:.2}, {:.2}) reported as {:?} but {anchored} of {} directions anchor",
                region.layer_index, region.probe_xy_mm[0], region.probe_xy_mm[1], region.kind, ends.len()
            ));
        }
    }

    if report.unanchored_strand_ends > 0 {
        failures.push(format!(
            "{} strand ends are not on solid material of the layer below",
            report.unanchored_strand_ends
        ));
    }
    if report.strands_outside_layer > 0 {
        failures.push(format!(
            "{} strands leave the solid of their own layer",
            report.strands_outside_layer
        ));
    }
    if report.strand_count > 0
        && report.min_anchor_overlap_mm < cfg.anchor_overlap_mm - 2.0 * sample
    {
        failures.push(format!(
            "anchor overlap {:.3} mm is below the required {:.3} mm",
            report.min_anchor_overlap_mm, cfg.anchor_overlap_mm
        ));
    }
    if report.max_unsupported_span_mm > cfg.max_bridge_span_mm + 2.0 * sample {
        failures.push(format!(
            "unsupported span {:.3} mm exceeds the {:.1} mm limit",
            report.max_unsupported_span_mm, cfg.max_bridge_span_mm
        ));
    }
    if report.max_bridge_flow_mm3_s > plan.machine.max_volumetric_flow_mm3_s {
        failures.push(format!(
            "bridge flow {:.2} mm3/s exceeds the machine's {:.2} mm3/s",
            report.max_bridge_flow_mm3_s, plan.machine.max_volumetric_flow_mm3_s
        ));
    }
    report.passed = failures.is_empty();
    report.failure_reasons = failures;
    Ok(report)
}
