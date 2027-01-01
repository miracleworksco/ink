//! Stationary fastener exempt zones and helical rotational hulls for swept proofs.

use super::PAD_MM;
use super::body::Work;
use super::geom::padded;
use super::pair::Pair;
use crate::fastener::{AutoFastenerZone, mat_mul_t_vec};
use crate::rigid::{IntervalRigid, RigidTransform};
use crate::types::Aabb;
use ink_core::eval::eval_interval_clamped_while;
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{self, I};
use ink_core::tape::{Op, Tape};

/// The automatic zone where a pair may overlap, as granted: its base world pose, an optional
/// local frame relative to that pose (kept separate so large world translations cancel before
/// adding it), and the zone itself.
pub(super) struct ExemptZone {
    pub(super) pose: RigidTransform,
    pub(super) local: Option<RigidTransform>,
    pub(super) zone: AutoFastenerZone,
}

/// A region fixed in place where this pair may overlap: an automatic fastener zone (thread
/// engagement, bearing seat) in its anchor's frame, held at the anchor's starting pose. Only
/// built for motion along the fastener's own axis, which leaves the zone where it was.
pub(super) struct StationaryZone {
    /// The anchor's starting pose in the search frame.
    pub(super) anchor: IntervalRigid,
    pub(super) zone: AutoFastenerZone,
}

impl StationaryZone {
    /// Outward-rounded enclosure of the zone's field over the search-frame box `x` (negative inside).
    pub(super) fn eval_box(&self, x: &Aabb) -> I {
        self.zone.eval_local_box(&padded(self.anchor.inv_apply_box(&x.to_intervals())))
    }
}

/// Rotational hull of a mover turning on a helix about one of its own local axes: at every
/// travel the mover lies inside its solid of revolution about the helix axis, shifted along
/// it by the travel, whatever the turn. Proving a cell clear of that is proving it clear at
/// every angle at once, which a box enclosure of the rotation cannot do once the turn per
/// cell is more than the gap over the radius (a fine-pitch screw leaving its thread).
pub(super) struct HelixHull {
    /// The helix axis in the search frame.
    origin: [I; 3],
    axis: [I; 3],
    /// The mover's local axis the helix runs along (`sign` gives its direction).
    k: usize,
    sign: f64,
    /// The helix origin in the mover's frame at the start of the segment.
    origin_local: [I; 3],
    /// Bound on how far the helix axis is off local axis `k` (radians).
    tilt: f64,
    /// Instruction indices in `mover.shape.tape` computing `u_i^2 + u_j^2` (squared distance to
    /// local axis `k`), enabling a 1-evaluation clamped-radius hull proof before falling back to
    /// angular arc subdivision.
    rad2_ops: Vec<usize>,
    /// Upper bound on radial offset of `origin_local` from the local axis `k`.
    origin_radial_off: f64,
}

/// Coarsest and finest arcs the hull's circle is covered by.
const HULL_ARCS: usize = 8;
const HULL_MAX_SPLITS: u32 = 5;
/// Largest tilt between the helix axis and the mover's local axis the hull is built for.
const HULL_MAX_TILT: f64 = 1e-6;

/// Find instruction indices in `tape` that compute `v_i^2 + v_j^2` (for perpendicular local axes).
fn find_rad2_ops(tape: &Tape, i: usize, j: usize) -> Vec<usize> {
    let vars = [Var::X, Var::Y, Var::Z];
    let (vi, vj) = (vars[i], vars[j]);
    let axis_var = |idx: u32| -> Option<Var> {
        let ins = tape.ssa.get(idx as usize)?;
        match ins.op {
            Op::Var(v) if v == vi || v == vj => Some(v),
            Op::Un(UnOp::Neg) => match tape.ssa.get(ins.a as usize)?.op {
                Op::Var(v) if v == vi || v == vj => Some(v),
                _ => None,
            },
            _ => None,
        }
    };
    let squared_axis = |idx: u32| -> Option<Var> {
        let ins = tape.ssa.get(idx as usize)?;
        match ins.op {
            Op::Un(UnOp::Square) => axis_var(ins.a),
            Op::Bin(BinOp::Mul) if ins.a == ins.b => axis_var(ins.a),
            _ => None,
        }
    };
    let mut out = Vec::new();
    for (idx, ins) in tape.ssa.iter().enumerate() {
        if matches!(ins.op, Op::Bin(BinOp::Add))
            && let (Some(va), Some(vb)) = (squared_axis(ins.a), squared_axis(ins.b))
            && va != vb
        {
            out.push(idx);
        }
    }
    out
}

