use super::*;
use crate::query::print::shifts::{dot_grad, hull_box, raise_floor, shift_box, sweep_box};
use crate::query::proof::grow_box;
use ink_core::eval::eval_point;
use ink_core::interval::{div_o, mul_o};
use ink_core::sign::inside;

impl Support<'_> {
    /// A material point of the box, its middle or a corner, whose segment along `d` comes farther than `delta` from any
    /// material within `reach`: no search can show that all of them are held up along it.
    pub(in crate::query::print) fn falls_short(&self, d: V3, reach: f64) -> bool {
        let Self { f_b, f, ctx, b, bed_lo, delta } = *self;
        std::iter::once(b.map(|x| x.mid())).chain(box_corners(b)).filter(|&p| inside(eval_point(f_b, ctx, p))).any(|p| {
            let reach = reach.min(p[2] - bed_lo - delta);
            reach > 0.0
                && (1..=16).rev().any(|i| {
                    let s = reach * f64::from(i) / 16.0;
                    let q: V3 = std::array::from_fn(|k| p[k] + s * d[k]);
                    q[2] - bed_lo > delta && !inside(eval_point(f, ctx, q)) && eval_interval(f, ctx, grow_box(q.map(I::point), delta), None).none_inside()
                })
        })
    }

    /// dist(p + s d, M) <= delta for every p in b and s; `exact` iff zero tolerance was used.
    pub(in crate::query::print) fn prove_segment(&self, d: V3, s_lo: f64, mut s_hi: f64, start_in_s: bool, depth: u32, nodes: &mut usize) -> Option<bool> {
        let Self { f_b, f, ctx, b, bed_lo, delta } = *self;
        if s_hi <= s_lo {
            return Some(true);
        }
        *nodes = nodes.checked_sub(1)?;
        let e0 = sweep_box(b, d, I::new(s_lo, s_hi), [0.0; 3]);
        let above_bed = sub_o(I::point(e0[2].hi), I::point(bed_lo)).hi;
        if above_bed <= 0.0 {
            return Some(true);
        }
        let z_floor_tol = add_o(I::point(bed_lo), I::point(delta)).lo;
        let clamp_z = |bx, floor| if d[2] < 0.0 { raise_floor(bx, floor) } else { bx };
        if d[2] < 0.0 && e0[2].lo < bed_lo {
            let drop = -d[2];
            let s_bed_exact = div_o(sub_o(I::point(b[2].hi), I::point(bed_lo)), I::point(drop)).hi;
            if s_bed_exact < s_hi {
                s_hi = s_bed_exact;
            }
            if s_hi <= s_lo {
                return Some(true);
            }
        }

        let e0_exact = clamp_z(sweep_box(b, d, I::new(s_lo, s_hi), [0.0; 3]), bed_lo);
        if eval_interval(f, ctx, e0_exact, None).all_inside() {
            return Some(true);
        }
        if start_in_s && s_lo == 0.0 {
            let f_sub = signed(f, ctx, hull_box(b, e0_exact));
            let g = eval_interval_grad(&f_sub, ctx, e0_exact);
            if dot_grad(&g, d).is_some_and(|dd| dd.hi <= 0.0) {
                return Some(true);
            }
        }
        if start_in_s {
            let seg_map = MapP::sweep(d, s_lo, s_hi);
            let g_seg = signed(f, ctx, e0_exact);
            if implies_inside(f_b, &g_seg, ctx, b, seg_map, (d[2] < 0.0).then_some(bed_lo)) {
                return Some(true);
            }
        }

        if above_bed <= delta {
            return Some(false);
        }
        let mut clipped_with_tol = false;
        if d[2] < 0.0 && e0[2].lo < bed_lo + delta {
            let drop = -d[2];
            let s_bed_tol = div_o(sub_o(I::point(b[2].hi), add_o(I::point(bed_lo), I::point(delta))), I::point(drop)).hi;
            if s_bed_tol <= s_lo {
                return Some(false);
            }
            if s_bed_tol < s_hi {
                s_hi = s_bed_tol;
                clipped_with_tol = true;
            }
        }

        let qb_end = clamp_z(sweep_box(b, d, I::point(s_hi), [0.0; 3]), bed_lo);
        if sub_o(I::point(qb_end[2].lo), I::point(bed_lo)).lo > delta && eval_interval(f, ctx, grow_box(qb_end, delta), None).none_inside() {
            return None;
        }

        let e0 = if clipped_with_tol { clamp_z(sweep_box(b, d, I::new(s_lo, s_hi), [0.0; 3]), bed_lo) } else { e0_exact };
        if clipped_with_tol && eval_interval(f, ctx, e0, None).all_inside() {
            return Some(false);
        }
        if d[0] == 0.0 && d[1] == 0.0 && depth == 0 {
            if start_in_s && s_lo == 0.0 {
                if self.falls_short(d, s_hi) {
                    return None;
                }
                let base = MapP::sweep([0.0; 3], 0.0, 0.0).with_fixed(2, I::point(0.0));
                if let Some(r) = self.cond_vertical_column(base, s_hi, &[]) {
                    return Some(r == 0.0 && !clipped_with_tol);
                }
            } else if box_within_support(f, ctx, e0, bed_lo, delta).is_some() {
                return Some(false);
            }
        }

        if clipped_with_tol && start_in_s && s_lo == 0.0 {
            let f_sub = signed(f, ctx, hull_box(b, e0));
            let g = eval_interval_grad(&f_sub, ctx, e0);
            if dot_grad(&g, d).is_some_and(|dd| dd.hi <= 0.0) {
                return Some(false);
            }
        }

        if start_in_s {
            let seg_map = MapP::sweep(d, s_lo, s_hi);
            if clipped_with_tol {
                let g_seg = signed(f, ctx, e0);
                if implies_inside(f_b, &g_seg, ctx, b, seg_map, None) {
                    return Some(false);
                }
            }
            if delta > 0.0 && d[2] < 0.0 {
                let e0_tol_above = clamp_z(sweep_box(b, d, I::new(s_lo, s_hi), [0.0; 3]), z_floor_tol);
                let g_above = signed(f, ctx, e0_tol_above);
                if implies_inside(f_b, &g_above, ctx, b, seg_map, Some(z_floor_tol)) {
                    return Some(false);
                }
            }
            // Seams across slanted segments with search left (the first directions tried) also on
            // their pieces and with several faces handed over: a gusset's lookdown into its wall.
            let slanted = (d[0] != 0.0 || d[1] != 0.0) && *nodes > 0;
            if (depth == 0 || slanted) && self.seam_split(seg_map, slanted) {
                return Some(false);
            }
        }

        if delta > 0.0 && depth > 0 {
            let dxy = d[0].hypot(d[1]);
            if dxy > 1e-12
                && let Some(vh) = clamp_vec_norm([d[0] / dxy * 0.98 * delta, d[1] / dxy * 0.98 * delta, 0.0], delta)
            {
                let ev = clamp_z(shift_box(e0, vh), bed_lo);
                if eval_interval(f, ctx, ev, None).all_inside() {
                    return Some(false);
                }
                if start_in_s {
                    let seg_v = MapP::sweep(d, s_lo, s_hi).shifted(vh);
                    let ev_above = if d[2] < 0.0 { clamp_z(shift_box(e0, vh), z_floor_tol) } else { ev };
                    let gv = signed(f, ctx, ev_above);
                    if implies_inside(f_b, &gv, ctx, b, seg_v, (d[2] < 0.0).then_some(z_floor_tol)) {
                        return Some(false);
                    }
                }
            }
        }
        if delta > 0.0 && depth == 0 {
            let mid_s = 0.5 * (s_lo + s_hi);
            let q_mid = clamp_z(sweep_box(b, d, I::point(mid_s), [0.0; 3]), z_floor_tol);
            let mut shifts = Vec::with_capacity(5);
            let dxy = d[0].hypot(d[1]);
            if start_in_s && s_lo == 0.0 && dxy > 1e-12 {
                let (ux, uy) = (d[0] / dxy, d[1] / dxy);
                if let Some(vh) = clamp_vec_norm([ux * 0.98 * delta, uy * 0.98 * delta, 0.0], delta) {
                    shifts.push(vh);
                }
                let (sx, sy) = self.inward((ux, uy));
                let sn = sx.hypot(sy);
                if sn > 1e-12
                    && sn.is_finite()
                    && let Some(vb) = clamp_vec_norm([sx / sn * 0.98 * delta, sy / sn * 0.98 * delta, 0.0], delta)
                    && !shifts.contains(&vb)
                {
                    shifts.push(vb);
                }
            }
            let target = if start_in_s && s_lo == 0.0 { b } else { q_mid };
            for v in candidate_shifts(f, ctx, target, delta).into_iter().take(2) {
                if !shifts.contains(&v) {
                    shifts.push(v);
                }
            }
            let b_above = raise_floor(b, z_floor_tol);
            let e0_tol = clamp_z(sweep_box(b_above, d, I::new(s_lo, s_hi), [0.0; 3]), z_floor_tol);
            let f_b_above = if start_in_s && s_lo == 0.0 && (d[0] != 0.0 || d[1] != 0.0) { Some(signed(f_b, ctx, b_above)) } else { None };
            shifts.retain(|&v| norm(v) <= delta);
            // The cheap proof for each of them, before the search for any.
            for &v in &shifts {
                let ev = clamp_z(shift_box(e0_tol, v), bed_lo);
                if eval_interval(f, ctx, ev, None).all_inside() {
                    return Some(false);
                }
                if start_in_s && s_lo == 0.0 {
                    let e_shift = hull_box(b_above, shift_box(b_above, v));
                    let f_sub = signed(f, ctx, hull_box(e_shift, ev));
                    let g0 = eval_interval_grad(&f_sub, ctx, e_shift);
                    if let Some(gain) = dot_grad(&g0, v)
                        && gain.hi < 0.0
                        && sliced_descent(&f_sub, ctx, b_above, d, v, z_floor_tol, bed_lo, 0.0, s_hi, gain.hi, 0).is_some()
                    {
                        return Some(false);
                    }
                }
            }
            if let Some(f_b) = &f_b_above
                && shifts.iter().take(3).any(|&v| mvf_segment_sliced(f_b, f, ctx, b_above, d, v, z_floor_tol, 0.0, s_hi, 0, &mut 128))
            {
                return Some(false);
            }
        }

        let qa_end = clamp_z(sweep_box(b, d, I::point(s_lo), [0.0; 3]), bed_lo);
        let end_dist = |s_val: f64, q_end: [I; 3]| -> Option<f64> {
            if start_in_s && s_val == 0.0 {
                return Some(0.0);
            }
            if start_in_s {
                let emap = MapP::sweep(d, s_val, s_val);
                let dxy = d[0].hypot(d[1]);
                let mut extra = Vec::with_capacity(2);
                if dxy > 1e-12 {
                    let (ux, uy) = (d[0] / dxy, d[1] / dxy);
                    for frac in [0.98, -0.98] {
                        if let Some(v) = clamp_vec_norm([ux * frac * delta, uy * frac * delta, 0.0], delta) {
                            extra.push(v);
                        }
                    }
                }
                return self.cond_within_support_flat(emap, &extra, false);
            }
            if d[0] == 0.0 && d[1] == 0.0 { box_within_support(f, ctx, q_end, bed_lo, delta) } else { box_within_support_flat(f, ctx, q_end, bed_lo, delta, depth == 0) }
        };
        let ra = end_dist(s_lo, qa_end)?;
        let rb = end_dist(s_hi, qb_end)?;
        let seg_len = mul_o(I::point(norm(d)), sub_o(I::point(s_hi), I::point(s_lo))).hi;
        let two_delta = mul_o(I::point(2.0), I::point(delta)).lo;
        if add_o(add_o(I::point(ra), I::point(rb)), I::point(seg_len)).hi <= two_delta {
            return Some(false);
        }

        if *nodes < 2 || depth >= 6 || !(s_hi - s_lo > 1e-12 * s_hi.abs().max(delta)) {
            return None;
        }
        if depth == 0 && start_in_s {
            let c: V3 = std::array::from_fn(|k| b[k].mid());
            if inside(eval_point(f_b, ctx, c)) {
                for i in 1..8 {
                    let s = s_lo + (s_hi - s_lo) * (i as f64 / 8.0);
                    let q = [c[0] + s * d[0], c[1] + s * d[1], c[2] + s * d[2]];
                    if q[2] > bed_lo + delta && !inside(eval_point(f, ctx, q)) && eval_interval(f, ctx, grow_box(q.map(I::point), delta), None).none_inside() {
                        return None;
                    }
                }
            }
        }
        let mid = 0.5 * (s_lo + s_hi);
        if !(s_lo < mid && mid < s_hi) {
            return None;
        }
        let qm = clamp_z(sweep_box(b, d, I::point(mid), [0.0; 3]), bed_lo);
        end_dist(mid, qm)?;
        let a = self.prove_segment(d, s_lo, mid, start_in_s, depth + 1, nodes)?;
        let b_ok = self.prove_segment(d, mid, s_hi, start_in_s, depth + 1, nodes)?;
        Some(a && b_ok && !clipped_with_tol)
    }
}

