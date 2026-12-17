//! FAIL certificates: witnesses that every support option leaves farther than delta.

use super::shifts::sweep_box;
use crate::query::proof::grow_box;
use crate::scope;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_interval, eval_point};
use ink_core::graph::UnOp;
use ink_core::interval::{I, add_o, mul_o, sub_o, un};
use ink_core::sign::inside;
use ink_core::tape::Tape;

pub(super) fn witness_contexts(tape: &Tape, spec_tapes: &[&Tape], ctx: &Ctx, b: [I; 3]) -> Vec<Ctx> {
    let mut out = Vec::new();
    let mid = scope::middle(ctx, ctx.t_span.is_some()).point();
    if mid.in_scope() {
        out.push(mid);
    }
    let c: V3 = std::array::from_fn(|k| b[k].mid());
    if let Some((pushed, _)) = scope::pushed(&[tape], ctx, c) {
        let p = pushed.point();
        if p.in_scope() {
            out.push(p);
        }
    }
    let mut ps = Vec::new();
    for t in spec_tapes {
        for k in scope::read_params(t, ctx) {
            if !ps.contains(&k) {
                ps.push(k);
            }
        }
    }
    if !ps.is_empty() && ps.len() <= 3 {
        let n = 1usize << ps.len();
        for mask in 0..n {
            let mut cc = ctx.clone();
            for (i, &k) in ps.iter().enumerate() {
                if let Some((lo, hi)) = ctx.p_spans.get(k) {
                    let val = if (mask >> i) & 1 == 0 { lo } else { hi };
                    cc = cc.with_param(k, (val, val));
                }
            }
            let cc = cc.into_scope().point();
            if cc.in_scope() {
                out.push(cc);
            }
        }
    }
    out
}

pub(super) fn descend_to_underside(f: &Tape, ctx: &Ctx, p: V3, z_min: f64, tol: f64) -> Option<V3> {
    let mut hi = p[2];
    let mut lo = z_min.min(hi);
    if inside(eval_point(f, ctx, [p[0], p[1], lo])) {
        return Some([p[0], p[1], lo]);
    }
    for _ in 0..24 {
        let m = 0.5 * (lo + hi);
        if inside(eval_point(f, ctx, [p[0], p[1], m])) {
            hi = m;
        } else {
            lo = m;
        }
        if hi - lo <= 1e-4 * tol {
            break;
        }
    }
    inside(eval_point(f, ctx, [p[0], p[1], hi])).then_some([p[0], p[1], hi])
}

pub(super) fn step_into_solid(f: &Tape, ctx: &Ctx, mut p: V3, b: [I; 3]) -> Option<V3> {
    for _ in 0..12 {
        let g = eval_grad(f, ctx, p);
        if inside(g[0]) {
            return Some(p);
        }
        let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
        if !(n2 > 0.0 && n2.is_finite()) {
            return None;
        }
        let k = (g[0] / n2) * 1.1;
        let q = [p[0] - k * g[1], p[1] - k * g[2], p[2] - k * g[3]];
        if !(0..3).all(|i| q[i].is_finite() && b[i].contains(q[i])) {
            return None;
        }
        p = q;
    }
    inside(eval_point(f, ctx, p)).then_some(p)
}

/// q_z - bed_hi > delta and q_box + B(0, delta) proven air.
pub(super) fn certify_air_far(f: &Tape, ctx: &Ctx, q_box: [I; 3], bed_hi: f64, delta: f64) -> bool {
    if !(sub_o(I::point(q_box[2].lo), I::point(bed_hi)).lo > delta) {
        return false;
    }
    let grown = grow_box(q_box, delta);
    if eval_interval(f, ctx, grown, None).none_inside() {
        return true;
    }
    let delta2_hi = mul_o(I::point(delta), I::point(delta)).hi;
    clear_ball(f, ctx, q_box, grown, delta2_hi, 0)
}

