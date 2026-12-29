//! A twist turns each point about an axis by an angle read at the point: (u, v) becomes
//! (a, b) = (cu + sv, cv - su), so a² + b² = u² + v² wherever the angle is finite. The part
//! untwisted is a shape of (a, b) and whatever else it reads of the point; where that is
//! one more coordinate w and the untwisted shape is bounded, the twisted one lies in the
//! cylinder u² + v² <= max(a² + b²) between w's ends, at any size.

use super::bounds::{EXTERIOR_READS, Extent, bounds_quick_with_limit, certified_box, cover_proposal, extent_with_limit, partitioned_exterior, radial_extent_by};
use crate::stop::{Limit, Stopped};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_clamped_while};
use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{I, add_o, mag, mul_o, un};
use ink_core::tape::{Ins, Op, Tape};
use std::collections::HashMap;
use std::sync::Arc;

const RADIAL_BUDGET: usize = 1 << 14;

struct Rotation {
    angle: usize,
    input: [usize; 2],
    output: [usize; 2],
}

/// Fixed operations use float arithmetic, so the real-number rotation identity does not hold for them.
fn rotations(t: &Tape, stopped: impl Fn() -> bool + Copy) -> impl Iterator<Item = Rotation> {
    let product = move |i: u32, op| {
        let p = t.ssa[i as usize];
        if t.fixed[i as usize] || !matches!(p.op, Op::Bin(BinOp::Mul)) {
            return None;
        }
        [(p.a, p.b), (p.b, p.a)].into_iter().find_map(|(trig, coord)| {
            let f = t.ssa[trig as usize];
            (matches!(f.op, Op::Un(o) if o == op) && !t.fixed[trig as usize]).then_some((f.a, coord))
        })
    };
    let terms = move |a, b| {
        let (angle, u) = product(a, UnOp::Cos)?;
        let (other, v) = product(b, UnOp::Sin)?;
        (angle == other).then_some((angle, u, v))
    };
    let mut differences = HashMap::<_, Vec<usize>>::new();
    let walking = move |&(i, _): &(usize, &Ins)| i % 256 != 0 || !stopped();
    for (i, ins) in t.ssa.iter().enumerate().take_while(walking) {
        if !t.fixed[i]
            && matches!(ins.op, Op::Bin(BinOp::Sub))
            && let Some((angle, v, u)) = terms(ins.a, ins.b)
        {
            differences.entry((angle, u, v)).or_default().push(i);
        }
    }
    // Inner twists read outer coordinates. Visit the sums in reverse tape order
    // so an outer twist starts with everything the inner ones proved.
    t.ssa
        .iter()
        .enumerate()
        .rev()
        .take_while(walking)
        .filter_map(move |(a, ins)| {
            if t.fixed[a] || !matches!(ins.op, Op::Bin(BinOp::Add)) {
                return None;
            }
            let key @ (angle, u, v) = terms(ins.a, ins.b).or_else(|| terms(ins.b, ins.a))?;
            Some(differences.remove(&key)?.into_iter().rev().map(move |b| Rotation { angle: angle as usize, input: [u as usize, v as usize], output: [a, b] }))
        })
        .flatten()
        .take_while(move |_| !stopped())
}

fn is_axis(t: &Tape, i: usize) -> Option<usize> {
    match t.ssa[i].op {
        Op::Var(Var::X) => Some(0),
        Op::Var(Var::Y) => Some(1),
        Op::Var(Var::Z) => Some(2),
        _ => None,
    }
}

