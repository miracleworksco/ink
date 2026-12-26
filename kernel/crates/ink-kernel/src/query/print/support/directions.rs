use super::*;
use crate::query::print::implies::collect_terms;
use crate::query::proof::grow_box;

/// Directions (a, b, -1) along which every conjunct of `f` near `b` with a sideways gradient stays
/// level or falls: g . d = 0 is a line in (a, b), and a sheared prism's faces pin its only interior
/// support where their lines cross, between the directions any one face suggests.
fn level_crossings(f: &Arc<Tape>, ctx: &Ctx, b: [I; 3], c: V3, t_max: f64, h_hi: f64) -> Vec<[f64; 2]> {
    let reach = (t_max * h_hi).next_up();
    let mut env = grow_box(b, reach);
    env[2] = I::new((b[2].lo - h_hi).next_down(), b[2].hi);
    let mut terms = Vec::new();
    collect_terms(&signed(f, ctx, env), true, 4, &mut terms);
    if terms.len() < 2 {
        return Vec::new();
    }
    let mut lines: Vec<V3> = Vec::new();
    for t in terms.iter().take(12) {
        let g = eval_grad(t, ctx, c);
        let n = norm([g[1], g[2], g[3]]);
        // Only faces the lookdown could reach constrain it; a value over the slope estimates distance.
        if n > 0.0 && n.is_finite() && g[1].hypot(g[2]) > 1e-9 * n && g[0] >= -(reach + h_hi) * n {
            lines.push([g[1] / n, g[2] / n, g[3] / n]);
        }
    }
    let mut out = Vec::new();
    for (i, li) in lines.iter().enumerate() {
        for lj in &lines[i + 1..] {
            let det = li[0] * lj[1] - li[1] * lj[0];
            if !(det.abs() > 1e-6) {
                continue;
            }
            let a = (li[2] * lj[1] - li[1] * lj[2]) / det;
            let bb = (li[0] * lj[2] - li[2] * lj[0]) / det;
            let rises = lines.iter().map(|l| l[0] * a + l[1] * bb - l[2]).fold(f64::NEG_INFINITY, f64::max);
            if a.hypot(bb) <= t_max * (1.0 + 1e-9) && rises <= 1e-9 && !out.contains(&[a, bb]) {
                out.push([a, bb]);
            }
        }
    }
    out
}

pub(in crate::query::print) fn overhang_directions(local_shape: &Tape, f: &Arc<Tape>, ctx: &Ctx, b: [I; 3], t_max: f64, h_hi: f64, bed_lo: f64) -> Vec<V3> {
    let mut dirs = Vec::with_capacity(13);
    let crossings = level_crossings(f, ctx, b, std::array::from_fn(|k| b[k].mid()), t_max, h_hi);
    let legal = |ux: f64, uy: f64| -> Option<V3> {
        let v = clamp_vec_norm([ux, uy, 0.0], t_max)?;
        Some([v[0], v[1], -1.0])
    };
    let mut push = |ux: f64, uy: f64| {
        if let Some(d) = legal(ux, uy)
            && !dirs.iter().any(|e: &V3| (e[0] - d[0]).hypot(e[1] - d[1]) <= 1e-9 * t_max)
        {
            dirs.push(d);
        }
    };
    let c: V3 = std::array::from_fn(|k| b[k].mid());
    let mut pts = Vec::with_capacity(9);
    pts.push(c);
    pts.extend(box_corners(b));
    let grads = eval_grads(local_shape, ctx, &pts);
    for [a, bb] in crossings.into_iter().take(2) {
        push(a, bb);
    }
    let mut push_grad = |g: [f64; 4]| {
        let n = g[1].hypot(g[2]);
        if n > 1e-15 && n.is_finite() {
            if g[3] < -1e-12 && g[3].is_finite() {
                let s_tan = (-g[3] / n).min(t_max);
                push(-s_tan * g[1] / n, -s_tan * g[2] / n);
                push(-t_max * g[1] / n, -t_max * g[2] / n);
            } else if g[3] > 1e-12 && g[3].is_finite() {
                let s_tan = (g[3] / n).min(t_max);
                push(s_tan * g[1] / n, s_tan * g[2] / n);
                push(t_max * g[1] / n, t_max * g[2] / n);
            } else {
                push(-t_max * g[1] / n, -t_max * g[2] / n);
                push(-t_max * g[2] / n, t_max * g[1] / n);
                push(t_max * g[2] / n, -t_max * g[1] / n);
            }
        }
    };
    push_grad(grads[0]);
    let below_pts = [[c[0], c[1], (c[2] - 0.5 * h_hi).max(bed_lo)], [c[0], c[1], (c[2] - h_hi).max(bed_lo)]];
    for gb in eval_grads(f, ctx, &below_pts) {
        push_grad(gb);
    }
    let mut sx = 0.0;
    let mut sy = 0.0;
    for g in &grads {
        if g[3] < -1e-12 {
            let n = g[1].hypot(g[2]);
            if n > 1e-15 && n.is_finite() {
                sx -= g[1] / n;
                sy -= g[2] / n;
            }
        }
    }
    let sn = sx.hypot(sy);
    if sn > 1e-12 && sn.is_finite() {
        push(t_max * sx / sn, t_max * sy / sn);
    }
    let q = t_max * std::f64::consts::FRAC_1_SQRT_2;
    for (ux, uy) in [(t_max, 0.0), (-t_max, 0.0), (0.0, t_max), (0.0, -t_max), (q, q), (-q, q), (-q, -q), (q, -q)] {
        push(ux, uy);
    }
    dirs
}
