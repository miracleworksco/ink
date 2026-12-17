//! Support proofs for overhangs: every point of a box rests within delta of supported material.

use super::implies::{MapP, implies_inside};
use super::shifts::{box_corners, box_within_support_flat, candidate_shifts, clamp_vec_norm};
use crate::query::proof::signed;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_grads, eval_interval, eval_interval_grad};
use ink_core::interval::{I, add_o, norm, sub_o};
use ink_core::tape::Tape;
use std::sync::Arc;

mod directions;
mod seam;
mod segment;

pub(super) use directions::overhang_directions;

#[derive(Clone, Copy)]
pub(super) struct Support<'a> {
    pub(super) f_b: &'a Arc<Tape>,
    pub(super) f: &'a Arc<Tape>,
    pub(super) ctx: &'a Ctx,
    pub(super) b: [I; 3],
    pub(super) bed_lo: f64,
    pub(super) delta: f64,
}

impl Support<'_> {
    pub(super) fn cond_within_support_flat(&self, map: MapP, extra_shifts: &[V3], allow_candidates: bool) -> Option<f64> {
        let Self { f_b, f, ctx, b, bed_lo, delta: budget } = *self;
        let q_box = map.image(b);
        if let Some(r) = box_within_support_flat(f, ctx, q_box, bed_lo, 0.0, false) {
            return Some(r);
        }
        let g0 = signed(f, ctx, q_box);
        if implies_inside(f_b, &g0, ctx, b, map, None) {
            return Some(0.0);
        }
        if !(budget > 0.0) {
            return None;
        }
        if let Some(r) = box_within_support_flat(f, ctx, q_box, bed_lo, budget, allow_candidates) {
            return Some(r);
        }
        if allow_candidates && let Some(r) = self.cond_seam_split(map, budget) {
            return Some(r);
        }
        let thin_z = q_box[2].hi - q_box[2].lo <= 0.6 * budget;
        let mut shifts: Vec<V3> = Vec::with_capacity(extra_shifts.len() + 6);
        for &v in extra_shifts {
            if !thin_z && v[2] != 0.0 {
                continue;
            }
            if norm(v) <= budget && !shifts.contains(&v) {
                shifts.push(v);
            }
        }
        if thin_z {
            for dz in [-0.95 * budget, 0.95 * budget] {
                if let Some(v) = clamp_vec_norm([0.0, 0.0, dz], budget)
                    && !shifts.contains(&v)
                {
                    shifts.push(v);
                }
            }
            if allow_candidates {
                let g = eval_grad(f_b, ctx, b.map(|x| x.mid()));
                add_inward_shifts(&mut shifts, -g[1], -g[2], budget);
            }
        }
        if allow_candidates && shifts.len() < 6 {
            for v in candidate_shifts(f, ctx, q_box, budget).into_iter().take(3) {
                if norm(v) <= budget && !shifts.contains(&v) {
                    shifts.push(v);
                }
            }
        }
        let box_inside = |v| eval_interval(f, ctx, map.shifted(v).image(b), None).all_inside();
        let conditional = |v| {
            let shifted = map.shifted(v);
            implies_inside(f_b, &signed(f, ctx, shifted.image(b)), ctx, b, shifted, None)
        };
        for v in shifts {
            if box_inside(v) {
                return Some(tighten_shift(v, box_inside));
            }
            if conditional(v) {
                return Some(tighten_shift(v, conditional));
            }
        }
        None
    }
}

fn add_inward_shifts(shifts: &mut Vec<V3>, x: f64, y: f64, budget: f64) {
    let len = x.hypot(y);
    if len > 1e-12 && len.is_finite() {
        let (dx, dy) = (x / len * 0.6 * budget, y / len * 0.6 * budget);
        for dz in [0.0, -0.6 * budget, 0.6 * budget] {
            if let Some(v) = clamp_vec_norm([dx, dy, dz], budget)
                && !shifts.contains(&v)
            {
                shifts.push(v);
            }
        }
    }
}

fn tighten_shift(mut v: V3, inside: impl Fn(V3) -> bool) -> f64 {
    for _ in 0..3 {
        let half = v.map(|x| 0.5 * x);
        if !inside(half) {
            break;
        }
        v = half;
    }
    norm(v)
}

fn cover_z(z: I, budget: f64, floor: f64, end_candidates: bool, check: impl Fn(I, bool) -> Option<f64>) -> Option<f64> {
    check(I::point(z.hi), end_candidates)?;
    check(I::point(z.lo), end_candidates)?;
    bisect_z(z, budget, floor, &mut 80, &check)
}

fn bisect_z(z_iv: I, budget: f64, stop_dz: f64, nodes: &mut usize, check: &impl Fn(I, bool) -> Option<f64>) -> Option<f64> {
    if crate::stop::reached() {
        return None;
    }
    *nodes = nodes.checked_sub(1)?;
    let dz = z_iv.hi - z_iv.lo;
    let is_leaf = !(dz > 0.6 * budget);
    if let Some(r) = check(z_iv, is_leaf) {
        return Some(r);
    }
    if *nodes < 2 || !(dz > stop_dz) {
        return None;
    }
    let mid_z = z_iv.mid();
    if !(z_iv.lo < mid_z && mid_z < z_iv.hi) {
        return None;
    }
    let r1 = bisect_z(I::new(z_iv.lo, mid_z), budget, stop_dz, nodes, check)?;
    let r2 = bisect_z(I::new(mid_z, z_iv.hi), budget, stop_dz, nodes, check)?;
    Some(r1.max(r2))
}

