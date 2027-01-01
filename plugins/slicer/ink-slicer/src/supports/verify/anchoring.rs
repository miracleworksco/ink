//! Anchoring of every bead on the layer below (or flat part deck), printed feet on the build
//! plate, skeleton binding & lean checks, designed-body containment, and hybrid same-layer
//! overlap verification.

use super::super::beads::{ANCHOR_TOL_MM, BEAD_ON_BEAD, BeadGrid};
use super::super::config::{SupportConfig, SupportMode, SupportPlan};
use super::super::slice::{
    foot_centre_ring, interface_ring_radii, node_root_index, subspans_rest_on_part,
    uncovered_intervals,
};
use super::super::targets::hyp;
use super::clearance::bead_in_designed_body;
use super::{Bead, along};
use crate::contour::union_root;
use crate::plan::PrintPlan;
use crate::sdf::SdfField;
use rayon::prelude::*;
use std::collections::HashMap;

/// What [`check_anchoring`] measured.
pub(super) struct Anchoring {
    pub(super) unanchored_samples: usize,
    pub(super) printed_feet: usize,
    pub(super) roots_anchored: usize,
    pub(super) part_resting_beads: usize,
    pub(super) min_foot_diameter_mm: f64,
    pub(super) max_branch_angle_deg: f64,
    pub(super) skeleton_mismatch_beads: usize,
    /// In `Designed` mode, printed support beads that lie outside every designed support SDF.
    pub(super) designed_outside_body_beads: usize,
    /// In `Hybrid` mode, auto support beads that overlap a designed support bead on the same layer.
    pub(super) same_layer_overlaps: usize,
    pub(super) designed_segments: usize,
    pub(super) auto_segments: usize,
}

