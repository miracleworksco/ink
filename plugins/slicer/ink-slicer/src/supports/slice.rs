//! Cutting the skeleton into the part's layers and adding it to the print plan.

mod landing;
mod rings;

pub(super) use landing::{
    above_part_landing_surface, advance_foot_layer, interface_ring_radii,
    rests_on_part_surface, subspans_rest_on_part, uncovered_intervals,
};

pub(super) use self::rings::MIN_RING_SEGMENTS;
use self::rings::{
    circle_inside_disk_angles, sample_ring_with_exact_cusps, subtract_angle_interval,
    union_of_discs_outlines, wrap_angle_interval,
};
use super::beads::{ANCHOR_PLAN_MARGIN_MM, BEAD_ON_BEAD, BeadGrid, ClearanceRule, Ring};
use super::config::{
    SupportConfig, SupportLayer, SupportNode, SupportPath, SupportPlan, SupportSource,
};
use super::targets::hyp;
use crate::plan::{PathRole, PathSegment, PrintPlan, ToolPath};
use crate::sdf::SdfField;
use rayon::prelude::*;
use std::f64::consts::TAU;

// Part landings need at least 90° of anchored arc on each layer and
// 135° at the top. Round up to whole chords of the printed small ring.
pub(super) const MIN_FOOT_ARC_SEGMENTS: usize = MIN_RING_SEGMENTS.div_ceil(4);
pub(super) const MIN_TOP_ARC_SEGMENTS: usize = (3 * MIN_RING_SEGMENTS).div_ceil(8);

/// Walk a node's `parent` chain to its root index (bounded by `nodes.len()`).
pub(super) fn node_root_index(nodes: &[SupportNode], mut i: usize) -> usize {
    let mut hops = 0usize;
    while let Some(p) = nodes[i].parent {
        i = p;
        hops += 1;
        if hops > nodes.len() {
            break;
        }
    }
    i
}

