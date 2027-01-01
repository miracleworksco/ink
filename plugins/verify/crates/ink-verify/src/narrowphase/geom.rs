//! Vector helpers, tape selection, surface projection, and box geometry shared by the bounds.

use super::side::{Cell, Half, MAX_HALVES};
use crate::octree::SdfOctree;
use crate::rigid::RigidTransform;
use crate::scene::LocalShape;
pub(super) use crate::swept::unit_stable as v_unit;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad};
use ink_core::interval::{I, add_dir, add_o, div_o, mul_o};
use ink_core::tape::Tape;
pub(super) use ink_core::v3::{add as v_add, dot as v_dot, scale as v_scale, sub as v_sub};
use std::sync::Arc;

#[inline]
pub(crate) fn v_norm(a: V3) -> f64 {
    let m = a[0].abs().max(a[1].abs()).max(a[2].abs());
    if !(m > 0.0) {
        return 0.0;
    }
    if !m.is_finite() {
        return f64::INFINITY;
    }
    let (x, y, z) = (a[0] / m, a[1] / m, a[2] / m);
    m * (x * x + y * y + z * z).sqrt()
}
#[inline]
pub(super) fn clamp_to(p: V3, lo: V3, hi: V3) -> V3 {
    [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1]), p[2].clamp(lo[2], hi[2])]
}

/// Covers the rounding of a few float operations on values of size `x` (mm).
#[inline]
pub(super) fn slack(x: f64) -> f64 {
    1.0e-11 * (1.0 + x.abs())
}

#[inline]
pub fn dist3(a: V3, b: V3) -> f64 {
    v_norm(v_sub(a, b))
}

#[inline]
fn contains_box(outer: &Aabb, inner: &Aabb) -> bool {
    (0..3).all(|k| inner.lo[k] >= outer.lo[k] && inner.hi[k] <= outer.hi[k])
}

/// The octree's tapes are narrowed to their boxes, the root's to the shape's bounds: outside
/// those bounds only the full tape is the field.
pub(super) fn tape_for_box<'a>(shape: &'a LocalShape, oct: Option<&'a SdfOctree>, b: &Aabb) -> &'a Arc<Tape> {
    match oct {
        Some(o) if !o.nodes.is_empty() && contains_box(&o.nodes[0].aabb, b) => o.tape_over(b, &shape.tape),
        _ => &shape.tape,
    }
}

/// For the search's point evaluations, which steer it and prove nothing: a point a hair
/// outside the bounds (a surface point on them, after rounding) reads the nearest box's tape.
pub(super) fn tape_near_point<'a>(shape: &'a LocalShape, oct: Option<&'a SdfOctree>, p: V3) -> &'a Arc<Tape> {
    match oct {
        Some(o) if !o.nodes.is_empty() => {
            let root = &o.nodes[0].aabb;
            let q = clamp_to(p, root.lo, root.hi);
            if dist3(p, q) <= 1e-7 * (1.0 + root.diag()) { o.tape_at(q, &shape.tape) } else { &shape.tape }
        }
        _ => &shape.tape,
    }
}

/// Tapes this short are bounded faster directly than through an octree's narrowed copies.
pub(super) const SHORT_TAPE: usize = 256;

/// The shape's octree, for its narrowed tapes: not for a short tape, which gains nothing,
/// nor a time-dependent field, whose octree holds only at the time it was built.
pub(super) fn octree_of<'a>(shape: &'a LocalShape, ctx: &Ctx) -> Option<&'a SdfOctree> {
    (!shape.depends_on_t && shape.tape.len() > SHORT_TAPE).then(|| shape.octree(ctx))
}

/// Builds what `pair_query` reads of a shape besides its tape (its octree, where it uses
/// one), so a batch can build each shape's once up front instead of inside its first pair.
pub fn prepare_shape(shape: &LocalShape, ctx: &Ctx) {
    let _ = octree_of(shape, ctx);
}

/// World value and gradient `[f, gx, gy, gz]` of a placed shape.
pub(super) fn grad_world(shape: &LocalShape, oct: Option<&SdfOctree>, pose: &RigidTransform, ctx: &Ctx, p: V3) -> [f64; 4] {
    let q = pose.inv_apply_point(p);
    let g = eval_grad(tape_near_point(shape, oct, q), ctx, q);
    let w = pose.apply_vec([g[1], g[2], g[3]]);
    [g[0], w[0], w[1], w[2]]
}

/// Newton steps along the gradient; a step is capped where the gradient is small. None
/// where the steps do not reach the surface.
pub(super) fn project_in(shape: &LocalShape, oct: Option<&SdfOctree>, pose: &RigidTransform, ctx: &Ctx, mut p: V3, tol: f64, n_evals: &mut usize) -> Option<V3> {
    for _ in 0..32 {
        let g = grad_world(shape, oct, pose, ctx, p);
        *n_evals += 1;
        if !g[0].is_finite() {
            return None;
        }
        if g[0].abs() <= tol {
            return Some(p);
        }
        let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
        if !(n2 > 1e-24 && n2.is_finite()) {
            return None;
        }
        let mut step = g[0] / n2;
        let len = step.abs() * n2.sqrt();
        let cap = 4.0 * g[0].abs() + 1e-9;
        if len > cap {
            step *= cap / len;
        }
        p = [p[0] - step * g[1], p[1] - step * g[2], p[2] - step * g[3]];
        if !p.iter().all(|x| x.is_finite()) {
            return None;
        }
    }
    None
}