pub(super) fn clear_ball(f: &Tape, ctx: &Ctx, q_box: [I; 3], sub: [I; 3], delta2_hi: f64, depth: u32) -> bool {
    if crate::stop::reached() {
        return false;
    }
    let mut d2_lo = 0.0f64;
    for k in 0..3 {
        let gap = if sub[k].lo > q_box[k].hi {
            sub_o(I::point(sub[k].lo), I::point(q_box[k].hi)).lo.max(0.0)
        } else if q_box[k].lo > sub[k].hi {
            sub_o(I::point(q_box[k].lo), I::point(sub[k].hi)).lo.max(0.0)
        } else {
            0.0
        };
        d2_lo = add_o(I::point(d2_lo), mul_o(I::point(gap), I::point(gap))).lo;
    }
    if d2_lo > delta2_hi {
        return true;
    }
    let iv = eval_interval(f, ctx, sub, None);
    if iv.none_inside() {
        return true;
    }
    if iv.all_inside() {
        let c: V3 = std::array::from_fn(|k| sub[k].mid());
        let mut cd2 = 0.0f64;
        for k in 0..3 {
            let g = if c[k] > q_box[k].hi {
                sub_o(I::point(c[k]), I::point(q_box[k].hi)).hi
            } else if q_box[k].lo > c[k] {
                sub_o(I::point(q_box[k].lo), I::point(c[k])).hi
            } else {
                0.0
            };
            cd2 = add_o(I::point(cd2), mul_o(I::point(g), I::point(g))).hi;
        }
        if cd2 <= delta2_hi {
            return false;
        }
    }
    if depth >= 5 {
        return false;
    }
    let k = (0..3).max_by(|&a, &b| (sub[a].hi - sub[a].lo).total_cmp(&(sub[b].hi - sub[b].lo))).unwrap();
    let mid = sub[k].mid();
    if !(sub[k].lo < mid && mid < sub[k].hi) {
        return false;
    }
    let (mut left, mut right) = (sub, sub);
    left[k] = I::new(sub[k].lo, mid);
    right[k] = I::new(mid, sub[k].hi);
    clear_ball(f, ctx, q_box, left, delta2_hi, depth + 1) && clear_ball(f, ctx, q_box, right, delta2_hi, depth + 1)
}

pub(super) fn near_surface_depths(delta: f64, limit: f64) -> impl Iterator<Item = f64> {
    [1.15, 1.35, 1.6, 2.0, 2.5, 3.5].into_iter().map(move |m| m * delta).chain(std::iter::successors(Some(5.0 * delta), |s| Some(s * 2.0))).take_while(move |&s| s < limit)
}

pub(super) fn air_depths_along(f: &Tape, ctx: &Ctx, p: V3, d: V3, s_max: f64, bed_hi: f64, delta: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(8);
    let max_above_bed = (p[2] - bed_hi - delta).min(s_max);
    if !(max_above_bed > 0.0) {
        return out;
    }
    let s_end = (p[2] - bed_hi - 1.5 * delta).min(s_max);
    if s_end > 0.0 {
        out.push(s_end);
    }
    let mut best_val = f64::NEG_INFINITY;
    let mut best_s = None;
    let mut run_start: Option<f64> = None;
    for i in 1..=32 {
        let s = max_above_bed * (i as f64 / 32.0);
        let q = [p[0] + s * d[0], p[1] + s * d[1], p[2] - s];
        let v = eval_point(f, ctx, q);
        if !inside(v) {
            run_start.get_or_insert(s);
            if v > best_val {
                best_val = v;
                best_s = Some(s);
            }
        } else if let Some(rs) = run_start.take() {
            out.push(0.5 * (rs + s - max_above_bed / 32.0));
        }
    }
    if let Some(rs) = run_start {
        out.push(0.5 * (rs + max_above_bed));
    }
    if let Some(bs) = best_s {
        out.push(bs);
    }
    for step in near_surface_depths(delta, max_above_bed) {
        let q = [p[0] + step * d[0], p[1] + step * d[1], p[2] - step];
        if !inside(eval_point(f, ctx, q)) {
            out.push(step);
        }
    }
    for k in [1, 2, 4, 8, 16] {
        let s = max_above_bed / f64::from(k);
        if s > 0.0 {
            out.push(s);
        }
    }
    out
}

