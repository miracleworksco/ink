//! Contact: every overhang and island target matched to a printed pad touching its own region
//! of the underside, every ledge the risk report names supported where it most needs it,
//! independent verification of excluded printable bridges, and the gap between each tip and the
//! part above it.

use super::super::beads::{CLEARANCE_TOL_MM, evaluate_target_coverage};
use super::super::config::{SupportConfig, SupportPlan, SupportTarget, TargetKind};
use super::super::targets::{find_support_targets_with_bridges, hyp, in_bbox, on_ledge};
use super::UncoveredRegion;
use crate::contour::point_to_segment_distance;
use crate::nonplanar::{UnresolvedScanInterval, column_crossings};
use crate::plan::PrintPlan;
use crate::risk::{RiskReport, UnsupportedLedge};
use crate::sdf::SdfField;
use rayon::prelude::*;

/// What [`check_contact`] measured.
pub(super) struct Contact {
    pub(super) targets: Vec<SupportTarget>,
    pub(super) excluded_bridge_targets: usize,
    /// Excluded bridge targets that have NO printed `; ROLE:Bridge` move covering them in G-code.
    pub(super) uncovered_bridge_targets: usize,
    pub(super) unresolved_scan_intervals: Vec<UnresolvedScanInterval>,
    pub(super) covered_targets: usize,
    pub(super) island_targets: usize,
    pub(super) covered_island_targets: usize,
    pub(super) overhang_coverage_pct: f64,
    pub(super) region_count: usize,
    pub(super) uncovered_regions: Vec<UncoveredRegion>,
    pub(super) report_regions: usize,
    pub(super) supported_report_regions: usize,
    pub(super) supported_ledges: usize,
    pub(super) min_contact_gap_mm: f64,
    pub(super) max_contact_gap_mm: f64,
    pub(super) tips_without_pad: usize,
}

/// Parse extruding straight moves under `; ROLE:Bridge` and bridging perimeter walls directly
/// from G-code text so the support verifier independently confirms that excluded printable
/// bridges were actually printed with bridge strands (and perimeter walls along open bridge edges).
fn bridge_and_wall_moves(
    trace: &crate::program::reader::Program,
) -> (
    Vec<([f64; 2], [f64; 2], f64)>,
    Vec<([f64; 2], [f64; 2], f64)>,
) {
    let mut bridges = Vec::new();
    let mut walls = Vec::new();
    use crate::PathRole::*;
    for m in trace
        .moves
        .iter()
        .filter(|m| !trace.in_skin(m.line) && m.arc.is_none() && m.extrudes())
    {
        let a = [m.from[0], m.from[1]];
        let b = [m.to[0], m.to[1]];
        if hyp(a, b) <= 1e-5 || m.e <= 1e-6 {
            continue;
        }
        match m.feature {
            Some(Bridge) => bridges.push((a, b, m.to[2])),
            Some(OuterWall | InnerWall | HoleOuterWall | HoleInnerWall) => {
                walls.push((a, b, m.to[2]))
            }
            _ => {}
        }
    }
    (bridges, walls)
}

