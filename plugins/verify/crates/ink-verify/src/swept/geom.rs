//! Vector and box helpers with outward rounding.

use super::PAD_MM;
use super::body::{Body, Work};
use crate::rigid::RigidTransform;
use crate::types::{Aabb, scale_pow2};
use ink_core::V3;
use ink_core::interval::{self, I};
use ink_core::v3::{scale, sub};

/// Step `p` along the field's normalized gradient until it reaches geometric depth `depth`
/// inside the body (scale-invariant under positive rescaling of the field).
pub(super) fn sink(body: Body, pose: &RigidTransform, mut p: V3, depth: f64, work: &mut Work) -> V3 {
    for _ in 0..6 {
        work.n_evals += 1;
        let g = body.shape.eval_world_grad(p, pose, body.ctx);
        let (d, u) = normalized_grad(g);
        let Some(u) = u else {
            break;
        };
        if d < -depth || !d.is_finite() {
            break;
        }
        p = sub(p, scale(u, d + 2.0 * depth));
    }
    p
}

/// Overflow/underflow-safe unit vector `v / ||v||`.
pub fn unit_stable(v: V3) -> Option<V3> {
    let m = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if !(m.is_finite() && m > 0.0) {
        return None;
    }
    let a = v[0] / m;
    let b = v[1] / m;
    let c = v[2] / m;
    let s = (a * a + b * b + c * c).sqrt();
    if !(s.is_finite() && s > 0.0) {
        return None;
    }
    Some([a / s, b / s, c / s])
}

/// Gradient-normalized signed distance estimate `f / ||grad||` and unit outward gradient.
pub(super) fn normalized_grad(g: [f64; 4]) -> (f64, Option<V3>) {
    let grad = [g[1], g[2], g[3]];
    let m = grad[0].abs().max(grad[1].abs()).max(grad[2].abs());
    if !(m.is_finite() && m > 0.0 && g[0].is_finite()) {
        let fallback = if g[0] < 0.0 { f64::NEG_INFINITY } else { f64::INFINITY };
        return (fallback, None);
    }
    let a = grad[0] / m;
    let b = grad[1] / m;
    let c = grad[2] / m;
    let s = (a * a + b * b + c * c).sqrt();
    if !(s.is_finite() && s > 0.0) {
        let fallback = if g[0] < 0.0 { f64::NEG_INFINITY } else { f64::INFINITY };
        return (fallback, None);
    }
    let d = (g[0] / m) / s;
    (d, Some([a / s, b / s, c / s]))
}

/// Outward-rounded enclosure of the unit vector `v / ||v||`, scaling by an exact power of 2
/// first so components never overflow or underflow during squaring.
pub(super) fn unit_interval(v: V3) -> Option<[I; 3]> {
    let m = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if !(m.is_finite() && m > 0.0) {
        return None;
    }
    // Scale by an exact power of 2 (exponent-only shift: zero mantissa rounding!).
    let sv = v.map(|c| I::point(c * scale_pow2(m)));
    let n2 = interval::add_o(interval::add_o(interval::mul_o(sv[0], sv[0]), interval::mul_o(sv[1], sv[1])), interval::mul_o(sv[2], sv[2]));
    let n = interval::un(ink_core::graph::UnOp::Sqrt, n2);
    if !(n.lo.is_finite() && n.hi.is_finite() && n.lo > 0.0) {
        return None;
    }
    let u = sv.map(|c| interval::bin(ink_core::graph::BinOp::Div, c, n).0);
    if u.iter().all(|c| c.lo.is_finite() && c.hi.is_finite()) { Some(u) } else { None }
}

/// Outward-rounded AABB expansion by `margin` on every face (never rounds inward at large coordinates).
pub(super) fn aabb_expand_out(b: &Aabb, margin: f64) -> Aabb {
    Aabb::new(std::array::from_fn(|k| interval::add_dir(b.lo[k], -margin, false)), std::array::from_fn(|k| interval::add_dir(b.hi[k], margin, true)))
}

/// Outward-rounded expansion of a local interval box by `margin` on every face.
pub(super) fn expand_local(b: [I; 3], margin: f64) -> [I; 3] {
    let m = I::point(margin);
    b.map(|i| I::new(interval::sub_o(i, m).lo, interval::add_o(i, m).hi))
}

/// Outward-rounded `R^T v`: a vector in the frame `f`.
pub(super) fn inv_rotate(f: &RigidTransform, v: [I; 3]) -> [I; 3] {
    std::array::from_fn(|j| (0..3).fold(I::point(0.0), |acc, i| interval::add_o(acc, interval::mul_o(I::point(f.r[i][j]), v[i]))))
}

pub(super) fn padded(b: [I; 3]) -> [I; 3] {
    b.map(|i| I::new(i.lo - PAD_MM, i.hi + PAD_MM))
}
