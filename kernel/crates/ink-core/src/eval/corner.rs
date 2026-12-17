use super::context::Ctx;
use super::gradient::{eval_interval_grad, eval_interval_grad_live_in};
use super::point::{eval_grads, eval_points};
use super::range::eval_interval;
use crate::V3;
use crate::graph::{BinOp, UnOp, defined, div_f64};
use crate::interval::{self, I};
use crate::tape::Tape;

pub(super) fn corner_reach_point(ta: &Tape, tb: &Tape, ctx: &Ctx, r: f64, q: V3) -> f64 {
    corner_reach_points(ta, tb, ctx, &[r], &[q])[0]
}

pub(super) fn corner_reach_points(ta: &Tape, tb: &Tape, ctx: &Ctx, r: &[f64], q: &[V3]) -> Vec<f64> {
    let ga = eval_grads(ta, ctx, q);
    let gb = eval_grads(tb, ctx, q);
    let shift = |k: usize, g: [f64; 4]| {
        let n = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
        let d = r[k] - g[0];
        [q[k][0] + d * div_f64(g[1], n), q[k][1] + d * div_f64(g[2], n), q[k][2] + d * div_f64(g[3], n)]
    };
    let qa: Vec<V3> = (0..q.len()).map(|k| shift(k, gb[k])).collect();
    let qb: Vec<V3> = (0..q.len()).map(|k| shift(k, ga[k])).collect();
    let (mut am, mut bm) = (Vec::new(), Vec::new());
    eval_points(ta, ctx, &qa, &mut am);
    eval_points(tb, ctx, &qb, &mut bm);
    (0..q.len()).map(|k| defined(r[k] - am[k].max(bm[k]))).collect()
}

fn prune_corner(t: &std::sync::Arc<Tape>, ctx: &Ctx, b: [I; 3]) -> std::sync::Arc<Tape> {
    if t.len() <= 32 {
        return t.clone();
    }
    let mut ch = vec![crate::tape::BOTH; t.len()];
    eval_interval(t, ctx, b, Some(&mut ch));
    t.narrowed(&ch)
}

/// A centred form about mid(q), so along a flat face q[k] and -v u[k] cancel
/// instead of doubling the width. Sound where |g.d| holds 0 (g.d / 0 = 0).
/// When `v_point` is `Some(v)`, `q` is a singleton point whose value `v` was already bounded.
fn corner_shifted_box(sub: &Tape, ctx: &Ctx, q: [I; 3], r: I, g: interval::G, v_point: Option<I>) -> Option<[I; 3]> {
    if !(g.v.is_finite() && g.d.iter().all(|c| c.is_finite())) {
        return None;
    }
    let s2 = interval::add_o(interval::add_o(interval::un(UnOp::Square, g.d[0]), interval::un(UnOp::Square, g.d[1])), interval::un(UnOp::Square, g.d[2]));
    let n = interval::un(UnOp::Sqrt, s2);
    let dr = interval::sub_o(r, g.v);
    let is_point = v_point.is_some();
    let mid = if is_point { [q[0].lo, q[1].lo, q[2].lo] } else { [0, 1, 2].map(|k| (0.5 * (q[k].lo + q[k].hi)).clamp(q[k].lo, q[k].hi)) };
    let delta = if is_point { [I::point(0.0); 3] } else { [0, 1, 2].map(|k| interval::sub_o(q[k], I::point(mid[k]))) };
    let v_mid = v_point.unwrap_or_else(|| eval_interval(sub, ctx, mid.map(I::point), None));
    let dr_mid = v_mid.is_finite().then(|| interval::sub_o(r, v_mid));
    let mut out = [I::ENTIRE; 3];
    for k in 0..3 {
        // |g.d[k] / n| <= 1 + 2e-15 for every finite gradient (0 where n is 0 or inf).
        let mut u_lo: f64 = if g.d[k].lo >= 0.0 { 0.0 } else { -1.000000000001 };
        let mut u_hi: f64 = if g.d[k].hi <= 0.0 { 0.0 } else { 1.000000000001 };
        if n.lo > 0.0 && n.hi.is_finite() {
            let qn = interval::div_o(g.d[k], n);
            if qn.is_finite() {
                u_lo = u_lo.max(qn.lo);
                u_hi = u_hi.min(qn.hi);
            }
        }
        if !(u_lo <= u_hi) {
            (u_lo, u_hi) = (-1.000000000001, 1.000000000001);
        }
        let u = I::new(u_lo, u_hi);
        let plain = interval::add_o(q[k], interval::mul_o(dr, u));
        let c = if let Some(drm) = dr_mid {
            let mut cen = interval::add_o(I::point(mid[k]), interval::mul_o(drm, u));
            if !is_point {
                for j in 0..3 {
                    let du = interval::mul_o(g.d[j], u);
                    let coeff = if j == k { interval::sub_o(I::point(1.0), du) } else { interval::un(UnOp::Neg, du) };
                    cen = interval::add_o(cen, interval::mul_o(coeff, delta[j]));
                }
            }
            let met = interval::meet(plain, cen);
            if met.lo <= met.hi { met } else { plain }
        } else {
            plain
        };
        if !c.is_finite() {
            return None;
        }
        out[k] = c;
    }
    Some(out)
}

