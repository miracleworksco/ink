//! Bridge proofs: locate bearings on either side of an unsupported span.

use super::BridgeQuery;
use super::implies::MapP;
use super::shifts::{box_corners, candidate_shifts, clamp_vec_norm, eval_points_vec};
use super::support::Support;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_point};
use ink_core::interval::{I, add_o, div_o, mul_o, norm, sub_o};
use ink_core::sign::inside;
use ink_core::tape::Tape;

impl Support<'_> {
    pub(super) fn prove_bridge(&self, bq: &BridgeQuery, h_hi: f64) -> Option<bool> {
        let Self { ctx, b, delta, .. } = *self;
        let [l_iv, w_iv] = bq.size_bounds(ctx, b);
        if !(l_iv.lo > 0.0 && l_iv.hi.is_finite() && w_iv.lo > 0.0 && w_iv.hi.is_finite()) {
            return None;
        }
        let l_lo = l_iv.lo;
        let w_hi = w_iv.hi;
        for (dir, dir_err) in bq.directions(ctx, b).flatten() {
            let reach = add_o(I::point(l_lo), I::point(w_hi)).hi;
            let dir_drift = mul_o(I::point(reach), I::point(dir_err)).hi;
            let delta_eff = sub_o(I::point(delta), I::point(dir_drift)).lo;
            if !(delta_eff >= 0.0) {
                continue;
            }
            if let Some(exact) = (Self { delta: delta_eff, ..*self }).prove_bridge_along(dir, l_lo, w_hi, h_hi, dir_drift == 0.0) {
                return Some(exact);
            }
        }
        None
    }
}

pub(super) fn locate_bearings(
    f: &Tape,
    ctx: &Ctx,
    c: V3,
    dir: V3,
    u_min_start: f64,
    u_max_start: f64,
    l_lo: f64,
    w_hi: f64,
    bed_lo: f64,
    h_hi: f64,
    delta: f64,
) -> Option<(f64, f64)> {
    let col_ok = |u: f64| -> bool {
        let px = c[0] + u * dir[0];
        let py = c[1] + u * dir[1];
        let drop = (c[2] - bed_lo).clamp(0.0, h_hi);
        for frac in [0.13, 0.37, 0.63, 0.87, 0.99] {
            let z = c[2] - drop * frac;
            if z > bed_lo && !inside(eval_point(f, ctx, [px, py, z])) {
                return false;
            }
        }
        true
    };
    let max_reach = l_lo + w_hi + 2.0 * delta;
    let max_steps = 4096usize;
    let base_step = (0.125 * w_hi).min(0.05 * max_reach).max(1e-6 * max_reach);
    let step = base_step.max(max_reach / max_steps as f64);
    let steps = (max_reach / step).ceil().min(max_steps as f64) as usize;
    let find_side = |sign: f64, start: f64| -> Option<f64> {
        let bisect_edge = |mut in_u: f64, mut out_u: f64| -> f64 {
            for _ in 0..24 {
                let m = 0.5 * (in_u + out_u);
                if col_ok(m) {
                    in_u = m;
                } else {
                    out_u = m;
                }
            }
            in_u
        };
        let edge_in = |rs: f64| {
            let prev = rs - sign * step;
            let lo = if (prev - start) * sign < 0.0 { start } else { prev };
            if col_ok(lo) { lo } else { bisect_edge(rs, lo) }
        };
        let min_w = (w_hi - 2.0 * delta).max(0.0);
        let mut run_start: Option<f64> = None;
        let mut prev_u = start;
        for i in 0..=steps {
            if crate::stop::reached() {
                return None;
            }
            let u = start + sign * (i as f64) * step;
            let past_reach = (u - start).abs() > max_reach;
            if !past_reach && col_ok(u) {
                let rs = *run_start.get_or_insert(u);
                if (u - rs).abs() >= w_hi {
                    return Some(edge_in(rs));
                }
            } else if let Some(rs) = run_start.take()
                && (prev_u - rs).abs() + 2.0 * step >= min_w
            {
                let inner = edge_in(rs);
                let outer = bisect_edge(prev_u, u);
                if (outer - inner).abs() >= min_w {
                    return Some(inner);
                }
            }
            if past_reach {
                break;
            }
            prev_u = u;
        }
        None
    };
    let mut u_minus = find_side(-1.0, u_min_start)?;
    let mut u_plus = find_side(1.0, u_max_start)?;
    let span = sub_o(I::point(u_plus), I::point(u_minus)).hi;
    if span > l_lo {
        let excess = span - l_lo;
        if excess > 2.0 * delta {
            return None;
        }
        let scale = u_plus.abs().max(u_minus.abs()).max(l_lo);
        let pull = 0.5 * excess + 4.0 * f64::EPSILON * scale;
        if pull <= delta {
            u_minus += pull;
            u_plus -= pull;
        }
    }
    (sub_o(I::point(u_plus), I::point(u_minus)).hi <= l_lo).then_some((u_minus, u_plus))
}

