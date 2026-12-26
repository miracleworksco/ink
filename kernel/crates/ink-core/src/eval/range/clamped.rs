//! Bounds with clamps: a value's known range met wherever it is read.

use super::{interval_ins, rotation_tights};
use crate::eval::context::Ctx;
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I};
use crate::tape::{Op, Tape};

/// Over a box split by the sign of a value read in several places, each part is
/// bounded with that sign known everywhere it is read. None: no point is in it.
pub fn eval_interval_clamped(tape: &Tape, ctx: &Ctx, b: [I; 3], clamps: &[(usize, I)], vals: &mut Vec<I>) -> Option<I> {
    eval_interval_clamped_while(tape, ctx, b, clamps, vals, || Ok::<_, std::convert::Infallible>(())).unwrap()
}

/// Evaluate `tape.ssa[start..]` with `clamps` and precomputed `rot_tight`, reusing `vals[..start]`
/// from an earlier evaluation on the same box `b` (valid when `b` is unchanged and all clamps in
/// `clamps` that differ from the base evaluation have index `>= start`).
/// When `live` is `Some(mask)`, instructions with `!mask[i]` are skipped, leaving their existing
/// sound parent-box enclosures in `vals[i]` untouched; callers must ensure `mask` includes every
/// instruction that can affect the root or any entry of `clamps`.
#[allow(clippy::too_many_arguments)]
pub fn eval_interval_clamped_ssa(tape: &Tape, ctx: &Ctx, b: [I; 3], clamps: &[(usize, I)], rot_tight: &[I], start: usize, live: Option<&[bool]>, vals: &mut Vec<I>) -> Option<I> {
    let n = tape.ssa.len();
    if vals.len() < n {
        vals.resize(n, I::point(0.0));
    } else {
        vals.truncate(n);
    }
    if clamps.is_empty() && rot_tight.is_empty() {
        for i in start..n {
            if live.is_some_and(|l| !l[i]) {
                continue;
            }
            vals[i] = interval_ins(tape, ctx, i, &tape.ssa, vals, b, None, None, false);
        }
        return Some(vals[n - 1]);
    }
    let mut rot_cur = if rot_tight.is_empty() { 0 } else { tape.rotations.partition_point(|r| (r.lca as usize) < start) };
    let mut by = Clamps::of(clamps);
    for i in start..n {
        if live.is_some_and(|l| !l[i]) {
            continue;
        }
        let mut v = interval_ins(tape, ctx, i, &tape.ssa, vals, b, None, None, false);
        if !rot_tight.is_empty() {
            while rot_cur < tape.rotations.len() && (tape.rotations[rot_cur].lca as usize) < i {
                rot_cur += 1;
            }
            if rot_cur < tape.rotations.len() && tape.rotations[rot_cur].lca as usize == i {
                v = interval::meet(v, rot_tight[rot_cur]);
                rot_cur += 1;
            }
        }
        for &(_, c) in by.at(i) {
            v = I { lo: v.lo.max(c.lo), hi: v.hi.min(c.hi) };
            if !(v.lo <= v.hi) {
                return None;
            }
        }
        vals[i] = v;
    }
    Some(vals[n - 1])
}

