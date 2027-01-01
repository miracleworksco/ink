//! Provably conservative spatial acceleration structures for swept toolhead clearance checks:
//!
//! 1. [`BodyBvh`]: binary bounding volume hierarchy over rigid carried bodies, grouped by height
//!    so upper toolhead tiers (shroud, ducts, idle hotends) prune as a single swept AABB whenever
//!    they are provably clear.
//! 2. [`SdfAccel`]: interval-certified lower-bound hierarchy over the part SDF (a 3D min-mipmap
//!    over the part's padded bounding box plus exact interval-certified exterior slabs covering
//!    the reachable workspace, and optional narrowed/focused tapes on complex CSG parts).
//!
//! **Soundness invariant:** every bound returned by [`SdfAccel::design_lower_bound`] is derived solely
//! from exact `eval_interval` enclosures over boxes that provably cover the query box (verified
//! with IEEE-754 edge checks, with zero Lipschitz assumptions). Whenever the precomputed bound
//! is tighter than or equal to `prune_at`, the cell is certified without re-evaluating the SDF
//! tape; otherwise the caller falls back to exact interval evaluation on the query box itself.

mod grid;
mod swept_bounds;

use self::grid::{FocusedTiles, MinGridPyramid};
use super::body::Body;
use crate::sdf::SdfField;
use ink_core::V3;
use ink_core::eval::{eval_grads, eval_interval, eval_point};
use ink_core::interval::{I, add_o, div_o, mul_o, sub_o};

#[inline]
fn sanitize_lb(v: f64) -> f64 {
    if v.is_nan() { f64::NEG_INFINITY } else { v }
}

#[inline]
fn printed_height_bound(z: f64, max_printed_z: f64) -> f64 {
    if max_printed_z.is_finite() {
        sub_o(I::point(z), I::point(max_printed_z)).lo
    } else {
        f64::NEG_INFINITY
    }
}

/// Outward-rounded upper bound on the linear cone/cylinder radius at height `z`.
#[inline]
pub(super) fn radius_at_upper(z0: f64, z1: f64, r0: f64, r1: f64, z: f64) -> f64 {
    if !r0.is_finite() || !r1.is_finite() {
        return f64::INFINITY;
    }
    let r_cap = r0.max(r1).max(0.0);
    if z1 - z0 <= 1e-12 || !z.is_finite() {
        return r_cap;
    }
    let num = sub_o(I::point(z), I::point(z0));
    let den = sub_o(I::point(z1), I::point(z0));
    let t_iv = div_o(num, den);
    if !t_iv.lo.is_finite() || !t_iv.hi.is_finite() {
        return r_cap;
    }
    let t_clamped = I::new(t_iv.lo.clamp(0.0, 1.0), t_iv.hi.clamp(0.0, 1.0));
    let dr = sub_o(I::point(r1), I::point(r0));
    let r_iv = add_o(I::point(r0), mul_o(t_clamped, dr));
    if !r_iv.hi.is_finite() {
        return r_cap;
    }
    r_iv.hi.max(0.0).min(r_cap)
}

