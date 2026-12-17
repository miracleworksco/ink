//! Box shifts, sweeps and support-envelope geometry shared by the PASS and FAIL proofs.

use crate::query::cover::far;
use crate::query::proof::grow_box;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval, eval_points};
use ink_core::interval::{G, I, add_o, div_o, mul_o, norm, sub_o};
use ink_core::sign::inside;
use ink_core::tape::Tape;

pub(super) fn shift_box(b: [I; 3], v: V3) -> [I; 3] {
    std::array::from_fn(|k| add_o(b[k], I::point(v[k])))
}

pub(super) fn sweep_box(b: [I; 3], d: V3, s: I, v: V3) -> [I; 3] {
    std::array::from_fn(|k| add_o(add_o(b[k], mul_o(s, I::point(d[k]))), I::point(v[k])))
}

pub(super) fn raise_floor(mut b: [I; 3], floor: f64) -> [I; 3] {
    if b[2].lo < floor {
        b[2] = I::new(floor, b[2].hi.max(floor));
    }
    b
}

pub(super) fn hull_box(a: [I; 3], b: [I; 3]) -> [I; 3] {
    std::array::from_fn(|k| I::new(a[k].lo.min(b[k].lo), a[k].hi.max(b[k].hi)))
}

pub(super) fn support_envelope(b: [I; 3], height: I, slope: I, bridge: Option<[I; 2]>, tol: f64) -> Option<[I; 3]> {
    if !height.hi.is_finite() || !slope.hi.is_finite() {
        return None;
    }
    let mut reach = mul_o(I::point(height.hi.max(0.0)), I::point(slope.hi.max(0.0))).hi;
    if let Some([span, width]) = bridge {
        if !span.hi.is_finite() || !width.hi.is_finite() {
            return None;
        }
        reach = reach.max(add_o(I::point(span.hi.max(0.0)), I::point(width.hi.max(0.0))).hi);
    }
    let pad_xy = (reach + 2.0 * tol).next_up();
    let pad_z = (height.hi.max(0.0) + 2.0 * tol).next_up();
    if !pad_xy.is_finite() || !pad_z.is_finite() {
        return None;
    }
    let mut env = grow_box(b, pad_xy);
    env[2] = I::new((b[2].lo - pad_z).next_down(), (b[2].hi + 2.0 * tol).next_up());
    Some(env)
}

pub(super) fn dot_grad(g: &G, v: V3) -> Option<I> {
    let mut sum = I::point(0.0);
    for k in 0..3 {
        if v[k] != 0.0 {
            if !(g.d[k].lo.is_finite() && g.d[k].hi.is_finite()) {
                return None;
            }
            sum = add_o(sum, mul_o(g.d[k], I::point(v[k])));
        }
    }
    (sum.lo.is_finite() && sum.hi.is_finite()).then_some(sum)
}

fn norm_hi(v: V3) -> f64 {
    let mut max_abs = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if max_abs == 0.0 {
        return 0.0;
    }
    if !max_abs.is_finite() {
        return f64::INFINITY;
    }
    let mut scaled = v.map(I::point);
    let mut inv_scale = I::point(1.0);
    if !(1e-100..=1e100).contains(&max_abs) {
        if max_abs < f64::MIN_POSITIVE {
            let boost = I::point(2.0f64.powi(512));
            scaled = scaled.map(|c| mul_o(c, boost));
            inv_scale = mul_o(inv_scale, I::point(2.0f64.powi(-512)));
            max_abs = scaled.iter().map(|c| c.lo.abs().max(c.hi.abs())).fold(0.0, f64::max);
        }
        let exp = ((max_abs.to_bits() >> 52) & 0x7ff) as i32 - 1023;
        let shift = (1023 - exp).clamp(1, 2046);
        let scale = I::point(f64::from_bits((shift as u64) << 52));
        let back = I::point(f64::from_bits(((2046 - shift) as u64) << 52));
        scaled = scaled.map(|c| mul_o(c, scale));
        inv_scale = mul_o(inv_scale, back);
    }
    let s2 = add_o(add_o(mul_o(scaled[0], scaled[0]), mul_o(scaled[1], scaled[1])), mul_o(scaled[2], scaled[2]));
    mul_o(ink_core::interval::un(ink_core::graph::UnOp::Sqrt, s2), inv_scale).hi
}