/// As `eval_interval_clamped`, with a cooperative stop during long tape walks.
pub fn eval_interval_clamped_while<E>(tape: &Tape, ctx: &Ctx, b: [I; 3], clamps: &[(usize, I)], vals: &mut Vec<I>, check: impl Fn() -> Result<(), E>) -> Result<Option<I>, E> {
    check()?;
    thread_local! {
        static CLAMP_SLOTS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut s = CLAMP_SLOTS.with(std::cell::Cell::take);
    if s.len() < tape.nslots {
        s.resize(tape.nslots, I::point(0.0));
    }
    vals.clear();
    vals.reserve(tape.code.len());
    let rot_tight = rotation_tights(tape, ctx, b);
    let out = if clamps.is_empty() && rot_tight.is_empty() {
        for (i, ins) in tape.code.iter().enumerate() {
            if i % 256 == 0 {
                check()?;
            }
            let v = interval_ins(tape, ctx, i, &tape.code, &s, b, None, None, true);
            vals.push(v);
            s[ins.out as usize] = v;
        }
        Some(s[tape.out_slot()])
    } else {
        let mut rot_cur = 0usize;
        let mut by = Clamps::of(clamps);
        'eval: {
            for (i, ins) in tape.code.iter().enumerate() {
                if i % 256 == 0 {
                    check()?;
                }
                let mut v = interval_ins(tape, ctx, i, &tape.code, &s, b, None, None, true);
                if !rot_tight.is_empty() {
                    while rot_cur < tape.rotations.len() && (tape.rotations[rot_cur].lca as usize) < i {
                        rot_cur += 1;
                    }
                    if rot_cur < tape.rotations.len() && tape.rotations[rot_cur].lca as usize == i {
                        v = interval::meet(v, rot_tight[rot_cur]);
                        rot_cur += 1;
                    }
                }
                for &(_, c) in by.at(i) {
                    v = I { lo: v.lo.max(c.lo), hi: v.hi.min(c.hi) };
                    if !(v.lo <= v.hi) {
                        break 'eval None;
                    }
                }
                vals.push(v);
                s[ins.out as usize] = v;
            }
            Some(s[tape.out_slot()])
        }
    };
    if s.capacity() * size_of::<I>() <= 1 << 20 {
        CLAMP_SLOTS.with(|scratch| scratch.set(s));
    }
    Ok(out)
}

/// Replay the point evaluator in SSA order, so clamps apply to every read of
/// an intermediate. A disjoint clamp rules out the entire cell.
pub fn eval_interval_rounded_while<E>(tape: &Tape, ctx: &Ctx, b: [I; 3], clamps: &[(usize, I)], vals: &mut Vec<I>, check: impl Fn() -> Result<(), E>) -> Result<Option<I>, E> {
    if clamps.is_empty() {
        eval_interval_rounded_inner::<false, E>(tape, ctx, b, clamps, vals, check)
    } else {
        eval_interval_rounded_inner::<true, E>(tape, ctx, b, clamps, vals, check)
    }
}

