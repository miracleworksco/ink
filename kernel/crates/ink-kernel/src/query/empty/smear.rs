use super::*;
use crate::query::proof::scope_shares;

/// Half a rate times a width: how far a value moves from the middle of a side to its end.
/// Across no width nothing moves, whatever the rate; the larger of the two is halved, so
/// a subnormal rate is not lost before it meets a wide side.
pub(in crate::query) fn reach(rate: f64, width: f64) -> f64 {
    match (rate.min(width), rate.max(width)) {
        (0.0, _) => 0.0,
        _ if rate.is_nan() || width.is_nan() => f64::INFINITY,
        (less, more) => less * (0.5 * more),
    }
}

/// A spread shared among the sides by their half widths, each share at most the spread.
/// The widths are weighed against the widest, so neither a product nor their sum
/// overflows; a side of no width has no share, of any spread.
pub(in crate::query) fn shares_of(hw: V3, spread: f64) -> V3 {
    let widest = hw.iter().fold(0.0, |a: f64, &h| a.max(h));
    let w = hw.map(|h| if h == widest { 1.0 } else { h / widest });
    let all: f64 = w.iter().filter(|x| **x > 0.0).sum();
    std::array::from_fn(|k| {
        if !(hw[k] > 0.0) || (widest.is_infinite() && hw[k] != widest) {
            0.0
        } else if spread.is_infinite() {
            spread
        } else if w[k] >= f64::MIN_POSITIVE {
            spread * w[k] / all
        } else {
            let (s, es) = libm::frexp(spread);
            let (h, eh) = libm::frexp(hw[k]);
            let (m, em) = libm::frexp(widest);
            libm::scalbn((s / m) * h / all, es + eh - em)
        }
    })
}

/// A select, a floor and an atan2 step where an argument crosses a level: a seam the
/// cell's field has no finite rate across. How far the cell reaches over the seams in
/// it: along each side, each ranged input and time, the most any seam's argument moves
/// (`reach`). Halving the axis that moves a seam most keeps it from most of the halves.
///
/// Only a step the cell holds is a seam: a select whose condition changes sign, a floor
/// over two whole numbers, an atan2 over its cut or over the origin, where its second
/// argument moves the cut's end too. A seam whose argument has no finite rate of its own
/// is not placed: it weighs nothing in space, and every input it reads stays unbounded.
pub(in crate::query) fn seams(signed: &Arc<Tape>, ctx: &Ctx, b: [I; 3]) -> (V3, Vec<(u32, f64)>, f64) {
    use ink_core::graph::{BinOp, UnOp};
    use ink_core::tape::Op;
    let g = ink_core::eval::eval_interval_grad_every(signed, ctx, b);
    let (sides, v) = (b.map(|x| x.hi - x.lo), |i: u32| g[i as usize].v);
    let zero = |i: u32| v(i).lo <= 0.0 && v(i).hi >= 0.0;
    let (mut across, mut blurs) = ([0.0f64; 3], Vec::new());
    for ins in &signed.ssa {
        // As the gradient's rules (interval::select, d_un, d_bin) find no rate.
        let args = match ins.op {
            Op::Select if v(ins.a).lo < 0.0 && v(ins.a).hi >= 0.0 => 1,
            Op::Un(UnOp::Floor) if v(ins.a).lo.floor() != v(ins.a).hi.floor() => 1,
            Op::Bin(BinOp::Atan2) if zero(ins.a) && zero(ins.b) => 2,
            Op::Bin(BinOp::Atan2) if zero(ins.a) && v(ins.a).lo < 0.0 && v(ins.b).lo < 0.0 => 1,
            _ if !finite_local_rate(ins, v) => {
                let (_, mut blur) = ink_core::eval::eval_interval_scope_blur(&signed.kept_cone(ins.out as usize), ctx, b, None);
                blur.retain(|x| !x.1.is_finite());
                blurs.push(blur);
                continue;
            }
            _ => continue,
        };
        let moved: Vec<(V3, Vec<_>, f64)> = [ins.a, ins.b][..args]
            .iter()
            .map(|&i| {
                let along = std::array::from_fn(|k| reach(ink_core::interval::mag(g[i as usize].d[k]), sides[k]));
                let (_, blur, jump) = ink_core::eval::eval_interval_scope_blur_jump(&signed.kept_cone(i as usize), ctx, b, None);
                (along, blur, jump)
            })
            .collect();
        let placed = moved.iter().all(|(along, blur, jump)| *jump == 0.0 && along.iter().chain(blur.iter().map(|x| &x.1)).all(|x| x.is_finite()));
        for (along, mut blur, _) in moved {
            match placed {
                true => across = std::array::from_fn(|k| across[k].max(along[k])),
                false => blur.iter_mut().for_each(|x| x.1 = f64::INFINITY),
            }
            blurs.push(blur);
        }
    }
    let (shares, t) = scope_shares(ctx, &blurs.iter().map(|b| (b, 1.0)).collect::<Vec<_>>());
    (across, shares, t)
}

/// Check the operation's own partials, not the unbounded rates it may inherit from a seam.
/// If it can introduce a singularity, the seam score must not displace an unbounded input there.
fn finite_local_rate(ins: &ink_core::tape::Ins, v: impl Fn(u32) -> I) -> bool {
    use ink_core::graph::BinOp;
    use ink_core::interval::{d_bin, d_un};
    use ink_core::tape::Op;
    let (unit, flat) = (I::point(1.0), I::point(0.0));
    match ins.op {
        Op::Un(op) => d_un(op, v(ins.a), v(ins.out), [unit]).is_some_and(|[r]| r.is_finite()),
        Op::Bin(op) => {
            let b = v(ins.b);
            let db = if op == BinOp::Pow && b.lo == b.hi { flat } else { unit };
            d_bin(op, v(ins.a), b, v(ins.out), BOTH, [unit, flat], [flat, db]).is_some_and(|r| r.into_iter().all(I::is_finite))
        }
        Op::Grid(..) | Op::CornerReach(..) | Op::Deriv(3) | Op::Var(_) => false,
        _ => true,
    }
}
