//! Implication proofs: show a shifted part stays inside the shape over a box.

use super::shifts::{dot_grad, hull_box, shift_box};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad};
use ink_core::graph::BinOp;
use ink_core::interval::{I, add_o, mag, mul_o, sub_o};
use ink_core::tape::{Op, Tape};
use std::sync::Arc;

/// q(p, u) = p + u dir + shift on tracked axes (else fixed + shift); with `proj`, (p_x, p_y) projected
/// onto the line through p along (ex, ey) at coordinate u.
#[derive(Clone, Copy)]
pub(super) struct MapP {
    pub(super) tracked: [bool; 3],
    pub(super) fixed: [I; 3],
    pub(super) dir: V3,
    pub(super) u_lo: f64,
    pub(super) u_hi: f64,
    pub(super) shift: V3,
    pub(super) proj: Option<[f64; 2]>,
}

impl MapP {
    pub(super) fn sweep(dir: V3, u_lo: f64, u_hi: f64) -> Self {
        Self { tracked: [true; 3], fixed: [I::point(0.0); 3], dir, u_lo, u_hi, shift: [0.0; 3], proj: None }
    }

    pub(super) fn with_fixed(mut self, axis: usize, range: I) -> Self {
        self.tracked[axis] = false;
        self.fixed[axis] = range;
        self.dir[axis] = 0.0;
        self.shift[axis] = 0.0;
        self
    }

    pub(super) fn shifted(mut self, v: V3) -> Self {
        for k in 0..3 {
            self.shift[k] += v[k];
        }
        self
    }

    fn proj_coeffs([ex, ey]: [f64; 2]) -> (I, I, I) {
        let ex_i = I::point(ex);
        let ey_i = I::point(ey);
        let cxx = sub_o(I::point(1.0), mul_o(ex_i, ex_i));
        let cyy = sub_o(I::point(1.0), mul_o(ey_i, ey_i));
        let cxy = mul_o(ex_i, ey_i);
        (cxx, cyy, cxy)
    }

    pub(super) fn image(&self, b: [I; 3]) -> [I; 3] {
        self.image_at(b, I::new(self.u_lo, self.u_hi))
    }

    fn image_at(&self, b: [I; 3], u_iv: I) -> [I; 3] {
        if let Some([ex, ey]) = self.proj {
            let (cxx, cyy, cxy) = Self::proj_coeffs([ex, ey]);
            let qx = add_o(add_o(sub_o(mul_o(cxx, b[0]), mul_o(cxy, b[1])), mul_o(u_iv, I::point(ex))), I::point(self.shift[0]));
            let qy = add_o(add_o(sub_o(mul_o(cyy, b[1]), mul_o(cxy, b[0])), mul_o(u_iv, I::point(ey))), I::point(self.shift[1]));
            let qz_base = if self.tracked[2] { add_o(b[2], mul_o(u_iv, I::point(self.dir[2]))) } else { self.fixed[2] };
            let qz = add_o(qz_base, I::point(self.shift[2]));
            return [qx, qy, qz];
        }
        std::array::from_fn(|k| {
            let base = if self.tracked[k] { add_o(b[k], mul_o(u_iv, I::point(self.dir[k]))) } else { self.fixed[k] };
            add_o(base, I::point(self.shift[k]))
        })
    }

    fn tracked_dir(&self) -> V3 {
        if let Some([ex, ey]) = self.proj {
            [ex, ey, if self.tracked[2] { self.dir[2] } else { 0.0 }]
        } else {
            std::array::from_fn(|k| if self.tracked[k] { self.dir[k] } else { 0.0 })
        }
    }
}

/// forall p in b, u: f_b(p) < 0 => g(q(p, u)) < 0.
pub(super) fn implies_inside(f_b: &Arc<Tape>, g: &Arc<Tape>, ctx: &Ctx, b: [I; 3], map: MapP, bed_z: Option<f64>) -> bool {
    implies_inside_in(f_b, g, ctx, b, map, 0, bed_z, &mut 32)
}