pub(super) fn clamp_vec_norm(mut v: V3, limit: f64) -> Option<V3> {
    if !(limit > 0.0 && limit.is_finite() && v.iter().all(|x| x.is_finite())) {
        return None;
    }
    let n = norm_hi(v);
    if n == 0.0 {
        return Some(v);
    }
    if !(n <= limit) {
        let d = if n.is_finite() { n } else { v[0].hypot(v[1]).hypot(v[2]) };
        if !(d > 0.0 && d.is_finite()) {
            return None;
        }
        let s = (limit / d) * (1.0 - 16.0 * f64::EPSILON);
        v = v.map(|c| c * s);
    }
    (norm_hi(v) <= limit).then_some(v)
}

pub(super) fn unit_dir_bounds(dx_iv: I, dy_iv: I) -> Option<(V3, f64)> {
    if !(dx_iv.lo.is_finite() && dx_iv.hi.is_finite() && dy_iv.lo.is_finite() && dy_iv.hi.is_finite()) {
        return None;
    }
    let mut dx = dx_iv;
    let mut dy = dy_iv;
    let mut max_abs = dx.lo.abs().max(dx.hi.abs()).max(dy.lo.abs()).max(dy.hi.abs());
    if !(max_abs > 0.0 && max_abs.is_finite()) {
        return None;
    }
    // Scaled by an exact power of two so dx^2 + dy^2 neither overflows nor underflows.
    if !(1e-100..=1e100).contains(&max_abs) {
        if max_abs < f64::MIN_POSITIVE {
            let boost = I::point(2.0f64.powi(512));
            dx = mul_o(dx, boost);
            dy = mul_o(dy, boost);
            max_abs = dx.lo.abs().max(dx.hi.abs()).max(dy.lo.abs()).max(dy.hi.abs());
        }
        let exp = ((max_abs.to_bits() >> 52) & 0x7ff) as i32 - 1023;
        let scale = I::point(f64::from_bits(((1023 - exp).clamp(1, 2046) as u64) << 52));
        dx = mul_o(dx, scale);
        dy = mul_o(dy, scale);
    }
    let len2 = add_o(mul_o(dx, dx), mul_o(dy, dy));
    if !(len2.lo > 0.0) {
        return None;
    }
    let len_iv = ink_core::interval::un(ink_core::graph::UnOp::Sqrt, len2);
    if !(len_iv.lo > 0.0 && len_iv.hi.is_finite()) {
        return None;
    }
    let ux_iv = div_o(dx, len_iv);
    let uy_iv = div_o(dy, len_iv);
    let mx = ux_iv.mid();
    let my = uy_iv.mid();
    let m = mx.hypot(my);
    if !(m > 0.0 && m.is_finite()) {
        return None;
    }
    let dir = [mx / m, my / m, 0.0];
    let ex = sub_o(ux_iv, I::point(dir[0]));
    let ey = sub_o(uy_iv, I::point(dir[1]));
    let err = norm([ex.lo.abs().max(ex.hi.abs()), ey.lo.abs().max(ey.hi.abs()), 0.0]);
    err.is_finite().then_some((dir, err))
}

pub(super) fn box_corners(q: [I; 3]) -> [V3; 8] {
    std::array::from_fn(|i| [if i & 1 == 0 { q[0].lo } else { q[0].hi }, if i & 2 == 0 { q[1].lo } else { q[1].hi }, if i & 4 == 0 { q[2].lo } else { q[2].hi }])
}

