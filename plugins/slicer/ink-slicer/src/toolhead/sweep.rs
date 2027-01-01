//! Branch-and-bound minimum of the part SDF over everything the toolhead bodies sweep along a
//! move.

mod field;

use self::field::{SweepField, bound_with_beads};
use super::accel::{BodyBvh, BodyBvhKind, SdfAccel, radius_at_upper};
use super::bead::{BeadBvh, DepositedBead};
use super::body::{Body, Prim};
use super::envelope::EnvelopePart;
use crate::sdf::SdfField;
use ink_core::interval::{I, add_o, mul_up, sub_o};
use serde::{Deserialize, Serialize};

pub(super) struct SweepAccel<'a> {
    pub(super) sdf: &'a SdfAccel,
    pub(super) body_bvh: &'a BodyBvh,
}

#[derive(Clone, Copy)]
pub(super) enum TipPlane {
    /// Moves with the nozzle tip (used while extruding along a surface).
    Riding([f64; 3]),
    /// Fixed in bed coordinates at `anchor` (used for vertical lifts and plunges).
    Fixed { normal: [f64; 3], anchor: [f64; 3] },
}

/// Plastic no higher than this above the plane through the nozzle tip along the surface being
/// printed counts as that surface (mm). It covers the path's own tolerance to the surface and
/// the surface's curvature under the tip.
pub const SURFACE_BAND_MM: f64 = 0.04;

/// Result of checking one move of the nozzle against already-deposited plastic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolheadClearance {
    /// Smallest printed-part SDF value found on the rigid toolhead anywhere along the move: the
    /// clearance in mm, or the penetration depth when negative.
    pub clearance_mm: f64,
    /// Interval-certified lower bound of the true minimum over the whole rigid toolhead and
    /// the whole move.
    pub lower_bound_mm: f64,
    /// Bed-coordinate point of the toolhead where `clearance_mm` was measured: the closest
    /// approach, or the deepest collision point when `collides`.
    pub point_bed_mm: [f64; 3],
    /// Where the nozzle tip was along the move at that moment.
    pub nozzle_bed_mm: [f64; 3],
    pub part: EnvelopePart,
    /// While extruding: how far the wetted tip stays from plastic that is not the surface it
    /// prints on, negative when it digs into such plastic. Infinite on a travel, where the tip
    /// is part of the rigid toolhead.
    pub tip_margin_mm: f64,
    /// Interval-certified lower bound of `tip_margin_mm`.
    pub tip_lower_bound_mm: f64,
    pub collides: bool,
    /// False when the search stopped early because the move was certified clear of the
    /// requested threshold; `clearance_mm` is then only an upper bound of the true minimum.
    pub exact: bool,
}

/// Every axis keeps at least this share of a cell's splitting priority, so a direction the
/// field looks flat in at one point is still refined eventually.
const MIN_AXIS_WEIGHT: f64 = 0.05;
/// Default for how close to the best value found a cell's certified bound must come before the
/// cell is left unrefined (mm).
pub(super) const PRUNE_TOL_MM: f64 = 1e-3;

/// Fail-closed node cap per certifying threshold check so a move grazing the exact limit along a
/// curve can never hang; hitting the cap leaves `best.bound = -inf` (rejects safely).
const CERTIFY_NODE_BUDGET: usize = 200_000;

/// Closest approach found for one class of body: the value, its certified lower bound, where
/// on the toolhead, where the nozzle was, and which body.
#[derive(Clone, Copy)]
pub(super) struct Closest {
    pub(super) value: f64,
    pub(super) bound: f64,
    pub(super) point: [f64; 3],
    pub(super) nozzle: [f64; 3],
    pub(super) part: EnvelopePart,
}