/// Rigid map between two local frames: `x_to = m x_from + d`.
pub(super) struct Rel {
    m: [[f64; 3]; 3],
    pub(super) abs: [[f64; 3]; 3],
    pub(super) d: V3,
}

impl Rel {
    pub(super) fn new(from: &RigidTransform, to: &RigidTransform) -> Self {
        let mut m = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] = to.r[0][i] * from.r[0][j] + to.r[1][i] * from.r[1][j] + to.r[2][i] * from.r[2][j];
            }
        }
        let d = to.inv_apply_vec(v_sub(from.t, to.t));
        let abs = m.map(|row| row.map(f64::abs));
        Self { m, abs, d }
    }
    #[inline]
    pub(super) fn vec(&self, v: V3) -> V3 {
        std::array::from_fn(|i| self.m[i][0] * v[0] + self.m[i][1] * v[1] + self.m[i][2] * v[2])
    }
    #[inline]
    pub(super) fn vec_inv(&self, v: V3) -> V3 {
        std::array::from_fn(|j| self.m[0][j] * v[0] + self.m[1][j] * v[1] + self.m[2][j] * v[2])
    }
    #[inline]
    pub(super) fn point(&self, p: V3) -> V3 {
        v_add(self.vec(p), self.d)
    }
    /// Centre and half extents of the box enclosing the image of a box.
    #[inline]
    pub(super) fn enclose(&self, c: V3, h: V3) -> (V3, V3) {
        (self.point(c), std::array::from_fn(|i| self.abs[i][0] * h[0] + self.abs[i][1] * h[1] + self.abs[i][2] * h[2]))
    }
}

/// Gap between two boxes of one frame, and the per-axis offset from the first to the second.
/// Uses overflow-safe halved subtraction so huge centers (e.g. ±2^1023) never overflow to +inf.
#[inline]
pub(super) fn box_gap(ca: V3, ha: V3, cb: V3, hb: V3) -> (f64, V3) {
    let dir: V3 = std::array::from_fn(|k| {
        let d = cb[k] - ca[k];
        if d.is_finite() {
            let h_sum = add_dir(ha[k], hb[k], true);
            let free = add_dir(d.abs(), -h_sum, false);
            if free > 0.0 { free.copysign(d) } else { 0.0 }
        } else {
            let d_half = 0.5 * cb[k] - 0.5 * ca[k];
            let h_half = add_dir(0.5 * ha[k], 0.5 * hb[k], true);
            let free_half = add_dir(d_half.abs(), -h_half, false);
            if free_half > 0.0 { (2.0 * free_half).min(f64::MAX).copysign(d_half) } else { 0.0 }
        }
    });
    let norm = v_norm(dir);
    (if norm.is_finite() { norm } else { f64::MAX }, dir)
}

/// At most the largest `n . x` over `|x_k| <= h_k` with `g . x <= tau`: for every
/// `lambda >= 0`, `n . x <= lambda tau + sum |n_k - lambda g_k| h_k`. With the `lambda` used.
#[inline]
fn support(n: V3, h: V3, half: Option<(V3, f64)>) -> (f64, f64) {
    let base = n[0].abs() * h[0] + n[1].abs() * h[1] + n[2].abs() * h[2];
    if !base.is_finite() {
        return (f64::INFINITY, 0.0);
    }
    let base_up = base + slack(base);
    if !base_up.is_finite() {
        return (f64::INFINITY, 0.0);
    }
    let Some((g, tau)) = half else { return (base_up, 0.0) };
    if !(tau.is_finite() && g.iter().all(|v| v.is_finite())) {
        return (base_up, 0.0);
    }
    let mut best = (base_up, 0.0);
    for k in 0..3 {
        if g[k] != 0.0 {
            let lam = n[k] / g[k];
            if lam > 0.0 && lam.is_finite() {
                let lt = lam * tau;
                let rem = (n[0] - lam * g[0]).abs() * h[0] + (n[1] - lam * g[1]).abs() * h[1] + (n[2] - lam * g[2]).abs() * h[2];
                let v = lt + rem;
                let sv = slack(lt.abs() + rem);
                let v_up = v + sv;
                if lt.is_finite() && rem.is_finite() && sv.is_finite() && v_up.is_finite() && v_up < best.0 {
                    best = (v_up, lam);
                }
            }
        }
    }
    best
}