fn sliced_descent(f_sub: &Tape, ctx: &Ctx, b_above: [I; 3], d: V3, v: V3, z_floor_tol: f64, z_floor_exact: f64, a: f64, b_s: f64, acc: f64, depth: u32) -> Option<f64> {
    let clamp = |bx, floor| if d[2] < 0.0 { raise_floor(bx, floor) } else { bx };
    let sub_e = clamp(shift_box(clamp(sweep_box(b_above, d, I::new(a, b_s), [0.0; 3]), z_floor_tol), v), z_floor_exact);
    let g = eval_interval_grad(f_sub, ctx, sub_e);
    let drift = dot_grad(&g, d)?;
    let ds = sub_o(I::point(b_s), I::point(a));
    let peak = add_o(I::point(acc), mul_o(ds, I::point(drift.hi.max(0.0)))).hi;
    if peak <= 0.0 {
        let end_acc = add_o(I::point(acc), mul_o(ds, I::point(drift.hi))).hi;
        return Some(end_acc.min(0.0));
    }
    if depth >= 4 {
        return None;
    }
    let m = 0.5 * (a + b_s);
    if !(a < m && m < b_s) {
        return None;
    }
    let acc_m = sliced_descent(f_sub, ctx, b_above, d, v, z_floor_tol, z_floor_exact, a, m, acc, depth + 1)?;
    sliced_descent(f_sub, ctx, b_above, d, v, z_floor_tol, z_floor_exact, m, b_s, acc_m, depth + 1)
}