/// Check every bead is anchored down to the build plate (or a flat part deck when allowed), find
/// the printed feet and their stability diameter, and measure skeleton lean, designed-body
/// containment, direct layer-to-layer lean for skeleton-less beads, and hybrid same-layer overlaps.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_anchoring(
    placed: &SdfField,
    designed_sdfs: &[SdfField],
    plan: &PrintPlan,
    supports: &SupportPlan,
    cfg: &SupportConfig,
    lh: f64,
    width: f64,
    beads: &[Bead],
    samples: &[([f64; 3], bool)],
) -> Anchoring {
    let first_z = plan.layers.first().map_or(lh, |l| l.z_gcode_mm);
    let layer_key = |z: f64| (z * 1e3).round() as i64;
    let mut by_layer: HashMap<i64, BeadGrid> = HashMap::new();
    for b in beads {
        by_layer
            .entry(layer_key(b.z))
            .or_default()
            .insert(b.a, b.b, b.width);
    }

    let min_landing_nz = cfg.min_part_landing_nz();
    let bead_anchor_state: Vec<(usize, bool)> = beads
        .par_iter()
        .map(|b| {
            if b.z <= first_z + 1e-6 {
                return (0usize, false);
            }
            let below = by_layer.get(&layer_key(b.z - b.height));
            let cov = below
                .map(|g| g.covered_intervals(b.a, b.b, b.width, ANCHOR_TOL_MM, None))
                .unwrap_or_default();
            let gaps = uncovered_intervals(&cov);
            if gaps.is_empty() {
                (0usize, false)
            } else if !cfg.build_plate_only
                && subspans_rest_on_part(
                    placed,
                    b.a,
                    b.b,
                    &gaps,
                    b.z - b.height,
                    cfg.bottom_z_distance_mm,
                    b.width,
                    b.height,
                    min_landing_nz,
                )
            {
                (0usize, true)
            } else {
                (gaps.len(), false)
            }
        })
        .collect();
    let unanchored_samples: usize = bead_anchor_state.iter().map(|&(g, _)| g).sum();
    let part_resting_beads: usize = bead_anchor_state.iter().filter(|&&(_, p)| p).count();

    // Separate printed footprints on the first layer and measure minimum foot diameter.
    let feet: Vec<[f64; 3]> = samples
        .iter()
        .filter(|s| (s.0[2] - first_z).abs() < 1e-6)
        .map(|s| s.0)
        .collect();
    let mut group: Vec<usize> = (0..feet.len()).collect();
    let foot_grid: HashMap<(i64, i64), Vec<usize>> = {
        let mut m: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, p) in feet.iter().enumerate() {
            m.entry((p[0].floor() as i64, p[1].floor() as i64))
                .or_default()
                .push(i);
        }
        m
    };
    for (i, p) in feet.iter().enumerate() {
        let (ci, cj) = (p[0].floor() as i64, p[1].floor() as i64);
        for cj2 in cj - 1..=cj + 1 {
            for ci2 in ci - 1..=ci + 1 {
                let Some(others) = foot_grid.get(&(ci2, cj2)) else {
                    continue;
                };
                for &o in others {
                    if o > i && hyp([p[0], p[1]], [feet[o][0], feet[o][1]]) <= 0.9 {
                        let (ra, rb) = (union_root(&mut group, i), union_root(&mut group, o));
                        group[ra] = rb;
                    }
                }
            }
        }
    }
    let mut foot_bounds: HashMap<usize, ([f64; 2], [f64; 2])> = HashMap::new();
    for (i, p) in feet.iter().enumerate() {
        let r = union_root(&mut group, i);
        let entry = foot_bounds
            .entry(r)
            .or_insert(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]));
        entry.0[0] = entry.0[0].min(p[0]);
        entry.0[1] = entry.0[1].min(p[1]);
        entry.1[0] = entry.1[0].max(p[0]);
        entry.1[1] = entry.1[1].max(p[1]);
    }
    let printed_feet = foot_bounds.len();
    let min_foot_diameter_mm = foot_bounds
        .values()
        .map(|(lo, hi)| (hi[0] - lo[0] + width).max(hi[1] - lo[1] + width))
        .fold(f64::INFINITY, f64::min);

    let roots_anchored = supports
        .roots
        .iter()
        .filter(|&&r| {
            let Some(n) = supports.nodes.get(r) else {
                return false;
            };
            if n.on_part {
                let z_lo = n.pos_mm[2];
                let z_hi = n.pos_mm[2] + 2.0 * lh + 0.05;
                samples.iter().any(|&(s, _)| {
                    s[2] >= z_lo
                        && s[2] <= z_hi
                        && hyp([s[0], s[1]], [n.pos_mm[0], n.pos_mm[1]]) <= n.radius_mm + width
                })
            } else {
                n.pos_mm[2].abs() < 1e-9
                    && feet.iter().any(|f| {
                        hyp([f[0], f[1]], [n.pos_mm[0], n.pos_mm[1]])
                            <= cfg.flared(n.radius_mm, 0.0) + cfg.brim_width_mm + width
                    })
            }
        })
        .count();

    // Independently classify every bead via the exact designed support SDFs.
    let mut designed_segments = 0usize;
    let mut auto_segments = 0usize;
    let mut designed_outside_body_beads = 0usize;
    let is_designed_bead: Vec<bool> = beads
        .iter()
        .map(|b| {
            let inside_designed = supports.mode != SupportMode::Auto
                && bead_in_designed_body(b, designed_sdfs, first_z, cfg.brim_width_mm);
            if supports.mode == SupportMode::Designed {
                if inside_designed {
                    designed_segments += 1;
                } else {
                    designed_outside_body_beads += 1;
                }
                inside_designed
            } else if inside_designed {
                designed_segments += 1;
                true
            } else {
                auto_segments += 1;
                false
            }
        })
        .collect();

    // In Hybrid mode, verify that ZERO auto beads overlap any designed bead on the same layer.
    let mut same_layer_overlaps = 0usize;
    if supports.mode == SupportMode::Hybrid && designed_segments > 0 && auto_segments > 0 {
        let mut designed_by_layer: HashMap<i64, BeadGrid> = HashMap::new();
        for (b, &is_d) in beads.iter().zip(&is_designed_bead) {
            if is_d {
                designed_by_layer
                    .entry(layer_key(b.z))
                    .or_default()
                    .insert(b.a, b.b, b.width);
            }
        }
        for (b, &is_d) in beads.iter().zip(&is_designed_bead) {
            if is_d {
                continue;
            }
            if let Some(dgrid) = designed_by_layer.get(&layer_key(b.z))
                && dgrid.overlaps_any(b.a, b.b, b.width, (1.0 - BEAD_ON_BEAD) * b.width)
            {
                same_layer_overlaps += 1;
            }
        }
    }

    // Lean of every segment of the skeleton, plus binding of every auto printed bead back to the
    // skeleton's rings at its layer (allowing stepped-in interface rings and layer-0 brim rings).
    let mut max_branch_angle_deg = supports
        .nodes
        .iter()
        .filter_map(|n| {
            let p = supports.nodes.get(n.parent?)?;
            let run = hyp([n.pos_mm[0], n.pos_mm[1]], [p.pos_mm[0], p.pos_mm[1]]);
            Some(run.atan2(n.pos_mm[2] - p.pos_mm[2]).to_degrees())
        })
        .fold(0.0f64, f64::max);

    let root_info: Vec<(f64, bool)> = (0..supports.nodes.len())
        .map(|i| {
            let root = &supports.nodes[node_root_index(&supports.nodes, i)];
            (root.pos_mm[2], root.on_part)
        })
        .collect();
    let brim_rings = if cfg.brim_width_mm > 1e-6 {
        (cfg.brim_width_mm / width).floor() as usize
    } else {
        0
    };

    let mut layer_rings: HashMap<i64, Vec<([f64; 2], Vec<f64>, f64)>> = HashMap::new();
    for b in beads {
        let key = layer_key(b.z);
        layer_rings.entry(key).or_insert_with(|| {
            let z_mid = b.z - 0.5 * b.height;
            let on_first = (b.z - first_z).abs() < 1e-6;
            let mut out = Vec::new();
            for (ni, n) in supports.nodes.iter().enumerate() {
                let Some(p) = n.parent.and_then(|pi| supports.nodes.get(pi)) else {
                    continue;
                };
                let (lo, hi) = (p.pos_mm[2], n.pos_mm[2]);
                if hi - lo < 1e-9 || z_mid < lo || z_mid >= hi || (n.is_tip && b.z > hi + 1e-6) {
                    continue;
                }
                let t = (z_mid - lo) / (hi - lo);
                let c = [
                    p.pos_mm[0] + t * (n.pos_mm[0] - p.pos_mm[0]),
                    p.pos_mm[1] + t * (n.pos_mm[1] - p.pos_mm[1]),
                ];
                let unflared = p.radius_mm + t * (n.radius_mm - p.radius_mm);
                let (root_z, root_on_part) = root_info[ni];
                let r = if root_on_part {
                    unflared
                } else {
                    cfg.flared(unflared, (z_mid - root_z).max(0.0))
                };
                let outer = (r - 0.5 * width).max(0.5 * width);
                let mut rhos: Vec<f64> = Vec::new();
                if on_first && !root_on_part && brim_rings > 0 {
                    for k in 1..=brim_rings {
                        rhos.push(outer + k as f64 * width);
                    }
                }
                for k in 0.. {
                    let rho = outer - k as f64 * width;
                    if k == 0 || rho >= 0.35 * width {
                        rhos.push(rho);
                    } else {
                        break;
                    }
                }
                if on_first && !root_on_part {
                    // A bed foot's centre-closing ring.
                    let last = rhos.last().copied().unwrap_or(outer);
                    rhos.extend(foot_centre_ring(last, width));
                }
                for rho in interface_ring_radii(outer, width, usize::MAX / 2)
                    .into_iter()
                    .skip(1)
                {
                    rhos.push(rho);
                }
                let seg_lean =
                    hyp([n.pos_mm[0], n.pos_mm[1]], [p.pos_mm[0], p.pos_mm[1]]).atan2(hi - lo);
                out.push((c, rhos, seg_lean));
            }
            out
        });
    }
    const SKELETON_RING_TOL_MM: f64 = 0.06;
    let mut skeleton_mismatch_beads = 0usize;
    let mut bound_to_skeleton = vec![false; beads.len()];
    if !supports.nodes.is_empty() {
        for (bi, b) in beads.iter().enumerate() {
            if is_designed_bead[bi] {
                continue;
            }
            bound_to_skeleton[bi] = true;
            let rings = layer_rings.get(&layer_key(b.z));
            let mid = [0.5 * (b.a[0] + b.b[0]), 0.5 * (b.a[1] + b.b[1])];
            let best = rings
                .into_iter()
                .flatten()
                .filter_map(|(c, rhos, seg_lean)| {
                    let da = hyp(b.a, *c);
                    let dm = hyp(mid, *c);
                    let db = hyp(b.b, *c);
                    rhos.iter()
                        .map(|&rho| {
                            let dev = (da - rho).abs().max((dm - rho).abs()).max((db - rho).abs());
                            (dev, *seg_lean)
                        })
                        .min_by(|x, y| x.0.total_cmp(&y.0))
                })
                .min_by(|x, y| x.0.total_cmp(&y.0));
            let (worst_dev, worst_lean) = match best {
                Some((dev, seg_lean)) => {
                    let implied = if dev > SKELETON_RING_TOL_MM {
                        (b.height * seg_lean.tan() + dev)
                            .atan2(b.height)
                            .to_degrees()
                    } else {
                        0.0
                    };
                    (dev, implied)
                }
                None => (f64::INFINITY, 90.0),
            };
            if worst_dev > SKELETON_RING_TOL_MM {
                skeleton_mismatch_beads += 1;
                max_branch_angle_deg = max_branch_angle_deg.max(worst_lean);
            }
        }
    }

    // Direct layer-to-layer lean check for EVERY bead not bound to a skeleton (Designed mode,
    // designed beads in Hybrid mode, and skeleton-less Auto mode), skipping only layer 0 and
    // part-resting landing layers.
    let direct_max_lean: f64 = beads
        .par_iter()
        .enumerate()
        .filter(|&(bi, b)| {
            !bound_to_skeleton[bi] && b.z > first_z + 1e-6 && !bead_anchor_state[bi].1
        })
        .map(|(_, b)| {
            let mut worst = 0.0f64;
            if let Some(below) = by_layer.get(&layer_key(b.z - b.height)) {
                for p in along(b, 0.25) {
                    let d = below
                        .beads
                        .iter()
                        .map(|&(la, lb, _)| {
                            let (dx, dy) = (lb[0] - la[0], lb[1] - la[1]);
                            let len2 = dx * dx + dy * dy;
                            let t = if len2 > 1e-18 {
                                (((p[0] - la[0]) * dx + (p[1] - la[1]) * dy) / len2).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            hyp([p[0], p[1]], [la[0] + t * dx, la[1] + t * dy])
                        })
                        .fold(f64::INFINITY, f64::min);
                    if d.is_finite() {
                        worst = worst.max(d.atan2(b.height).to_degrees());
                    }
                }
            }
            worst
        })
        .reduce(|| 0.0f64, f64::max);
    max_branch_angle_deg = max_branch_angle_deg.max(direct_max_lean);

    Anchoring {
        unanchored_samples,
        printed_feet,
        roots_anchored,
        part_resting_beads,
        min_foot_diameter_mm,
        max_branch_angle_deg,
        skeleton_mismatch_beads,
        designed_outside_body_beads,
        same_layer_overlaps,
        designed_segments,
        auto_segments,
    }
}