/// Cut the skeleton into the part's layers: hollow rings per branch per layer, dense stepped-in
/// top interface pads, bottom interface feet when resting on the part, and a flared bed foot
/// with optional outward brim. A bead is printed only if its whole volume keeps the configured
/// clearance and it is anchored on the layer below (or on a flat part deck for a part-resting foot).
pub(super) fn slice_trees(
    nodes: &[SupportNode],
    missing_pads: &[[f64; 3]],
    plan: &PrintPlan,
    cfg: &SupportConfig,
    width: f64,
    placed: &SdfField,
    rule: &ClearanceRule,
    designed_beads_by_layer: Option<&[BeadGrid]>,
) -> Vec<SupportLayer> {
    struct Disc {
        c: [f64; 2],
        r: f64,
        /// A second wall to carry a leaning or tapering branch, or the inside of a pad.
        extra_wall: bool,
        interface: bool,
        /// Number of concentric step-in rings allowed for dense top/bottom interfaces.
        interface_depth: usize,
        /// True for the very first printed layer of a part-resting root (anchored on part deck).
        lands_on_part: bool,
        /// True for a bed-anchored foot on layer 0 (eligible for outward bed brim).
        bed_foot: bool,
    }
    // On the retry, trace each missing pad to its foot. A short column can flare
    // all the way to its tip. Its outer ring can lie outside the contact radius, and
    // stepping in to the pad's inner ring can exceed the overlap with the wall below.
    let mut reinforce = vec![false; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if n.is_tip && missing_pads.contains(&n.pos_mm) {
            let mut at = Some(i);
            while let Some(j) = at
                && !reinforce[j]
            {
                reinforce[j] = true;
                at = nodes[j].parent;
            }
        }
    }
    // Precompute each node's root `(base_z, landing_top_z, on_part)`.
    let root_info: Vec<(f64, f64, bool)> = (0..nodes.len())
        .map(|i| {
            let root = &nodes[node_root_index(nodes, i)];
            let top_z = root.landing_top_z_mm.max(root.pos_mm[2]);
            (root.pos_mm[2], top_z, root.on_part)
        })
        .collect();
    let planner_min_nz = (cfg.min_part_landing_nz() + 0.015).min(0.99);

    let overlap_reach = width - ANCHOR_PLAN_MARGIN_MM - 0.04;
    let if_layers = cfg.interface_layers.max(1);
    let brim_rings = if cfg.brim_width_mm > 1e-6 {
        (cfg.brim_width_mm / width).floor() as usize
    } else {
        0
    };

    struct CandidateRing {
        ring: Ring,
        eligible: Vec<bool>,
        lands_on_part: bool,
    }

    // Rings of every layer: overlapping branches share one unified outer outline by default
    // (suppressing interior walls strictly inside another disc on the same layer), while keeping
    // full solid concentric rings on interface pads.
    let mut ring_layers: Vec<Vec<CandidateRing>> = plan
        .layers
        .par_iter()
        .map(|layer| {
            let (z_mid, z_top) = (layer.z_sample_mm, layer.z_gcode_mm);
            let lh = layer.layer_height_mm;
            let z_bot = z_top - lh;
            let mut discs: Vec<Disc> = Vec::new();
            for (ni, n) in nodes.iter().enumerate() {
                let Some(p) = n.parent.and_then(|p| nodes.get(p)) else {
                    continue;
                };
                let (lo, hi) = (p.pos_mm[2], n.pos_mm[2]);
                if hi - lo < 1e-9 || z_mid < lo || z_mid >= hi || (n.is_tip && z_top > hi + 1e-6) {
                    continue;
                }
                let t = (z_mid - lo) / (hi - lo);
                let c = [
                    p.pos_mm[0] + t * (n.pos_mm[0] - p.pos_mm[0]),
                    p.pos_mm[1] + t * (n.pos_mm[1] - p.pos_mm[1]),
                ];
                let unflared = p.radius_mm + t * (n.radius_mm - p.radius_mm);
                let (root_z, root_landing_top_z, root_on_part) = root_info[ni];
                let h_above_root = (z_mid - root_z).max(0.0);
                // Bed-anchored trunks flare toward z=0 for bed adhesion; part-resting feet stay
                // unflared so slender trunks fit cleanly on narrow decks, turret rims, and bores.
                let r = if root_on_part {
                    unflared
                } else {
                    cfg.flared(unflared, h_above_root)
                };
                if discs
                    .iter()
                    .any(|d| hyp(d.c, c) < 0.05 && (d.r - r).abs() < 0.05)
                {
                    continue;
                }
                let dist_to_tip = n.tip_z_mm - z_top;
                let top_if = dist_to_tip < if_layers as f64 * lh + 1e-6;
                let bot_if =
                    root_on_part && z_top <= root_landing_top_z + if_layers as f64 * lh + 1e-6;
                let lands_on_part = root_on_part
                    && z_bot >= root_z - 1e-6
                    && z_bot <= root_landing_top_z + lh + 1e-6;
                let interface_depth = if top_if {
                    let rem = (dist_to_tip / lh).round().max(0.0) as usize;
                    if_layers.saturating_sub(rem).max(1)
                } else if bot_if {
                    2
                } else {
                    0
                };
                let seg_shift =
                    lh * hyp([n.pos_mm[0], n.pos_mm[1]], [p.pos_mm[0], p.pos_mm[1]]) / (hi - lo);
                let taper_shrink = ((p.radius_mm - n.radius_mm) * lh / (hi - lo)).max(0.0);
                let flare_shrink = if root_on_part {
                    0.0
                } else {
                    (cfg.flared(unflared, (h_above_root - lh).max(0.0)) - r).max(0.0)
                };
                // Supply one more ring through the flare, even when the pad
                // itself extends to the bed. The same clearance and backing
                // checks below still decide which arcs can print.
                let back_pad = reinforce[ni] && flare_shrink > 0.0;
                discs.push(Disc {
                    c,
                    r,
                    extra_wall: back_pad || flare_shrink + taper_shrink + seg_shift > overlap_reach,
                    interface: top_if || bot_if,
                    interface_depth: interface_depth + usize::from(back_pad),
                    lands_on_part,
                    bed_foot: layer.index == 0 && !root_on_part,
                });
            }
            // Centreline radii of the rings each disc prints.
            let outer_rhos: Vec<f64> = discs
                .iter()
                .map(|d| (d.r - 0.5 * width).max(0.5 * width))
                .collect();
            let ring_radii = |di: usize, d: &Disc| -> Vec<f64> {
                let outer = outer_rhos[di];
                let mut out: Vec<f64> = Vec::new();
                if d.bed_foot && brim_rings > 0 {
                    // Outward brim rings on the build plate for wide bed adhesion.
                    for k in (1..=brim_rings).rev() {
                        out.push(outer + k as f64 * width);
                    }
                }
                if d.interface {
                    // Stepped-in dense concentric interface rings plus a center-closing ring so
                    // contact pads print as solid discs with 100% anchoring on the layer below.
                    out.extend(interface_ring_radii(outer, width, d.interface_depth));
                } else {
                    let extra = if d.bed_foot {
                        // Fill bed-anchored Layer-0 feet solid to the center for rock-solid bed
                        // adhesion (matching the verifier's allowed solid foot rings).
                        usize::MAX
                    } else if layer.index == 0 {
                        2
                    } else if d.extra_wall {
                        1
                    } else {
                        0
                    };
                    for k in 0.. {
                        let rho = outer - k as f64 * width;
                        if k == 0 || (k <= extra && rho >= 0.35 * width) {
                            out.push(rho);
                        } else {
                            break;
                        }
                    }
                }
                out
            };
            let radii: Vec<Vec<f64>> = discs
                .iter()
                .enumerate()
                .map(|(di, d)| ring_radii(di, d))
                .collect();
            let designed_grid = designed_beads_by_layer.and_then(|v| v.get(layer.index));
            // A chord may be printed only where its whole bead keeps clear of the part and of
            // designed support beads on this layer.
            let chord_clears = |a: [f64; 2], b: [f64; 2]| -> bool {
                designed_grid
                    .is_none_or(|g| !g.overlaps_any(a, b, width, (1.0 - BEAD_ON_BEAD) * width))
                    && rule.bead_clears(placed, a, b, z_top, lh, width)
            };
            let in_foot = |d: &Disc| d.bed_foot && !d.interface;
            let mut rings: Vec<CandidateRing> = Vec::new();
            for (di, d) in discs.iter().enumerate() {
                if in_foot(d) {
                    continue;
                }
                let outer_here = outer_rhos[di];
                for &rho in &radii[di] {
                    let is_brim = d.bed_foot && rho > outer_here + 1e-6;
                    let brim_off = if is_brim { rho - outer_here } else { 0.0 };
                    let mut excluded_union: Vec<(f64, f64)> = Vec::new();
                    if !d.interface {
                        for (oi, o) in discs.iter().enumerate() {
                            if oi == di {
                                continue;
                            }
                            if d.bed_foot && !is_brim && o.bed_foot && oi > di {
                                // Keep earlier bed-foot discs filled solid inside overlapping
                                // feet so clustered trunks never mutually annihilate their
                                // Layer-0 base pad; later discs yield to earlier ones (`oi < di`).
                                continue;
                            }
                            let bound = if is_brim && o.bed_foot && brim_rings > 0 {
                                // Clip brim ring `k` against the SAME brim level of neighbor `o`
                                // (not `o`'s outermost brim), forming clean continuous concentric
                                // brim loops around clustered feet instead of hollow shards.
                                outer_rhos[oi] + brim_off
                            } else {
                                outer_rhos[oi]
                            };
                            // For equal/near-concentric discs, keep the earlier disc's boundary
                            // and suppress the later disc's interior up to `bound`.
                            let r_ex = if oi < di { bound + 1e-3 } else { bound - 1e-3 };
                            if let Some(iv) = circle_inside_disk_angles(d.c, rho, o.c, r_ex) {
                                excluded_union.push(iv);
                            }
                        }
                    }
                    // For bead-on-bead clearance against earlier discs' rings, clip to the exact
                    // angular boundary `rho_o +/- BEAD_ON_BEAD * width` instead of dropping an
                    // entire 0.45 mm chord near a figure-8 cusp (which would leave a gap at the
                    // cusp and break anchoring on the layer above).
                    let mut excluded_bob: Vec<(f64, f64)> = Vec::new();
                    for (o, rhos) in discs[..di].iter().zip(&radii) {
                        for &rho_o in rhos {
                            let band = BEAD_ON_BEAD * width;
                            if let Some(outer_iv) =
                                circle_inside_disk_angles(d.c, rho, o.c, rho_o + band)
                            {
                                let inner_iv = if rho_o > band + 1e-6 {
                                    circle_inside_disk_angles(d.c, rho, o.c, rho_o - band)
                                } else {
                                    None
                                };
                                match inner_iv {
                                    None => excluded_bob.push(outer_iv),
                                    Some((ia, ib)) => {
                                        let ann = wrap_angle_interval(outer_iv.0, outer_iv.1);
                                        excluded_bob.extend(subtract_angle_interval(ann, ia, ib));
                                    }
                                }
                            }
                        }
                    }
                    let mut all_excluded = excluded_union;
                    all_excluded.extend(excluded_bob.iter().copied());
                    let (points, chord_on_union) =
                        sample_ring_with_exact_cusps(d.c, rho, &all_excluded);
                    // Also check bead-on-bead exclusion alone so Pass 1 can promote internal
                    // chords ONLY where they stay free of bead-on-bead overlap with earlier discs.
                    let mut bob_kept_ivs = vec![(0.0, TAU)];
                    for &(lo, hi) in &excluded_bob {
                        bob_kept_ivs = subtract_angle_interval(bob_kept_ivs, lo, hi);
                    }
                    let angle_in_ivs = |a: f64, ivs: &[(f64, f64)]| -> bool {
                        let a = a.rem_euclid(TAU);
                        ivs.iter().any(|&(lo, hi)| a >= lo - 1e-6 && a <= hi + 1e-6)
                    };
                    let n_pts = points.len();
                    let mut eligible = Vec::with_capacity(n_pts);
                    let mut keep = Vec::with_capacity(n_pts);
                    for i in 0..n_pts {
                        let j = (i + 1) % n_pts;
                        let (a, b) = (points[i], points[j]);
                        let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                        let ang_m = (m[1] - d.c[1]).atan2(m[0] - d.c[0]);
                        let ok = angle_in_ivs(ang_m, &bob_kept_ivs) && chord_clears(a, b);
                        eligible.push(ok);
                        keep.push(ok && chord_on_union[i]);
                    }
                    rings.push(CandidateRing {
                        ring: Ring {
                            interface: d.interface,
                            points,
                            keep,
                        },
                        eligible,
                        lands_on_part: d.lands_on_part,
                    });
                }
            }
            // Bed feet on layer 0 print as one footprint: ring `k` is the outline of the union of
            // every foot's disc at that ring's radius (brim rings outward, solid fill inward), so
            // clustered feet share continuous concentric loops instead of each disc's rings being
            // clipped by its neighbours into shards, slivers and voids.
            let feet: Vec<usize> = (0..discs.len()).filter(|&i| in_foot(&discs[i])).collect();
            let inner_steps = feet
                .iter()
                .map(|&i| ((outer_rhos[i] - 0.35 * width) / width).floor().max(0.0) as i64)
                .max();
            if let Some(inner_steps) = inner_steps {
                // Other discs here (interface pads) keep their own rings: foot beads stay out of
                // their interiors and off their rings.
                let others: Vec<usize> =
                    (0..discs.len()).filter(|&i| !in_foot(&discs[i])).collect();
                let band = BEAD_ON_BEAD * width;
                let clear_of_others = |m: [f64; 2]| {
                    others.iter().all(|&o| {
                        let r = hyp(m, discs[o].c);
                        r >= outer_rhos[o] && radii[o].iter().all(|&rho| (r - rho).abs() >= band)
                    })
                };
                let min_rho = 0.35 * width;
                for k in (-inner_steps - 1..=brim_rings as i64).rev() {
                    let level: Vec<([f64; 2], f64)> = feet
                        .iter()
                        .filter_map(|&i| {
                            let rho = outer_rhos[i] + k as f64 * width;
                            if k >= 0 || rho >= min_rho {
                                return Some((discs[i].c, rho));
                            }
                            // A foot whose innermost ring leaves a hollow centre closes it.
                            foot_centre_ring(rho + width, width)
                                .filter(|_| rho + width >= min_rho)
                                .map(|r| (discs[i].c, r))
                        })
                        .collect();
                    for points in union_of_discs_outlines(&level) {
                        let n_pts = points.len();
                        let eligible: Vec<bool> = (0..n_pts)
                            .map(|i| {
                                let (a, b) = (points[i], points[(i + 1) % n_pts]);
                                let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                                clear_of_others(m) && chord_clears(a, b)
                            })
                            .collect();
                        rings.push(CandidateRing {
                            ring: Ring {
                                interface: false,
                                points,
                                keep: eligible.clone(),
                            },
                            eligible,
                            lands_on_part: false,
                        });
                    }
                }
            }
            rings
        })
        .collect();

    // Top-down demand pass: wherever two overlapping branches split apart on layer `L` (exposing
    // a newly separated inner arc) or a trunk tapers rapidly, promote only the specific eligible
    // internal chords on layer `L - 1` strictly needed to anchor those uncovered segments.
    for li in (1..plan.layers.len()).rev() {
        let z_bot = plan.layers[li].z_gcode_mm - plan.layers[li].layer_height_mm;
        let mut below_want = BeadGrid::default();
        for cand in &ring_layers[li - 1] {
            let n_pts = cand.ring.points.len();
            for i in 0..n_pts {
                if cand.ring.keep[i] {
                    below_want.insert(
                        cand.ring.points[i],
                        cand.ring.points[(i + 1) % n_pts],
                        width,
                    );
                }
            }
        }
        let mut uncovered: Vec<([f64; 2], [f64; 2], bool)> = Vec::new();
        let mut need_grid = BeadGrid::default();
        for cand in &ring_layers[li] {
            let n_pts = cand.ring.points.len();
            for i in 0..n_pts {
                if !cand.ring.keep[i] {
                    continue;
                }
                let (a, b) = (cand.ring.points[i], cand.ring.points[(i + 1) % n_pts]);
                let cov = below_want.covered_intervals(a, b, width, ANCHOR_PLAN_MARGIN_MM, None);
                let gaps = uncovered_intervals(&cov);
                if gaps.is_empty() {
                    continue;
                }
                let lh_li = plan.layers[li].layer_height_mm;
                if cand.lands_on_part
                    && subspans_rest_on_part(
                        placed,
                        a,
                        b,
                        &gaps,
                        z_bot,
                        cfg.bottom_z_distance_mm,
                        width,
                        lh_li,
                        planner_min_nz,
                    )
                {
                    continue;
                }
                for (u0, u1) in gaps {
                    let ga = [a[0] + u0 * (b[0] - a[0]), a[1] + u0 * (b[1] - a[1])];
                    let gb = [a[0] + u1 * (b[0] - a[0]), a[1] + u1 * (b[1] - a[1])];
                    need_grid.insert(ga, gb, width);
                    uncovered.push((ga, gb, false));
                }
            }
        }
        if uncovered.is_empty() {
            continue;
        }
        for cand in &mut ring_layers[li - 1] {
            let n_pts = cand.ring.points.len();
            for i in 0..n_pts {
                if cand.ring.keep[i] || !cand.eligible[i] {
                    continue;
                }
                let (a, b) = (cand.ring.points[i], cand.ring.points[(i + 1) % n_pts]);
                if !need_grid.overlaps_any(a, b, width, ANCHOR_PLAN_MARGIN_MM) {
                    continue;
                }
                // Promote only if at least one still-uncovered gap on layer `li` sits within
                // anchor reach of `(a, b)`, then update `below_want` immediately so sibling
                // overlapping discs do not duplicate the same internal wall.
                let mut probe = BeadGrid::default();
                probe.insert(a, b, width);
                let mut helps = false;
                for &(ga, gb, done) in &uncovered {
                    if !done && probe.overlaps_any(ga, gb, width, ANCHOR_PLAN_MARGIN_MM) {
                        helps = true;
                        break;
                    }
                }
                if !helps {
                    continue;
                }
                cand.ring.keep[i] = true;
                below_want.insert(a, b, width);
                for (ga, gb, done) in &mut uncovered {
                    if !*done && below_want.covers_segment(*ga, *gb, width, ANCHOR_PLAN_MARGIN_MM) {
                        *done = true;
                    }
                }
            }
        }
    }

    // Bottom-up: every bead above layer 0 is printed only where it overlaps a bead of the layer
    // below along its whole length (or rests directly on a flat part deck for part-resting feet).
    let mut out: Vec<SupportLayer> = Vec::new();
    let mut below = BeadGrid::default();
    for (layer, mut cands) in plan.layers.iter().zip(ring_layers) {
        let z_bot = layer.z_gcode_mm - layer.layer_height_mm;
        if layer.index > 0 {
            for cand in &mut cands {
                let n_pts = cand.ring.points.len();
                // Split partially backed chords in reverse so the original
                // indices and the wraparound endpoint stay valid.
                for i in (0..n_pts).rev() {
                    if !cand.ring.keep[i] {
                        continue;
                    }
                    let (a, b) = (cand.ring.points[i], cand.ring.points[(i + 1) % n_pts]);
                    let cov = below.covered_intervals(a, b, width, ANCHOR_PLAN_MARGIN_MM, None);
                    let gaps = uncovered_intervals(&cov);
                    let on_support = gaps.is_empty();
                    let on_part = !on_support
                        && cand.lands_on_part
                        && subspans_rest_on_part(
                            placed,
                            a,
                            b,
                            &gaps,
                            z_bot,
                            cfg.bottom_z_distance_mm,
                            width,
                            layer.layer_height_mm,
                            planner_min_nz,
                        );
                    if !on_support && !on_part {
                        clip_to_backing(&mut cand.ring, i, a, b, &cov);
                    }
                }
            }
        }
        let mut paths: Vec<SupportPath> = Vec::new();
        for cand in &cands {
            let ring = &cand.ring;
            let n_pts = ring.points.len();
            match ring.keep.iter().position(|&f| !f) {
                None => paths.push(SupportPath {
                    interface: ring.interface,
                    closed: true,
                    points: ring.points.clone(),
                    source: SupportSource::Auto,
                    width_mm: None,
                }),
                Some(first_gap) => {
                    let mut arc: Vec<[f64; 2]> = Vec::new();
                    for s in 1..=n_pts {
                        let i = (first_gap + s) % n_pts;
                        if ring.keep[i] {
                            if arc.is_empty() {
                                arc.push(ring.points[i]);
                            }
                            arc.push(ring.points[(i + 1) % n_pts]);
                        } else if !arc.is_empty() {
                            let points = std::mem::take(&mut arc);
                            // A stroke shorter than half a bead on a trunk or bed-foot ring is a
                            // blob, not a bead; keep tight part-resting feet and interface pads
                            // intact so slender roots landing on narrow decks stay anchored.
                            let len: f64 = points.windows(2).map(|w| hyp(w[0], w[1])).sum();
                            if len >= 0.5 * width || cand.lands_on_part || ring.interface {
                                paths.push(SupportPath {
                                    interface: ring.interface,
                                    closed: false,
                                    points,
                                    source: SupportSource::Auto,
                                    width_mm: None,
                                });
                            }
                        }
                    }
                }
            }
        }
        below = BeadGrid::from_paths(&paths, width);
        if paths.is_empty() {
            continue;
        }
        let ordered = order_support_paths(paths);
        out.push(SupportLayer {
            layer_index: layer.index,
            z_mm: layer.z_gcode_mm,
            paths: ordered,
        });
    }
    out
}