pub(super) fn any_ray_looks_solid(f: &Tape, ctx: &Ctx, p: V3, bed_hi: f64, slope_hi: f64, height_lo: f64, delta: f64) -> bool {
    let ray_looks_solid = |dx: f64, dy: f64| -> bool {
        let s_lim = (p[2] - bed_hi - delta).min(height_lo);
        if !(s_lim > 0.0) {
            return true;
        }
        near_surface_depths(delta, s_lim).chain((1..=16).map(|i| s_lim * (i as f64 / 16.0))).all(|s| inside(eval_point(f, ctx, [p[0] + s * dx, p[1] + s * dy, p[2] - s])))
    };
    if ray_looks_solid(0.0, 0.0) {
        return true;
    }
    if slope_hi > 0.0 {
        let g = eval_grad(f, ctx, p);
        let gn = g[1].hypot(g[2]);
        if gn > 1e-15 && gn.is_finite() {
            let nx = -g[1] / gn;
            let ny = -g[2] / gn;
            if ray_looks_solid(slope_hi * nx, slope_hi * ny) || ray_looks_solid(0.5 * slope_hi * nx, 0.5 * slope_hi * ny) {
                return true;
            }
        }
        for i in 0..8 {
            let ang = (i as f64) * std::f64::consts::FRAC_PI_4;
            let (ux, uy) = (slope_hi * ang.cos(), slope_hi * ang.sin());
            if ray_looks_solid(ux, uy) || ray_looks_solid(0.5 * ux, 0.5 * uy) {
                return true;
            }
        }
    }
    false
}

/// Every direction of the cone ||d_xy|| <= slope_hi meets some q with dist(q, M) > delta.
pub(super) fn certify_overhang_fail(f: &Tape, ctx: &Ctx, p: V3, bed_hi: f64, slope_hi: f64, height_lo: f64, delta: f64) -> bool {
    if any_ray_looks_solid(f, ctx, p, bed_hi, slope_hi, height_lo, delta) {
        return false;
    }
    let vert_depths = air_depths_along(f, ctx, p, [0.0, 0.0, -1.0], height_lo, bed_hi, delta);
    let vert_ok = vert_depths
        .iter()
        .copied()
        .any(|s| s > 0.0 && s <= height_lo && certify_air_far(f, ctx, [I::point(p[0]), I::point(p[1]), sub_o(I::point(p[2]), I::point(s))], bed_hi, delta));
    if !vert_ok {
        return false;
    }
    for &s in &vert_depths {
        if !(s > 0.0 && s <= height_lo) {
            continue;
        }
        let r = mul_o(I::point(s), I::point(slope_hi));
        let q_box = [add_o(I::point(p[0]), mul_o(r, I::new(-1.0, 1.0))), add_o(I::point(p[1]), mul_o(r, I::new(-1.0, 1.0))), sub_o(I::point(p[2]), I::point(s))];
        if certify_air_far(f, ctx, q_box, bed_hi, delta) {
            return true;
        }
    }
    let half_turn = std::f64::consts::PI.next_up();
    clear_cone(f, ctx, p, bed_hi, slope_hi, height_lo, delta, [0.0, 1.0], [-half_turn, half_turn], &mut 2048)
}