impl HelixHull {
    /// `None` unless the helix runs along one of the mover's local axes (to `HULL_MAX_TILT`).
    pub(super) fn new(base: &IntervalRigid, origin: [I; 3], axis: [I; 3], mover_tape: &Tape) -> Option<Self> {
        // u = R^T (w - t): the helix axis and origin in the mover's frame.
        let axis_local = mat_mul_t_vec(&base.r, &axis);
        let k = (0..3).max_by(|&a, &b| axis_local[a].mid().abs().total_cmp(&axis_local[b].mid().abs()))?;
        let sign = if axis_local[k].mid() < 0.0 { -1.0 } else { 1.0 };
        let tilt = (0..3).filter(|&m| m != k).map(|m| interval::mag(axis_local[m])).fold(0.0, f64::max);
        if !(tilt <= HULL_MAX_TILT) || !(interval::mag(axis_local[k]) > 0.5) {
            return None;
        }
        let origin_local = mat_mul_t_vec(&base.r, &std::array::from_fn(|c| interval::sub_o(origin[c], base.t[c])));
        if !origin_local.iter().all(|v| v.is_finite()) {
            return None;
        }
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        let oi = interval::mag(origin_local[i]);
        let oj = interval::mag(origin_local[j]);
        let origin_radial_off = interval::sqrt_up(interval::add_up(interval::mul_up(oi, oi), interval::mul_up(oj, oj)));
        let rad2_ops = if origin_radial_off <= 1e-3 { find_rad2_ops(mover_tape, i, j) } else { Vec::new() };
        Some(Self { origin, axis, k, sign, origin_local, tilt, rad2_ops, origin_radial_off })
    }
}