/// Axis-aligned node in the carried rigid-body BVH (stored in nozzle coordinates).
#[derive(Clone, Debug)]
pub(super) struct BodyBvhNode {
    pub(super) lo: [f64; 3],
    pub(super) hi: [f64; 3],
    pub(super) kind: BodyBvhKind,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum BodyBvhKind {
    Leaf(usize),
    Branch { left: usize, right: usize },
}

/// Partition of `bodies` for hierarchical swept clearance checks.
#[derive(Clone, Debug)]
pub(super) struct BodyBvh {
    /// Wetted tip body indices (at most one).
    pub(super) wetted: Vec<usize>,
    /// Bodies that do not follow the nozzle on all three axes (e.g. X-gantry beam).
    pub(super) non_carried: Vec<usize>,
    /// Binary BVH over rigid carried bodies (`!wetted && follows == [true; 3]`).
    /// Root is index 0 when non-empty; left children always have lower or equal `lo[2]`.
    pub(super) nodes: Vec<BodyBvhNode>,
}

impl BodyBvh {
    pub(super) fn build(bodies: &[Body]) -> Self {
        let mut wetted = Vec::new();
        let mut non_carried = Vec::new();
        let mut carried: Vec<(usize, [f64; 3], [f64; 3])> = Vec::new();
        for (idx, b) in bodies.iter().enumerate() {
            if b.wetted {
                wetted.push(idx);
            } else if b.follows != [true, true, true] {
                non_carried.push(idx);
            } else {
                let (plo, phi) = b.prim.aabb();
                let (c, h) = b.enclose(plo, phi);
                let lo = [c[0] - h[0], c[1] - h[1], c[2] - h[2]];
                let hi = [c[0] + h[0], c[1] + h[1], c[2] + h[2]];
                carried.push((idx, lo, hi));
            }
        }
        // Sort carried rigid bodies by ascending bottom Z (`lo[2]`) so low-Z bodies (nozzle cone,
        // heater block) separate cleanly from high-Z bodies (ducts, shroud, fans, carriage).
        carried.sort_by(|a, b| {
            a.1[2]
                .total_cmp(&b.1[2])
                .then_with(|| a.2[2].total_cmp(&b.2[2]))
                .then_with(|| a.0.cmp(&b.0))
        });

        let mut nodes = Vec::with_capacity(carried.len().saturating_mul(2));
        fn build_rec(items: &[(usize, [f64; 3], [f64; 3])], nodes: &mut Vec<BodyBvhNode>) -> usize {
            let idx = nodes.len();
            if items.len() == 1 {
                let (body_idx, lo, hi) = items[0];
                nodes.push(BodyBvhNode {
                    lo,
                    hi,
                    kind: BodyBvhKind::Leaf(body_idx),
                });
                return idx;
            }
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for &(_, blo, bhi) in items {
                for a in 0..3 {
                    lo[a] = lo[a].min(blo[a]);
                    hi[a] = hi[a].max(bhi[a]);
                }
            }
            // Pick the largest Z-bottom jump if one exists so Z-tiers (nozzle vs ducts vs shroud)
            // split cleanly into tight AABBs; otherwise split at the midpoint.
            let mut split = items.len() / 2;
            let mut best_gap = 0.0f64;
            for k in 1..items.len() {
                let gap = items[k].1[2] - items[k - 1].1[2];
                if gap > best_gap + 1e-9 {
                    best_gap = gap;
                    split = k;
                }
            }
            // Only take a very imbalanced split when the gap actually separates distinct Z tiers
            // (>= 1.0 mm); otherwise stay balanced.
            if best_gap < 1.0 {
                split = items.len() / 2;
            }
            nodes.push(BodyBvhNode {
                lo,
                hi,
                kind: BodyBvhKind::Leaf(0),
            });
            let left = build_rec(&items[..split], nodes);
            let right = build_rec(&items[split..], nodes);
            nodes[idx].kind = BodyBvhKind::Branch { left, right };
            idx
        }

        if !carried.is_empty() {
            build_rec(&carried, &mut nodes);
        }
        Self {
            wetted,
            non_carried,
            nodes,
        }
    }
}

/// One exact interval-certified slab `[lo, hi]` with lower bound `lb <= inf_{p in [lo, hi]} f_printed(p)`.
#[derive(Clone, Copy, Debug)]
struct CertifiedBox {
    lo: [f64; 3],
    hi: [f64; 3],
    lb: f64,
}

impl CertifiedBox {
    fn build(sdf: &SdfField, lo: [f64; 3], hi: [f64; 3], max_printed_z: f64) -> Self {
        let z_lb = printed_height_bound(lo[2], max_printed_z);
        let lb = if z_lb.is_finite() && z_lb > 10.0 {
            z_lb
        } else {
            sanitize_lb(sdf.eval_interval_box(lo, hi).lo).max(z_lb)
        };
        Self { lo, hi, lb }
    }
}

/// Complete sound SDF spatial accelerator built once per [`crate::toolhead::ClearanceChecker`].
#[derive(Clone)]
pub(super) struct SdfAccel {
    /// Fine 3D interval lower-bound pyramid covering `G = [g_lo, g_hi]`.
    grid: Option<MinGridPyramid>,
    /// Contiguous Z-slabs strictly above `bhi[2]` for carried bodies (finite XY reach).
    carriage_z_slabs: Vec<CertifiedBox>,
    /// Contiguous Z-slabs strictly above `bhi[2]` for wide gantry beams.
    gantry_z_slabs: Vec<CertifiedBox>,
    /// Exterior partition of the carriage workspace `W` around `G`:
    /// `[left, right, front, back, below]` (disjoint from `G` and `above`).
    exterior: Option<ExteriorPartition>,
    /// Optional focused sub-tapes for complex CSG SDFs.
    tiles: Option<FocusedTiles>,
}

#[derive(Clone, Copy, Debug)]
struct ExteriorPartition {
    w_lo: [f64; 3],
    w_hi: [f64; 3],
    g_lo: [f64; 3],
    g_hi: [f64; 3],
    left: CertifiedBox,
    right: CertifiedBox,
    front: CertifiedBox,
    back: CertifiedBox,
    below: CertifiedBox,
}

impl SdfAccel {
    pub(super) fn build(sdf: &SdfField, bodies: &[Body], max_printed_z: f64) -> Self {
        let (blo, bhi) = sdf.bed_bounds();

        // Compute horizontal/vertical reach of the toolhead so our precomputed slabs cover
        // every move over the part without needing magic constants.
        let (mut reach_xy, mut reach_z_hi, mut reach_z_lo) = (120.0f64, 150.0f64, 5.0f64);
        let (mut gantry_x_lo, mut gantry_x_hi) = (-5500.0f64, 5500.0f64);
        for b in bodies {
            let (plo, phi) = b.prim.aabb();
            let (c, h) = b.enclose(plo, phi);
            if b.follows[0] {
                reach_xy = reach_xy.max((c[0] - h[0]).abs()).max((c[0] + h[0]).abs());
            } else {
                gantry_x_lo = gantry_x_lo.min(c[0] - h[0] - 10.0);
                gantry_x_hi = gantry_x_hi.max(c[0] + h[0] + 10.0);
            }
            if b.follows[1] {
                reach_xy = reach_xy.max((c[1] - h[1]).abs()).max((c[1] + h[1]).abs());
            }
            if b.follows[2] {
                reach_z_hi = reach_z_hi.max(c[2] + h[2] + 50.0);
                reach_z_lo = reach_z_lo.max(-(c[2] - h[2]) + 5.0);
            }
        }
        let pad_xy = reach_xy + 80.0;
        let w_lo = [
            blo[0] - pad_xy,
            blo[1] - pad_xy,
            (blo[2] - reach_z_lo).min(-10.0),
        ];
        let w_hi = [bhi[0] + pad_xy, bhi[1] + pad_xy, bhi[2] + reach_z_hi];

        // Build fine 3D min-mipmap over padded part bounds `G`.
        let g_lo_req = [blo[0] - 2.0, blo[1] - 2.0, (blo[2] - 1.0).min(-0.5)];
        let g_hi_req = [bhi[0] + 2.0, bhi[1] + 2.0, bhi[2] + 4.0];
        let grid = MinGridPyramid::build(sdf, g_lo_req, g_hi_req, max_printed_z);

        // Build contiguous Z-slabs starting just above `bhi[2]`.
        let z_base = bhi[2];
        let z_offsets = [0.02, 0.25, 1.0, 4.0, 16.0, 64.0, reach_z_hi.max(250.0)];
        let certify = |lo, hi| CertifiedBox::build(sdf, lo, hi, max_printed_z);
        let build_slabs = |x0: f64, x1: f64, y0: f64, y1: f64| -> Vec<CertifiedBox> {
            z_offsets
                .windows(2)
                .map(|w| certify([x0, y0, z_base + w[0]], [x1, y1, z_base + w[1]]))
                .collect()
        };
        let carriage_z_slabs = build_slabs(w_lo[0], w_hi[0], w_lo[1], w_hi[1]);
        let gantry_z_slabs = build_slabs(gantry_x_lo, gantry_x_hi, w_lo[1], w_hi[1]);

        let exterior = grid.as_ref().map(|g| {
            let g_lo = g.origin;
            let g_hi = g.hi;
            let left = certify([w_lo[0], w_lo[1], g_lo[2]], [g_lo[0], w_hi[1], g_hi[2]]);
            let right = certify([g_hi[0], w_lo[1], g_lo[2]], [w_hi[0], w_hi[1], g_hi[2]]);
            let front = certify([g_lo[0], w_lo[1], g_lo[2]], [g_hi[0], g_lo[1], g_hi[2]]);
            let back = certify([g_lo[0], g_hi[1], g_lo[2]], [g_hi[0], w_hi[1], g_hi[2]]);
            let below = certify([w_lo[0], w_lo[1], w_lo[2]], [w_hi[0], w_hi[1], g_lo[2]]);
            ExteriorPartition {
                w_lo,
                w_hi,
                g_lo,
                g_hi,
                left,
                right,
                front,
                back,
                below,
            }
        });

        let tiles = FocusedTiles::build(sdf, g_lo_req, g_hi_req);
        Self {
            grid,
            carriage_z_slabs,
            gantry_z_slabs,
            exterior,
            tiles,
        }
    }

