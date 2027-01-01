//! Point witnesses and deposited-bead pruning for a swept move.

use super::{SURFACE_BAND_MM, TipPlane};
use crate::sdf::SdfField;
use crate::toolhead::accel::SdfAccel;
use crate::toolhead::bead::{BeadBvh, DepositedBead};
use crate::toolhead::body::{Body, Prim};
use ink_core::V3;

pub(super) struct SweepField<'a> {
    pub(super) sdf: &'a SdfField,
    pub(super) beads: Option<&'a BeadBvh>,
    pub(super) accel: Option<&'a SdfAccel>,
    pub(super) from: V3,
    pub(super) d: V3,
    pub(super) max_printed_z: f64,
}

/// Field value, gradient, whether it moves with the nozzle, and witness/nozzle positions.
type Witness = (f64, V3, bool, V3, V3);

impl SweepField<'_> {
    fn point_positions(&self, body: &Body, u: V3, t: f64) -> (V3, V3, V3) {
        let q = body.in_nozzle(u);
        let nozzle = std::array::from_fn(|a| self.from[a] + t * self.d[a]);
        let q_bed = std::array::from_fn(|a| q[a] + if body.follows[a] { nozzle[a] } else { 0.0 });
        (q, q_bed, nozzle)
    }

    pub(super) fn measure(
        &self,
        body: &Body,
        lo: V3,
        hi: V3,
        t: f64,
        plane: Option<TipPlane>,
    ) -> Witness {
        let (q, q_bed, nozzle) = self.point_positions(body, body.prim.point_in(lo, hi), t);
        let (f, grad) = match self.accel {
            Some(acc) => acc.eval_grad_exact(self.sdf, q_bed),
            None => self.sdf.eval_grad(q_bed),
        };
        let above = q_bed[2] - self.max_printed_z;
        let (mut v, mut grad) = if above > f {
            (above, [0.0, 0.0, 1.0])
        } else {
            (f, grad)
        };
        if let Some(bvh) = self.beads
            && let Some((bv, bg)) = bvh.eval_grad(q_bed, v)
        {
            v = bv;
            grad = bg;
        }
        let (v, grad, rides) = apply_band(v, grad, plane, q, q_bed);
        (v, grad, rides, q_bed, nozzle)
    }

    pub(super) fn eval_scalar(
        &self,
        body: &Body,
        u: V3,
        t: f64,
        plane: Option<TipPlane>,
    ) -> (f64, V3, V3) {
        let (q, q_bed, nozzle) = self.point_positions(body, u, t);
        let f = match self.accel {
            Some(acc) => acc.eval_point_exact(self.sdf, q_bed),
            None => self.sdf.eval(q_bed),
        };
        let mut v = f.max(q_bed[2] - self.max_printed_z);
        if let Some(bvh) = self.beads
            && let Some((bv, _)) = bvh.eval_grad(q_bed, v)
        {
            v = bv;
        }
        if let Some(p) = plane {
            let (under, _, _) = p.point_band(q, q_bed);
            if under > v {
                v = under;
            }
        }
        (v, q_bed, nozzle)
    }

    pub(super) fn measure_beads(
        &self,
        bvh: &BeadBvh,
        active_local: Option<(f64, &[DepositedBead])>,
        body: &Body,
        lo: V3,
        hi: V3,
        t: f64,
        plane: Option<TipPlane>,
        design_certified: f64,
    ) -> Option<Witness> {
        let (q, qb, nozzle) = self.point_positions(body, body.prim.point_in(lo, hi), t);
        let cap = if let Some((out_lb, _)) = active_local {
            design_certified.min(out_lb)
        } else {
            design_certified
        };
        let bead_hit = if let Some((_, near)) = active_local {
            let mut best_b = cap;
            let mut best_g = [0.0; 3];
            let mut hit = false;
            for b in near {
                let (bv, bg) = b.eval_grad(qb);
                if bv < best_b {
                    best_b = bv;
                    best_g = bg;
                    hit = true;
                }
            }
            hit.then_some((best_b, best_g))
        } else {
            bvh.eval_grad(qb, cap)
        };
        let (v, grad) = bead_hit?;
        let (v, grad, rides) = apply_band(v, grad, plane, q, qb);
        Some((v, grad, rides, qb, nozzle))
    }
}