#[inline(always)]
pub(super) fn rounded_step(tape: &Tape, ctx: &Ctx, ins: &crate::tape::Ins, vals: &[I], b: [I; 3]) -> I {
    use crate::graph::{bin_f64, defined, un_f64};
    let abs = |a: I| {
        if a.lo >= 0.0 {
            a
        } else if a.hi <= 0.0 {
            -a
        } else {
            I::new(0.0, (-a.lo).max(a.hi))
        }
    };
    let square = |a: I| {
        let m = abs(a);
        I::new(m.lo * m.lo, m.hi * m.hi)
    };
    match ins.op {
        Op::Const(v) => I::point(v),
        Op::Var(Var::X) => b[0],
        Op::Var(Var::Y) => b[1],
        Op::Var(Var::Z) => b[2],
        Op::Var(Var::T) => ctx.t_span.map_or(I::point(ctx.t), |(lo, hi)| I::new(lo, hi)),
        Op::Var(Var::Param(p)) => ctx.param(p),
        Op::Tag(_) | Op::Read | Op::Deriv(_) | Op::Real | Op::Lipschitz => vals[ins.a as usize],
        Op::Frame => I::point(0.0),
        Op::Select => interval::select(vals[ins.a as usize], vals[ins.b as usize], vals[ins.c as usize]).0,
        // A band stands for every number in it: a symbolic constant's, or what an
        // enclosure (a stair's rounding) holds of an original's floats. A point
        // evaluation reads its representative, so the bound holds that too.
        Op::Within(_) => interval::hull(I::new(vals[ins.a as usize].lo, vals[ins.b as usize].hi), vals[ins.c as usize]),
        // The centred corner bound cancels terms that the point evaluator rounds separately.
        Op::CornerReach(..) => I::ENTIRE,
        Op::Un(op) => {
            let a = vals[ins.a as usize];
            match op {
                _ if a.lo == a.hi => I::point(un_f64(op, a.lo)),
                UnOp::Neg => -a,
                UnOp::Abs => abs(a),
                UnOp::Square => square(a),
                UnOp::Sqrt => I::new(a.lo.max(0.0).sqrt(), a.hi.max(0.0).sqrt()),
                _ => interval::un(op, a),
            }
        }
        Op::Bin(op) => {
            let (a, bb) = (vals[ins.a as usize], vals[ins.b as usize]);
            if a.lo == a.hi && bb.lo == bb.hi {
                return I::point(bin_f64(op, a.lo, bb.lo));
            }
            match op {
                BinOp::Add => {
                    if a.is_finite() && bb.is_finite() {
                        I::new(a.lo + bb.lo, a.hi + bb.hi)
                    } else {
                        I::new(defined(a.lo + bb.lo), defined(a.hi + bb.hi))
                    }
                }
                BinOp::Sub => {
                    let raw = if a.is_finite() && bb.is_finite() { I::new(a.lo - bb.hi, a.hi - bb.lo) } else { I::new(defined(a.lo - bb.hi), defined(a.hi - bb.lo)) };
                    folded_difference(tape, ins, vals, raw)
                }
                BinOp::Min => I::new(a.lo.min(bb.lo), a.hi.min(bb.hi)),
                BinOp::Max => I::new(a.lo.max(bb.lo), a.hi.max(bb.hi)),
                BinOp::Mul if ins.a == ins.b => square(a),
                BinOp::Mul => {
                    if a.lo == a.hi {
                        let c = a.lo;
                        let (p0, p1) = (defined(c * bb.lo), defined(c * bb.hi));
                        I::new(p0.min(p1), p0.max(p1))
                    } else if bb.lo == bb.hi {
                        let c = bb.lo;
                        let (p0, p1) = (defined(a.lo * c), defined(a.hi * c));
                        I::new(p0.min(p1), p0.max(p1))
                    } else if a.is_finite() && bb.is_finite() {
                        if a.lo >= 0.0 {
                            I::new(if bb.lo < 0.0 { a.hi * bb.lo } else { a.lo * bb.lo }, if bb.hi < 0.0 { a.lo * bb.hi } else { a.hi * bb.hi })
                        } else if a.hi <= 0.0 {
                            I::new(if bb.hi < 0.0 { a.hi * bb.hi } else { a.lo * bb.hi }, if bb.lo < 0.0 { a.lo * bb.lo } else { a.hi * bb.lo })
                        } else if bb.lo >= 0.0 {
                            I::new(a.lo * bb.hi, a.hi * bb.hi)
                        } else if bb.hi <= 0.0 {
                            I::new(a.hi * bb.lo, a.lo * bb.lo)
                        } else {
                            let (p0, p1, p2, p3) = (a.lo * bb.lo, a.lo * bb.hi, a.hi * bb.lo, a.hi * bb.hi);
                            I::new(p0.min(p1).min(p2).min(p3), p0.max(p1).max(p2).max(p3))
                        }
                    } else {
                        let left = [defined(a.lo * bb.lo), defined(a.lo * bb.hi)];
                        let right = [defined(a.hi * bb.lo), defined(a.hi * bb.hi)];
                        I::new(left[0].min(left[1]).min(right[0]).min(right[1]), left[0].max(left[1]).max(right[0]).max(right[1]))
                    }
                }
                BinOp::Atan2 if !a.is_finite() && !bb.is_finite() => {
                    let pi = std::f64::consts::PI.next_up();
                    I::new(-pi, pi)
                }
                _ => interval::bin(op, a, bb).0,
            }
        }
        Op::Grid(gi, m) => tape.grids[gi as usize].component_bound([vals[ins.a as usize], vals[ins.b as usize], vals[ins.c as usize]], m),
    }
}

