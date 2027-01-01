//! Free-standing proofs over one solid: box volumes, first-order positivity, and shifted clearance.

use super::GRAD_COST;
use super::geom::{slack, support_of, tape_for_box, tape_near_point, v_add, v_norm, v_scale, v_unit};
use super::side::{Half, Side};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{eval_interval_every_in, eval_interval_grad, eval_interval_grad_every_in};
use ink_core::interval::{G, I, add_dir, mul_dir, mul_o, mul_up, sqrt_up, sub_o};
use ink_core::tape::Tape;
use std::sync::Arc;

/// First-order proof that `f(x) > 0` everywhere on `region ∩ cuts` (relative to `point`,
/// half-extents `h`), checking both the root expression and each conjunct term (`f >= term`)
/// in a single interval-gradient pass so flush end-caps never pollute radial separation.
pub(super) fn first_order_positive_in(side: &mut Side<'_>, tape: &Arc<Tape>, region: &Aabb, point: V3, h: V3, cuts: &[Half]) -> bool {
    if tape.ssa.is_empty() {
        return false;
    }
    eval_interval_grad_every_in(tape, side.ctx, region.to_intervals(), &mut side.grads);
    eval_interval_every_in(tape, side.ctx, [I::point(point[0]), I::point(point[1]), I::point(point[2])], &mut side.values);
    side.n_evals += 2;
    side.work += (GRAD_COST + 1) * tape.len() as u64;
    let check = |g: &G, v: I, below: bool| -> bool {
        let box_lo = if below { g.v.lo } else { -g.v.hi };
        if box_lo > 0.0 {
            return true;
        }
        if !g.d.iter().all(|x| x.is_finite()) || !v.is_finite() {
            return false;
        }
        let sgn = if below { 1.0 } else { -1.0 };
        let at_lo = if below { v.lo } else { -v.hi };
        let mut mid = [0.0; 3];
        let mut stray = 0.0;
        for k in 0..3 {
            let m = 0.5 * g.d[k].lo + 0.5 * g.d[k].hi;
            mid[k] = sgn * m;
            stray += (g.d[k].hi - m).max(m - g.d[k].lo) * h[k];
        }
        let drop = support_of(v_scale(mid, -1.0), h, cuts);
        let sl = slack(at_lo.abs() + stray + drop.abs());
        stray.is_finite() && drop.is_finite() && sl.is_finite() && at_lo - stray - drop - sl > 0.0
    };
    let root = tape.ssa.len() - 1;
    if check(&side.grads[root], side.values[root], true) {
        return true;
    }
    let terms = side.terms_of(tape);
    terms.iter().any(|&(ti, below)| {
        let ti = ti as usize;
        ti != root && check(&side.grads[ti], side.values[ti], below)
    })
}

/// Certified upper bound on the distance from any point in `[lo, hi]` to the nearest face of
/// `enclosing` (which contains the solid). Scale-invariant, valid for any field, and immune
/// to midpoint rounding on ultra-thin intervals (e.g. `[1, 1 + 2^-52]`).
pub(super) fn aabb_face_depth(lo: V3, hi: V3, enclosing: &Aabb) -> f64 {
    let mut best = f64::INFINITY;
    for k in 0..3 {
        let d_lo_max = add_dir(hi[k], -enclosing.lo[k], true).max(0.0);
        let d_hi_max = add_dir(enclosing.hi[k], -lo[k], true).max(0.0);
        let d_half_max = mul_up(0.5, add_dir(enclosing.hi[k], -enclosing.lo[k], true).max(0.0));
        best = best.min(d_lo_max.min(d_hi_max).min(d_half_max));
    }
    best
}