/// Holds its tapes, so no other tape takes their address. `reach` is the bound
/// over the box before the guard is read: a box split by a value's sign
/// (`eval_interval_clamped`) is bounded part by part, each with its own guard and
/// the one reach.
struct Bound {
    shapes: [std::sync::Arc<Tape>; 2],
    ctx: Ctx,
    at: [u64; 8],
    fork_depth: u32,
    reach: I,
}

struct Bounds {
    kept: Vec<Bound>,
    next: usize,
}

const BOUNDS_KEPT: usize = 32;

thread_local! {
    static BOUNDS: std::cell::RefCell<Bounds> = const { std::cell::RefCell::new(Bounds { kept: Vec::new(), next: 0 }) };
}

pub(super) fn corner_reach_interval(ta: &std::sync::Arc<Tape>, tb: &std::sync::Arc<Tape>, ctx: &Ctx, r: I, q: [I; 3], guard: I) -> I {
    if guard.lo >= 0.0 {
        return I::point(0.0);
    }
    // 0 where the guard is at least 0.
    let guarded = |reach: I| if guard.hi < 0.0 { reach } else { interval::hull(reach, I::point(0.0)) };
    let ends = [r, q[0], q[1], q[2]];
    let at: [u64; 8] = std::array::from_fn(|k| if k % 2 == 0 { ends[k / 2].lo.to_bits() } else { ends[k / 2].hi.to_bits() });
    // A shallower caller may have bounded an inner floor that would throttle here.
    let fork_depth = super::fork::fork_depth();
    let same = |b: &Bound| b.fork_depth == fork_depth && b.at == at && std::sync::Arc::ptr_eq(&b.shapes[0], ta) && std::sync::Arc::ptr_eq(&b.shapes[1], tb) && b.ctx.same(ctx);
    if let Some(reach) = BOUNDS.with(|m| m.borrow().kept.iter().find(|b| same(b)).map(|b| b.reach)) {
        return guarded(reach);
    }
    let before = super::fork::throttled_count();
    let reach = corner_reach_bound(ta, tb, ctx, r, q);
    // Recompute throttled bounds so every caller records the throttle.
    if super::fork::throttled_count() == before {
        BOUNDS.with(|m| {
            let mut m = m.borrow_mut();
            let b = Bound { shapes: [ta.clone(), tb.clone()], ctx: ctx.clone(), at, fork_depth, reach };
            let next = m.next;
            if m.kept.len() < BOUNDS_KEPT {
                m.kept.push(b)
            } else {
                m.kept[next] = b
            }
            m.next = (next + 1) % BOUNDS_KEPT;
        });
    }
    guarded(reach)
}