fn mvf_segment_sliced(f_b: &Arc<Tape>, f: &Arc<Tape>, ctx: &Ctx, b_above: [I; 3], d: V3, v: V3, bed_tol: f64, a: f64, b_s: f64, depth: u32, nodes: &mut usize) -> bool {
    let Some(rest) = nodes.checked_sub(1) else { return false };
    *nodes = rest;
    let mut b_slice = b_above;
    if d[2] < 0.0 {
        let z_need = add_o(I::point(bed_tol), mul_o(I::point(a), I::point(-d[2]))).lo;
        if b_slice[2].hi <= z_need {
            return true;
        }
        if b_slice[2].lo < z_need {
            b_slice[2] = I::new(z_need, b_slice[2].hi);
        }
    }
    // Points with (p + s d)_z <= bed_tol are within delta of the bed.
    let z_bed_q = add_o(I::point(bed_tol), I::point(v[2])).lo;
    let map = MapP::sweep(d, a, b_s).shifted(v);
    if d[2] < 0.0 && map.image(b_slice)[2].hi <= z_bed_q {
        return true;
    }
    if depth == 0 {
        let c: V3 = std::array::from_fn(|k| b_slice[k].mid());
        let fc = eval_point(f_b, ctx, c);
        let qe = [c[0] + b_s * d[0] + v[0], c[1] + b_s * d[1] + v[1], c[2] + b_s * d[2] + v[2]];
        if qe[2] > z_bed_q && inside(fc) && !inside(eval_point(f, ctx, qe)) {
            return false;
        }
        for pt in box_corners(b_slice) {
            let fpt = eval_point(f_b, ctx, pt);
            if inside(fpt) {
                for part in [1.0, 0.5, 0.0, 0.25, 0.75] {
                    let s = a + part * (b_s - a);
                    let qpt = [pt[0] + s * d[0] + v[0], pt[1] + s * d[1] + v[1], pt[2] + s * d[2] + v[2]];
                    if qpt[2] > z_bed_q && eval_point(f, ctx, qpt) >= 0.0 {
                        return false;
                    }
                }
            }
        }
        let end_map = MapP::sweep(d, b_s, b_s).shifted(v);
        let mut q_end = end_map.image(b_slice);
        if d[2] < 0.0 {
            if q_end[2].hi > z_bed_q {
                if q_end[2].lo < z_bed_q {
                    q_end[2] = I::new(z_bed_q, q_end[2].hi);
                }
                let g_end = signed(f, ctx, q_end);
                if !implies_inside(f_b, &g_end, ctx, b_slice, end_map, Some(z_bed_q)) {
                    return false;
                }
            }
        } else {
            let g_end = signed(f, ctx, q_end);
            if !implies_inside(f_b, &g_end, ctx, b_slice, end_map, None) {
                return false;
            }
        }
    }
    let bed = (d[2] < 0.0).then_some(z_bed_q);
    let holds = |map: MapP| {
        let mut q = map.image(b_slice);
        if let Some(zb) = bed {
            if q[2].hi <= zb {
                return true;
            }
            q[2] = I::new(q[2].lo.max(zb), q[2].hi);
        }
        implies_inside(f_b, &signed(f, ctx, q), ctx, b_slice, map, bed)
    };
    if holds(map) {
        return true;
    }
    let m = 0.5 * (a + b_s);
    // A mean-value bound over a slice errs by its length times the spread of slopes along d, which
    // stays first order on a curved face exactly at the limit. Past three halvings, halve further
    // only where no sampled point leaves the material and the claim holds at the slice's middle,
    // so that length is all that is missing.
    let leaves = || {
        let ps = std::iter::once(b_slice.map(|x| x.mid())).chain(box_corners(b_slice)).filter(|&p| inside(eval_point(f_b, ctx, p)));
        ps.take(5).any(|p| {
            [a, m, b_s].into_iter().any(|u| {
                let q: V3 = std::array::from_fn(|k| p[k] + u * d[k] + v[k]);
                q[2] > z_bed_q && !inside(eval_point(f, ctx, q))
            })
        })
    };
    if depth >= 6 || *nodes < 2 || !(a < m && m < b_s) || (depth >= 3 && (leaves() || !holds(MapP::sweep(d, m, m).shifted(v)))) {
        return false;
    }
    mvf_segment_sliced(f_b, f, ctx, b_above, d, v, bed_tol, a, m, depth + 1, nodes) && mvf_segment_sliced(f_b, f, ctx, b_above, d, v, bed_tol, m, b_s, depth + 1, nodes)
}