/// Scale-invariant spatial shift certificate: if translating `[lo, hi]` in `side`'s local frame
/// by any vector `v` with outward-rounded `||v||_up <= limit` lands strictly outside `side`
/// (`f.lo > 0` or outside `local_aabb`), every point in `[lo, hi]` has geometric depth `<= limit`.
pub(super) fn clear_by_shift_side(side: &mut Side<'_>, lo: V3, hi: V3, box_hi_val: f64, limit: f64) -> bool {
    if !(limit > 0.0 && limit.is_finite()) {
        return false;
    }
    let ext = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let min_ext = ext[0].min(ext[1]).min(ext[2]);
    if box_hi_val < 0.0 && min_ext > 2.0 * limit {
        return false;
    }
    let step = limit * (1.0 - 1e-12);
    let eval_shifted = |side: &mut Side<'_>, v: V3| -> bool {
        let n2_up = add_dir(add_dir(mul_up(v[0].abs(), v[0].abs()), mul_up(v[1].abs(), v[1].abs()), true), mul_up(v[2].abs(), v[2].abs()), true);
        if !(sqrt_up(n2_up) <= limit) {
            return false;
        }
        let bb = &side.shape.local_aabb;
        let mut slo = [0.0; 3];
        let mut shi = [0.0; 3];
        for k in 0..3 {
            let l = add_dir(lo[k], v[k], false).max(bb.lo[k]);
            let h = add_dir(hi[k], v[k], true).min(bb.hi[k]);
            if l > h {
                return true;
            }
            slo[k] = l;
            shi[k] = h;
        }
        let cell = Aabb::new(slo, shi);
        let tape = Arc::clone(tape_for_box(side.shape, side.oct, &cell));
        side.eval_box(&tape, slo, shi).lo > 0.0
    };
    let mid_local = [lo[0] + 0.5 * ext[0], lo[1] + 0.5 * ext[1], lo[2] + 0.5 * ext[2]];
    let mid_world = side.pose.apply_point(mid_local);
    let g_world = side.grad(mid_world);
    let g_local = side.pose.inv_apply_vec([g_world[1], g_world[2], g_world[3]]);
    if let Some(u) = v_unit(g_local) {
        if eval_shifted(side, v_scale(u, step)) {
            return true;
        }
        let min_ext = ext[0].min(ext[1]).min(ext[2]);
        if min_ext <= limit {
            let axis = (0..3).min_by(|&a, &b| ext[a].total_cmp(&ext[b])).unwrap_or(0);
            for sgn in [1.0, -1.0] {
                let mut v = [0.0; 3];
                v[axis] = sgn * step;
                if eval_shifted(side, v) {
                    return true;
                }
            }
        }
    } else {
        for k in 0..3 {
            for sgn in [1.0, -1.0] {
                let mut v = [0.0; 3];
                v[k] = sgn * step;
                if eval_shifted(side, v) {
                    return true;
                }
            }
        }
    }
    false
}

