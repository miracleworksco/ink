//! What a walk certifies in real numbers: material along a segment, a step's length, the pieces
//! of material in a box; and the probes it tries.

use super::{FINDS, QUICK, SEARCHED, SHORTER};
use crate::eval::{Ctx, eval_interval};
use crate::slivers::found::{Found, material_found};
use crate::slivers::walk::{convex_below, convex_sublevel, level_sets};
use crate::tape::Tape;
use ink_core::{V3, eval, interval};
use std::sync::Arc;

/// The steps shorter than `stride` a probe tries, longest first.
pub(super) fn shorter(stride: f64) -> Vec<f64> {
    (1..=SHORTER).map(|j| stride / f64::from(1u32 << j)).collect()
}

/// The nodes of the union the field is over a box, by their `values` over it, whose bounds may
/// hold material there: in the box, the field is below zero where one of them is and nowhere
/// else. An intersection one side of which is nowhere above the other in the box, as a part
/// clipped to a block it lies well inside, is its other side there: only there, so the terms are
/// the field's over that box alone.
pub(super) fn union_terms(tape: &Tape, values: &[interval::I]) -> Vec<usize> {
    use ink_core::graph::BinOp;
    use ink_core::tape::Op;
    let (mut terms, mut asked) = (Vec::new(), vec![tape.len() - 1]);
    while let Some(i) = asked.pop() {
        if values[i].lo >= 0.0 {
            continue;
        }
        let ins = &tape.ssa[i];
        match ins.op {
            Op::Tag(_) | Op::Read | Op::Real | Op::Lipschitz => asked.push(ins.a as usize),
            Op::Bin(BinOp::Min) => asked.extend([ins.a as usize, ins.b as usize]),
            Op::Bin(BinOp::Max) if values[ins.a as usize].hi <= values[ins.b as usize].lo => asked.push(ins.b as usize),
            Op::Bin(BinOp::Max) if values[ins.b as usize].hi <= values[ins.a as usize].lo => asked.push(ins.a as usize),
            _ => terms.push(i),
        }
    }
    terms.sort_unstable();
    terms.dedup();
    terms
}

/// The field of node `t`.
pub(super) fn term_of(tape: &Arc<Tape>, t: usize) -> Arc<Tape> {
    if t == tape.len() - 1 { tape.clone() } else { tape.kept_cone(t) }
}

/// A point of each piece of the material strictly inside `b`, where the field is below zero: a
/// point of each term of the union the field is, where each term's material is one convex piece
/// or none (`convex_below`), as each piece of a union holds a piece of one of its terms. A term's
/// piece too thin for the search to find in `b`, as a wall an edge of `b` lies a rounding inside,
/// is sought `around` it, a box holding `b`: where the term is one of the union's there too and
/// its material one convex piece or none there, a point of that piece is a point of what `b`
/// holds of it. `None` where a term's is not shown so, or is neither given a point nor shown to
/// have none: a piece too thin or small for the search to find is not taken as none.
pub(crate) fn pieces(tape: &Arc<Tape>, ctx: &Ctx, b: [interval::I; 3], around: [interval::I; 3]) -> Option<Vec<V3>> {
    pieces_of(tape, ctx, &union_terms(tape, &eval::eval_interval_every(tape, ctx, b)), b, around)
}

/// As `pieces`, of those `terms` of the union the field is over `b` alone.
pub(super) fn pieces_of(tape: &Arc<Tape>, ctx: &Ctx, terms: &[usize], b: [interval::I; 3], around: [interval::I; 3]) -> Option<Vec<V3>> {
    let floor = |b: &[interval::I; 3]| (0..3).map(|a| b[a].hi - b[a].lo).fold(0.0, f64::max) / FINDS;
    let mut wider: Option<Vec<usize>> = None;
    let mut at = Vec::new();
    for &t in terms {
        let term = term_of(tape, t);
        if !convex_below(&term, ctx, b) {
            return None;
        }
        // A few boxes find a piece a part's middle lies in. One they do not find is sought beside
        // the part before the whole search of the part, that a wall along its edge runs out.
        let mut found = material_found(&term, ctx, b, floor(&b), true, QUICK);
        if found == Found::Undecided && around != b {
            let wider = wider.get_or_insert_with(|| union_terms(tape, &eval::eval_interval_every(tape, ctx, around)));
            if wider.contains(&t) && convex_below(&term, ctx, around) {
                found = material_found(&term, ctx, around, floor(&around), true, SEARCHED);
            }
        }
        if found == Found::Undecided {
            found = material_found(&term, ctx, b, floor(&b), true, SEARCHED);
        }
        match found {
            Found::At(q) => at.push(q),
            Found::Empty => {}
            Found::Undecided => return None,
        }
    }
    Some(at)
}