/// Covers the disk of directions t = rho (cos th, sin th) in polar cells, so no cell reaches past
/// the slope limit: a square cell across the rim holds steeper directions that may meet material.
pub(super) fn clear_cone(f: &Tape, ctx: &Ctx, p: V3, bed_hi: f64, slope_hi: f64, height_lo: f64, delta: f64, rho: [f64; 2], th: [f64; 2], cells: &mut usize) -> bool {
    if crate::stop::reached() {
        return false;
    }
    let Some(rest) = cells.checked_sub(1) else { return false };
    *cells = rest;
    let (rho_iv, th_iv) = (I::new(rho[0], rho[1]), I::new(th[0], th[1]));
    let tx = mul_o(rho_iv, un(UnOp::Cos, th_iv));
    let ty = mul_o(rho_iv, un(UnOp::Sin, th_iv));
    let (rho_m, th_m) = (rho_iv.mid(), th_iv.mid());
    let mid_dir = [rho_m * th_m.cos() * slope_hi, rho_m * th_m.sin() * slope_hi, -1.0];
    for s in air_depths_along(f, ctx, p, mid_dir, height_lo, bed_hi, delta) {
        if !(s > 0.0 && s <= height_lo) {
            continue;
        }
        let rad = mul_o(I::point(s), I::point(slope_hi));
        let q_box = [add_o(I::point(p[0]), mul_o(rad, tx)), add_o(I::point(p[1]), mul_o(rad, ty)), sub_o(I::point(p[2]), I::point(s))];
        if certify_air_far(f, ctx, q_box, bed_hi, delta) {
            return true;
        }
    }
    // Split whichever spread moves the ray end farther: the arc rho_hi * dth or the radius drho.
    let (arc, drho) = (rho[1] * (th[1] - th[0]), rho[1] - rho[0]);
    // A cell whose rays end within a tenth of delta of each other meets material itself.
    if height_lo * slope_hi * arc.max(drho) < 0.1 * delta {
        return false;
    }
    let split_th = arc >= drho;
    let (k_lo, k_hi) = if split_th { (th[0], th[1]) } else { (rho[0], rho[1]) };
    let mid = 0.5 * (k_lo + k_hi);
    if *cells < 2 || !(k_lo < mid && mid < k_hi) {
        return false;
    }
    let cone = |rho, th, cells: &mut usize| clear_cone(f, ctx, p, bed_hi, slope_hi, height_lo, delta, rho, th, cells);
    if split_th { cone(rho, [th[0], mid], cells) && cone(rho, [mid, th[1]], cells) } else { cone([rho[0], mid], th, cells) && cone([mid, rho[1]], th, cells) }
}