impl Pair<'_> {
    /// Is the search-frame box `x` proven clear of the mover's rotational hull over the travel `s`?
    /// The box, shifted back along the axis by the travel, is a range of radius and height
    /// about the axis; its circle is covered by arcs in the mover's frame, split where the
    /// mover is not proven absent, down to `HULL_ARCS << HULL_MAX_SPLITS` arcs. Also returns
    /// the mover's lower bound on the first arc that failed (or the least on all), a measure
    /// for ranking splits only. `None` without a hull.
    pub(super) fn hull_bound(&self, s: I, x: &Aabb, work: &mut Work) -> Option<(bool, f64)> {
        let h = self.hull.as_ref()?;
        let y: [I; 3] = std::array::from_fn(|c| interval::sub_o(I::new(x.lo[c], x.hi[c]), interval::mul_o(s, h.axis[c])));
        let d: [I; 3] = std::array::from_fn(|c| interval::sub_o(y[c], h.origin[c]));
        let along = (0..3).fold(I::point(0.0), |acc, c| interval::add_o(acc, interval::mul_o(d[c], h.axis[c])));
        let r2 = (0..3).fold(I::point(0.0), |acc, c| {
            let perp = interval::sub_o(d[c], interval::mul_o(along, h.axis[c]));
            interval::add_o(acc, interval::un(UnOp::Square, perp))
        });
        let r = interval::un(UnOp::Sqrt, r2);
        if !(r.is_finite() && along.is_finite()) {
            return Some((false, f64::NEG_INFINITY));
        }
        // The true circle is tilted from the local one by at most ~`tilt` (radians).
        let pad = interval::add_up(interval::mul_up(2.0 * h.tilt, interval::add_up(interval::mag(along), 2.0 * r.hi)), PAD_MM);
        let (i, j) = ((h.k + 1) % 3, (h.k + 2) % 3);
        let mut height = interval::add_o(h.origin_local[h.k], interval::mul_o(I::point(h.sign), along));
        height = I::new(height.lo - pad, height.hi + pad);
        // Fast 1-evaluation clamped-radius hull proof: every point on the solid of revolution
        // lies in `[-r_out, r_out]^2 x height` AND satisfies `u_i^2 + u_j^2 in [r_in^2, r_out^2]`.
        // Clamping all `u_i^2 + u_j^2` ops in `mover.shape.tape` proves axisymmetric regions
        // (shank, threads, outer head) clear in 1 eval instead of 8..256 angular arc boxes.
        if !h.rad2_ops.is_empty() {
            let r_pad = interval::add_up(interval::add_up(pad, h.origin_radial_off), PAD_MM);
            let r_out = interval::add_up(r.hi, r_pad);
            let r_in = interval::sub_o(I::point(r.lo), I::point(r_pad)).lo.max(0.0);
            let r2_lo = interval::mul_dir(r_in, r_in, false);
            let r2_hi = interval::mul_up(r_out, r_out);
            if r_out.is_finite() && r2_hi.is_finite() {
                let r2_clamp = I::new(r2_lo, r2_hi);
                let mut box_local = [I::point(0.0); 3];
                box_local[i] = I::new(-r_out, r_out);
                box_local[j] = I::new(-r_out, r_out);
                box_local[h.k] = height;
                let clamps: Vec<(usize, I)> = h.rad2_ops.iter().map(|&idx| (idx, r2_clamp)).collect();
                work.n_evals += 1;
                if let Ok(Some(v)) = eval_interval_clamped_while(&self.mover.shape.tape, self.mover.ctx, padded(box_local), &clamps, &mut work.slots, || Ok::<(), ()>(()))
                    && v.lo > 0.0
                {
                    return Some((true, v.lo));
                }
            }
        }
        let oi = h.origin_local[i].mid();
        let oj = h.origin_local[j].mid();
        let h_mid = height.mid();
        let eval_pt = |rad: f64, c: f64, s_val: f64, work: &mut Work| -> f64 {
            let mut p = [0.0; 3];
            p[i] = oi + rad * c;
            p[j] = oj + rad * s_val;
            p[h.k] = h_mid;
            work.n_evals += 1;
            self.mover.shape.eval_local(p, self.mover.ctx)
        };
        // Fast 1-point reject & starting-depth estimate: if `(r.lo, 0, h_mid)` is already inside
        // or on the mover, no arc cover can prove `lo > 0`. Otherwise choose the coarsest arc count
        // whose chord sagitta `r.hi * (1 - cos(pi / n))` is small enough to clear `v0`, avoiding
        // wasted coarse passes that are guaranteed to fail and split.
        let v0 = eval_pt(r.lo, 1.0, 0.0, work);
        if v0 <= 0.0 {
            return Some((false, v0));
        }
        let mut start_depth = 0u32;
        if r.hi > 0.0 && v0.is_finite() {
            while start_depth < HULL_MAX_SPLITS {
                let of = (HULL_ARCS << start_depth) as f64;
                let sagitta = r.hi * (1.0 - (std::f64::consts::PI / of).cos());
                if sagitta <= 0.5 * v0 {
                    break;
                }
                start_depth += 1;
            }
        }
        let tau = I::new(std::f64::consts::TAU.next_down(), std::f64::consts::TAU.next_up());
        let angle = |n: usize, of: usize| interval::div_o(interval::mul_o(I::point(n as f64), tau), I::point(of as f64));
        let start_n = HULL_ARCS << start_depth;
        let mut arcs: Vec<(usize, u32)> = (0..start_n).map(|n| (n, start_depth)).collect();
        let mut least = f64::INFINITY;
        while let Some((n, depth)) = arcs.pop() {
            let of = HULL_ARCS << depth;
            let phi = I::new(angle(n, of).lo, angle(n + 1, of).hi);
            let mut local = [I::point(0.0); 3];
            local[i] = interval::add_o(h.origin_local[i], interval::mul_o(r, interval::un(UnOp::Cos, phi)));
            local[j] = interval::add_o(h.origin_local[j], interval::mul_o(r, interval::un(UnOp::Sin, phi)));
            local[i] = I::new(local[i].lo - pad, local[i].hi + pad);
            local[j] = I::new(local[j].lo - pad, local[j].hi + pad);
            local[h.k] = height;
            let lo = self.mover.sign_range(&padded(local), work).0;
            if lo > 0.0 {
                least = least.min(lo);
                continue;
            }
            if depth == HULL_MAX_SPLITS {
                return Some((false, lo));
            }
            // Before splitting this arc, test its midpoint at `r.lo`: if already inside or on the
            // surface, no sub-arc can ever clear `lo > 0`.
            let (s_phi, c_phi) = phi.mid().sin_cos();
            let vm = eval_pt(r.lo, c_phi, s_phi, work);
            if vm <= 0.0 {
                return Some((false, vm));
            }
            arcs.extend([(2 * n, depth + 1), (2 * n + 1, depth + 1)]);
        }
        Some((true, least))
    }
}