/// Recompute the targets and their regions from the SDF, match them to the printed pads that
/// touch the same region, verify any excluded bridges were printed as bridges, and measure the
/// contact gap at every tip.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_contact(
    trace: &crate::program::reader::Program,
    placed: &SdfField,
    plan: &PrintPlan,
    report: &RiskReport,
    supports: &SupportPlan,
    cfg: &SupportConfig,
    lh: f64,
    samples: &[([f64; 3], bool)],
) -> Contact {
    let (targets, unresolved_scan_intervals, excluded_bridge_pts) =
        find_support_targets_with_bridges(
            placed,
            plan,
            report,
            cfg.overhang_threshold_deg
                .unwrap_or(report.overhang_threshold_deg),
            cfg.target_sample_mm,
            lh,
            cfg.exclude_bridges,
        );
    let excluded_bridge_targets = excluded_bridge_pts.len();
    let uncovered_bridge_targets = if excluded_bridge_pts.is_empty() {
        0
    } else {
        let (bridge_moves, wall_moves) = bridge_and_wall_moves(trace);
        let nozzle = plan.machine.nozzle_diameter_mm;
        let strand_reach = 1.5 * nozzle + cfg.target_sample_mm;
        // Open-sided bridges print perimeter walls around the interior bridge fill; require a
        // real `; ROLE:Bridge` strand within the wall-band depth AND a covering bridge or
        // bridging-wall move right at the target.
        let wall_band =
            plan.settings.wall_count as f64 * plan.settings.outer_wall_width_mm + strand_reach;
        excluded_bridge_pts
            .par_iter()
            .filter(|&&p| {
                let has_bridge_strand = bridge_moves.iter().any(|&(a, b, z)| {
                    (z - (p[2] + lh)).abs() <= 1.5 * lh
                        && point_to_segment_distance([p[0], p[1]], a, b) <= strand_reach
                });
                if has_bridge_strand {
                    return false;
                }
                let near_bridge_interior = bridge_moves.iter().any(|&(a, b, z)| {
                    (z - (p[2] + lh)).abs() <= 1.5 * lh
                        && point_to_segment_distance([p[0], p[1]], a, b) <= wall_band
                });
                let on_bridging_wall = near_bridge_interior
                    && wall_moves.iter().any(|&(a, b, z)| {
                        (z - (p[2] + lh)).abs() <= 1.5 * lh
                            && point_to_segment_distance([p[0], p[1]], a, b) <= strand_reach
                    });
                !on_bridging_wall
            })
            .count()
    };

    let zero_gap = cfg.is_zero_gap_top();
    let contact_reach = cfg.z_contact_gap_mm + lh + cfg.tip_radius_mm + 0.05;
    let z_lo_eps = if zero_gap { 0.01 } else { 0.0 };
    let min_gap = if zero_gap { -CLEARANCE_TOL_MM } else { 0.0 };
    let covered_flags = evaluate_target_coverage(
        placed,
        &targets,
        samples,
        |&(p, interface)| interface.then_some(p),
        cfg,
        lh,
        |z| (z - z_lo_eps).max(0.0),
        min_gap,
    );
    let covered_targets = covered_flags.iter().filter(|&&c| c).count();
    let island_targets = targets
        .iter()
        .filter(|t| t.kind == TargetKind::FloatingIsland)
        .count();
    let covered_island_targets = targets
        .iter()
        .zip(&covered_flags)
        .filter(|(t, c)| t.kind == TargetKind::FloatingIsland && **c)
        .count();
    let overhang_coverage_pct = if targets.is_empty() {
        100.0
    } else {
        100.0 * covered_targets as f64 / targets.len() as f64
    };
    let region_count = targets.iter().map(|t| t.region + 1).max().unwrap_or(0);
    let mut uncovered_regions: Vec<UncoveredRegion> = Vec::new();
    for region in 0..region_count {
        let of_region = || {
            targets
                .iter()
                .zip(&covered_flags)
                .filter(move |(t, _)| t.region == region)
        };
        let bare: Vec<&SupportTarget> = of_region().filter(|(_, c)| !**c).map(|(t, _)| t).collect();
        let Some(first) = bare.first() else {
            continue;
        };
        uncovered_regions.push(UncoveredRegion {
            region,
            kind: first.kind,
            targets: of_region().count(),
            uncovered_targets: bare.len(),
            bbox_mm: bare.iter().fold(
                ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
                |(lo, hi), t| {
                    let p = t.point_mm;
                    (
                        [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                        [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
                    )
                },
            ),
        });
    }

    // A region the RiskReport names is supported when it has targets and all of them are
    // covered; skip a zone ONLY when excluded printable-bridge targets specifically fell inside
    // that exact zone's Z band and removed all its targets.
    let zone_status = |inside: &dyn Fn(&SupportTarget) -> bool| -> (bool, bool) {
        let mut any = false;
        for (t, &c) in targets.iter().zip(&covered_flags) {
            if inside(t) {
                if !c {
                    return (true, false);
                }
                any = true;
            }
        }
        (any, any)
    };
    let mut report_regions = 0usize;
    let mut supported_report_regions = 0usize;
    for zone in &report.overhangs {
        let (has_targets, ok) = zone_status(&|t| {
            t.point_mm[2] >= zone.z_min_mm - 2.0 * lh && t.point_mm[2] <= zone.z_max_mm + lh
        });
        let zone_had_excluded_bridges = excluded_bridge_pts
            .iter()
            .any(|p| p[2] >= zone.z_min_mm - 2.0 * lh && p[2] <= zone.z_max_mm + lh);
        if zone_had_excluded_bridges && !has_targets {
            continue;
        }
        report_regions += 1;
        if ok {
            supported_report_regions += 1;
        }
    }
    for isl in &report.floating_islands {
        report_regions += 1;
        let (_, ok) = zone_status(&|t| {
            in_bbox(t.point_mm, isl.bbox_xy_mm)
                && (t.point_mm[2] - (isl.z_mm - lh)).abs() <= 2.0 * lh
        });
        if ok {
            supported_report_regions += 1;
        }
    }
    let supported_ledges = supported_ledges(
        &report.unsupported_ledges,
        &targets,
        &covered_flags,
        lh,
        cfg.target_sample_mm,
    );

    // Contact gap at every auto tip (and for designed-only mode, directly from interface pads).
    let mut min_contact_gap_mm = f64::INFINITY;
    let mut max_contact_gap_mm = 0.0f64;
    let mut tips_without_pad = 0usize;
    if !supports.tips_mm.is_empty() {
        for tip in &supports.tips_mm {
            let mut pad_top = f64::NEG_INFINITY;
            for (p, interface) in samples {
                if *interface
                    && hyp([p[0], p[1]], [tip[0], tip[1]]) <= cfg.tip_radius_mm + 1e-6
                    && p[2] <= tip[2] + 1e-6
                {
                    pad_top = pad_top.max(p[2]);
                }
            }
            if !pad_top.is_finite() || tip[2] - pad_top > lh + 1e-6 {
                tips_without_pad += 1;
                continue;
            }
            let surface = column_crossings(
                placed,
                tip[0],
                tip[1],
                (pad_top - z_lo_eps).max(0.0),
                pad_top + 3.0,
            )
            .into_iter()
            .find(|c| c.2)
            .map(|(a, b, _)| 0.5 * (a + b));
            match surface {
                Some(zs) => {
                    let g = (zs - pad_top).max(0.0);
                    min_contact_gap_mm = min_contact_gap_mm.min(g);
                    max_contact_gap_mm = max_contact_gap_mm.max(g);
                }
                None => tips_without_pad += 1,
            }
        }
    } else if !targets.is_empty() {
        for &(p, interface) in samples {
            if !interface {
                continue;
            }
            if let Some((a, b, _)) = column_crossings(
                placed,
                p[0],
                p[1],
                (p[2] - z_lo_eps).max(0.0),
                p[2] + contact_reach,
            )
            .into_iter()
            .find(|c| c.2)
            {
                let g = (0.5 * (a + b) - p[2]).max(0.0);
                min_contact_gap_mm = min_contact_gap_mm.min(g);
                max_contact_gap_mm = max_contact_gap_mm.max(g);
            }
        }
    }

    Contact {
        targets,
        excluded_bridge_targets,
        uncovered_bridge_targets,
        unresolved_scan_intervals,
        covered_targets,
        island_targets,
        covered_island_targets,
        overhang_coverage_pct,
        region_count,
        uncovered_regions,
        report_regions,
        supported_report_regions,
        supported_ledges,
        min_contact_gap_mm,
        max_contact_gap_mm,
        tips_without_pad,
    }
}

/// How many of `ledges` are supported where they most need it: `--supports` lifts the ledge
/// refusal, so each needs targets there ([`on_ledge`]), every one `covered`.
fn supported_ledges(
    ledges: &[UnsupportedLedge],
    targets: &[SupportTarget],
    covered: &[bool],
    lh: f64,
    sample_mm: f64,
) -> usize {
    ledges
        .iter()
        .filter(|ledge| {
            let mut on = targets
                .iter()
                .zip(covered)
                .filter(|(t, _)| on_ledge(t.point_mm, ledge, lh, sample_mm))
                .peekable();
            on.peek().is_some() && on.all(|(_, &c)| c)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ledge counts as supported only with targets where it hangs farthest, all covered.
    #[test]
    fn a_ledge_needs_covered_targets_where_it_hangs_farthest() {
        let ledge = UnsupportedLedge {
            layer_index: 40,
            z_mm: 8.2,
            xy_mm: [0.0, 24.6],
            area_mm2: 30.0,
            bridge: false,
            reach_mm: 15.1,
            limit_mm: 2.86,
        };
        let target = |x: f64, y: f64, z: f64| SupportTarget {
            point_mm: [x, y, z],
            angle_deg: 90.0,
            kind: TargetKind::Overhang,
            region: 0,
        };
        let count = |targets: &[SupportTarget], covered: &[bool]| {
            supported_ledges(std::slice::from_ref(&ledge), targets, covered, 0.2, 0.5)
        };
        let there = [target(0.25, 24.25, 8.0), target(-0.25, 24.75, 8.0)];
        assert_eq!(count(&there, &[true, true]), 1);
        // One target under it without a pad, or none there at all, leaves it unsupported.
        assert_eq!(count(&there, &[true, false]), 0);
        assert_eq!(count(&[], &[]), 0);
        // Covered targets elsewhere (on the bridge it hangs from, or a layer lower) do not count.
        let elsewhere = [target(0.0, 5.0, 8.0), target(0.0, 24.5, 6.0)];
        assert_eq!(count(&elsewhere, &[true, true]), 0);
    }
}
