//! Growing the tips down into a smoothed, merged skeleton of branches and trunks.

mod grow;
mod tips;

use self::grow::grow_tree_skeleton;
use self::tips::{Landing, LandingCtx};
use super::beads::{BeadGrid, ClearanceRule};
use super::config::{
    SupportConfig, SupportLayer, SupportMode, SupportNode, SupportPath, SupportPlan, SupportTarget,
};
use super::guide::{Grower, Guide};
use super::slice::slice_trees;
use super::targets::{find_support_targets_with_bridges, hyp, underside_joins};
use crate::error::{Result, SlicerError};
use crate::nonplanar::column_crossings;
use crate::plan::PrintPlan;
use crate::profile::bead_cross_section_area_mm2;
use crate::risk::RiskReport;
use crate::sdf::SdfField;
use rayon::prelude::*;
use std::collections::HashMap;

/// Result of growing and slicing auto tree supports for a given set of targets.
#[derive(Default)]
pub(super) struct AutoTreeResult {
    pub(super) tips_mm: Vec<[f64; 3]>,
    pub(super) unsupported_tips_mm: Vec<[f64; 3]>,
    pub(super) nodes: Vec<SupportNode>,
    pub(super) roots: Vec<usize>,
    pub(super) part_resting_roots: usize,
    pub(super) branch_count: usize,
    pub(super) layers: Vec<SupportLayer>,
    pub(super) volume_mm3: f64,
}

/// Plan tree supports for the part behind `plan`, from its `RiskReport` and exact SDF.
pub fn plan_supports(
    sdf: &SdfField,
    plan: &PrintPlan,
    report: &RiskReport,
    cfg: &SupportConfig,
) -> Result<SupportPlan> {
    cfg.validate()?;
    let placed = sdf.placed_on_bed(&plan.machine)?;
    let lh = plan.settings.layer_height_mm;
    let width = cfg.width(plan);
    let threshold = cfg
        .overhang_threshold_deg
        .unwrap_or(report.overhang_threshold_deg);
    let (targets, _unresolved, excluded_bridge_pts) = find_support_targets_with_bridges(
        &placed,
        plan,
        report,
        threshold,
        cfg.target_sample_mm,
        lh,
        cfg.exclude_bridges,
    );
    let excluded_bridge_targets = excluded_bridge_pts.len();
    if targets.is_empty() || cfg.mode == SupportMode::Designed {
        return Ok(SupportPlan::empty(
            cfg.mode,
            targets,
            excluded_bridge_targets,
            width,
            threshold,
        ));
    }

    let auto = plan_auto_trees(&placed, plan, &targets, &targets, &[], None, cfg, width)?;
    let auto_covered = targets
        .iter()
        .filter(|t| {
            !auto.unsupported_tips_mm.iter().any(|u| {
                hyp([u[0], u[1]], [t.point_mm[0], t.point_mm[1]]) <= cfg.tip_spacing_mm
                    && (u[2] - t.point_mm[2]).abs() <= 2.0 * lh + cfg.z_contact_gap_mm
            })
        })
        .count();
    Ok(SupportPlan {
        mode: cfg.mode,
        targets,
        excluded_bridge_targets,
        designed_covered_targets: 0,
        auto_covered_targets: auto_covered,
        tips_mm: auto.tips_mm,
        unsupported_tips_mm: auto.unsupported_tips_mm,
        nodes: auto.nodes,
        roots: auto.roots,
        part_resting_roots: auto.part_resting_roots,
        branch_count: auto.branch_count,
        layers: auto.layers,
        line_width_mm: width,
        volume_mm3: auto.volume_mm3,
        designed_volume_mm3: 0.0,
        auto_volume_mm3: auto.volume_mm3,
        overhang_threshold_deg: threshold,
    })
}