/// Minimum of the printed-part SDF over everything `bodies` sweep while the nozzle runs from
/// `from` to `to`, for the rigid bodies (`[0]`) and the wetted tip (`[1]`).
///
/// Depth-first branch and bound over cells of each body's own frame crossed with a stretch of
/// the move. Ink's interval evaluator bounds the part SDF over the box a cell sweeps along its
/// stretch, so a cell is dropped only when no point in it, at no moment, can beat the best
/// value already measured. Cells are split across the direction the field changes fastest,
/// which keeps them flat against nearby surfaces, or along the move when that changes it most.
///
/// With `tip_plane` (the unit normal of the surface being printed) the wetted tip is its own
/// class and its value is the larger of the part SDF and the depth below the surface band, so
/// plastic at or under that band never counts against it.
pub(super) fn sweep_min(
    sdf: &SdfField,
    beads: Option<&BeadBvh>,
    bodies: &[Body],
    accel: Option<&SweepAccel<'_>>,
    from: [f64; 3],
    to: [f64; 3],
    tip_plane: Option<TipPlane>,
    max_printed_z: f64,
    limit: [f64; 2],
    floor: [f64; 2],
    tol: f64,
) -> [Closest; 2] {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let end_lo = [from[0].min(to[0]), from[1].min(to[1]), from[2].min(to[2])];
    let end_hi = [from[0].max(to[0]), from[1].max(to[1]), from[2].max(to[2])];
    let mut out = [Closest {
        value: f64::INFINITY,
        bound: f64::INFINITY,
        point: from,
        nozzle: from,
        part: EnvelopePart::Nozzle,
    }; 2];
    let field = SweepField {
        sdf,
        beads,
        accel: accel.map(|acc| acc.sdf),
        from,
        d,
        max_printed_z,
    };
    let move_len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();

    enum WorkItem {
        BodyNode(usize),
        Cell {
            idx: usize,
            lo: [f64; 3],
            hi: [f64; 3],
            t0: f64,
            t1: f64,
            /// Provably sound lower bound on `max(f_design, z_lb[, sf])` inherited from the
            /// parent cell (`-inf` at root cells).
            design_floor: f64,
        },
    }

    impl WorkItem {
        fn root_cell(idx: usize, lo: [f64; 3], hi: [f64; 3]) -> Self {
            Self::Cell {
                idx,
                lo,
                hi,
                t0: 0.0,
                t1: 1.0,
                design_floor: f64::NEG_INFINITY,
            }
        }
    }

    let mut stack: Vec<WorkItem> = Vec::with_capacity(64);
    if let Some(acc) = accel {
        // LIFO stack: push far bodies first, closest bodies (low nozzle, wetted tip) last so
        // collisions and tight clearances are found immediately.
        for &idx in &acc.body_bvh.non_carried {
            let (lo, hi) = bodies[idx].prim.aabb();
            stack.push(WorkItem::root_cell(idx, lo, hi));
        }
        if !acc.body_bvh.nodes.is_empty() {
            stack.push(WorkItem::BodyNode(0));
        }
        for &idx in &acc.body_bvh.wetted {
            let (lo, hi) = bodies[idx].prim.aabb();
            stack.push(WorkItem::root_cell(idx, lo, hi));
        }
    } else {
        for (idx, body) in bodies.iter().enumerate() {
            let (lo, hi) = body.prim.aabb();
            stack.push(WorkItem::root_cell(idx, lo, hi));
        }
    }

    let certifying_class = [
        limit[0].is_finite() && floor[0].is_finite() && (floor[0] - limit[0]).abs() <= 1e-12,
        limit[1].is_finite() && floor[1].is_finite() && (floor[1] - limit[1]).abs() <= 1e-12,
    ];
    let mut visited = 0usize;
    // Lazy per-body local bead cache: populated only on rare moves that subdivide deeply (`>= 32`
    // cells) in certifying mode with deposited beads, shrinking 35k-bead BVH queries to ~2-8 local
    // beads while keeping a sound `outside_lb >= limit[class]` for all skipped beads.
    let mut local_beads: Option<(usize, f64, Vec<DepositedBead>)> = None;
    while let Some(item) = stack.pop() {
        let (idx, lo, hi, t0, t1, parent_design_floor) = match item {
            WorkItem::BodyNode(node_idx) => {
                let acc = accel.expect("BodyNode requires SweepAccel");
                let node = &acc.body_bvh.nodes[node_idx];
                match node.kind {
                    BodyBvhKind::Leaf(body_idx) => {
                        let (lo, hi) = bodies[body_idx].prim.aabb();
                        // Split tall flared nozzle cones into a tight lower skirt and upper flare
                        // so the lower skirt's XY box shrinks immediately and avoids straddling
                        // nearby surface creases.
                        if let Prim::Round { z0, z1, r0, r1, .. } = bodies[body_idx].prim
                            && !bodies[body_idx].wetted
                            && r1 > r0 + 0.05
                            && z1 - z0 > 0.5
                            && z0 < 1.0
                        {
                            let z_mid = (z0 + 0.16).min(0.5 * (z0 + z1));
                            let mut hi_lower = hi;
                            hi_lower[2] = z_mid;
                            let mut lo_upper = lo;
                            lo_upper[2] = z_mid;
                            stack.push(WorkItem::root_cell(body_idx, lo_upper, hi));
                            (body_idx, lo, hi_lower, 0.0, 1.0, f64::NEG_INFINITY)
                        } else {
                            (body_idx, lo, hi, 0.0, 1.0, f64::NEG_INFINITY)
                        }
                    }
                    BodyBvhKind::Branch { left, right } => {
                        let certifying = certifying_class[0];
                        if certifying {
                            visited += 1;
                            if visited > CERTIFY_NODE_BUDGET {
                                out[0].bound = f64::NEG_INFINITY;
                                out[1].bound = f64::NEG_INFINITY;
                                break;
                            }
                        }
                        let best = &mut out[0];
                        let (_, prune_at) = pruning(best.value, tol, limit[0], certifying);
                        let lo_bed = [
                            node.lo[0] + end_lo[0],
                            node.lo[1] + end_lo[1],
                            node.lo[2] + end_lo[2],
                        ];
                        let hi_bed = [
                            node.hi[0] + end_hi[0],
                            node.hi[1] + end_hi[1],
                            node.hi[2] + end_hi[2],
                        ];
                        let mut bound = acc.sdf.design_lower_bound(
                            sdf,
                            lo_bed,
                            hi_bed,
                            max_printed_z,
                            prune_at,
                        );
                        if let Some(bvh) = beads
                            && bound >= prune_at
                        {
                            bound = bvh.lower_bound_box(lo_bed, hi_bed, bound, prune_at, prune_at);
                        }
                        if bound >= prune_at {
                            best.bound = best.bound.min(bound);
                            continue;
                        }
                        // Push higher-Z right subtree first, lower-Z left subtree second (popped first).
                        stack.push(WorkItem::BodyNode(right));
                        stack.push(WorkItem::BodyNode(left));
                        continue;
                    }
                }
            }
            WorkItem::Cell {
                idx,
                lo,
                hi,
                t0,
                t1,
                design_floor,
            } => (idx, lo, hi, t0, t1, design_floor),
        };

        let body = &bodies[idx];
        if !body.prim.overlaps(lo, hi) {
            continue;
        }
        // Tighten a revolved primitive's cell XY bounds to its exact outward-rounded max radius
        // over `[lo[2], hi[2]]`, preserving `prim ∩ [lo, hi]` identically while shrinking boxes
        // dramatically whenever a cone is split in Z.
        let (mut lo, mut hi) = (lo, hi);
        if accel.is_some()
            && let Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } = body.prim
        {
            let za = lo[2].max(z0);
            let zb = hi[2].min(z1);
            if za > zb {
                continue;
            }
            let r_max =
                radius_at_upper(z0, z1, r0, r1, za).max(radius_at_upper(z0, z1, r0, r1, zb));
            let rx_lo = sub_o(I::point(cx), I::point(r_max)).lo;
            let rx_hi = add_o(I::point(cx), I::point(r_max)).hi;
            let ry_lo = sub_o(I::point(cy), I::point(r_max)).lo;
            let ry_hi = add_o(I::point(cy), I::point(r_max)).hi;
            lo[0] = lo[0].max(rx_lo);
            hi[0] = hi[0].min(rx_hi);
            lo[1] = lo[1].max(ry_lo);
            hi[1] = hi[1].min(ry_hi);
            lo[2] = za;
            hi[2] = zb;
            if lo[0] > hi[0] || lo[1] > hi[1] {
                continue;
            }
        }
        let (c, h) = body.enclose(lo, hi);
        let (mut lo_bed, mut hi_bed) = ([0.0; 3], [0.0; 3]);
        for a in 0..3 {
            let (s0, s1) = if body.follows[a] {
                (from[a] + t0 * d[a], from[a] + t1 * d[a])
            } else {
                (0.0, 0.0)
            };
            lo_bed[a] = c[a] - h[a] + s0.min(s1);
            hi_bed[a] = c[a] + h[a] + s0.max(s1);
        }
        let plane = tip_plane.filter(|_| body.wetted);
        let class = usize::from(plane.is_some());
        let certifying = certifying_class[class];
        if certifying {
            visited += 1;
            if visited > CERTIFY_NODE_BUDGET {
                out[0].bound = f64::NEG_INFINITY;
                out[1].bound = f64::NEG_INFINITY;
                break;
            }
        }
        let best = &mut out[class];
        // When `tol` is coarser than a small positive clearance (e.g. SWEEP_TOLERANCE_MM vs a
        // 0.003 mm tip margin), tighten down to half the margin (floored at PRUNE_TOL_MM) so a
        // clear move is certified > 0 without over-refining flat exact-contact sheets.
        let (_, prune_at) = pruning(best.value, tol, limit[class], certifying);
        // Populate lazy local bead list once a certifying move subdivides deeply (`>= 32` cells).
        if certifying
            && accel.is_some()
            && visited >= 32
            && let Some(bvh) = beads
            && local_beads
                .as_ref()
                .is_none_or(|(b_idx, _, _)| *b_idx != idx)
        {
            let (blo_p, bhi_p) = body.prim.aabb();
            let (bc, bh) = body.enclose(blo_p, bhi_p);
            let mut b_lo_bed = [0.0; 3];
            let mut b_hi_bed = [0.0; 3];
            for a in 0..3 {
                let (s_lo, s_hi) = if body.follows[a] {
                    (end_lo[a], end_hi[a])
                } else {
                    (0.0, 0.0)
                };
                // Widen outward proportionally to operand magnitudes so cancellation cannot cause
                // any sub-cell `[lo_bed, hi_bed]` to poke outside `[b_lo_bed, b_hi_bed]`.
                let scale = bc[a].abs() + bh[a].abs() + s_lo.abs().max(s_hi.abs()) + 1.0;
                let pad = mul_up(16.0 * f64::EPSILON, scale);
                b_lo_bed[a] = sub_o(I::point(bc[a] - bh[a] + s_lo), I::point(pad)).lo;
                b_hi_bed[a] = add_o(I::point(bc[a] + bh[a] + s_hi), I::point(pad)).hi;
            }
            let (near, outside_lb) = bvh.collect_within(b_lo_bed, b_hi_bed, limit[class]);
            local_beads = Some((idx, outside_lb, near));
        }
        let active_local = local_beads
            .as_ref()
            .filter(|(b_idx, _, _)| *b_idx == idx)
            .map(|(_, out_lb, vec)| (*out_lb, vec.as_slice()));
        let surface_floor = plane.map(|p| p.cell_band(c, h, lo_bed, hi_bed));
        // Early exit 1: if the surface band alone lifts this wetted-tip cell to or above
        // `prune_at`, neither the design SDF nor any deposited bead can lower its bound below `sf`.
        if let Some(sf) = surface_floor
            && sf >= prune_at
        {
            best.bound = best.bound.min(sf);
            continue;
        }
        // Early exit 2: if the parent cell already certified the design SDF (+ surface band) >=
        // `prune_at`, inherit that bound in O(1) without re-evaluating the design SDF tape!
        let mut design_certified = parent_design_floor;
        if let Some(sf) = surface_floor {
            design_certified = design_certified.max(sf);
        }
        if design_certified < prune_at {
            let d_lb = match accel {
                Some(acc) => {
                    acc.sdf
                        .design_lower_bound(sdf, lo_bed, hi_bed, max_printed_z, prune_at)
                }
                None => {
                    let z_lb = lo_bed[2] - max_printed_z;
                    if z_lb >= prune_at {
                        z_lb
                    } else {
                        sdf.eval_interval_box(lo_bed, hi_bed).lo.max(z_lb)
                    }
                }
            };
            design_certified = design_certified.max(d_lb);
        }
        // Prune before measuring or using the mean-value bound if the design bound suffices.
        let mut bound = bound_with_beads(
            beads,
            active_local,
            lo_bed,
            hi_bed,
            design_certified,
            surface_floor,
            prune_at,
        );
        if bound >= prune_at {
            best.bound = best.bound.min(bound);
            continue;
        }
        let tm = 0.5 * (t0 + t1);
        // When the design SDF is already certified >= `limit[class]` over this entire cell, only
        // deposited beads can push `v < limit[class]`. Check beads first so cells subdividing
        // purely around a deposited bead skip expensive SDF evaluations completely.
        let (v, grad, rides, q_bed, nozzle) = if certifying
            && accel.is_some()
            && design_certified >= limit[class]
            && let Some(bvh) = beads
        {
            field.measure_beads(bvh, active_local, body, lo, hi, tm, plane, design_certified)
        } else {
            None
        }
        .unwrap_or_else(|| field.measure(body, lo, hi, tm, plane));
        if v < best.value {
            best.value = v;
            best.point = q_bed;
            best.nozzle = nozzle;
            best.part = body.part;
            if v < floor[class] {
                // Short of what the caller needs: no bound is worth working out.
                best.bound = f64::NEG_INFINITY;
                break;
            }
        }
        // How much the value can change across the cell along each of its axes, to first
        // order, and how much the bound loosens over its stretch of the move: the swept box
        // grows along every bed axis the move has a component on, whichever way the field
        // slopes along the move itself.
        let g = body.in_frame(grad);
        let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        let (mut along, mut spread, mut reach2) = (0.0, 0.0, 0.0);
        for a in 0..3 {
            if body.follows[a] {
                along += grad[a] * d[a];
                spread += (grad[a] * d[a]).abs();
                reach2 += d[a] * d[a];
            }
        }
        let size_max = size[0].max(size[1]).max(size[2]);
        let sweep_span = (t1 - t0) * move_len;
        // Primal extreme-point witness probe: on coarse cells, test the valid body point furthest
        // along `(-g, -along)` with a single cheap scalar eval. Catches colliding cones/boxes at
        // depth 0 without calling `eval_interval_grad` or subdividing, and tightens `best.value`
        // immediately in exact mode.
        if accel.is_some() && (size_max > 0.04 || sweep_span > 0.04) {
            let t_ext = if rides {
                if along > 0.0 { t0 } else { t1 }
            } else {
                tm
            };
            if let Some(u_ext) = body.prim.extreme_point(lo, hi, g) {
                let (v_ext, q_ext, noz_ext) = field.eval_scalar(body, u_ext, t_ext, plane);
                if v_ext < best.value {
                    best.value = v_ext;
                    best.point = q_ext;
                    best.nozzle = noz_ext;
                    best.part = body.part;
                    if v_ext < floor[class] {
                        best.bound = f64::NEG_INFINITY;
                        break;
                    }
                }
            }
        }
        // Refresh tolerances in case `measure` or the witness probe lowered `best.value`.
        let (eff_tol, prune_at) = pruning(best.value, tol, limit[class], certifying);
        let leaf_tol = if certifying && best.value.is_finite() {
            eff_tol
                .min(0.5 * (best.value - limit[class]).max(0.0))
                .max(2e-4)
        } else {
            eff_tol
        };
        // Early exit 3: first-order Mean Value Theorem (Clarke subdifferential) bound with exact
        // cone support function and riding-tip-plane gradient cancellation. Gated to cells where
        // MVT can beat `eval_interval_box` (wetted tips, on-axis cones, oriented boxes, or moving
        // medium blocks) so tiny subdivided cells avoid `eval_interval_grad` overhead.
        if design_certified < prune_at
            && let Some(acc) = accel
        {
            let run_mvt = if plane.is_some() {
                size_max > 0.02 || sweep_span > 0.02
            } else {
                match body.prim {
                    Prim::Round { cx, cy, .. } => {
                        let on_axis = body.rot.is_none()
                            && cx >= lo[0]
                            && cx <= hi[0]
                            && cy >= lo[1]
                            && cy <= hi[1];
                        (on_axis && (size_max > 0.01 || sweep_span > 1e-4))
                            || (sweep_span > 0.08 && size_max <= 4.0)
                    }
                    Prim::Block { .. } => {
                        (body.rot.is_some() && size_max > 0.04)
                            || (sweep_span > 0.08 && size_max <= 4.0)
                    }
                }
            };
            if run_mvt
                && let Some((mvt_design, mvt_combined)) = acc
                    .sdf
                    .mvt_cell_bounds(sdf, body, lo, hi, lo_bed, hi_bed, from, d, t0, t1, plane)
            {
                let mvt_lb = if plane.is_some() {
                    mvt_combined
                } else {
                    mvt_design
                };
                design_certified = design_certified.max(mvt_lb);
                bound = bound.max(mvt_lb);
            }
        }
        bound = bound_with_beads(
            beads,
            active_local,
            lo_bed,
            hi_bed,
            bound,
            surface_floor,
            prune_at,
        );
        if bound >= prune_at {
            best.bound = best.bound.min(bound);
            continue;
        }
        let (mut axis, mut most) = (3, 0.0);
        if rides {
            most = (t1 - t0) * spread.max(MIN_AXIS_WEIGHT * reach2.sqrt());
        }
        for a in 0..3 {
            let change = size[a] * g[a].abs().max(MIN_AXIS_WEIGHT);
            if change > most {
                (axis, most) = (a, change);
            }
        }
        if most <= 0.25 * leaf_tol {
            // Recompute the exact lower bound over every relevant deposited bead without early
            // stopping before certifying a terminal cell, so a closer penetrating bead cannot be
            // skipped behind an earlier bead that stopped the pruning query.
            let mut full_bound = design_certified;
            if let Some(bvh) = beads {
                if let Some((out_lb, near)) = active_local {
                    full_bound = full_bound.min(out_lb);
                    for b in near {
                        full_bound = full_bound.min(b.lower_bound_box(lo_bed, hi_bed));
                    }
                } else {
                    full_bound = bvh.lower_bound_box(
                        lo_bed,
                        hi_bed,
                        full_bound,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                    );
                }
            }
            if let Some(sf) = surface_floor {
                full_bound = full_bound.max(sf);
            }
            best.bound = best.bound.min(full_bound);
            if certifying && best.bound < limit[class] {
                // The bound only ever falls, so the check has failed. A face lying parallel to the
                // part would otherwise be tiled with cells like this one up to the node budget.
                break;
            }
            continue;
        }
        // Preserve `on_axis` for flared cones only while the move's own `t`-sweep slack exceeds the
        // remaining clearance headroom (typically 1-4 halvings of `t`), so rim-anchored MVT can
        // certify grazing moves without staircase-chopping the cone rim. Never force `t` on
        // cylinders (`r1 == r0`, e.g. heater block) or once `t` is already tight.
        if accel.is_some()
            && plane.is_none()
            && body.rot.is_none()
            && rides
            && (axis == 0 || axis == 1)
            && (t1 - t0) > 0.01
            && let Prim::Round { cx, cy, r0, r1, .. } = body.prim
            && r1 > r0 + 0.05
            && cx >= lo[0]
            && cx <= hi[0]
            && cy >= lo[1]
            && cy <= hi[1]
            && 0.5 * (t1 - t0) * spread > (best.value - prune_at).max(1e-3)
        {
            axis = 3;
        }
        // Visit the half the value falls toward first so the bound tightens early.
        if axis == 3 {
            let first = WorkItem::Cell {
                idx,
                lo,
                hi,
                t0,
                t1: tm,
                design_floor: design_certified,
            };
            let second = WorkItem::Cell {
                idx,
                lo,
                hi,
                t0: tm,
                t1,
                design_floor: design_certified,
            };
            if along > 0.0 {
                stack.push(second);
                stack.push(first);
            } else {
                stack.push(first);
                stack.push(second);
            }
            continue;
        }
        let mid = 0.5 * (lo[axis] + hi[axis]);
        let (mut hi_a, mut lo_b) = (hi, lo);
        hi_a[axis] = mid;
        lo_b[axis] = mid;
        let low = WorkItem::Cell {
            idx,
            lo,
            hi: hi_a,
            t0,
            t1,
            design_floor: design_certified,
        };
        let high = WorkItem::Cell {
            idx,
            lo: lo_b,
            hi,
            t0,
            t1,
            design_floor: design_certified,
        };
        if g[axis] > 0.0 {
            stack.push(high);
            stack.push(low);
        } else {
            stack.push(low);
            stack.push(high);
        }
    }
    for (class, best) in out.iter_mut().enumerate() {
        // Every cell of this class was certified clear before any point needed evaluating. The
        // value must still be one the toolhead really has somewhere, never the bound, which
        // would otherwise read as a closest approach (or a collision) that nothing measured.
        if !best.value.is_finite()
            && best.bound.is_finite()
            && let Some(body) = bodies.iter().find(|b| {
                usize::from(tip_plane.is_some() && b.wetted) == class && {
                    let (lo, hi) = b.prim.aabb();
                    b.prim.overlaps(lo, hi)
                }
            })
        {
            let (lo, hi) = body.prim.aabb();
            let plane = tip_plane.filter(|_| body.wetted);
            let (v, _, _, q_bed, nozzle) = field.measure(body, lo, hi, 0.5, plane);
            (best.value, best.point, best.nozzle, best.part) = (v, q_bed, nozzle, body.part);
        }
        best.bound = best.bound.min(best.value);
    }
    out
}

fn pruning(best: f64, tol: f64, limit: f64, certifying: bool) -> (f64, f64) {
    let eff_tol = if best > 0.0 {
        tol.min(0.5 * best).max(PRUNE_TOL_MM)
    } else {
        tol
    };
    let prune_at = if certifying {
        limit
    } else {
        (best - eff_tol).min(limit)
    };
    (eff_tol, prune_at)
}