/// The lowest instruction every read of x, y or z passes on its way to the value, the
/// rotated pair apart: with the pair, all the value reads of a point.
fn third(t: &Tape, pair: [usize; 2], stop: Limit) -> Option<usize> {
    let root = t.len() - 1;
    let (mut above, mut depth) = (vec![usize::MAX; t.len()], vec![0u32; t.len()]);
    above[root] = root;
    let meet = |above: &[usize], depth: &[u32], mut x: usize, mut y: usize| {
        while x != y {
            if stop.reached() {
                return None;
            }
            if depth[x] >= depth[y] { x = above[x] } else { y = above[y] }
        }
        Some(x)
    };
    let mut third = None;
    // Readers come after what they read: each is settled before its arguments.
    for i in (0..=root).rev().filter(|i| !pair.contains(i)) {
        if i % 256 == 0 && stop.reached() {
            return None;
        }
        if above[i] == usize::MAX {
            continue;
        }
        if i != root {
            depth[i] = depth[above[i]] + 1;
        }
        if is_axis(t, i).is_some() {
            third = Some(if let Some(w) = third { meet(&above, &depth, w, i)? } else { i });
        }
        let (args, k) = t.ssa[i].args();
        for a in args[..k].iter().map(|&a| a as usize).filter(|a| !pair.contains(a)) {
            above[a] = if above[a] == usize::MAX { i } else { meet(&above, &depth, above[a], i)? };
        }
    }
    third.filter(|&w| sealed(t, [pair[0], pair[1], w], stop))
}

/// No x, y or z reaches the value but through `cut`.
fn sealed(t: &Tape, cut: [usize; 3], stop: Limit) -> bool {
    let mut seen = vec![false; t.len()];
    let mut stack = vec![t.len() - 1];
    while let Some(i) = stack.pop() {
        if stop.reached() {
            return false;
        }
        if cut.contains(&i) || std::mem::replace(&mut seen[i], true) {
            continue;
        }
        if is_axis(t, i).is_some() {
            return false;
        }
        let (args, k) = t.ssa[i].args();
        stack.extend(args[..k].iter().map(|&a| a as usize));
    }
    true
}

/// Every clamp is a range the solid is proven within, or the case being asked about.
struct Clamped<'a> {
    t: &'a Tape,
    ctx: &'a Ctx,
    stop: Limit<'a>,
    clamps: Vec<(usize, I)>,
    proven: usize,
    values: Vec<I>,
}

impl Clamped<'_> {
    fn eval(&mut self, ctx: &Ctx, space: [I; 3]) -> Result<Option<I>, Stopped> {
        eval_interval_clamped_while(self.t, ctx, space, &self.clamps, &mut self.values, || if self.stop.reached() { Err(Stopped) } else { Ok(()) })
    }

    fn air_in(&mut self, space: [I; 3], cases: &[(usize, I)]) -> bool {
        self.clamps.truncate(self.proven);
        self.clamps.extend_from_slice(cases);
        self.eval(self.ctx, space).is_ok_and(|v| v.is_none_or(I::none_inside))
    }

    fn air(&mut self, cases: &[(usize, I)]) -> bool {
        self.air_in([I::ENTIRE; 3], cases)
    }
}

/// The untwisted shape is bounded over real coordinates; one that overflowed is none, so
/// nothing may be solid where any does, whatever the others are.
fn overflow_is_air(c: &mut Clamped, nodes: [usize; 3], stop: Limit) -> bool {
    let real = I::new(-f64::MAX, f64::MAX);
    let cases = [real, I::point(f64::NEG_INFINITY), I::point(f64::INFINITY)];
    (1..27).all(|n| !stop.reached() && c.air_in([real; 3], &[(nodes[0], cases[n % 3]), (nodes[1], cases[n / 3 % 3]), (nodes[2], cases[n / 9])]))
}

/// The solid lies where every range holds. An end moves in to wherever nothing is solid beyond it.
fn shrink(c: &mut Clamped, held: &mut [(usize, I); 3], stop: Limit) {
    for j in 0..3 {
        for upper in [false, true] {
            let whole = held[j].1;
            let (mut end, mut inner) = if upper { (whole.hi, whole.lo) } else { (whole.lo, whole.hi) };
            for _ in 0..32 {
                let mid = I::new(end.min(inner), end.max(inner)).mid();
                if stop.reached() || !(end.min(inner) < mid && mid < end.max(inner)) {
                    break;
                }
                held[j].1 = I::new(mid.min(end), mid.max(end));
                if c.air(&*held) { end = mid } else { inner = mid }
            }
            held[j].1 = if upper { I::new(whole.lo, end) } else { I::new(end, whole.hi) };
        }
    }
}