impl TipPlane {
    pub(super) fn cell_band(self, c: V3, h: V3, lo_bed: V3, hi_bed: V3) -> f64 {
        let highest: f64 = match self {
            TipPlane::Riding(n) => (0..3).map(|a| n[a] * c[a] + n[a].abs() * h[a]).sum(),
            TipPlane::Fixed { normal: n, anchor } => (0..3)
                .map(|a| {
                    let extreme = if n[a] >= 0.0 { hi_bed[a] } else { lo_bed[a] };
                    n[a] * (extreme - anchor[a])
                })
                .sum(),
        };
        SURFACE_BAND_MM - highest
    }

    fn point_band(self, q: V3, q_bed: V3) -> (f64, V3, bool) {
        match self {
            TipPlane::Riding(n) => (
                SURFACE_BAND_MM - (n[0] * q[0] + n[1] * q[1] + n[2] * q[2]),
                n,
                false,
            ),
            TipPlane::Fixed { normal: n, anchor } => (
                SURFACE_BAND_MM
                    - (n[0] * (q_bed[0] - anchor[0])
                        + n[1] * (q_bed[1] - anchor[1])
                        + n[2] * (q_bed[2] - anchor[2])),
                n,
                true,
            ),
        }
    }
}

fn apply_band(v: f64, grad: V3, plane: Option<TipPlane>, q: V3, q_bed: V3) -> (f64, V3, bool) {
    // A riding band makes the value independent of progress along the move.
    if let Some(p) = plane {
        let (under, n, fixed) = p.point_band(q, q_bed);
        if under > v {
            return (under, [-n[0], -n[1], -n[2]], fixed);
        }
    }
    (v, grad, true)
}

pub(super) fn bound_with_beads(
    beads: Option<&BeadBvh>,
    active_local: Option<(f64, &[DepositedBead])>,
    lo: V3,
    hi: V3,
    mut bound: f64,
    surface_floor: Option<f64>,
    prune_at: f64,
) -> f64 {
    if bound >= prune_at
        && let Some(bvh) = beads
    {
        if let Some((out_lb, near)) = active_local {
            bound = bound.min(out_lb);
            if bound >= prune_at {
                for b in near {
                    bound = bound.min(b.lower_bound_box(lo, hi));
                    if bound < prune_at {
                        break;
                    }
                }
            }
        } else {
            bound = bvh.lower_bound_box(lo, hi, bound, prune_at, prune_at);
        }
        if let Some(sf) = surface_floor {
            bound = bound.max(sf);
        }
    }
    bound
}

impl Prim {
    // A point inside the cell toward decreasing field value, when one can be found.
    pub(super) fn extreme_point(self, lo: V3, hi: V3, g: V3) -> Option<V3> {
        match self {
            Prim::Block { lo: blo, hi: bhi } => Some([
                (if g[0] > 0.0 { lo[0] } else { hi[0] }).clamp(blo[0], bhi[0]),
                (if g[1] > 0.0 { lo[1] } else { hi[1] }).clamp(blo[1], bhi[1]),
                (if g[2] > 0.0 { lo[2] } else { hi[2] }).clamp(blo[2], bhi[2]),
            ]),
            Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } => {
                let z_ext = (if g[2] > 0.0 { lo[2] } else { hi[2] }).clamp(z0, z1);
                let r_ext = (Prim::radius_at(z0, z1, r0, r1, z_ext) * (1.0 - 1e-9)).max(0.0);
                let g_xy = g[0].hypot(g[1]);
                let (x_ext, y_ext) = if g_xy > 1e-12 {
                    (
                        (cx - r_ext * (g[0] / g_xy)).clamp(lo[0], hi[0]),
                        (cy - r_ext * (g[1] / g_xy)).clamp(lo[1], hi[1]),
                    )
                } else {
                    (cx.clamp(lo[0], hi[0]), cy.clamp(lo[1], hi[1]))
                };
                ((x_ext - cx).hypot(y_ext - cy) <= r_ext).then_some([x_ext, y_ext, z_ext])
            }
        }
    }
}