    #[inline]
    fn query_slabs(slabs: &[CertifiedBox], lo: [f64; 3], hi: [f64; 3]) -> Option<f64> {
        let first = slabs.first()?;
        let last = slabs.last()?;
        if lo[2] < first.lo[2]
            || hi[2] > last.hi[2]
            || lo[0] < first.lo[0]
            || hi[0] > first.hi[0]
            || lo[1] < first.lo[1]
            || hi[1] > first.hi[1]
        {
            return None;
        }
        let mut lb = f64::INFINITY;
        for s in slabs {
            if s.hi[2] >= lo[2] && s.lo[2] <= hi[2] {
                lb = lb.min(s.lb);
            }
        }
        Some(lb)
    }

    /// Sound lower bound from precomputed spatial structures alone (O(1), ~5-15 ns).
    /// Returns `None` if the query box extends outside precomputed coverage.
    #[inline]
    pub(super) fn fast_lower_bound(&self, lo: [f64; 3], hi: [f64; 3]) -> Option<f64> {
        // 1. Fast path: completely above the part's Z slabs (most upper X2D bodies + gantry!).
        if let Some(lb) = Self::query_slabs(&self.carriage_z_slabs, lo, hi) {
            return Some(lb);
        }
        if let Some(lb) = Self::query_slabs(&self.gantry_z_slabs, lo, hi) {
            return Some(lb);
        }

        // 2. Partitioned workspace query over `G` + 5 exterior boxes + `carriage_z_slabs`.
        let grid = self.grid.as_ref()?;
        let ext = self.exterior.as_ref()?;
        if lo[0] < ext.w_lo[0]
            || hi[0] > ext.w_hi[0]
            || lo[1] < ext.w_lo[1]
            || hi[1] > ext.w_hi[1]
            || lo[2] < ext.w_lo[2]
            || hi[2] > ext.w_hi[2]
        {
            return None;
        }
        let mut lb = f64::INFINITY;
        if lo[2] < ext.g_lo[2] {
            lb = lb.min(ext.below.lb);
        }
        if hi[2] > ext.g_hi[2] {
            let above_lo = [lo[0], lo[1], lo[2].max(ext.g_hi[2])];
            lb = lb.min(Self::query_slabs(&self.carriage_z_slabs, above_lo, hi)?);
        }
        // Check the Z-band overlapping `[g_lo[2], g_hi[2]]`.
        if lo[2] <= ext.g_hi[2] && hi[2] >= ext.g_lo[2] {
            if lo[0] < ext.g_lo[0] {
                lb = lb.min(ext.left.lb);
            }
            if hi[0] > ext.g_hi[0] {
                lb = lb.min(ext.right.lb);
            }
            let x_in_lo = lo[0].max(ext.g_lo[0]);
            let x_in_hi = hi[0].min(ext.g_hi[0]);
            if x_in_lo <= x_in_hi {
                if lo[1] < ext.g_lo[1] {
                    lb = lb.min(ext.front.lb);
                }
                if hi[1] > ext.g_hi[1] {
                    lb = lb.min(ext.back.lb);
                }
                let y_in_lo = lo[1].max(ext.g_lo[1]);
                let y_in_hi = hi[1].min(ext.g_hi[1]);
                if y_in_lo <= y_in_hi {
                    let z_in_lo = lo[2].max(ext.g_lo[2]);
                    let z_in_hi = hi[2].min(ext.g_hi[2]);
                    lb =
                        lb.min(grid.query_inside(
                            [x_in_lo, y_in_lo, z_in_lo],
                            [x_in_hi, y_in_hi, z_in_hi],
                        )?);
                }
            }
        }
        Some(lb)
    }