pub(super) fn candidate_shifts(f: &Tape, ctx: &Ctx, q: [I; 3], r: f64) -> Vec<V3> {
    if !(r > 0.0) {
        return Vec::new();
    }
    let corners = box_corners(q);
    let grads = eval_grads(f, ctx, &corners);
    let mut out: Vec<V3> = Vec::with_capacity(8);
    let mut push = |u: V3| {
        if let Some(v) = clamp_vec_norm(u, r)
            && !out.contains(&v)
        {
            out.push(v);
        }
    };

    let mut sum = [0.0f64; 3];
    let mut worst_v = f64::NEG_INFINITY;
    let mut worst_g = [0.0f64; 3];
    let mut worst_c = corners[0];
    for (c, g) in corners.iter().zip(&grads) {
        if g[0] > worst_v {
            worst_v = g[0];
            worst_g = [g[1], g[2], g[3]];
            worst_c = *c;
        }
        if g[0] >= -2.0 * r {
            let n = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
            if n > 1e-15 && n.is_finite() {
                sum[0] -= g[1] / n;
                sum[1] -= g[2] / n;
                sum[2] -= g[3] / n;
            }
        }
    }
    let sn = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
    if sn > 1e-12 && sn.is_finite() {
        push([sum[0] / sn * 0.98 * r, sum[1] / sn * 0.98 * r, sum[2] / sn * 0.98 * r]);
        push([sum[0] / sn * 0.5 * r, sum[1] / sn * 0.5 * r, sum[2] / sn * 0.5 * r]);
    }
    let wn = (worst_g[0] * worst_g[0] + worst_g[1] * worst_g[1] + worst_g[2] * worst_g[2]).sqrt();
    if wn > 1e-15 && wn.is_finite() {
        push([-worst_g[0] / wn * 0.98 * r, -worst_g[1] / wn * 0.98 * r, -worst_g[2] / wn * 0.98 * r]);
    }

    let mut cube: Vec<V3> = Vec::with_capacity(26);
    for dx in [-1.0f64, 0.0, 1.0] {
        for dy in [-1.0f64, 0.0, 1.0] {
            for dz in [-1.0f64, 0.0, 1.0] {
                if dx == 0.0 && dy == 0.0 && dz == 0.0 {
                    continue;
                }
                let inv = 1.0 / (dx * dx + dy * dy + dz * dz).sqrt();
                if let Some(v) = clamp_vec_norm([dx * inv * 0.98 * r, dy * inv * 0.98 * r, dz * inv * 0.98 * r], r) {
                    cube.push(v);
                }
            }
        }
    }
    let test_pts: Vec<V3> = cube.iter().map(|v| [worst_c[0] + v[0], worst_c[1] + v[1], worst_c[2] + v[2]]).collect();
    let vals = eval_points_vec(f, ctx, &test_pts);
    let mut good: Vec<(f64, V3)> = cube.into_iter().zip(vals).filter(|&(_, val)| inside(val)).map(|(v, val)| (val, v)).collect();
    good.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, v) in good.into_iter().take(4) {
        push(v);
    }
    out
}

pub(super) fn box_within_support_flat(f: &Tape, ctx: &Ctx, q: [I; 3], bed_lo: f64, budget: f64, allow_candidates: bool) -> Option<f64> {
    let above_bed = sub_o(I::point(q[2].hi), I::point(bed_lo)).hi;
    if above_bed <= 0.0 {
        return Some(0.0);
    }
    if eval_interval(f, ctx, q, None).all_inside() {
        return Some(0.0);
    }
    if above_bed <= budget {
        return Some(above_bed.max(0.0));
    }
    if !(budget > 0.0) || !allow_candidates {
        return None;
    }
    if eval_interval(f, ctx, grow_box(q, budget), None).none_inside() {
        return None;
    }
    let shifts = candidate_shifts(f, ctx, q, budget);
    for v in &shifts {
        let rv = norm(*v);
        if rv <= budget && eval_interval(f, ctx, shift_box(q, *v), None).all_inside() {
            let half_v = v.map(|x| 0.5 * x);
            if norm(half_v) <= budget && eval_interval(f, ctx, shift_box(q, half_v), None).all_inside() {
                return Some(norm(half_v));
            }
            return Some(rv);
        }
    }
    let c: V3 = std::array::from_fn(|k| q[k].mid());
    let half: V3 = std::array::from_fn(|k| (0.5 * (q[k].hi - q[k].lo)).next_up());
    let reach = budget - norm(half);
    if reach > 0.0 {
        if eval_interval(f, ctx, c.map(I::point), None).all_inside() {
            let d = far(c, c, half, q, [false; 3]);
            if d <= budget {
                return Some(d);
            }
        }
        let scale = 0.95 * reach / budget;
        for v in shifts {
            let m = [c[0] + v[0] * scale, c[1] + v[1] * scale, c[2] + v[2] * scale];
            let d = far(m, c, half, q, [false; 3]);
            if d <= budget && eval_interval(f, ctx, m.map(I::point), None).all_inside() {
                return Some(d);
            }
        }
    }
    None
}

pub(super) fn eval_points_vec(t: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<f64> {
    let mut out = Vec::new();
    eval_points(t, ctx, pts, &mut out);
    out
}