#[cfg(test)]
thread_local! { static BOUNDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn point_grad_and_val(t: &Tape, ctx: &Ctx, q: [I; 3]) -> (interval::G, I) {
    if t.len() <= 32 {
        let v = eval_interval(t, ctx, q, None);
        let g = eval_interval_grad(t, ctx, q);
        return (g, v);
    }
    thread_local! {
        static POINT_SCRATCH: std::cell::Cell<(Vec<u8>, Vec<interval::G>)> = const { std::cell::Cell::new((Vec::new(), Vec::new())) };
    }
    let (mut ch, mut gs) = POINT_SCRATCH.with(std::cell::Cell::take);
    ch.clear();
    ch.resize(t.len(), crate::tape::BOTH);
    let v = eval_interval(t, ctx, q, Some(&mut ch));
    let live = t.live(&ch);
    eval_interval_grad_live_in(t, ctx, q, &ch, &live, &mut gs);
    let g = gs[t.len() - 1];
    if ch.capacity() <= 65536 && gs.capacity() <= 65536 {
        POINT_SCRATCH.with(|c| c.set((ch, gs)));
    }
    (g, v)
}

fn corner_reach_bound(ta: &std::sync::Arc<Tape>, tb: &std::sync::Arc<Tape>, ctx: &Ctx, r: I, q: [I; 3]) -> I {
    #[cfg(test)]
    BOUNDED.with(|c| c.set(c.get() + 1));
    if q.iter().all(|c| c.is_finite()) && r.is_finite() {
        let is_point = q[0].lo == q[0].hi && q[1].lo == q[1].hi && q[2].lo == q[2].hi;
        let (qa, qb) = if is_point {
            let (ga, va) = point_grad_and_val(ta, ctx, q);
            let (gb, vb) = point_grad_and_val(tb, ctx, q);
            (corner_shifted_box(tb, ctx, q, r, gb, Some(vb)), corner_shifted_box(ta, ctx, q, r, ga, Some(va)))
        } else {
            let ta_q = prune_corner(ta, ctx, q);
            let tb_q = prune_corner(tb, ctx, q);
            let ga = eval_interval_grad(&ta_q, ctx, q);
            let gb = eval_interval_grad(&tb_q, ctx, q);
            (corner_shifted_box(&tb_q, ctx, q, r, gb, None), corner_shifted_box(&ta_q, ctx, q, r, ga, None))
        };
        let am = qa.map_or(I::ENTIRE, |b| eval_interval(ta, ctx, b, None));
        let bm = qb.map_or(I::ENTIRE, |b| eval_interval(tb, ctx, b, None));
        interval::sub_o(r, interval::bin(BinOp::Max, am, bm).0)
    } else {
        I::ENTIRE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Graph, Var};
    use std::sync::Arc;

    fn forget() {
        BOUNDS.with(|m| {
            m.borrow_mut().kept.clear();
            m.borrow_mut().next = 0;
        });
    }

    /// A wall (x < 0) on a floor (y < 0), exact: the ball of radius 1 touching the
    /// floor over a point is centred at height 1, as far from the wall as the point.
    #[test]
    fn a_boxs_corner_bound_is_kept_for_every_guard_over_it() {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let (ta, tb) = (Arc::new(Tape::new(&g, x)), Arc::new(Tape::new(&g, y)));
        let ctx = Ctx::new(0.0, vec![]);
        let (r, q) = (I::point(1.0), [I::new(0.25, 0.5), I::new(0.125, 0.375), I::new(0.0, 0.25)]);
        let bits = |v: I| [v.lo.to_bits(), v.hi.to_bits()];
        let (inside, across, outside) = (I::new(-0.75, -0.5), I::new(-0.25, 0.25), I::new(0.0, 0.5));
        forget();
        BOUNDED.set(0);
        // In the corner's zone throughout: every point of the box is filled.
        let whole = corner_reach_interval(&ta, &tb, &ctx, r, q, inside);
        assert_eq!(bits(whole), bits(I::new(0.5, 0.75)), "1 - max(x, y) over the box");
        assert!(whole.lo > 1e-6);
        assert_eq!(BOUNDED.get(), 1);
        // The box again as one of a split's parts, its guard clamped: the zone's edge
        // crosses it, so 0 joins the bound and no fill is decided. Not bounded again.
        let part = corner_reach_interval(&ta, &tb, &ctx, r, q, across);
        assert_eq!(bits(part), bits(I::new(0.0, 0.75)));
        assert_eq!(bits(corner_reach_interval(&ta, &tb, &ctx, r, q, I::new(-0.5, -0.125))), bits(whole));
        assert_eq!(BOUNDED.get(), 1, "one box, bounded once");
        // Out of the zone: exactly 0, the box's bound unread.
        assert_eq!(bits(corner_reach_interval(&ta, &tb, &ctx, r, q, outside)), bits(I::point(0.0)));
        assert_eq!(BOUNDED.get(), 1);
        // Each as it is bounded afresh.
        for guard in [across, inside, outside] {
            let kept = corner_reach_interval(&ta, &tb, &ctx, r, q, guard);
            forget();
            assert_eq!(bits(corner_reach_interval(&ta, &tb, &ctx, r, q, guard)), bits(kept), "{guard:?}");
        }
        // Another box, radius or shape is another bound.
        forget();
        BOUNDED.set(0);
        let moved = [q[0], I::new(0.5, 0.875), q[2]];
        let bounds = [
            corner_reach_interval(&ta, &tb, &ctx, r, q, inside),
            corner_reach_interval(&ta, &tb, &ctx, r, moved, inside),
            corner_reach_interval(&ta, &tb, &ctx, I::point(2.0), q, inside),
            corner_reach_interval(&tb, &ta, &ctx, r, moved, inside),
        ];
        assert_eq!(BOUNDED.get(), 4);
        assert_eq!(bounds.map(bits), [I::new(0.5, 0.75), I::new(0.125, 0.5), I::new(1.5, 1.75), I::new(0.125, 0.5)].map(bits));
    }

    /// Two faces facing the same way (a wall and the same wall 0.25 deeper) are no
    /// corner: the ball touching either is clear of neither, wherever the guard has
    /// the box.
    #[test]
    fn faces_facing_one_way_are_no_corner_under_any_guard() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let deep = g.constant(0.25);
        let buried = g.sub(x, deep);
        let (ta, tb) = (Arc::new(Tape::new(&g, x)), Arc::new(Tape::new(&g, buried)));
        let ctx = Ctx::new(0.0, vec![]);
        let (r, q) = (I::point(1.0), [I::new(0.25, 0.5), I::new(0.125, 0.375), I::new(0.0, 0.25)]);
        forget();
        BOUNDED.set(0);
        for guard in [I::new(-0.75, -0.5), I::new(-0.25, 0.25), I::new(-1.0, -0.0)] {
            let reach = corner_reach_interval(&ta, &tb, &ctx, r, q, guard);
            assert!(reach.hi < 1e-6, "{guard:?}: {reach:?}");
            assert_eq!(reach.lo, -0.25, "{guard:?}");
        }
        assert_eq!(BOUNDED.get(), 1);
    }

    #[test]
    fn throttled_corner_bound_is_not_cached() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let y = g.var(Var::Y);
        let z = g.var(Var::Z);
        let t = g.var(Var::T);
        let fx = g.un(UnOp::Floor, x);
        let half = g.constant(0.5);
        let fz = g.un(UnOp::Floor, z);
        let wz = g.bin(BinOp::Sub, z, fz);
        let qz = g.bin(BinOp::Sub, wz, half);
        let qz = g.un(UnOp::Abs, qz);
        let fx_qz = g.bin(BinOp::Add, fx, qz);
        let wx = g.bin(BinOp::Sub, x, fx);
        let a_root = g.bin(BinOp::Add, fx_qz, wx);

        let ft = g.un(UnOp::Floor, t);
        let r_node = g.constant(1.0);
        let neg_one = g.constant(-1.0);
        let cr = g.corner_reach(a_root, y, r_node, neg_one);
        let ft_cr = g.bin(BinOp::Add, ft, cr);
        let wt = g.bin(BinOp::Sub, t, ft);
        let root = g.bin(BinOp::Add, ft_cr, wt);
        let outer_tape = Tape::new(&g, root);

        let mut ctx = Ctx::new(1.0, vec![]);
        ctx.t_span = Some((0.5, 1.5));
        let bx = [I::new(0.5, 1.5), I::new(-0.1, 0.1), I::new(0.875, 1.125)];

        forget();
        let before = super::super::fork::throttled_count();
        let cold = eval_interval_grad(&outer_tape, &ctx, bx).v;
        assert_eq!(cold.lo, f64::NEG_INFINITY);
        assert!(super::super::fork::throttled_count() > before, "expected inner corner_reach to throttle");
        assert!(BOUNDS.with(|m| m.borrow().kept.is_empty()), "throttled corner bound must not be cached");

        // Warm the same shapes at depth zero under a different guard.
        forget();
        let [ta, tb] = outer_tape.forms.as_slice() else { panic!("expected two corner shapes") };
        let before = super::super::fork::throttled_count();
        let tight = corner_reach_interval(ta, tb, &ctx, I::point(1.0), bx, I::point(-2.0));
        assert_eq!(super::super::fork::throttled_count(), before);
        assert!(tight.is_finite(), "{tight:?}");
        assert_eq!(BOUNDS.with(|m| m.borrow().kept.len()), 1);

        let warm = eval_interval_grad(&outer_tape, &ctx, bx).v;
        assert_eq!(warm, cold);
        assert!(super::super::fork::throttled_count() > before, "expected the nested evaluation to throttle again");
    }
}