    /// Sound lower bound on `inf_{p in [lo, hi]} max(sdf(p), p.z - max_printed_z)`.
    /// Uses O(1) precomputed bounds first; falls back to exact `eval_interval` (on a focused tile
    /// tape when applicable) only when the precomputed bound is below `prune_at`, and returns the
    /// tighter of the two sound bounds.
    #[inline]
    pub(super) fn design_lower_bound(
        &self,
        sdf: &SdfField,
        lo: [f64; 3],
        hi: [f64; 3],
        max_printed_z: f64,
        prune_at: f64,
    ) -> f64 {
        let z_lb = printed_height_bound(lo[2], max_printed_z);
        if z_lb >= prune_at {
            return z_lb;
        }
        let fast = self
            .fast_lower_bound(lo, hi)
            .unwrap_or(f64::NEG_INFINITY)
            .max(z_lb);
        if fast >= prune_at {
            return fast;
        }
        let exact = self.eval_interval_lo_exact(sdf, lo, hi).max(z_lb);
        fast.max(exact)
    }

    /// Exact interval lower bound on `[lo, hi]`, using a focused tile tape when `[lo, hi]` lies
    /// strictly inside one.
    #[inline]
    pub(super) fn eval_interval_lo_exact(&self, sdf: &SdfField, lo: [f64; 3], hi: [f64; 3]) -> f64 {
        if let Some(tiles) = &self.tiles
            && let Some(tape) = tiles.tile_for_box(lo, hi)
        {
            let mlo = sdf.to_model(lo);
            let mhi = sdf.to_model(hi);
            return sanitize_lb(
                eval_interval(
                    tape,
                    sdf.ctx(),
                    [
                        I::new(mlo[0], mhi[0]),
                        I::new(mlo[1], mhi[1]),
                        I::new(mlo[2], mhi[2]),
                    ],
                    None,
                )
                .lo,
            );
        }
        sanitize_lb(sdf.eval_interval_box(lo, hi).lo)
    }