pub(super) fn bearing_shifts(inward_dir: V3, side_inward: Option<V3>, delta: f64) -> Vec<V3> {
    let mut out = Vec::with_capacity(12);
    if !(delta > 0.0) {
        return out;
    }
    let mut push = |v: V3| {
        if let Some(c) = clamp_vec_norm(v, delta)
            && !out.contains(&c)
        {
            out.push(c);
        }
    };
    let s = side_inward.unwrap_or([0.0; 3]);
    let d5 = [0.5 * delta * inward_dir[0], 0.5 * delta * inward_dir[1], 0.0];
    let d9 = [0.9 * delta * inward_dir[0], 0.9 * delta * inward_dir[1], 0.0];
    let s3 = [0.3 * delta * s[0], 0.3 * delta * s[1], 0.0];
    for dz in [0.0, -0.75 * delta, 0.75 * delta] {
        push([d5[0], d5[1], dz]);
        push([d9[0], d9[1], dz]);
        if side_inward.is_some() {
            push([d5[0] + s3[0], d5[1] + s3[1], dz]);
            push([s3[0], s3[1], dz]);
        }
    }
    out
}

impl Support<'_> {
    pub(super) fn prove_bridge_along(&self, dir: V3, l_lo: f64, w_hi: f64, h_hi: f64, exact_dir: bool) -> Option<bool> {
        let Self { f_b, f, ctx, b, bed_lo, delta } = *self;
        let c: V3 = std::array::from_fn(|k| b[k].mid());
        let mut probe = c;
        if !inside(eval_point(f_b, ctx, probe)) {
            let corners = box_corners(b);
            let vals = eval_points_vec(f_b, ctx, &corners);
            if let Some((&pt, _)) = corners.iter().zip(vals).find(|&(_, v)| inside(v)) {
                probe = pt;
            } else if let Some(v) = candidate_shifts(f_b, ctx, b, delta).into_iter().next() {
                probe = [c[0] + v[0], c[1] + v[1], c[2] + v[2]];
            }
        }

        if let Some(axis) = if dir[1] == 0.0 && dir[0].abs() == 1.0 {
            Some(0usize)
        } else if dir[0] == 0.0 && dir[1].abs() == 1.0 {
            Some(1usize)
        } else {
            None
        } {
            let sign = dir[axis];
            let u_lo = (b[axis].lo - probe[axis]) * sign;
            let u_hi = (b[axis].hi - probe[axis]) * sign;
            let (u_min, u_max) = (u_lo.min(u_hi), u_lo.max(u_hi));
            let (u_minus, u_plus) = locate_bearings(f, ctx, probe, dir, u_min, u_max, l_lo, w_hi, bed_lo, h_hi, delta)?;
            let p_minus = probe[axis] + u_minus * sign;
            let p_plus = probe[axis] + u_plus * sign;
            let (a_lo, a_hi) = if p_minus <= p_plus { (p_minus.min(b[axis].lo), p_plus.max(b[axis].hi)) } else { (p_plus.min(b[axis].lo), p_minus.max(b[axis].hi)) };
            if !(sub_o(I::point(a_hi), I::point(a_lo)).hi <= l_lo) {
                return None;
            }
            let mut along = [0.0; 3];
            along[axis] = 1.0;
            return self.bridge_row(BridgeLine { axis: Some(axis), along, side_inward: None }, b[axis], I::new(a_lo, a_hi), w_hi, h_hi, exact_dir);
        }

        let (ex, ey) = (dir[0], dir[1]);
        let u_p_iv = add_o(mul_o(b[0], I::point(ex)), mul_o(b[1], I::point(ey)));
        let probe_u = probe[0] * ex + probe[1] * ey;
        let du_lo = u_p_iv.lo - probe_u;
        let du_hi = u_p_iv.hi - probe_u;
        let (u_minus_rel, u_plus_rel) = locate_bearings(f, ctx, probe, dir, du_lo, du_hi, l_lo, w_hi, bed_lo, h_hi, delta)?;
        let mut u_minus_abs = (probe_u + u_minus_rel).min(u_p_iv.lo);
        let mut u_plus_abs = (probe_u + u_plus_rel).max(u_p_iv.hi);
        let dir_len_hi = norm(dir);
        let dir_len_lo = ink_core::interval::un(ink_core::graph::UnOp::Sqrt, add_o(mul_o(I::point(ex), I::point(ex)), mul_o(I::point(ey), I::point(ey)))).lo;
        if !(dir_len_lo > 0.0 && dir_len_hi.is_finite()) {
            return None;
        }
        let span_phys = mul_o(sub_o(I::point(u_plus_abs), I::point(u_minus_abs)), I::point(dir_len_hi)).hi;
        if span_phys > l_lo {
            let excess = span_phys - l_lo;
            if excess > 2.0 * delta {
                return None;
            }
            let scale = u_plus_abs.abs().max(u_minus_abs.abs()).max(l_lo);
            let pull = 0.5 * excess / dir_len_lo + 4.0 * f64::EPSILON * scale;
            if pull <= delta {
                u_minus_abs = (u_minus_abs + pull).min(u_p_iv.lo);
                u_plus_abs = (u_plus_abs - pull).max(u_p_iv.hi);
            }
        }
        if !(mul_o(sub_o(I::point(u_plus_abs), I::point(u_minus_abs)), I::point(dir_len_hi)).hi <= l_lo) {
            return None;
        }
        let w_step = div_o(I::point(w_hi), I::point(dir_len_lo)).hi;
        let side_inward = {
            let nx = -dir[1];
            let ny = dir[0];
            let probes = [c, [c[0], c[1], c[2] - 0.5 * delta], [c[0], c[1], c[2] + 0.5 * delta]];
            eval_grads(f_b, ctx, &probes).into_iter().find_map(|g| {
                let dot = g[1] * nx + g[2] * ny;
                if dot > 1e-12 {
                    Some([-nx, -ny, 0.0])
                } else if dot < -1e-12 {
                    Some([nx, ny, 0.0])
                } else {
                    None
                }
            })
        };
        self.bridge_row(BridgeLine { axis: None, along: dir, side_inward }, u_p_iv, I::new(u_minus_abs, u_plus_abs), w_step, h_hi, exact_dir)
    }

    fn bridge_row(&self, line: BridgeLine, start: I, roof: I, width: f64, height: f64, exact_dir: bool) -> Option<bool> {
        let delta = self.delta;
        let forward = line.along;
        let backward = [0.0 - forward[0], 0.0 - forward[1], 0.0];
        let side_shifts: Vec<V3> = line.side_inward.into_iter().filter_map(|s| clamp_vec_norm([0.5 * delta * s[0], 0.5 * delta * s[1], 0.0], delta)).collect();
        let row_exact = if let Some(r) = self.cond_within_support_flat(line.map(roof), &side_shifts, true) {
            r == 0.0
        } else {
            let dl = sub_o(I::point(start.hi), I::point(roof.lo)).hi.max(0.0);
            let dr = sub_o(I::point(roof.hi), I::point(start.lo)).hi.max(0.0);
            let left = self.prove_segment(backward, 0.0, dl, true, 0, &mut 16)?;
            let right = self.prove_segment(forward, 0.0, dr, true, 0, &mut 16)?;
            left && right
        };
        let left = I::new(sub_o(I::point(roof.lo), I::point(width)).lo, roof.lo);
        let right = I::new(roof.hi, add_o(I::point(roof.hi), I::point(width)).hi);
        let left_exact = self.bearing(line, left, backward, height, 0)?;
        let right_exact = self.bearing(line, right, forward, height, 0)?;
        Some(exact_dir && row_exact && left_exact && right_exact)
    }

    fn bearing(&self, line: BridgeLine, width: I, inward: V3, height: f64, depth: u32) -> Option<bool> {
        let map = line.map(width).with_fixed(2, I::point(0.0));
        let mut shifts = bearing_shifts(inward, line.side_inward, self.delta);
        if line.axis.is_some() && depth > 0 {
            for v in bearing_shifts(inward.map(|x| 0.0 - x), None, self.delta) {
                if !shifts.contains(&v) {
                    shifts.push(v);
                }
            }
        }
        if let Some(r) = self.cond_vertical_column(map, height, &shifts) {
            return Some(r == 0.0);
        }

        if line.axis.is_none() {
            let mut top = map.image(self.b);
            top[2] = self.b[2];
            if let Some(exact) = (Self { b: top, ..*self }).prove_segment([0.0, 0.0, -1.0], 0.0, height, false, 0, &mut 16) {
                return Some(exact);
            }
        }

        let mid = 0.5 * (width.lo + width.hi);
        if line.axis.is_some() {
            if depth >= 2 || !(width.lo < mid && mid < width.hi) {
                return None;
            }
        } else if depth >= 4 {
            return None;
        }
        let left = self.bearing(line, I::new(width.lo, mid), inward, height, depth + 1)?;
        let right = self.bearing(line, I::new(mid, width.hi), inward, height, depth + 1)?;
        Some(left && right)
    }
}

#[derive(Clone, Copy)]
pub(super) struct BridgeLine {
    pub(super) axis: Option<usize>,
    pub(super) along: V3,
    pub(super) side_inward: Option<V3>,
}

impl BridgeLine {
    fn map(self, u: I) -> MapP {
        if let Some(axis) = self.axis {
            MapP::sweep([0.0; 3], 0.0, 0.0).with_fixed(axis, u)
        } else {
            MapP { proj: Some([self.along[0], self.along[1]]), ..MapP::sweep(self.along, u.lo, u.hi) }
        }
    }
}
