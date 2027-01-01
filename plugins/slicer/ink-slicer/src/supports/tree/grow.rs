//! Level-by-level downward tree growth, sibling merging, dead-wood pruning, and skeleton smoothing.

use super::super::config::SupportNode;
use super::super::guide::{Branch, Grower, PART_LANDING_PENALTY_MM, PartDeckSite};
use super::super::slice::node_root_index;
use super::super::targets::hyp;
use super::tips::{LandingCtx, ShortDrop};
use rayon::prelude::*;
use std::f64::consts::TAU;

/// Grow contact tips downward level-by-level into a merged, pruned, smoothed tree skeleton,
/// returning `(nodes, unsupported_tips_mm)`.
pub(super) fn grow_tree_skeleton(
    lctx: &LandingCtx<'_>,
    contacts: &[([f64; 3], Option<ShortDrop>)],
    max_move: f64,
    steer_siblings: bool,
) -> (Vec<SupportNode>, Vec<[f64; 3]>) {
    let grow = lctx.grow;
    let (placed, cfg) = (grow.placed, grow.cfg);
    let guide = lctx.guide;
    let dz = lctx.dz;
    let tan_max = lctx.tan_max;

    let top_z = contacts.iter().map(|c| c.0[2]).fold(0.0f64, f64::max);

    let mut nodes: Vec<SupportNode> = Vec::new();
    let mut active: Vec<Branch> = Vec::new();
    let mut landed_on_part: Vec<usize> = Vec::new();
    // Contacts too close to the surface below for a branch stand on one straight column.
    let mut dropped: Vec<usize> = Vec::new();
    // Knees and tops of those columns, which smoothing must not move off their checked line.
    let mut knees: Vec<usize> = Vec::new();
    for &(c, drop) in contacts {
        let Some(d) = drop else {
            continue;
        };
        nodes.push(SupportNode {
            pos_mm: [d.root_xy[0], d.root_xy[1], d.root_z],
            radius_mm: d.r_foot,
            parent: None,
            tips: 1,
            is_tip: false,
            on_part: d.on_part,
            tip_z_mm: c[2],
            landing_top_z_mm: d.landing_top_z,
        });
        let root = nodes.len() - 1;
        let below_tip = push_knee(&mut nodes, &d, root, cfg.tip_radius_mm, 1, c[2]);
        if below_tip != root {
            knees.push(below_tip);
        }
        nodes.push(SupportNode {
            pos_mm: c,
            radius_mm: cfg.tip_radius_mm,
            parent: Some(below_tip),
            tips: 1,
            is_tip: true,
            on_part: false,
            tip_z_mm: c[2],
            landing_top_z_mm: 0.0,
        });
        dropped.push(root);
    }
    let mut waiting: Vec<[f64; 3]> = contacts
        .iter()
        .filter(|c| c.1.is_none())
        .map(|c| c.0)
        .collect();
    waiting.sort_by(|a, b| a[2].total_cmp(&b[2]));
    let top_level = (top_z / dz).floor() as usize;

    for level in (0..=top_level).rev() {
        let z = level as f64 * dz;
        while waiting.last().is_some_and(|c| c[2] - z >= 0.25 * dz - 1e-9) {
            let Some(c) = waiting.pop() else {
                break;
            };
            nodes.push(SupportNode {
                pos_mm: c,
                radius_mm: cfg.tip_radius_mm,
                parent: None,
                tips: 1,
                is_tip: true,
                on_part: false,
                tip_z_mm: c[2],
                landing_top_z_mm: 0.0,
            });
            active.push(Branch {
                node: nodes.len() - 1,
                xy: [c[0], c[1]],
                z: c[2],
                tips: 1,
                tip_z: c[2],
                radius: cfg.tip_radius_mm,
                tip_node: nodes.len() - 1,
            });
        }
        if active.is_empty() {
            continue;
        }

        // Each branch proposes either a next node on `level` or a clean part-surface landing.
        enum Proposal {
            Step([f64; 2], f64),
            LandOnPart(
                [f64; 2],
                f64, /* root_z */
                f64, /* landing_top_z */
                f64, /* radius */
            ),
            /// A straight column from the branch's lowest node, or (`true`) from its lone tip.
            Drop(ShortDrop, bool),
        }
        let snapshot: Vec<[f64; 2]> = active.iter().map(|b| b.xy).collect();
        let proposals: Vec<Option<Proposal>> = active
            .par_iter()
            .enumerate()
            .map(|(bi, b)| {
                let rise = b.z - z;
                let reach = rise * tan_max;
                let depth = b.tip_z - z;
                let radius = grow
                    .radius(b.tips, depth)
                    .min(b.radius + 0.2 * rise)
                    .max(cfg.tip_radius_mm);
                // Do not let sibling steering overpower tight part-deck routes (e.g. inside
                // a counterbore) or pull a branch back toward a nearby side wall/fillet.
                // Check `z` AND one routing step lower (`z - dz`): under a flat overhang
                // ceiling with open air below, `z - dz` is clear so tips merge immediately,
                // whereas beside a vertical wall or rising fillet `z - dz` stays tight.
                let near_limit = radius + cfg.min_part_clearance_mm + 0.6;
                let (v_here, g_here) = placed.eval_grad([b.xy[0], b.xy[1], z]);
                let gn_here =
                    (g_here[0] * g_here[0] + g_here[1] * g_here[1] + g_here[2] * g_here[2]).sqrt();
                let under_flat_ceiling = gn_here > 1e-9 && g_here[2] / gn_here < -0.85;
                let near_below = placed.eval([b.xy[0], b.xy[1], (z - dz).max(0.2)]) < near_limit;
                let near_part = near_below || (!under_flat_ceiling && v_here < near_limit);
                let here_cost = {
                    let c0 = f64::from(guide.at(level, b.xy));
                    if !c0.is_finite() && level > 0 {
                        f64::from(guide.at(level - 1, b.xy))
                    } else {
                        c0
                    }
                };
                let allow_steer = steer_siblings
                    && !near_part
                    && here_cost < f64::from(PART_LANDING_PENALTY_MM) - 1.0;

                // Compute both the nearest sibling and a proximity/tip-weighted local cluster
                // center within `merge_radius_mm` so grids of tips converge radially into shared
                // trunks instead of zigzagging pairwise in X then Y.
                let mut nearest_mate: Option<(f64, [f64; 2])> = None;
                let mut w_sum = 0.0f64;
                let mut c_sum = [0.0f64; 2];
                if allow_steer {
                    for (oi, &o) in snapshot.iter().enumerate() {
                        if oi == bi {
                            continue;
                        }
                        let d = hyp(o, b.xy);
                        if d <= cfg.merge_radius_mm {
                            if nearest_mate.is_none_or(|(bd, _)| d < bd) {
                                nearest_mate = Some((d, o));
                            }
                            let weight = (active[oi].tips as f64).sqrt() / (d + 0.75);
                            w_sum += weight;
                            c_sum[0] += weight * o[0];
                            c_sum[1] += weight * o[1];
                        }
                    }
                }
                let attract = if w_sum > 1e-12 {
                    let centroid = [c_sum[0] / w_sum, c_sum[1] / w_sum];
                    let target = match nearest_mate {
                        Some((d_near, m_xy)) if d_near <= 2.5 * radius => [
                            0.65 * m_xy[0] + 0.35 * centroid[0],
                            0.65 * m_xy[1] + 0.35 * centroid[1],
                        ],
                        _ => centroid,
                    };
                    Some((hyp(target, b.xy), target))
                } else {
                    nearest_mate
                };
                let mut cands: Vec<(f64, f64, [f64; 2])> = Vec::with_capacity(28);
                let mut extra_pts: Vec<[f64; 2]> = Vec::with_capacity(2);
                if allow_steer {
                    if let Some((d_att, a_xy)) = attract
                        && d_att > 1e-6
                    {
                        let step = d_att.min(reach);
                        let ux = (a_xy[0] - b.xy[0]) / d_att;
                        let uy = (a_xy[1] - b.xy[1]) / d_att;
                        extra_pts.push([b.xy[0] + step * ux, b.xy[1] + step * uy]);
                    }
                    if let Some((d_mate, m_xy)) = nearest_mate
                        && d_mate > 1e-6
                    {
                        // Direct midpoint toward the nearest sibling so converging branches meet
                        // cleanly on the same routing step instead of overshooting each other.
                        let half_step = (0.5 * d_mate).min(reach);
                        let ux = (m_xy[0] - b.xy[0]) / d_mate;
                        let uy = (m_xy[1] - b.xy[1]) / d_mate;
                        extra_pts.push([b.xy[0] + half_step * ux, b.xy[1] + half_step * uy]);
                    }
                }
                for k in 0..25 + extra_pts.len() {
                    let q = if k == 0 {
                        b.xy
                    } else if k <= 16 {
                        let a = TAU * (k - 1) as f64 / 16.0;
                        [b.xy[0] + reach * a.cos(), b.xy[1] + reach * a.sin()]
                    } else if k < 25 {
                        let a = TAU * (k - 17) as f64 / 8.0;
                        [
                            b.xy[0] + 0.5 * reach * a.cos(),
                            b.xy[1] + 0.5 * reach * a.sin(),
                        ]
                    } else {
                        extra_pts[k - 25]
                    };
                    let to_bed = f64::from(guide.at(level, q));
                    let below_cost = if !to_bed.is_finite() && level > 0 {
                        f64::from(guide.at(level - 1, q))
                    } else {
                        to_bed
                    };
                    let steer =
                        if allow_steer && below_cost < f64::from(PART_LANDING_PENALTY_MM) - 1.0 {
                            attract.map_or(0.0, |(d_att, target)| {
                                let w = if d_att <= 2.5 * radius { 0.9 } else { 0.7 };
                                w * hyp(q, target)
                            })
                        } else {
                            0.0
                        };
                    let wall_push = if near_part {
                        -0.15 * placed.eval([q[0], q[1], z]).min(3.0)
                    } else {
                        0.0
                    };
                    let score = if to_bed.is_finite() {
                        to_bed + steer + wall_push
                    } else if below_cost < f64::from(PART_LANDING_PENALTY_MM) - 1.0 {
                        // Under an open overhang roof shadow (`cost[level] == inf`) with a clear
                        // bed route right below, steer toward the guide field one level below AND
                        // nearby siblings so tips under a flat roof converge on the very first step.
                        1e5 + below_cost + steer + wall_push
                    } else {
                        1e6 - 10.0 * placed.eval([q[0], q[1], (z - dz).max(0.1)]) + hyp(q, b.xy)
                    };
                    cands.push((score + 0.01 * hyp(q, b.xy), below_cost, q));
                }
                cands.sort_by(|a, c| a.0.total_cmp(&c.0));

                let try_land_at = |q: [f64; 2], site: PartDeckSite| -> Option<Proposal> {
                    lctx.try_land_at_site(b.xy, b.z, b.radius, q, site, radius)
                        .map(|(q_root, root_z, landing_top_z, r_foot)| {
                            Proposal::LandOnPart(q_root, root_z, landing_top_z, r_foot)
                        })
                };

                if !cfg.build_plate_only && level > 0 {
                    let best_below = cands.first().map_or(f64::INFINITY, |c| c.1);
                    if best_below >= f64::from(PART_LANDING_PENALTY_MM) - 1.0
                        && let Some((q, root_z, landing_top_z, r_foot)) =
                            lctx.find_direct_deck_landing(b.xy, b.z, level, b.radius)
                    {
                        return Some(Proposal::LandOnPart(q, root_z, landing_top_z, r_foot));
                    }
                }

                for r_step in [
                    radius,
                    (0.7 * radius).max(cfg.tip_radius_mm),
                    cfg.tip_radius_mm,
                ] {
                    for &(score, eff_cost, q) in &cands {
                        if score >= 1e6 && depth > cfg.interface_height_mm + 2.0 * dz {
                            break;
                        }
                        let is_part_route = eff_cost >= f64::from(PART_LANDING_PENALTY_MM) - 1.0;
                        // If this candidate is a part-landing cell itself and no bed route below,
                        // land directly on its part surface when no lower level is free.
                        if !cfg.build_plate_only
                            && is_part_route
                            && let Some(site) = guide.deck_at(level, q)
                            && (level == 0 || !guide.at(level - 1, q).is_finite())
                            && let Some(prop) = try_land_at(q, site)
                        {
                            return Some(prop);
                        }
                        let use_flare = !is_part_route && (level == 0 || z < cfg.flare_height_mm);
                        let Some(mut xy) =
                            grow.clear_with_flare(q, z, r_step, depth, reach, use_flare)
                        else {
                            continue;
                        };
                        let moved = hyp(xy, b.xy);
                        if moved > reach {
                            let back = [
                                b.xy[0] + (xy[0] - b.xy[0]) * reach / moved,
                                b.xy[1] + (xy[1] - b.xy[1]) * reach / moved,
                            ];
                            match grow.clear_with_flare(back, z, r_step, depth, 0.0, use_flare) {
                                Some(p) => xy = p,
                                None => continue,
                            }
                        }
                        let mid = [0.5 * (b.xy[0] + xy[0]), 0.5 * (b.xy[1] + xy[1])];
                        if depth < cfg.interface_height_mm
                            || grow
                                .clear_with_margin(
                                    mid,
                                    z + 0.5 * rise,
                                    r_step,
                                    depth - 0.5 * rise,
                                    0.0,
                                    use_flare,
                                    0.015,
                                )
                                .is_some()
                        {
                            return Some(Proposal::Step(xy, r_step));
                        }
                    }
                }
                // Final fallback: if continuous stepping failed (even when a bed cell appeared
                // nearby in the guide), land cleanly on any directly reachable upward-facing part
                // surface (mirroring `tip_has_route`) rather than letting the tip die.
                if !cfg.build_plate_only {
                    if let Some((q, root_z, landing_top_z, r_foot)) =
                        lctx.find_direct_deck_landing(b.xy, b.z, level, b.radius)
                    {
                        return Some(Proposal::LandOnPart(q, root_z, landing_top_z, r_foot));
                    }
                    for &(_, _, q) in &cands {
                        if let Some(site) = guide.deck_at(level, q)
                            && let Some(prop) = try_land_at(q, site)
                        {
                            return Some(prop);
                        }
                    }
                }
                // Last resort, for a branch boxed in right above a surface (inside a bore, under
                // a ledge): one straight column onto the surface below.
                if let Some(d) = lctx.find_short_drop([b.xy[0], b.xy[1], b.z], b.radius) {
                    return Some(Proposal::Drop(d, false));
                }
                if b.tips == 1 {
                    let tip = nodes[b.tip_node].pos_mm;
                    if let Some(d) = lctx.find_short_drop(tip, cfg.tip_radius_mm) {
                        return Some(Proposal::Drop(d, true));
                    }
                }
                None
            })
            .collect();

        // Branches that end up close enough merge into one node, as long as none of them has
        // to lean past the limit to reach it.
        let reaches = |at: [f64; 2], m: usize, radius: f64, use_flare: bool| {
            let b = &active[m];
            let rise = b.z - z;
            let depth = b.tip_z - z;
            let mid = [0.5 * (b.xy[0] + at[0]), 0.5 * (b.xy[1] + at[1])];
            hyp(at, b.xy) <= rise * tan_max + 1e-9
                && (depth < cfg.interface_height_mm
                    || grow
                        .clear_with_flare(
                            mid,
                            z + 0.5 * rise,
                            radius,
                            depth - 0.5 * rise,
                            0.0,
                            use_flare,
                        )
                        .is_some())
        };
        let mut next: Vec<Branch> = Vec::new();
        let mut merged_into: Vec<Option<usize>> = vec![None; active.len()];
        for bi in 0..active.len() {
            let Some(prop) = &proposals[bi] else {
                continue;
            };
            if merged_into[bi].is_some() {
                continue;
            }
            match *prop {
                Proposal::LandOnPart(xy, root_z, landing_top_z, r) => {
                    nodes.push(SupportNode {
                        pos_mm: [xy[0], xy[1], root_z],
                        radius_mm: r,
                        parent: None,
                        tips: active[bi].tips,
                        is_tip: false,
                        on_part: true,
                        tip_z_mm: active[bi].tip_z,
                        landing_top_z_mm: landing_top_z,
                    });
                    let id = nodes.len() - 1;
                    merged_into[bi] = Some(id);
                    nodes[active[bi].node].parent = Some(id);
                    landed_on_part.push(id);
                }
                Proposal::Drop(d, from_tip) => {
                    nodes.push(SupportNode {
                        pos_mm: [d.root_xy[0], d.root_xy[1], d.root_z],
                        radius_mm: d.r_foot,
                        parent: None,
                        tips: active[bi].tips,
                        is_tip: false,
                        on_part: d.on_part,
                        tip_z_mm: active[bi].tip_z,
                        landing_top_z_mm: d.landing_top_z,
                    });
                    let id = nodes.len() - 1;
                    merged_into[bi] = Some(id);
                    // From the tip, the branch's nodes below it are left without a tip and
                    // pruned as dead wood.
                    let child = if from_tip {
                        active[bi].tip_node
                    } else {
                        active[bi].node
                    };
                    let r_top = nodes[child].radius_mm;
                    let below =
                        push_knee(&mut nodes, &d, id, r_top, active[bi].tips, active[bi].tip_z);
                    if below != id {
                        knees.push(below);
                    }
                    knees.push(child);
                    nodes[child].parent = Some(below);
                    dropped.push(id);
                }
                Proposal::Step(xy, radius) => {
                    let mut members = vec![(bi, xy, radius)];
                    let reach_i = (active[bi].z - z) * tan_max;
                    let is_open_bed_route = f64::from(guide.at(level, xy))
                        < f64::from(PART_LANDING_PENALTY_MM) - 1.0
                        && placed.eval([xy[0], xy[1], z])
                            >= radius + cfg.min_part_clearance_mm + 0.4;
                    for bj in bi + 1..active.len() {
                        let Some(Proposal::Step(xy_j, r_j)) = proposals[bj] else {
                            continue;
                        };
                        let reach_j = (active[bj].z - z) * tan_max;
                        let can_merge = if is_open_bed_route {
                            let discs_overlap =
                                hyp(xy, xy_j) <= (1.05 * (radius + r_j)).max(guide.pitch);
                            let cones_meet = hyp(active[bi].xy, active[bj].xy)
                                <= reach_i + reach_j - 1e-4
                                && hyp(xy, xy_j) <= (1.35 * (radius + r_j)).max(guide.pitch);
                            discs_overlap || cones_meet
                        } else {
                            hyp(xy, xy_j) <= (0.85 * (radius + r_j)).max(guide.pitch)
                        };
                        if merged_into[bj].is_none() && can_merge {
                            members.push((bj, xy_j, r_j));
                        }
                    }
                    let (mut at, mut tips, mut tip_z, mut r) =
                        (xy, active[bi].tips, active[bi].tip_z, radius);
                    while members.len() > 1 {
                        let all_tips: usize = members.iter().map(|m| active[m.0].tips).sum();
                        let mut centre = members.iter().fold([0.0, 0.0], |c, m| {
                            let w = active[m.0].tips as f64 / all_tips as f64;
                            [c[0] + w * m.1[0], c[1] + w * m.1[1]]
                        });
                        // Project `centre` onto the intersection of every member's lean-angle
                        // reach disk on open bed routes so a heavy trunk does not pull the merge
                        // point just outside a lighter sibling's reach cone and delay their merge.
                        if is_open_bed_route {
                            for _ in 0..8 {
                                let mut adjusted = false;
                                for m in &members {
                                    let b_m = &active[m.0];
                                    let reach_m = ((b_m.z - z) * tan_max - 1e-4).max(0.0);
                                    let d = hyp(centre, b_m.xy);
                                    if d > reach_m && d > 1e-12 {
                                        let s = reach_m / d;
                                        centre = [
                                            b_m.xy[0] + s * (centre[0] - b_m.xy[0]),
                                            b_m.xy[1] + s * (centre[1] - b_m.xy[1]),
                                        ];
                                        adjusted = true;
                                    }
                                }
                                if !adjusted {
                                    break;
                                }
                            }
                        }
                        let low = members
                            .iter()
                            .map(|m| active[m.0].tip_z)
                            .fold(f64::INFINITY, f64::min);
                        let wide = members.iter().map(|m| m.2).fold(0.0f64, f64::max);
                        let use_flare = z < cfg.flare_height_mm
                            && f64::from(guide.at(level, centre))
                                < f64::from(PART_LANDING_PENALTY_MM) - 1.0;
                        if let Some(c) =
                            grow.clear_with_flare(centre, z, wide, low - z, max_move, use_flare)
                            && members.iter().all(|m| reaches(c, m.0, m.2, use_flare))
                        {
                            (at, tips, tip_z, r) = (c, all_tips, low, wide);
                            break;
                        }
                        let far = (1..members.len())
                            .max_by(|&a, &b| {
                                hyp(members[a].1, centre).total_cmp(&hyp(members[b].1, centre))
                            })
                            .unwrap_or(1);
                        members.remove(far);
                    }
                    nodes.push(SupportNode {
                        pos_mm: [at[0], at[1], z],
                        radius_mm: r,
                        parent: None,
                        tips,
                        is_tip: false,
                        on_part: false,
                        tip_z_mm: tip_z,
                        landing_top_z_mm: 0.0,
                    });
                    let id = nodes.len() - 1;
                    for m in &members {
                        merged_into[m.0] = Some(id);
                        nodes[active[m.0].node].parent = Some(id);
                    }
                    next.push(Branch {
                        node: id,
                        xy: at,
                        z,
                        tips,
                        tip_z,
                        radius: r,
                        tip_node: if members.len() == 1 {
                            active[bi].tip_node
                        } else {
                            id
                        },
                    });
                }
            }
        }
        active = next;
    }
    let mut reached: Vec<usize> = active.iter().map(|b| b.node).collect();
    reached.extend(landed_on_part);
    reached.extend(dropped);

    // Tips whose branch died on the way down are unsupported; prune their dead wood.
    let mut alive = vec![false; nodes.len()];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            children[p].push(i);
        }
    }
    let mut stack = reached;
    while let Some(i) = stack.pop() {
        alive[i] = true;
        stack.extend(children[i].iter().copied());
    }
    let mut remap: Vec<Option<usize>> = vec![None; nodes.len()];
    let mut kept: Vec<SupportNode> = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        if alive[i] {
            remap[i] = Some(kept.len());
            kept.push(n.clone());
        }
    }
    for n in &mut kept {
        n.parent = n.parent.and_then(|p| remap[p]);
    }
    let unsupported_tips_mm: Vec<[f64; 3]> = nodes
        .iter()
        .enumerate()
        .filter(|&(i, n)| n.is_tip && !alive[i])
        .map(|(_, n)| n.pos_mm)
        .collect();
    let mut nodes = kept;
    let mut fixed = vec![false; nodes.len()];
    for k in knees {
        if let Some(i) = remap[k] {
            fixed[i] = true;
        }
    }
    smooth(grow, &mut nodes, &fixed);
    let widen = 0.5 * cfg.max_branch_angle_deg.to_radians().tan();
    for i in (0..nodes.len()).rev() {
        if let Some(p) = nodes[i].parent {
            let limit =
                nodes[p].radius_mm + widen * (nodes[i].pos_mm[2] - nodes[p].pos_mm[2]).max(0.0);
            nodes[i].radius_mm = nodes[i].radius_mm.min(limit);
        }
    }
    (nodes, unsupported_tips_mm)
}