impl Support<'_> {
    /// `(sx, sy)` less each corner's sideways unit gradient of f_b: a way into the material.
    fn inward(&self, (mut sx, mut sy): (f64, f64)) -> (f64, f64) {
        for g in eval_grads(self.f_b, self.ctx, &box_corners(self.b)) {
            let gn = g[1].hypot(g[2]);
            if gn > 1e-12 && gn.is_finite() {
                sx -= g[1] / gn;
                sy -= g[2] / gn;
            }
        }
        (sx, sy)
    }

    fn cond_within_support(&self, map: MapP, extra_shifts: &[V3]) -> Option<f64> {
        let Self { b, delta: budget, .. } = *self;
        if let Some(r) = self.cond_within_support_flat(map, extra_shifts, true) {
            return Some(r);
        }
        let q_box = map.image(b);
        let dz = q_box[2].hi - q_box[2].lo;
        if !(budget > 0.0 && dz > 0.5 * budget) {
            return None;
        }
        let mut local_shifts: Vec<V3> = extra_shifts.to_vec();
        if local_shifts.is_empty() && budget > 0.0 {
            let (sx, sy) = self.inward((0.0, 0.0));
            add_inward_shifts(&mut local_shifts, sx, sy, budget);
        }
        cover_z(q_box[2], budget, 0.4 * budget, false, |z, candidates| self.cond_within_support_flat(map.with_fixed(2, z), &local_shifts, candidates))
    }

    pub(super) fn cond_vertical_column(&self, base_map: MapP, h_hi: f64, extra_shifts: &[V3]) -> Option<f64> {
        let Self { f_b, f, ctx, b, bed_lo, delta: budget } = *self;
        let raw_lo = sub_o(I::point(b[2].lo), I::point(h_hi)).lo;
        if raw_lo < bed_lo && budget > 0.0 {
            if b[2].hi <= bed_lo {
                return Some(0.0);
            }
            let z_exact = I::new(bed_lo, b[2].hi);
            let m_exact = base_map.with_fixed(2, z_exact);
            let g_exact = signed(f, ctx, m_exact.image(b));
            if implies_inside(f_b, &g_exact, ctx, b, m_exact, Some(bed_lo)) {
                return Some(0.0);
            }
        }
        // Points with q_z <= bed_lo + budget are already within budget of the bed.
        let bed_tol = add_o(I::point(bed_lo), I::point(budget)).lo;
        let clipped_bed = raw_lo < bed_tol;
        let z_lo_col = raw_lo.max(bed_tol);
        let floor_r = if clipped_bed { budget } else { 0.0 };
        if b[2].hi <= z_lo_col {
            return Some(floor_r);
        }
        let z_full = I::new(z_lo_col, b[2].hi);
        if let Some(r) = self.cond_within_support(base_map.with_fixed(2, z_full), extra_shifts) {
            return Some(r.max(floor_r));
        }
        let dz = sub_o(I::point(b[2].hi), I::point(b[2].lo)).hi;
        if !(dz > 0.0) {
            return None;
        }
        let s_drop = dz.min(h_hi);
        let z_top_lo = sub_o(I::point(b[2].lo), I::point(s_drop)).lo.max(bed_tol);
        let z_top = I::new(z_top_lo, b[2].hi.max(z_top_lo));
        let mut top_s0 = base_map;
        top_s0.tracked[2] = true;
        top_s0.dir[2] = 0.0;
        let check_top_shift = |v: V3| -> Option<f64> {
            if !(norm(v) <= budget) {
                return None;
            }
            let m0 = top_s0.shifted(v);
            let mut q_top = m0.image(b);
            q_top[2] = add_o(z_top, I::point(v[2]));
            if q_top[2].lo < bed_lo {
                q_top[2] = I::new(bed_lo, q_top[2].hi.max(bed_lo));
            }
            let g_top = signed(f, ctx, q_top);
            // dg_top / dz >= 0 on q_top, so descending -s only decreases g_top.
            let grad_top = eval_interval_grad(&g_top, ctx, q_top);
            if !(grad_top.d[2].lo >= 0.0 && grad_top.d[2].hi.is_finite()) {
                return None;
            }
            implies_inside(f_b, &g_top, ctx, b, m0, None).then(|| norm(v))
        };
        let r_top = check_top_shift([0.0; 3]).or_else(|| extra_shifts.iter().copied().find_map(check_top_shift))?;
        if s_drop >= h_hi || b[2].lo <= z_lo_col {
            return Some(r_top.max(floor_r));
        }
        let z_bot = I::new(z_lo_col, b[2].lo);
        let r_bot = self.cond_within_support(base_map.with_fixed(2, z_bot), extra_shifts)?;
        Some(r_top.max(r_bot).max(floor_r))
    }
}

fn box_within_support(f: &Tape, ctx: &Ctx, q: [I; 3], bed_lo: f64, budget: f64) -> Option<f64> {
    if let Some(r) = box_within_support_flat(f, ctx, q, bed_lo, budget, true) {
        return Some(r);
    }
    let dz = q[2].hi - q[2].lo;
    if !(budget > 0.0 && dz > 0.5 * budget) {
        return None;
    }
    cover_z(q[2], budget, 0.5 * budget, true, |z, candidates| {
        let mut sub = q;
        sub[2] = z;
        box_within_support_flat(f, ctx, sub, bed_lo, budget, candidates)
    })
}