/// Find a tight upper bound on `dist(p_world, ∂side)` from an interior point `p_world`.
pub(super) fn surface_dist_upper(side: &mut Side<'_>, p_world: V3) -> f64 {
    let p_local = side.pose.inv_apply_point(p_world);
    let aabb_bound = aabb_face_depth(p_local, p_local, &side.shape.local_aabb);
    let g = side.grad(p_world);
    let mut dirs: Vec<V3> = Vec::with_capacity(7);
    if let Some(u) = v_unit([g[1], g[2], g[3]]) {
        dirs.push(u);
    } else {
        dirs.extend_from_slice(&[[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]]);
    }
    let mut best = aabb_bound;
    for u in dirs {
        let mut lo = 0.0;
        let mut hi = {
            let n = v_norm([g[1], g[2], g[3]]);
            let guess = if n > 0.0 && n.is_finite() && g[0].is_finite() { (-g[0] / n).clamp(1e-6, best.max(1e-6)) } else { (0.5 * best).max(1e-6) };
            let mut s = guess;
            let mut found = false;
            for _ in 0..16 {
                let q = v_add(p_world, v_scale(u, s));
                if side.value(q) >= 0.0 {
                    found = true;
                    break;
                }
                lo = s;
                if s >= best {
                    break;
                }
                s = (2.0 * s).min(best);
            }
            if !found {
                continue;
            }
            s
        };
        for _ in 0..24 {
            let mid = lo + 0.5 * (hi - lo);
            if !(lo < mid && mid < hi) {
                break;
            }
            if side.value(v_add(p_world, v_scale(u, mid))) >= 0.0 {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        best = best.min(hi);
    }
    best
}

/// Certify that the closed Euclidean ball `B(p_local, r)` lies strictly inside `side` (`f < 0`).
/// Uses a 1-evaluation Mean Value Theorem / Lipschitz check first (certifying any smooth
/// non-singular ball immediately, regardless of field scaling) and falls back to recursive
/// corner carving near gradient singularities (such as a sphere's exact center).
pub(super) fn ball_in_side(side: &mut Side<'_>, p_local: V3, r: f64, max_evals: usize) -> bool {
    if !(r > 0.0 && r.is_finite()) {
        return true;
    }
    // Quick refutation: probe along the local outward gradient at `p_local`.
    let g0 = side.grad(side.pose.apply_point(p_local));
    if let Some(u) = v_unit(side.pose.inv_apply_vec([g0[1], g0[2], g0[3]])) {
        let probe = v_add(p_local, v_scale(u, r * (1.0 - 1e-9)));
        let t0 = Arc::clone(tape_near_point(side.shape, side.oct, probe));
        if side.eval_box(&t0, probe, probe).lo >= 0.0 {
            return false;
        }
    }
    let lo = std::array::from_fn(|k| add_dir(p_local[k], -r, false));
    let hi = std::array::from_fn(|k| add_dir(p_local[k], r, true));
    let r_sq_up = mul_up(r, r);
    let mut budget = max_evals;
    fn recurse(side: &mut Side<'_>, p: V3, r: f64, r_sq_up: f64, lo: V3, hi: V3, budget: &mut usize) -> bool {
        // If the closest point of `[lo, hi]` to `p` is strictly farther than `r`, the cell
        // misses the ball completely.
        let mut d2_lo = 0.0_f64;
        for k in 0..3 {
            let dk = add_dir(lo[k], -p[k], false).max(add_dir(p[k], -hi[k], false)).max(0.0);
            d2_lo = add_dir(d2_lo, mul_dir(dk, dk, false), false);
        }
        if d2_lo > r_sq_up {
            return true;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let cell = Aabb::new(lo, hi);
        let tape = Arc::clone(tape_for_box(side.shape, side.oct, &cell));
        let v = side.eval_box(&tape, lo, hi);
        if v.hi < 0.0 {
            return true;
        }
        if v.lo >= 0.0 {
            return false;
        }
        let c = cell.center();
        let fc = side.eval_box(&tape, c, c);
        if fc.lo >= 0.0 {
            let mut dc2_up = 0.0_f64;
            for k in 0..3 {
                let dk = add_dir(c[k], -p[k], true).abs().max(add_dir(p[k], -c[k], true).abs());
                dc2_up = add_dir(dc2_up, mul_up(dk, dk), true);
            }
            if dc2_up <= r_sq_up {
                return false;
            }
        }
        // First-order Cauchy-Schwarz ball certificate on any smooth sub-box:
        // For every x in `cell ∩ B(p, r)`,
        //   f(x) <= f(c) + g_mid.(x - c) + stray
        //         = f(c) + g_mid.(x - p) - g_mid.(c - p) + stray
        //        <= f(c) + ||g_mid||_up * r - g_mid.(c - p) + stray.
        // Proves curved balls (spheres, cylinders, 100x-scaled SDFs) in ~10x fewer splits.
        let g = eval_interval_grad(&tape, side.ctx, cell.to_intervals());
        side.n_evals += 1;
        side.work += GRAD_COST * tape.len() as u64;
        if g.d.iter().all(|d| d.is_finite()) {
            let h: V3 = std::array::from_fn(|k| (hi[k] - c[k]).max(c[k] - lo[k]));
            let gm: V3 = std::array::from_fn(|k| g.d[k].mid());
            let mut stray = 0.0_f64;
            for k in 0..3 {
                let dev = add_dir(g.d[k].hi, -gm[k], true).max(add_dir(gm[k], -g.d[k].lo, true));
                stray = add_dir(stray, mul_up(dev, h[k]), true);
            }
            let gm_norm_up = {
                let m = gm[0].abs().max(gm[1].abs()).max(gm[2].abs());
                if m > 0.0 && m.is_finite() {
                    let s = [gm[0].abs() / m, gm[1].abs() / m, gm[2].abs() / m];
                    let sq = add_dir(add_dir(mul_up(s[0], s[0]), mul_up(s[1], s[1]), true), mul_up(s[2], s[2]), true);
                    mul_up(m, sqrt_up(sq)) * (1.0 + 4.0 * f64::EPSILON)
                } else {
                    0.0
                }
            };
            let fc_hi = fc.hi;
            let mut dot_lo = 0.0_f64;
            for k in 0..3 {
                let d = sub_o(I::point(c[k]), I::point(p[k]));
                let term = mul_o(I::point(gm[k]), d);
                dot_lo = add_dir(dot_lo, term.lo, false);
            }
            let upper = add_dir(add_dir(add_dir(fc_hi, stray, true), mul_up(gm_norm_up, r), true), -dot_lo, true);
            if upper < 0.0 {
                return true;
            }
        }
        let axis = (0..3)
            .filter(|&k| {
                let mid = lo[k] + 0.5 * (hi[k] - lo[k]);
                lo[k] < mid && mid < hi[k]
            })
            .max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b])));
        let Some(axis) = axis else {
            return false;
        };
        let mid = lo[axis] + 0.5 * (hi[axis] - lo[axis]);
        let (l1, mut h1) = (lo, hi);
        let (mut l2, h2) = (lo, hi);
        h1[axis] = mid;
        l2[axis] = mid;
        recurse(side, p, r, r_sq_up, l1, h1, budget) && recurse(side, p, r, r_sq_up, l2, h2, budget)
    }
    recurse(side, p_local, r, r_sq_up, lo, hi, &mut budget)
}