    /// Exact scalar SDF value at `p_bed`, using a focused tile tape when `p_bed` lies inside one.
    #[inline]
    pub(super) fn eval_point_exact(&self, sdf: &SdfField, p_bed: V3) -> f64 {
        if let Some(tiles) = &self.tiles
            && let Some(tape) = tiles.tile_for_box(p_bed, p_bed)
        {
            let pm = sdf.to_model(p_bed);
            return eval_point(tape, sdf.ctx(), pm);
        }
        sdf.eval(p_bed)
    }

    /// Exact `(value, grad)` at `p_bed`, using a focused tile tape when `p_bed` lies inside one.
    #[inline]
    pub(super) fn eval_grad_exact(&self, sdf: &SdfField, p_bed: V3) -> (f64, V3) {
        if let Some(tiles) = &self.tiles
            && let Some(tape) = tiles.tile_for_box(p_bed, p_bed)
        {
            let pm = sdf.to_model(p_bed);
            let res = eval_grads(tape, sdf.ctx(), &[pm]);
            let g = res[0];
            let val = g[0];
            let grad = [g[1], g[2], g[3]];
            let norm2 = grad[0] * grad[0] + grad[1] * grad[1] + grad[2] * grad[2];
            if grad.iter().all(|v| v.is_finite()) && norm2 > 1e-12 {
                return (val, grad);
            }
            // Fall back to the full tape for finite-difference ridge gradients so `pm ± eps`
            // never steps outside the tile's narrowed domain.
        }
        sdf.eval_grad(p_bed)
    }
}