/// The box enclosing the part of `[lo, hi]` with `g . (x - c) <= tau`; None where no part is.
/// Uses IEEE-754 directed interval rounding so finite cancellation or overflow never discards
/// a non-empty box.
pub(super) fn clip_box(mut lo: V3, mut hi: V3, g: V3, c: V3, tau: f64) -> Option<(V3, V3)> {
    if !(tau.is_finite() && g.iter().all(|v| v.is_finite()) && c.iter().all(|v| v.is_finite()) && lo.iter().all(|v| v.is_finite()) && hi.iter().all(|v| v.is_finite())) {
        return Some((lo, hi));
    }
    let mut gc = I::point(0.0);
    for k in 0..3 {
        gc = add_o(gc, mul_o(I::point(g[k]), I::point(c[k])));
    }
    let t_hi = add_o(I::point(tau), gc).hi;
    let mins: V3 = std::array::from_fn(|k| mul_o(I::point(g[k]), I::point(lo[k])).lo.min(mul_o(I::point(g[k]), I::point(hi[k])).lo));
    let total_lo = add_dir(add_dir(mins[0], mins[1], false), mins[2], false);
    if !(t_hi.is_finite() && total_lo.is_finite()) {
        return Some((lo, hi));
    }
    if total_lo > t_hi {
        return None;
    }
    for k in 0..3 {
        if g[k] != 0.0 {
            let other_lo = add_dir(mins[(k + 1) % 3], mins[(k + 2) % 3], false);
            let rhs_hi = add_dir(t_hi, -other_lo, true);
            if !rhs_hi.is_finite() {
                continue;
            }
            let q = div_o(I::point(rhs_hi), I::point(g[k]));
            if g[k] > 0.0 {
                if q.hi.is_finite() {
                    hi[k] = hi[k].min(q.hi);
                }
            } else if q.lo.is_finite() {
                lo[k] = lo[k].max(q.lo);
            }
        }
    }
    (0..3).all(|k| lo[k] <= hi[k]).then_some((lo, hi))
}

/// `support` with several half-spaces, all of which hold: for any weights `lambda_i >= 0`,
/// `n . x <= sum lambda_i tau_i + sum |n_k - sum lambda_i g_ik| h_k`. The tightest single
/// one, then a few rounds lowering one weight at a time, which reaches a corner's own
/// support where each half-space alone leaves the box's slack along the others.
pub(super) fn support_of(n: V3, h: V3, halves: &[Half]) -> f64 {
    let mut best = support(n, h, None).0;
    if !best.is_finite() {
        return f64::INFINITY;
    }
    for x in halves {
        best = best.min(support(n, h, Some((x.g, x.tau))).0);
    }
    if halves.len() < 2 {
        return best;
    }
    let mut lam = [0.0f64; MAX_HALVES];
    let mut rest = n;
    for _ in 0..2 {
        for (i, x) in halves.iter().enumerate() {
            // Without this half-space's share, its best weight alone.
            let free = v_add(rest, v_scale(x.g, lam[i]));
            if !free.iter().all(|v| v.is_finite()) {
                return best;
            }
            let (_, l) = support(free, h, Some((x.g, x.tau)));
            let next_rest = v_sub(free, v_scale(x.g, l));
            if !next_rest.iter().all(|v| v.is_finite()) {
                return best;
            }
            lam[i] = l;
            rest = next_rest;
        }
    }
    let mut lt_sum = 0.0;
    let mut lt_abs = 0.0;
    for (x, l) in halves.iter().zip(lam) {
        let lt = l * x.tau;
        if !lt.is_finite() {
            return best;
        }
        lt_sum += lt;
        lt_abs += lt.abs();
    }
    let rem = rest[0].abs() * h[0] + rest[1].abs() * h[1] + rest[2].abs() * h[2];
    let joint = lt_sum + rem;
    let sj = slack(lt_abs + rem);
    let joint_up = joint + sj;
    if lt_sum.is_finite() && rem.is_finite() && sj.is_finite() && joint_up.is_finite() { best.min(joint_up) } else { best }
}

/// The part of a cell that can hold a point of another box (centre `c`, half extents `h`,
/// in the cell's frame) and of that box's half-spaces. Outer None: no such point. Inner
/// None: the part is not much smaller than the cell, so its range would say nothing new.
pub(super) fn clip_part(cell: &Cell, c: V3, h: V3, halves: &[(V3, f64)], s: f64) -> Option<Option<(V3, V3)>> {
    if !(s.is_finite() && c.iter().all(|v| v.is_finite()) && h.iter().all(|v| v.is_finite())) {
        return Some(None);
    }
    let mut lo: V3 = std::array::from_fn(|k| cell.lo[k].max(c[k] - h[k] - s));
    let mut hi: V3 = std::array::from_fn(|k| cell.hi[k].min(c[k] + h[k] + s));
    if !(lo.iter().all(|v| v.is_finite()) && hi.iter().all(|v| v.is_finite())) {
        return Some(None);
    }
    if !(0..3).all(|k| lo[k] <= hi[k]) {
        return None;
    }
    for &(g, tau) in halves {
        (lo, hi) = clip_box(lo, hi, g, c, tau)?;
    }
    let smaller = (0..3).any(|k| hi[k] - lo[k] < 0.75 * (cell.hi[k] - cell.lo[k]));
    Some(smaller.then_some((lo, hi)))
}