/// Adding a non-negative float, or +inf, never lowers a sum.
fn sum_of_squares(t: &Tape, entire: &[I], a: usize, b: usize, stop: Limit) -> Option<Vec<usize>> {
    let is_square = |i: usize, coord: usize| {
        !t.fixed[i]
            && match t.ssa[i].op {
                Op::Un(UnOp::Square) => t.ssa[i].a as usize == coord,
                Op::Bin(BinOp::Mul) => t.ssa[i].a as usize == coord && t.ssa[i].b as usize == coord,
                _ => false,
            }
    };
    let mut out = Vec::new();
    let mut terms = Vec::with_capacity(8);
    let mut stack = Vec::with_capacity(8);
    for i in 0..t.ssa.len() {
        if i % 256 == 0 && stop.reached() {
            return None;
        }
        if t.fixed[i] || !matches!(t.ssa[i].op, Op::Bin(BinOp::Add)) {
            continue;
        }
        terms.clear();
        stack.clear();
        stack.push(i);
        let mut ok = true;
        while let Some(j) = stack.pop() {
            if !t.fixed[j] && matches!(t.ssa[j].op, Op::Bin(BinOp::Add)) {
                if terms.len() + stack.len() + 2 > 16 {
                    ok = false;
                    break;
                }
                stack.push(t.ssa[j].a as usize);
                stack.push(t.ssa[j].b as usize);
            } else {
                terms.push(j);
            }
        }
        if !ok {
            continue;
        }
        let (mut has_a, mut has_b, mut nonneg) = (false, false, true);
        for &term in &terms {
            if !has_a && is_square(term, a) {
                has_a = true;
            } else if !has_b && is_square(term, b) {
                has_b = true;
            } else if !(entire[term].lo >= 0.0) {
                nonneg = false;
                break;
            }
        }
        if has_a && has_b && nonneg {
            out.push(i);
        }
    }
    Some(out)
}

fn tighten_sum_of_squares(c: &mut Clamped, held: &[(usize, I); 3], cap_sq: f64, stop: Limit) -> Option<f64> {
    let (a, b) = (held[0].0, held[1].0);
    c.clamps.truncate(c.proven);
    c.eval(c.ctx, [I::ENTIRE; 3]).ok()??;
    let rrs = sum_of_squares(c.t, &c.values, a, b, stop)?;
    if rrs.is_empty() {
        return None;
    }
    let mut cases = Vec::with_capacity(rrs.len() + 4);
    let mut fits = |sq: f64| {
        // Every (a, b) with a² + b² >= sq satisfies |a| >= s or |b| >= s where 2 s² <= sq.
        let s = un(UnOp::Sqrt, mul_o(I::point(sq), I::point(0.5))).lo;
        let rr_band = I::new(sq, f64::INFINITY);
        [(a, I::new(f64::NEG_INFINITY, -s)), (a, I::new(s, f64::INFINITY)), (b, I::new(f64::NEG_INFINITY, -s)), (b, I::new(s, f64::INFINITY))].into_iter().all(|side| {
            cases.clear();
            cases.extend(held.iter().copied().chain([side]).chain(rrs.iter().map(|&rr| (rr, rr_band))));
            !stop.reached() && c.air(&cases)
        })
    };
    let (mut lo, mut hi) = (0.0, cap_sq);
    if !hi.is_finite() || !fits(hi) {
        return None;
    }
    for _ in 0..48 {
        if stop.reached() {
            return None;
        }
        let mid = I::new(lo, hi).mid();
        if !(lo < mid && mid < hi) {
            break;
        }
        if fits(mid) { hi = mid } else { lo = mid }
    }
    Some(hi)
}

fn tighten_radial(c: &mut Clamped, held: &[(usize, I); 3], stop: Limit) -> Option<f64> {
    let [(a, ia), (b, ib), band] = *held;
    let size = mag(ia).max(mag(ib));
    if size == 0.0 || stop.reached() {
        return None;
    }
    let found = radial_extent_by(c.ctx, ([ia.lo, ib.lo, 0.0], [ia.hi, ib.hi, 0.0]), false, 1e-6 * size, RADIAL_BUDGET, stop, |ctx, bx| {
        c.clamps.truncate(c.proven);
        c.clamps.extend([(a, bx[0]), (b, bx[1]), band]);
        c.eval(ctx, [I::ENTIRE; 3]).unwrap_or(Some(I::ENTIRE))
    });
    if stop.reached() {
        return None;
    }
    // Every kept box has a² + b² <= upper² < r_sq, so u² + v² >= r_sq strictly excludes it.
    let r_sq = match found {
        None => 0.0,
        Some((_, upper)) => mul_o(I::point(upper), I::point(upper)).hi.next_up(),
    };
    r_sq.is_finite().then_some(r_sq)
}

