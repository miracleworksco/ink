//! An extra emptiness proof for a ray grazing a fillet. Where two faces point nearly
//! the same way, the ball touching one can stay just clear of the other for a long
//! stretch. Boxing the ball centre loses that fact: its motion is mostly along the
//! other face. Bound its distance to that face directly, in the corner's own frame.

use ink_core::eval::{Ctx, eval_interval, eval_interval_clamped, eval_interval_grad};
use ink_core::graph::UnOp;
use ink_core::interval::{I, add_o, div_o, hull, mag, meet, mul_o, sub_o, un};
use ink_core::tape::{Op, Tape};

type Box3 = [I; 3];

fn dot(a: Box3, b: Box3) -> I {
    (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(a[k], b[k])))
}

fn squared(a: Box3) -> I {
    a.into_iter().fold(I::point(0.0), |s, x| add_o(s, un(UnOp::Square, x)))
}

/// Each component of a unit normal is also bounded by the other two. This matters
/// near an axis, where dividing a varying component by a length varying with it
/// would make a nearly constant direction look as though it turned.
fn normal(d: Box3) -> Option<Box3> {
    let n = un(UnOp::Sqrt, squared(d));
    if !(n.lo > 0.0 && n.is_finite()) {
        return None;
    }
    let u = d.map(|x| div_o(x, n));
    Some(std::array::from_fn(|k| {
        if u[k].contains(0.0) {
            return u[k];
        }
        let mut others = u;
        others[k] = I::point(0.0);
        let abs = un(UnOp::Sqrt, sub_o(I::point(1.0), squared(others)));
        meet(u[k], if u[k].lo > 0.0 { abs } else { -abs })
    }))
}

/// r - B(x) for the centre x = q + (r - A(q)) u, u the unit normal of A at q.
fn reach(a: &Tape, b: &Tape, ctx: &Ctx, q: Box3, r: I) -> I {
    let g = eval_interval_grad(a, ctx, q);
    let Some(u) = normal(g.d) else { return I::ENTIRE };
    let t = sub_o(r, g.v);
    if !t.is_finite() {
        return I::ENTIRE;
    }
    // Reference direction e and point m. Start on the inward side of the box,
    // so that movement along the normal has one sign.
    let e = u.map(|x| I::point(x.mid()));
    let m: Box3 = std::array::from_fn(|k| I::point(if e[k].lo >= 0.0 { q[k].lo } else { q[k].hi }));
    let t0 = sub_o(r, eval_interval(a, ctx, m, None));
    let x0: Box3 = std::array::from_fn(|k| add_o(m[k], mul_o(t0, e[k])));
    let bx: Box3 = std::array::from_fn(|k| hull(x0[k], add_o(q[k], mul_o(t, u[k]))));
    if bx.iter().any(|x| !x.is_finite()) {
        return I::ENTIRE;
    }
    let d = eval_interval_grad(b, ctx, bx).d;
    if !d.iter().all(|x| x.is_finite()) {
        return I::ENTIRE;
    }
    let initial = sub_o(r, eval_interval(b, ctx, x0, None));

    // Mean value on both segments, g.d over m..q and d over x0..x:
    // B(x) - B(x0) = (d - (d·e) g.d)·(q-m) + t d·(u-e).
    // Factor out d[k] in the first term so a shared plane cancels exactly.
    let slope = std::array::from_fn(|k| {
        let mut rest = e;
        rest[k] = I::point(0.0);
        sub_o(mul_o(d[k], sub_o(I::point(1.0), mul_o(e[k], g.d[k]))), mul_o(dot(d, rest), g.d[k]))
    });
    let linear = dot(slope, std::array::from_fn(|k| sub_o(q[k], m[k])));
    // |u| = 1, so d·(u-e) = (d-e)·(u-e) + (1 - |e|² - |u-e|²)/2.
    let du = std::array::from_fn(|k| sub_o(u[k], e[k]));
    let along_e = mul_o(I::point(0.5), sub_o(sub_o(I::point(1.0), squared(e)), squared(du)));
    let turn = add_o(dot(std::array::from_fn(|k| sub_o(d[k], e[k])), du), along_e);
    sub_o(sub_o(initial, linear), mul_o(t, turn))
}

/// Re-evaluate the field with a tighter enclosure for the corner test. The
/// guard can turn it off (value zero). Either face can admit the ball.
pub(super) fn clear(tape: &Tape, ctx: &Ctx, bx: Box3, inside: bool, vals: &mut Vec<I>) -> bool {
    let Some((i, ins, a, b)) = tape.ssa.iter().enumerate().find_map(|(i, ins)| match ins.op {
        Op::CornerReach(a, b) => Some((i, ins, a, b)),
        _ => None,
    }) else {
        return false;
    };
    eval_interval_clamped(tape, ctx, bx, &[], vals);
    let guard = vals[ins.c as usize];
    let r = vals[ins.a as usize];
    if guard.lo >= 0.0 || !r.is_finite() {
        return false;
    }
    let f = tape.ssa[ins.b as usize];
    let q = [f.a, f.b, f.c].map(|j| vals[j as usize]);
    if q.iter().any(|x| !x.is_finite()) {
        return false;
    }
    let (a, b) = (&tape.forms[a as usize], &tape.forms[b as usize]);
    let x = reach(a, b, ctx, q, r);
    let y = reach(b, a, ctx, q, r);
    // As in clear_along, leave room for rounding in the point evaluations.
    let room = 1e-12 * q.into_iter().map(mag).fold(mag(r).max(1.0), f64::max);
    let v = I::new(x.lo.min(y.lo) - room, x.hi.min(y.hi) + room);
    let v = if guard.hi < 0.0 { v } else { hull(v, I::point(0.0)) };
    if v.lo <= vals[i].lo && v.hi >= vals[i].hi {
        return false;
    }
    eval_interval_clamped(tape, ctx, bx, &[(i, v)], vals).is_some_and(|r| if inside { r.hi < -room } else { r.lo > room })
}