fn eval_interval_rounded_inner<const HAS_CLAMPS: bool, E>(
    tape: &Tape,
    ctx: &Ctx,
    b: [I; 3],
    clamps: &[(usize, I)],
    vals: &mut Vec<I>,
    check: impl Fn() -> Result<(), E>,
) -> Result<Option<I>, E> {
    vals.clear();
    vals.reserve(tape.len());
    let mut by = if HAS_CLAMPS { Some(Clamps::of(clamps)) } else { None };
    // The rotation shortcut proves `A + B = u² + v²` in exact reals; this
    // evaluator bounds f64 rounded arithmetic, where `A + B` can exceed
    // `u² + v²` by one ulp of the sum, by subnormal round-up, or overflow to
    // `+inf`. Keep the shortcut out of this loop.
    for (i, ins) in tape.ssa.iter().enumerate() {
        if i & 255 == 0 {
            check()?;
        }
        let mut v = rounded_step(tape, ctx, ins, vals, b);
        if HAS_CLAMPS {
            for &(_, c) in by.as_mut().unwrap().at(i) {
                v = I::new(v.lo.max(c.lo), v.hi.min(c.hi));
                if v.lo > v.hi {
                    return Ok(None);
                }
            }
        }
        vals.push(v);
    }
    Ok(vals.last().copied())
}

/// Clamps in instruction order, read once each as the evaluation passes them: a cover
/// can hold dozens, and each instruction looked through all of them. Sorted stably, so
/// several at one instruction meet its value in the order they were given.
pub(super) struct Clamps<'a> {
    by: std::borrow::Cow<'a, [(usize, I)]>,
    next: usize,
}

impl<'a> Clamps<'a> {
    pub(super) fn of(clamps: &'a [(usize, I)]) -> Clamps<'a> {
        let by = match clamps.is_sorted_by_key(|c| c.0) {
            true => std::borrow::Cow::Borrowed(clamps),
            false => {
                let mut by = clamps.to_vec();
                by.sort_by_key(|c| c.0);
                std::borrow::Cow::Owned(by)
            }
        };
        Clamps { by, next: 0 }
    }

    /// Instruction `i`'s clamps, the instructions asked for in increasing order.
    #[inline]
    pub(super) fn at(&mut self, i: usize) -> &[(usize, I)] {
        while self.by.get(self.next).is_some_and(|c| c.0 < i) {
            self.next += 1;
        }
        let from = self.next;
        while self.by.get(self.next).is_some_and(|c| c.0 == i) {
            self.next += 1;
        }
        &self.by[from..self.next]
    }
}

/// For x - floor(x + c), the fractional part of the rounded sum is in [0, 1].
/// Subtract c and allow one ulp for rounding the sum before taking its floor.
fn folded_difference(tape: &Tape, ins: &crate::tape::Ins, vals: &[I], plain: I) -> I {
    let floor = &tape.ssa[ins.b as usize];
    if !matches!(floor.op, Op::Un(UnOp::Floor)) {
        return plain;
    }
    let sum = &tape.ssa[floor.a as usize];
    if !matches!(sum.op, Op::Bin(BinOp::Add)) {
        return plain;
    }
    let c = if sum.a == ins.a {
        sum.b
    } else if sum.b == ins.a {
        sum.a
    } else {
        return plain;
    };
    let m = interval::mag(vals[floor.a as usize]);
    if !m.next_up().is_finite() {
        return plain;
    }
    let error = m.next_up() - m;
    let remainder = interval::sub_o(I::new(0.0, 1.0), vals[c as usize]);
    interval::meet(plain, interval::add_o(remainder, I::new(-error, error)))
}