/// What one twist proves of the solid: where its rotated pair and third coordinate lie, and
/// so that the pair it rotates has u² + v² < `beyond`.
struct Wrap {
    held: [(usize, I); 3],
    input: [usize; 2],
    beyond: f64,
}

/// `whole` is the tape `t` cut to within the wraps before this one, `proven` what they proved.
fn wrap(t: &Tape, whole: &Tape, ctx: &Ctx, window: (V3, V3), proven: &[(usize, I)], p: &Rotation, stop: Limit) -> Option<Wrap> {
    let [a, b] = p.output;
    let w = third(t, p.output, stop)?;
    let mut c = Clamped { t: whole, ctx, stop, clamps: proven.to_vec(), proven: proven.len(), values: Vec::new() };
    let known = |i: usize| proven.iter().filter(|f| f.0 == i).fold(I::ENTIRE, |r, f| I { lo: r.lo.max(f.1.lo), hi: r.hi.min(f.1.hi) });
    let mut held = [a, b, w].map(|i| (i, known(i)));
    // An inner twist may already hold all three within finite ranges.
    if !held.iter().all(|h| h.1.is_finite()) {
        let untwisted = Arc::new(t.with_vars(&[(a, Var::X), (b, Var::Y), (w, Var::Z)]));
        let Extent::Bounded(lo, hi) = extent_with_limit(&untwisted, ctx, window, stop) else { return None };
        // The extent is a cover's cells: a grid inside it follows a shape that leans across the three.
        let (lo, hi, _) = bounds_quick_with_limit(&untwisted, ctx, lo, hi, stop).ok()??;
        // The real-number cover only proposes these ranges. Check their complement
        // on the rounded field, including points where a cut coordinate overflowed.
        let finite = [I::new(-f64::MAX, f64::MAX); 3];
        if !overflow_is_air(&mut c, [a, b, w], stop) {
            return None;
        }
        let mut air = |[x, y, z]: [I; 3]| c.air_in(finite, &[(a, x), (b, y), (w, z)]);
        let (lo, hi) = certified_box(lo, hi, &mut air).or_else(|| (partitioned_exterior(lo, hi, &mut air, stop, EXTERIOR_READS) == Ok(true)).then_some((lo, hi)))?;
        for k in 0..3 {
            held[k].1 = I { lo: held[k].1.lo.max(lo[k]), hi: held[k].1.hi.min(hi[k]) };
        }
    }
    if !held.iter().all(|h| h.1.lo <= h.1.hi) {
        return None;
    }
    shrink(&mut c, &mut held, stop);
    // ink reads sin and cos of an infinite angle as 0, collapsing both rotated coordinates onto the axis.
    c.clamps.truncate(c.proven);
    c.clamps.extend(held);
    if c.eval(ctx, [I::ENTIRE; 3]).ok()?.is_some() && !c.values[p.angle].is_finite() {
        return None;
    }
    let square = |x: I| mul_o(I::point(mag(x)), I::point(mag(x)));
    let mut sq = add_o(square(held[0].1), square(held[1].1)).hi;
    for tighter in [tighten_sum_of_squares(&mut c, &held, sq, stop), tighten_radial(&mut c, &held, stop)] {
        sq = tighter.map_or(sq, |t| t.min(sq));
    }
    // The float rotation keeps a² + b² = u² + v² to a few ulps.
    let beyond = sq * (1.0 + 2f64.powi(-40)) + f64::MIN_POSITIVE;
    (beyond.is_finite() && !stop.reached()).then_some(Wrap { held, input: p.input, beyond })
}