/// Push the knee node of `d`, if it has one, on top of `root`, returning the node the column's
/// top hangs from.
fn push_knee(
    nodes: &mut Vec<SupportNode>,
    d: &ShortDrop,
    root: usize,
    radius_mm: f64,
    tips: usize,
    tip_z_mm: f64,
) -> usize {
    let Some(k) = d.knee else {
        return root;
    };
    nodes.push(SupportNode {
        pos_mm: k,
        radius_mm,
        parent: Some(root),
        tips,
        is_tip: false,
        on_part: false,
        tip_z_mm,
        landing_top_z_mm: 0.0,
    });
    nodes.len() - 1
}

/// Relax each plain run of the skeleton toward the straight line between its neighbours,
/// keeping only moves the exact SDF still clears and that leave both segments within the lean
/// limit.
fn smooth(grow: &Grower<'_>, nodes: &mut [SupportNode], fixed: &[bool]) {
    let tan_max = grow.cfg.max_branch_angle_deg.to_radians().tan();
    let mut child: Vec<Option<usize>> = vec![None; nodes.len()];
    let mut child_count = vec![0usize; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            child[p] = Some(i);
            child_count[p] += 1;
        }
    }
    let root_on_part: Vec<bool> = (0..nodes.len())
        .map(|i| nodes[node_root_index(nodes, i)].on_part)
        .collect();
    for _ in 0..3 {
        for i in 0..nodes.len() {
            let (Some(p), Some(c)) = (nodes[i].parent, child[i]) else {
                continue;
            };
            if child_count[i] != 1 || nodes[i].is_tip || nodes[p].on_part || fixed[i] {
                continue;
            }
            let n = &nodes[i];
            let want = [
                0.5 * n.pos_mm[0] + 0.25 * (nodes[p].pos_mm[0] + nodes[c].pos_mm[0]),
                0.5 * n.pos_mm[1] + 0.25 * (nodes[p].pos_mm[1] + nodes[c].pos_mm[1]),
            ];
            let depth = n.tip_z_mm - n.pos_mm[2];
            let use_flare = !root_on_part[i];
            let leans = |xy: [f64; 2], other: &SupportNode| {
                hyp(xy, [other.pos_mm[0], other.pos_mm[1]])
                    <= (other.pos_mm[2] - n.pos_mm[2]).abs() * tan_max + 1e-9
            };
            let mid_clears = |xy: [f64; 2], other: &SupportNode| {
                let mz = 0.5 * (n.pos_mm[2] + other.pos_mm[2]);
                let md = n.tip_z_mm - mz;
                if md < grow.cfg.interface_height_mm || (root_on_part[i] && other.parent.is_none())
                {
                    return true;
                }
                let mr = 0.5 * (n.radius_mm + other.radius_mm);
                let mxy = [
                    0.5 * (xy[0] + other.pos_mm[0]),
                    0.5 * (xy[1] + other.pos_mm[1]),
                ];
                grow.clear_with_flare(mxy, mz, mr, md, 0.0, use_flare)
                    .is_some()
            };
            if let Some(xy) =
                grow.clear_with_flare(want, n.pos_mm[2], n.radius_mm, depth, 0.0, use_flare)
                && leans(xy, &nodes[p])
                && leans(xy, &nodes[c])
                && mid_clears(xy, &nodes[p])
                && mid_clears(xy, &nodes[c])
            {
                nodes[i].pos_mm[0] = xy[0];
                nodes[i].pos_mm[1] = xy[1];
            }
        }
    }
}