/// At a fork a chord can extend beyond the wall below it. Dropping it
/// whole loses up to a chord per layer and can erase the entire branch.
/// Split it at the exact overlap boundaries and keep only backed spans.
fn clip_to_backing(ring: &mut Ring, i: usize, a: [f64; 2], b: [f64; 2], covered: &[(f64, f64)]) {
    let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
    ring.keep[i] = false;
    for &(lo, hi) in covered.iter().rev() {
        // Avoid slivers too short to encode extrusion reliably.
        if (hi - lo) * hyp(a, b) < 0.03 {
            continue;
        }
        if hi < 1.0 {
            ring.points.insert(i + 1, at(hi));
            ring.keep.insert(i + 1, false);
        }
        if lo > 0.0 {
            ring.points.insert(i + 1, at(lo));
            ring.keep.insert(i + 1, true);
        } else {
            ring.keep[i] = true;
        }
    }
}

/// The ring that closes the bare centre a bed foot's innermost ring of radius `last` leaves:
/// half the hollow's radius, which just covers it with the least overlap, and never under a
/// tenth of a bead (a ring shorter than half a bead is a blob). Hollows under 0.02 mm close as the bead spreads.
pub(super) fn foot_centre_ring(last: f64, width: f64) -> Option<f64> {
    let hollow = last - 0.5 * width;
    (hollow > 0.02).then(|| (0.5 * hollow).max(0.1 * width))
}