pub(super) fn implies_inside_in(f_b: &Arc<Tape>, g: &Arc<Tape>, ctx: &Ctx, b: [I; 3], map: MapP, depth: u32, bed_z: Option<f64>, budget: &mut usize) -> bool {
    let Some(rem) = budget.checked_sub(1) else { return false };
    *budget = rem;
    let q_box = map.image(b);
    if let Some(zb) = bed_z {
        if q_box[2].hi <= zb {
            return true;
        }
        let mut q_above = q_box;
        if q_above[2].lo < zb {
            q_above[2] = I::new(zb, q_above[2].hi);
        }
        if eval_interval(g, ctx, q_above, None).all_inside() {
            return true;
        }
        // g <= 0 on z = zb and dg/dz < 0 above it give g < 0 for every q_z > zb.
        if q_above[2].hi > zb && q_above[2].lo == zb {
            let q_bed = [q_above[0], q_above[1], I::point(zb)];
            if eval_interval(g, ctx, q_bed, None).hi <= 0.0 {
                let gg = eval_interval_grad(g, ctx, q_above);
                if gg.d[2].lo.is_finite() && gg.d[2].hi < 0.0 {
                    return true;
                }
                // Split at quarters, away from an interior abs kink at the midpoint.
                let g_reads = g.space_read();
                if !g_reads[0] && !g_reads[1] && g_reads[2] && map.proj.is_none() && map.tracked[2] && map.dir[2] <= 0.0 && map.u_lo == 0.0 && map.shift[2] == 0.0 {
                    let mid_z = q_above[2].mid();
                    let q1 = I::new(zb, mid_z).mid();
                    let q3 = I::new(mid_z, q_above[2].hi).mid();
                    if zb < q1 && q1 < q3 && q3 < q_above[2].hi {
                        let bot = [q_above[0], q_above[1], I::new(zb, q1)];
                        let mid = [q_above[0], q_above[1], I::new(q1, q3)];
                        let top = [q_above[0], q_above[1], I::new(q3, q_above[2].hi)];
                        let bot_ok = eval_interval(g, ctx, bot, None).all_inside() || {
                            let gb = eval_interval_grad(g, ctx, bot);
                            gb.d[2].lo.is_finite() && gb.d[2].hi < 0.0
                        };
                        if bot_ok && eval_interval(g, ctx, mid, None).all_inside() {
                            let top_ok = eval_interval(g, ctx, top, None).all_inside() || {
                                let gt = eval_interval_grad(g, ctx, top);
                                gt.d[2].lo >= 0.0 && gt.d[2].hi.is_finite() && implies_inside_in(f_b, g, ctx, b, MapP { u_hi: 0.0, ..map }, depth + 1, None, budget)
                            };
                            if top_ok {
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }
    if eval_interval(f_b, ctx, b, None).none_inside() || eval_interval(g, ctx, q_box, None).all_inside() {
        return true;
    }
    if mvf_implies(f_b, g, ctx, b, map, q_box) {
        return true;
    }
    if depth >= 6 || *budget == 0 {
        return false;
    }
    match split_top(g) {
        TopOp::Unwrap(sub) => return implies_inside_in(f_b, &sub, ctx, b, map, depth + 1, bed_z, budget),
        TopOp::And(g1, g2) => {
            return implies_inside_in(f_b, &g1, ctx, b, map, depth + 1, bed_z, budget) && implies_inside_in(f_b, &g2, ctx, b, map, depth + 1, bed_z, budget);
        }
        TopOp::Or(g1, g2) => {
            return implies_inside_in(f_b, &g1, ctx, b, map, depth + 1, bed_z, budget) || implies_inside_in(f_b, &g2, ctx, b, map, depth + 1, bed_z, budget);
        }
        TopOp::Leaf => {}
    }
    // Or(A, B) < 0 => g < 0 iff both imply g; And(A, B) < 0 => g < 0 if either does.
    match split_top(f_b) {
        TopOp::Unwrap(sub) => return implies_inside_in(&sub, g, ctx, b, map, depth + 1, bed_z, budget),
        TopOp::Or(f1, f2) => {
            return implies_inside_in(&f1, g, ctx, b, map, depth + 1, bed_z, budget) && implies_inside_in(&f2, g, ctx, b, map, depth + 1, bed_z, budget);
        }
        TopOp::And(f1, f2) => {
            return implies_inside_in(&f1, g, ctx, b, map, depth + 1, bed_z, budget) || implies_inside_in(&f2, g, ctx, b, map, depth + 1, bed_z, budget);
        }
        TopOp::Leaf => {}
    }
    false
}

/// Find alpha > 0 with alpha f_b(p) - g(q(p, u)) >= 0 over b and u.
pub(super) fn mvf_implies(f_b: &Tape, g: &Tape, ctx: &Ctx, b: [I; 3], map: MapP, q_box: [I; 3]) -> bool {
    let g_reads = g.space_read();
    if map.proj.is_none() && f_b.same(g) && (0..3).all(|k| !g_reads[k] || (map.tracked[k] && map.shift[k] == 0.0 && (map.dir[k] == 0.0 || map.u_lo == map.u_hi))) {
        let u0 = map.u_lo;
        if (0..3).all(|k| !g_reads[k] || (u0 * map.dir[k] == 0.0)) {
            return true;
        }
    }
    let c: V3 = std::array::from_fn(|k| b[k].mid());
    let half: V3 = std::array::from_fn(|k| sub_o(I::point(b[k].hi), I::point(c[k])).hi.max(sub_o(I::point(c[k]), I::point(b[k].lo)).hi));
    let fc = eval_interval(f_b, ctx, c.map(I::point), None);
    if !(fc.lo.is_finite() && fc.hi.is_finite()) {
        return false;
    }
    let gf = eval_interval_grad(f_b, ctx, b);
    let gg = eval_interval_grad(g, ctx, q_box);
    // g(p + shift + u dir) - g(p) = zeta . shift + u (zeta . dir) for one subgradient zeta: u stays factored.
    if map.proj.is_none() && f_b.same(g) && (0..3).all(|k| !g_reads[k] || map.tracked[k]) {
        let hull = hull_box(b, q_box);
        let gh = eval_interval_grad(g, ctx, hull);
        let shift_m: V3 = std::array::from_fn(|k| if g_reads[k] { map.shift[k] } else { 0.0 });
        let dir_m: V3 = std::array::from_fn(|k| if g_reads[k] { map.dir[k] } else { 0.0 });
        if let (Some(st), Some(dt)) = (dot_grad(&gh, shift_m), dot_grad(&gh, dir_m)) {
            let rise = add_o(st, mul_o(I::new(map.u_lo, map.u_hi), dt));
            if rise.hi <= 0.0 {
                return true;
            }
        }
    }
    let (u_eval, u_err) = if map.u_hi > map.u_lo {
        let Some(du) = dot_grad(&gg, map.tracked_dir()) else { return false };
        if du.hi <= 0.0 {
            (map.u_lo, 0.0)
        } else if du.lo >= 0.0 {
            (map.u_hi, 0.0)
        } else {
            let u_iv = I::new(map.u_lo, map.u_hi);
            let u_mid = u_iv.mid();
            if !(u_mid.is_finite() && u_iv.contains(u_mid)) {
                return false;
            }
            let u_half = sub_o(I::point(map.u_hi), I::point(u_mid)).hi.max(sub_o(I::point(u_mid), I::point(map.u_lo)).hi);
            if !u_half.is_finite() {
                return false;
            }
            let du_max = du.lo.abs().max(du.hi.abs());
            (u_mid, mul_o(I::point(du_max), I::point(u_half)).hi)
        }
    } else {
        (map.u_lo, 0.0)
    };
    if !u_err.is_finite() {
        return false;
    }
    let gc = eval_interval(g, ctx, map.image_at(c.map(I::point), I::point(u_eval)), None);
    if !(gc.lo.is_finite() && gc.hi.is_finite()) {
        return false;
    }
    let gg_p: [I; 3] = if let Some([ex, ey]) = map.proj {
        let (cxx, cyy, cxy) = MapP::proj_coeffs([ex, ey]);
        let gpx = sub_o(mul_o(cxx, gg.d[0]), mul_o(cxy, gg.d[1]));
        let gpy = sub_o(mul_o(cyy, gg.d[1]), mul_o(cxy, gg.d[0]));
        let gpz = if map.tracked[2] { gg.d[2] } else { I::point(0.0) };
        [gpx, gpy, gpz]
    } else {
        std::array::from_fn(|k| if map.tracked[k] { gg.d[k] } else { I::point(0.0) })
    };
    {
        let mut err0 = u_err;
        let mut ok0 = true;
        for k in 0..3 {
            if map.proj.is_some() || map.tracked[k] {
                if !(gg_p[k].lo.is_finite() && gg_p[k].hi.is_finite()) {
                    ok0 = false;
                    break;
                }
                let dk_max = gg_p[k].lo.abs().max(gg_p[k].hi.abs());
                err0 = add_o(I::point(err0), mul_o(I::point(dk_max), I::point(half[k]))).hi;
            }
        }
        if ok0 && err0.is_finite() && add_o(I::point(gc.hi), I::point(err0)).hi < 0.0 {
            return true;
        }
    }
    let check_alpha = |alpha: f64| -> bool {
        if !(alpha > 0.0 && alpha.is_finite()) {
            return false;
        }
        let hc = sub_o(mul_o(I::point(alpha), fc), gc);
        let mut err = u_err;
        for k in 0..3 {
            let gfk = mul_o(I::point(alpha), gf.d[k]);
            let dk = sub_o(gfk, gg_p[k]);
            if !(dk.lo.is_finite() && dk.hi.is_finite()) {
                return false;
            }
            let dk_max = dk.lo.abs().max(dk.hi.abs());
            err = add_o(I::point(err), mul_o(I::point(dk_max), I::point(half[k]))).hi;
        }
        err.is_finite() && sub_o(I::point(hc.lo), I::point(err)).lo >= 0.0
    };
    if check_alpha(1.0) {
        return true;
    }
    let nf = (0..3).map(|k| gf.d[k].mid().powi(2)).sum::<f64>().sqrt();
    let ng = (0..3).map(|k| gg_p[k].mid().powi(2)).sum::<f64>().sqrt();
    if nf > 1e-12 && ng > 1e-12 && nf.is_finite() && ng.is_finite() {
        let alpha = ng / nf;
        if (alpha - 1.0).abs() > 1e-9 && check_alpha(alpha) {
            return true;
        }
    }
    false
}

pub(super) enum TopOp {
    /// max(a, b) or -min(a, b): both must be < 0.
    And(Arc<Tape>, Arc<Tape>),
    /// min(a, b) or -max(a, b): either may be < 0.
    Or(Arc<Tape>, Arc<Tape>),
    Unwrap(Arc<Tape>),
    Leaf,
}

pub(super) fn split_top(t: &Arc<Tape>) -> TopOp {
    let Some(mut idx) = t.ssa.len().checked_sub(1) else { return TopOp::Leaf };
    let mut neg = false;
    let mut stripped = false;
    for _ in 0..8 {
        let ins = &t.ssa[idx];
        match ins.op {
            Op::Tag(_) | Op::Lipschitz | Op::Real => {
                stripped = true;
                idx = ins.a as usize;
            }
            Op::Un(ink_core::graph::UnOp::Neg) => {
                if neg {
                    stripped = true;
                }
                neg = !neg;
                idx = ins.a as usize;
            }
            Op::Bin(op @ (BinOp::Max | BinOp::Emax | BinOp::Min)) => {
                let [a, b] = [ins.a, ins.b].map(|i| Arc::new(t.cone_terms(&[(i as usize, !neg)])));
                return if (op == BinOp::Min) ^ neg { TopOp::Or(a, b) } else { TopOp::And(a, b) };
            }
            _ => {
                return if stripped { TopOp::Unwrap(Arc::new(t.cone_terms(&[(idx, !neg)]))) } else { TopOp::Leaf };
            }
        }
    }
    TopOp::Leaf
}

pub(super) fn collect_terms(t: &Arc<Tape>, conjunction: bool, levels: u32, out: &mut Vec<Arc<Tape>>) {
    if levels > 0 {
        match (conjunction, split_top(t)) {
            (true, TopOp::And(a, b)) | (false, TopOp::Or(a, b)) => {
                collect_terms(&a, conjunction, levels - 1, out);
                collect_terms(&b, conjunction, levels - 1, out);
                return;
            }
            (_, TopOp::Unwrap(sub)) => {
                out.push(sub);
                return;
            }
            _ => {}
        }
    }
    out.push(t.clone());
}

/// Find alpha > 0 with phi(q + v_a) + alpha psi(q + v_b) < 0 on q_box.
pub(super) fn oppose_under_shifts(phi: &Tape, psi: &Tape, ctx: &Ctx, q_box: [I; 3], v_a: V3, v_b: V3) -> bool {
    let c: V3 = std::array::from_fn(|k| q_box[k].mid());
    let half: V3 = std::array::from_fn(|k| sub_o(I::point(q_box[k].hi), I::point(c[k])).hi.max(sub_o(I::point(c[k]), I::point(q_box[k].lo)).hi));
    let qa = shift_box(q_box, v_a);
    let qb = shift_box(q_box, v_b);
    let phi_c = eval_interval(phi, ctx, shift_box(c.map(I::point), v_a), None);
    let psi_c = eval_interval(psi, ctx, shift_box(c.map(I::point), v_b), None);
    if !(phi_c.hi.is_finite() && psi_c.hi.is_finite()) {
        return false;
    }
    let g_phi = eval_interval_grad(phi, ctx, qa);
    let g_psi = eval_interval_grad(psi, ctx, qb);
    let check_alpha = |alpha: f64| -> bool {
        if !(alpha > 0.0 && alpha.is_finite()) {
            return false;
        }
        let sum_c = add_o(phi_c, mul_o(I::point(alpha), psi_c));
        let mut err = 0.0f64;
        for k in 0..3 {
            let dk = add_o(g_phi.d[k], mul_o(I::point(alpha), g_psi.d[k]));
            if !(dk.lo.is_finite() && dk.hi.is_finite()) {
                return false;
            }
            let dk_max = dk.lo.abs().max(dk.hi.abs());
            err = add_o(I::point(err), mul_o(I::point(dk_max), I::point(half[k]))).hi;
        }
        err.is_finite() && add_o(I::point(sum_c.hi), I::point(err)).hi < 0.0
    };
    if check_alpha(1.0) {
        return true;
    }
    let np = (0..3).map(|k| g_phi.d[k].mid().powi(2)).sum::<f64>().sqrt();
    let nq = (0..3).map(|k| g_psi.d[k].mid().powi(2)).sum::<f64>().sqrt();
    if np > 1e-12 && nq > 1e-12 && np.is_finite() && nq.is_finite() {
        let alpha = np / nq;
        if (alpha - 1.0).abs() > 1e-9 && check_alpha(alpha) {
            return true;
        }
    }
    false
}

/// f_b(p) < 0 => phi(q + v_a) < 0 or psi(q + v_b) < 0 at every q = q(p, u): certified by
/// beta f_b(p) - phi(q + v_a) - alpha psi(q + v_b) >= 0 (beta > 0; or > 0 with beta = 0) over b and u,
/// in mean-value form. A segment handed from one branch of a union to another at a place that
/// moves with p (a gusset meeting a wall) is covered pointwise, without splitting it there.
pub(super) fn oppose_given(f_b: &Tape, phi: &Tape, psi: &Tape, ctx: &Ctx, b: [I; 3], map: MapP, v_a: V3, v_b: V3) -> bool {
    let ok_dom = map.proj.is_none()
        && map.tracked.iter().all(|&t| t)
        && map.u_lo.is_finite()
        && map.u_hi.is_finite()
        && map.u_lo <= map.u_hi
        && b.iter().all(|iv| iv.is_finite() && iv.lo <= iv.hi);
    if !ok_dom {
        return false;
    }
    let (ma, mb) = (map.shifted(v_a), map.shifted(v_b));
    let c: V3 = std::array::from_fn(|k| b[k].mid());
    let half: V3 = std::array::from_fn(|k| sub_o(I::point(b[k].hi), I::point(c[k])).hi.max(sub_o(I::point(c[k]), I::point(b[k].lo)).hi));
    let u_iv = I::new(map.u_lo, map.u_hi);
    let u_m = u_iv.mid();
    let u_half = sub_o(I::point(map.u_hi), I::point(u_m)).hi.max(sub_o(I::point(u_m), I::point(map.u_lo)).hi);
    if !(u_m.is_finite() && u_iv.contains(u_m) && u_half.is_finite() && (0..3).all(|k| c[k].is_finite() && b[k].contains(c[k]) && half[k].is_finite())) {
        return false;
    }
    let at = c.map(I::point);
    let fc = eval_interval(f_b, ctx, at, None);
    let pc = eval_interval(phi, ctx, ma.image_at(at, I::point(u_m)), None);
    let qc = eval_interval(psi, ctx, mb.image_at(at, I::point(u_m)), None);
    if !(pc.is_finite() && qc.is_finite()) {
        return false;
    }
    let gf = eval_interval_grad(f_b, ctx, b);
    let gp = eval_interval_grad(phi, ctx, ma.image(b));
    let gq = eval_interval_grad(psi, ctx, mb.image(b));
    let (Some(pu), Some(qu)) = (dot_grad(&gp, map.dir), dot_grad(&gq, map.dir)) else { return false };
    let check = |alpha: f64, beta: f64| -> bool {
        if !(alpha > 0.0 && alpha.is_finite() && beta >= 0.0 && beta.is_finite()) || (beta > 0.0 && !fc.is_finite()) {
            return false;
        }
        let (a, be) = (I::point(alpha), I::point(beta));
        let hc = if beta > 0.0 { sub_o(sub_o(mul_o(be, fc), pc), mul_o(a, qc)) } else { sub_o(I::point(0.0), add_o(pc, mul_o(a, qc))) };
        let du = add_o(pu, mul_o(a, qu));
        if !du.is_finite() {
            return false;
        }
        let mut err = mul_o(I::point(mag(du)), I::point(u_half)).hi;
        for k in 0..3 {
            let dk = if beta > 0.0 { sub_o(sub_o(mul_o(be, gf.d[k]), gp.d[k]), mul_o(a, gq.d[k])) } else { sub_o(I::point(0.0), add_o(gp.d[k], mul_o(a, gq.d[k]))) };
            if !dk.is_finite() {
                return false;
            }
            err = add_o(I::point(err), mul_o(I::point(mag(dk)), I::point(half[k]))).hi;
        }
        let lo = sub_o(I::point(hc.lo), I::point(err)).lo;
        err.is_finite() && hc.lo.is_finite() && if beta > 0.0 { lo >= 0.0 } else { lo > 0.0 }
    };
    // beta f - phi - alpha psi ~ 0 in slope at the middles: least squares in (beta, alpha).
    let (f, p, q) = ([0, 1, 2].map(|k| gf.d[k].mid()), [0, 1, 2].map(|k| gp.d[k].mid()), [0, 1, 2].map(|k| gq.d[k].mid()));
    let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let (ff, fq, qq, fp, qp) = (dot(f, f), dot(f, q), dot(q, q), dot(f, p), dot(q, p));
    let det = fq * fq - ff * qq;
    let mut tries = vec![(1.0, 1.0)];
    if qq > 0.0 {
        tries.push((-qp / qq, 0.0));
    }
    if det.abs() > 1e-12 * (ff * qq).max(f64::MIN_POSITIVE) {
        tries.push(((ff * qp - fq * fp) / det, (fq * qp - qq * fp) / det));
    }
    tries.into_iter().any(|(alpha, beta)| check(alpha, beta))
}