/// The tape cut to within the wrap, and all it proves the solid within.
fn wrapped(t: &Tape, w: &Wrap, proven: &mut Vec<(usize, I)>) -> Tape {
    let first = t.len() as u32;
    let mut more: Vec<Ins> = Vec::new();
    let mut push = |op: Op, a: u32, b: u32| {
        more.push(Ins { op, out: 0, a, b, c: 0 });
        first + more.len() as u32 - 1
    };
    let (third, band) = w.held[2];
    let [u, v] = w.input.map(|i| push(Op::Un(UnOp::Square), i as u32, 0));
    let (sum, beyond) = (push(Op::Bin(BinOp::Add), u, v), push(Op::Const(w.beyond), 0, 0));
    let (above, below) = (push(Op::Const(band.hi.next_up()), 0, 0), push(Op::Const(band.lo.next_down()), 0, 0));
    let mut value = first - 1;
    for outside in [push(Op::Bin(BinOp::Sub), sum, beyond), push(Op::Bin(BinOp::Sub), third as u32, above), push(Op::Bin(BinOp::Sub), below, third as u32)] {
        value = push(Op::Bin(BinOp::Max), value, outside);
    }
    let r = un(UnOp::Sqrt, I::point(w.beyond)).hi;
    proven.extend(w.held);
    proven.extend([(w.input[0], I::new(-r, r)), (w.input[1], I::new(-r, r)), (sum as usize, I::new(f64::NEG_INFINITY, w.beyond))]);
    t.appended(&more)
}

/// A box holding the whole solid, from its twists. None where they do not prove one.
pub(super) fn extent(t: &Tape, ctx: &Ctx, window: (V3, V3), stop: Limit) -> Option<Extent> {
    let (mut whole, mut proven) = (None, Vec::new());
    for p in rotations(t, || stop.reached()) {
        if let Some(w) = wrap(t, whole.as_ref().unwrap_or(t), ctx, window, &proven, &p, stop) {
            if stop.reached() {
                return None;
            }
            whole = Some(wrapped(whole.as_ref().unwrap_or(t), &w, &mut proven));
        }
    }
    let whole = whole.filter(|_| !stop.reached())?;
    // A twist of x, y and z themselves gives its box outright.
    let (mut lo, mut hi) = ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]);
    for &(i, range) in &proven {
        if let Some(k) = is_axis(&whole, i) {
            (lo[k], hi[k]) = (lo[k].max(range.lo), hi[k].min(range.hi));
        }
    }
    if (0..3).any(|k| !(lo[k].is_finite() && hi[k].is_finite())) {
        let whole = Arc::new(whole);
        let Extent::Bounded(l, h) = cover_proposal(&whole, ctx, window, stop)? else { return None };
        // The linear cover proposes a world box. Certify the rounded coordinate
        // expressions on its exterior before pulling any cut-coordinate bound back.
        let mut c = Clamped { t, ctx, stop, proven: proven.len(), clamps: proven, values: Vec::new() };
        let mut air = |slab| c.air_in(slab, &[]);
        let widened = certified_box(l, h, &mut air);
        let (l, h) = if widened != Some((l, h)) && partitioned_exterior(l, h, &mut air, stop, EXTERIOR_READS) == Ok(true) { (l, h) } else { widened? };
        (lo, hi) = (std::array::from_fn(|k| lo[k].max(l[k])), std::array::from_fn(|k| hi[k].min(h[k])));
    }
    Some(if (0..3).all(|k| lo[k] <= hi[k]) { Extent::Bounded(lo, hi) } else { Extent::Empty })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::graph::Graph;
    use std::cell::Cell;

    #[test]
    fn a_deadline_between_twist_candidates_stops_the_walk() {
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let mut pairs = Vec::new();
        for angle in [x, y, z] {
            let (c, s) = (g.un(UnOp::Cos, angle), g.un(UnOp::Sin, angle));
            let (cu, sv, cv, su) = (g.mul(c, x), g.mul(s, y), g.mul(c, y), g.mul(s, x));
            let (a, b) = (g.add(cu, sv), g.sub(cv, su));
            pairs.push(g.max(a, b));
        }
        let two = g.max(pairs[0], pairs[1]);
        let root = g.max(two, pairs[2]);
        let tape = Tape::new(&g, root);
        assert_eq!(rotations(&tape, || false).count(), 3);
        let stopped = Cell::new(false);
        let mut candidates = rotations(&tape, || stopped.get());
        assert!(candidates.next().is_some());
        stopped.set(true);
        assert!(candidates.next().is_none());
    }
}