/// Visit support paths nearest-first to keep travel short.
pub(super) fn order_support_paths(mut paths: Vec<SupportPath>) -> Vec<SupportPath> {
    let mut ordered: Vec<SupportPath> = Vec::with_capacity(paths.len());
    let mut at: Option<[f64; 2]> = None;
    while !paths.is_empty() {
        let next = match at {
            Some(a) => paths
                .iter()
                .enumerate()
                .min_by(|x, y| hyp(x.1.points[0], a).total_cmp(&hyp(y.1.points[0], a)))
                .map_or(0, |(i, _)| i),
            None => 0,
        };
        let p = paths.swap_remove(next);
        at = if p.closed {
            p.points.first().copied()
        } else {
            p.points.last().copied()
        };
        ordered.push(p);
    }
    ordered
}

/// Return `plan` with the support toolpaths added to the layers they belong to, so the
/// ordinary G-code compiler prints part and supports together.
///
/// Attach nominal trunk and interface speeds. The scheduler applies cooling
/// and flow limits after support paths and travel corridors are present.
pub fn add_supports_to_plan(
    plan: &PrintPlan,
    supports: &SupportPlan,
    cfg: &SupportConfig,
) -> PrintPlan {
    let mut out = plan.clone();
    let m = &plan.machine;
    // Slender single-wall leaning tree trunks peel off the bed if driven at full inner-wall speed
    // (e.g. 225 mm/s on high-speed CoreXY machines); cap default trunk/interface speeds sensibly.
    let trunk_speed = cfg
        .speed_mm_s
        .unwrap_or_else(|| (0.50 * plan.settings.inner_wall_speed_mm_s).min(120.0));
    let interface_speed = cfg.interface_speed_mm_s.unwrap_or_else(|| {
        cfg.speed_mm_s
            .unwrap_or_else(|| (0.35 * plan.settings.inner_wall_speed_mm_s).min(80.0))
    });

    let default_width = supports.line_width_mm;
    let min_travel = m.effective_retraction_minimum_travel_mm();
    for sl in &supports.layers {
        let Some(layer) = out.layers.get_mut(sl.layer_index) else {
            continue;
        };
        let mut beads = BeadGrid::default();
        let mut paths: Vec<ToolPath> = Vec::with_capacity(sl.paths.len());
        for p in &sl.paths {
            let width = p.width_mm.unwrap_or(default_width);
            let feed = if p.interface {
                interface_speed
            } else {
                trunk_speed
            };
            let mut pts = p.points.clone();
            if p.closed
                && let Some(&first) = pts.first()
            {
                pts.push(first);
            }
            let segments: Vec<PathSegment> = pts
                .windows(2)
                .filter(|w| hyp(w[0], w[1]) > 1e-5)
                .map(|w| PathSegment::Line {
                    start: w[0],
                    end: w[1],
                    width_mm: width,
                    feed_mm_s: feed,
                })
                .collect();
            if segments.is_empty() {
                continue;
            }
            for s in &segments {
                beads.insert(s.start(), s.end(), width);
            }
            paths.push(ToolPath {
                role: if p.interface {
                    PathRole::SupportInterface
                } else {
                    PathRole::Support
                },
                closed: p.closed,
                target_iso_level_mm: None,
                segments,
            });
        }
        let mut cursor = layer
            .paths
            .iter()
            .rev()
            .find_map(|p| p.segments.last())
            .map(PathSegment::end);
        // The first hop leaves the part, whose supports keep a clearance gap of air from it.
        let mut from_part = true;
        for path in paths {
            let (Some(first), Some(last)) = (path.segments.first(), path.segments.last()) else {
                continue;
            };
            let (start, end) = (first.start(), last.end());
            if let Some(prev) = cursor {
                let dist = hyp(prev, start);
                if dist > 0.05 {
                    let crosses_air =
                        from_part || !beads.covers_segment(prev, start, 0.5 * default_width, 0.0);
                    layer.paths.push(ToolPath {
                        role: PathRole::Travel,
                        closed: false,
                        target_iso_level_mm: None,
                        segments: vec![PathSegment::Travel {
                            start: prev,
                            end: start,
                            feed_mm_s: m.max_travel_speed_mm_s,
                            retract: crosses_air && dist > min_travel,
                            crosses_air,
                        }],
                    });
                }
            }
            from_part = false;
            cursor = Some(end);
            layer.paths.push(path);
        }
    }
    out
}