pub(super) fn certify_bridge_fail(f: &Tape, ctx: &Ctx, p: V3, bed_hi: f64, height_lo: f64, dir: V3, l_hi: f64, w_lo: f64, delta: f64) -> bool {
    let reach = add_o(I::point(l_hi), I::point(w_lo)).hi;
    let find_roof_break = |sign: f64| -> Option<f64> {
        let steps = 128usize;
        let du = reach / steps as f64;
        let mut run_start: Option<f64> = None;
        for i in 1..=steps {
            if crate::stop::reached() {
                return None;
            }
            let u = sign * (i as f64) * du;
            let q = [p[0] + u * dir[0], p[1] + u * dir[1], p[2]];
            if !inside(eval_point(f, ctx, q)) {
                run_start.get_or_insert(u);
                if (u - run_start.unwrap()).abs() >= delta || i == steps {
                    let mid = 0.5 * (run_start.unwrap() + u);
                    let qb = sweep_box(p.map(I::point), dir, I::point(mid), [0.0; 3]);
                    if certify_air_far(f, ctx, qb, bed_hi, delta) {
                        return Some(mid);
                    }
                    let qb2 = sweep_box(p.map(I::point), dir, I::point(u), [0.0; 3]);
                    if certify_air_far(f, ctx, qb2, bed_hi, delta) {
                        return Some(u);
                    }
                }
            } else if let Some(rs) = run_start.take() {
                let mid = 0.5 * (rs + u - sign * du);
                let qb = sweep_box(p.map(I::point), dir, I::point(mid), [0.0; 3]);
                if certify_air_far(f, ctx, qb, bed_hi, delta) {
                    return Some(mid);
                }
            }
        }
        None
    };
    let (left_limit, left_broken) = match find_roof_break(-1.0) {
        Some(u) => (u, true),
        None => (-reach, false),
    };
    let (right_limit, right_broken) = match find_roof_break(1.0) {
        Some(u) => (u, true),
        None => (reach, false),
    };

    if crate::stop::reached() {
        return false;
    }

    let mut maybe: Vec<(f64, f64)> = Vec::new();
    if !collect_maybe_bearings(f, ctx, p, bed_hi, height_lo, dir, delta, w_lo, left_limit, right_limit, 0, &mut maybe) || crate::stop::reached() {
        return false;
    }
    maybe.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (a, b) in maybe {
        if let Some(last) = merged.last_mut()
            && a <= last.1
        {
            last.1 = last.1.max(b);
        } else {
            merged.push((a, b));
        }
    }

    let mut u_minus_max: Option<f64> = None;
    let mut u_plus_min: Option<f64> = None;
    for &(a, b) in &merged {
        if a < 0.0 && (!left_broken || b > left_limit) {
            let u = b.min(0.0);
            let a_eff = if left_broken { a.max(left_limit) } else { a };
            if sub_o(I::point(u), I::point(w_lo)).hi >= a_eff {
                u_minus_max = Some(u_minus_max.map_or(u, |prev| prev.max(u)));
            }
        }
        if b > 0.0 && (!right_broken || a < right_limit) {
            let u = a.max(0.0);
            let b_eff = if right_broken { b.min(right_limit) } else { b };
            if add_o(I::point(u), I::point(w_lo)).lo <= b_eff {
                u_plus_min = Some(u_plus_min.map_or(u, |prev| prev.min(u)));
            }
        }
    }
    match (u_minus_max, u_plus_min) {
        (Some(um), Some(up)) => sub_o(I::point(up), I::point(um)).lo > l_hi,
        _ => true,
    }
}

pub(super) fn collect_maybe_bearings(
    f: &Tape,
    ctx: &Ctx,
    p: V3,
    bed_hi: f64,
    height_lo: f64,
    dir: V3,
    delta: f64,
    w_lo: f64,
    ua: f64,
    ub: f64,
    depth: u32,
    out: &mut Vec<(f64, f64)>,
) -> bool {
    if crate::stop::reached() {
        return false;
    }
    if ub <= ua {
        return true;
    }
    let u_iv = I::new(ua, ub);
    let p_box = p.map(I::point);
    let mut col_box = sweep_box(p_box, dir, u_iv, [0.0; 3]);
    let z_lo = sub_o(I::point(p[2]), I::point(height_lo)).lo.max(bed_hi);
    col_box[2] = I::new(z_lo, p[2].max(z_lo));
    if eval_interval(f, ctx, col_box, None).all_inside() {
        out.push((ua, ub));
        return true;
    }
    let um = 0.5 * (ua + ub);
    let qm = [p[0] + um * dir[0], p[1] + um * dir[1], p[2]];
    let mut depths = vec![0.0];
    depths.extend(air_depths_along(f, ctx, qm, [0.0, 0.0, -1.0], height_lo, bed_hi, delta));
    for s in depths {
        if crate::stop::reached() {
            return false;
        }
        if !(s >= 0.0 && s <= height_lo) {
            continue;
        }
        let qb = sweep_box(p_box, dir, u_iv, [0.0, 0.0, -s]);
        if certify_air_far(f, ctx, qb, bed_hi, delta) {
            return true;
        }
    }
    if depth >= 12 || (ub - ua) <= (0.25 * w_lo).min(0.25 * delta) {
        out.push((ua, ub));
        return true;
    }
    collect_maybe_bearings(f, ctx, p, bed_hi, height_lo, dir, delta, w_lo, ua, um, depth + 1, out)
        && collect_maybe_bearings(f, ctx, p, bed_hi, height_lo, dir, delta, w_lo, um, ub, depth + 1, out)
}