/// Grow and slice SDF-native organic tree supports for `tree_targets` (a subset of `all_targets`),
/// optionally routing around `designed_obstacles` and avoiding `designed_beads_by_layer`.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_auto_trees(
    placed: &SdfField,
    plan: &PrintPlan,
    all_targets: &[SupportTarget],
    tree_targets: &[SupportTarget],
    designed_obstacles: &[&SdfField],
    designed_beads_by_layer: Option<&[BeadGrid]>,
    cfg: &SupportConfig,
    width: f64,
) -> Result<AutoTreeResult> {
    if tree_targets.is_empty() {
        return Ok(AutoTreeResult::default());
    }
    let lh = plan.settings.layer_height_mm;

    // Free-space box the trees may use: around the part, inside the bed, with room for a foot.
    let (blo, bhi) = placed.bed_bounds();
    let (bed_lo, bed_hi) = plan.machine.bed_xy_bounds();
    let foot = cfg.flared(cfg.max_trunk_radius_mm, 0.0) + cfg.brim_width_mm + width;
    let reach = 12.0;
    let lo = [
        (blo[0] - reach).max(bed_lo[0] + foot),
        (blo[1] - reach).max(bed_lo[1] + foot),
    ];
    let hi = [
        (bhi[0] + reach).min(bed_hi[0] - foot),
        (bhi[1] + reach).min(bed_hi[1] - foot),
    ];
    if hi[0] <= lo[0] || hi[1] <= lo[1] {
        return Err(SlicerError::InvalidGeometry(
            "supports: no room on the build plate around the part".into(),
        ));
    }
    let dz = 4.0 * lh;
    let grow = Grower {
        placed,
        designed_obstacles,
        cfg,
        width,
        lo,
        hi,
    };

    let rule = ClearanceRule::new(all_targets, cfg, lh, 1e-3);
    let tan_max = cfg.max_branch_angle_deg.to_radians().tan();
    let max_move = dz * tan_max;

    // Build the reachability & part-deck guide FIRST from the overhang targets so contact tip
    // placement is guide-aware and steers out of tight curved-fillet creases into adjacent
    // routable overhang space instead of blindly jamming tips into fillets.
    let raw_contacts: Vec<[f64; 3]> = tree_targets
        .iter()
        .map(|t| {
            [
                t.point_mm[0],
                t.point_mm[1],
                (t.point_mm[2] - cfg.z_contact_gap_mm).max(0.0),
            ]
        })
        .collect();
    let guide_top_z = raw_contacts.iter().map(|c| c[2]).fold(0.0f64, f64::max);
    let land = Landing::new(&rule, &grow, lh, dz, tan_max);
    // Whether a contact stands on a straight column of its own; only those that do not need
    // the guide's part decks. (Tip selection later also tries columns with a knee.)
    let has_own_anchor = |i: usize| {
        land.settle_tip(tree_targets[i].point_mm)
            .and_then(|t| land.find_straight_drop(t, cfg.tip_radius_mm))
            .is_some()
    };
    let guide = Guide::build(
        placed,
        designed_obstacles,
        &raw_contacts,
        &has_own_anchor,
        cfg,
        &rule,
        lo,
        hi,
        guide_top_z,
        dz,
        lh,
        width,
    )?;

    let lctx = LandingCtx::new(&land, &guide);
    let (contacts, passed_over) = lctx.select_contact_tips(tree_targets);
    // A routed tip can lose its pad over a hollow flared foot or at a fork.
    // Back the missing pads inside the flare, then also try without sibling attraction.
    let route = |missing_pads: &[[f64; 3]], steer: bool| {
        let (nodes, mut unsupported_tips_mm) =
            grow_tree_skeleton(&lctx, &contacts, max_move, steer);

        let layers = slice_trees(
            &nodes,
            missing_pads,
            plan,
            cfg,
            width,
            placed,
            &rule,
            designed_beads_by_layer,
        );
        let missing_pad = |tip: &[f64; 3]| {
            let xy = [tip[0], tip[1]];
            let reach = cfg.tip_radius_mm + 1e-6;
            !layers.iter().any(|l| {
                let under = tip[2] - l.z_mm;
                under >= -1e-6
                    && under <= lh + 1e-6
                    && l.paths.iter().any(|p| {
                        p.interface
                            && p.points.iter().any(|q| {
                                // A marginal pad must still reach the tip at printed precision.
                                hyp(*q, xy) <= reach
                                    && hyp(q.map(crate::program::round4), xy) <= reach
                            })
                    })
            })
        };
        unsupported_tips_mm.extend(
            nodes
                .iter()
                .filter(|n| n.is_tip && missing_pad(&n.pos_mm))
                .map(|n| n.pos_mm),
        );
        (nodes, unsupported_tips_mm, layers)
    };
    let mut result = route(&[], true);
    if !result.1.is_empty()
        && result
            .0
            .iter()
            .any(|n| n.is_tip && result.1.contains(&n.pos_mm))
    {
        // Tall overhangs may need their merged trunks, so give those up last.
        for steer in [true, false] {
            let retry = route(&result.1, steer);
            if retry.1.is_empty() {
                result = retry;
                break;
            }
        }
    }
    let (nodes, mut unsupported_tips_mm, layers) = result;
    let roots: Vec<usize> = (0..nodes.len())
        .filter(|&i| nodes[i].parent.is_none())
        .collect();
    let part_resting_roots = roots.iter().filter(|&&r| nodes[r].on_part).count();
    let mut child_count = vec![0usize; nodes.len()];
    for n in &nodes {
        if let Some(p) = n.parent {
            child_count[p] += 1;
        }
    }
    let branch_count = (0..nodes.len())
        .filter(|&i| nodes[i].is_tip || child_count[i] > 1)
        .count();
    let tips_mm: Vec<[f64; 3]> = nodes
        .iter()
        .filter(|n| n.is_tip)
        .map(|n| n.pos_mm)
        .collect();
    // Any target passed over because no tip could fit directly in its crease is still reported
    // as unsupported unless a real printed TOP-interface pad touching the SAME connected underside
    // covers it within contact reach (matching `verify/contact.rs` — never matching bottom-interface
    // feet or pads on a different region).
    let cover_r = cfg.tip_spacing_mm + cfg.tip_radius_mm;
    let contact_reach = cfg.z_contact_gap_mm + lh + cfg.tip_radius_mm + 0.05;
    let z_lo_eps = if cfg.is_zero_gap_top() { 0.01 } else { 0.0 };
    // Interface pad points of each layer on a 1 mm grid.
    let pad_cells: Vec<HashMap<(i64, i64), Vec<[f64; 2]>>> = layers
        .iter()
        .map(|l| {
            let mut cells: HashMap<(i64, i64), Vec<[f64; 2]>> = HashMap::new();
            for q in l
                .paths
                .iter()
                .filter(|p| p.interface)
                .flat_map(|p| &p.points)
            {
                cells
                    .entry((q[0].floor() as i64, q[1].floor() as i64))
                    .or_default()
                    .push(*q);
            }
            cells
        })
        .collect();
    let reach_cells = cover_r.ceil() as i64;
    let uncovered: Vec<[f64; 3]> = passed_over
        .par_iter()
        .map(|&(p, _)| p)
        .filter(|&p| {
            let (ci, cj) = (p[0].floor() as i64, p[1].floor() as i64);
            !layers.iter().zip(&pad_cells).any(|(l, cells)| {
                let gap = p[2] - l.z_mm;
                gap >= -1e-6
                    && gap <= cfg.z_contact_gap_mm + lh + cover_r + cfg.tip_radius_mm + 0.05
                    && (cj - reach_cells..=cj + reach_cells)
                        .flat_map(|j| (ci - reach_cells..=ci + reach_cells).map(move |i| (i, j)))
                        .filter_map(|cell| cells.get(&cell))
                        .flatten()
                        .any(|&q| {
                            let d = hyp(q, [p[0], p[1]]);
                            if d > cover_r
                                || gap > cfg.z_contact_gap_mm + lh + (d + cfg.tip_radius_mm) + 0.05
                            {
                                return false;
                            }
                            let Some((za, zb, _)) = column_crossings(
                                placed,
                                q[0],
                                q[1],
                                (l.z_mm - z_lo_eps).max(0.0),
                                l.z_mm + contact_reach,
                            )
                            .into_iter()
                            .find(|c| c.2) else {
                                return false;
                            };
                            underside_joins(placed, [q[0], q[1], 0.5 * (za + zb)], p)
                        })
            })
        })
        .collect();
    unsupported_tips_mm.extend(uncovered);
    let volume_mm3 = support_layers_volume_mm3(&layers, plan, width);
    Ok(AutoTreeResult {
        tips_mm,
        unsupported_tips_mm,
        nodes,
        roots,
        part_resting_roots,
        branch_count,
        layers,
        volume_mm3,
    })
}

pub(super) fn support_layers_volume_mm3(
    layers: &[SupportLayer],
    plan: &PrintPlan,
    default_width: f64,
) -> f64 {
    let lh = plan.settings.layer_height_mm;
    layers
        .iter()
        .map(|l| {
            let h = plan
                .layers
                .get(l.layer_index)
                .map_or(lh, |pl| pl.layer_height_mm);
            l.paths
                .iter()
                .map(|p| {
                    let w = p.width_mm.unwrap_or(default_width);
                    path_length(p) * bead_cross_section_area_mm2(w, h)
                })
                .sum::<f64>()
        })
        .sum()
}

pub(super) fn path_length(p: &SupportPath) -> f64 {
    let open: f64 = p.points.windows(2).map(|w| hyp(w[0], w[1])).sum();
    match (p.closed, p.points.first(), p.points.last()) {
        (true, Some(&a), Some(&b)) => open + hyp(a, b),
        _ => open,
    }
}