/// Outward-rounded certificate that `||q - p|| >= 0.5 * ||c - p||` in exact real arithmetic
/// (`4 * ||q - p||^2 >= ||c - p||^2`), failing closed on non-finite coordinates or overflow.
pub(super) fn at_least_half_step(p: V3, c: V3, q: V3) -> bool {
    use interval::{I, add_o, mul_o, sub_o};
    if !p.iter().chain(&c).chain(&q).all(|v| v.is_finite()) {
        return false;
    }
    let sq = |a: V3, b: V3| {
        (0..3).fold(I::point(0.0), |s, k| {
            let d = sub_o(I::point(a[k]), I::point(b[k]));
            add_o(s, mul_o(d, d))
        })
    };
    let cp_sq = sq(c, p).hi;
    let four_qp_sq = mul_o(I::point(4.0), sq(q, p)).lo;
    cp_sq.is_finite() && four_qp_sq >= cp_sq
}

/// Whether material, `f <= 0`, joins `a` to `b` along the segment between them, shown in real
/// numbers: finite ends certified by interval bounds, then all of it at once where the bounds over
/// its box hold only material, or a term of the union the field is has convex sublevel sets there
/// and holds both ends; else halved at a rounded middle, no more than `halves` times, each half
/// shown so or its box's material shown convex. `false` where those do not show it, or where it
/// meets air.
pub(super) fn segment_certified(tape: &Tape, ctx: &Ctx, a: V3, b: V3, halves: usize) -> bool {
    if !a.iter().chain(&b).all(|v| v.is_finite()) {
        return false;
    }
    let root = tape.len() - 1;
    let va = eval::eval_interval_every(tape, ctx, a.map(interval::I::point));
    let vb = eval::eval_interval_every(tape, ctx, b.map(interval::I::point));
    let (a_hi, b_hi) = (va[root].hi, vb[root].hi);
    if !(a_hi <= 0.0 && b_hi <= 0.0) {
        return false;
    }
    let bx0: [interval::I; 3] = std::array::from_fn(|k| interval::I::new(a[k].min(b[k]), a[k].max(b[k])));
    let values = eval::eval_interval_every(tape, ctx, bx0);
    if values[root].hi <= 0.0 {
        return true;
    }
    let shape = level_sets(tape, &values);
    if union_terms(tape, &values).into_iter().any(|m| shape[m].0 && va[m].hi <= 0.0 && vb[m].hi <= 0.0) {
        return true;
    }
    let mut stack = vec![(a, a_hi, b, b_hi)];
    let mut evals = 0usize;
    while let Some((p, p_hi, q, q_hi)) = stack.pop() {
        evals += 1;
        if evals > halves {
            return false;
        }
        let bx: [interval::I; 3] = std::array::from_fn(|k| interval::I::new(p[k].min(q[k]), p[k].max(q[k])));
        let r = eval_interval(tape, ctx, bx, None);
        if r.hi <= 0.0 || convex_sublevel(tape, ctx, bx) || (p_hi < 0.0 && q_hi < 0.0 && convex_below(tape, ctx, bx)) {
            continue;
        }
        if r.lo > 0.0 || r.lo.is_nan() || r.hi.is_nan() {
            return false;
        }
        let mid: V3 = std::array::from_fn(|k| 0.5 * p[k] + 0.5 * q[k]);
        if !mid.iter().all(|v| v.is_finite()) || mid == p || mid == q {
            return false;
        }
        let mid_hi = eval_interval(tape, ctx, mid.map(interval::I::point), None).hi;
        if !(mid_hi <= 0.0) {
            return false;
        }
        stack.push((p, p_hi, mid, mid_hi));
        stack.push((mid, mid_hi, q, q_hi));
    }
    true
}

/// Points spread evenly over the unit sphere, about 13 degrees apart.
pub(super) fn sphere() -> &'static [V3] {
    static AT: std::sync::OnceLock<Vec<V3>> = std::sync::OnceLock::new();
    AT.get_or_init(|| {
        let n = 256;
        let turn = std::f64::consts::PI * (3.0 - 5f64.sqrt());
        (0..n)
            .map(|k| {
                let z = 1.0 - (2.0 * k as f64 + 1.0) / n as f64;
                let (r, a) = ((1.0 - z * z).sqrt(), turn * k as f64);
                [r * a.cos(), r * a.sin(), z]
            })
            .collect()
    })
}
