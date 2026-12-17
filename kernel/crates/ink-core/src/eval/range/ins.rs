//! One instruction's interval, the step every interval evaluator runs.

use crate::eval::context::{Ctx, fixed, fixed_slot, fixed_value};
use crate::eval::corner::corner_reach_interval;
use crate::eval::promise::{Frames, promised};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I};
use crate::tape::{Op, Tape};

/// Floats' four steps move a - p floor(a / p) past [0, p] by under
/// 2^-52 (|a| + |p|) plus an underflow's 2^-1074 (1.7 mod 0.1 is -2.2e-16): the
/// window takes twice that and the least normal float. Where a / p or
/// p floor(a / p) may overflow, the formula's bound stands.
pub(in crate::eval) fn remainder_within_slot(a: I, p: I, v: I) -> I {
    let (m, q) = (a.lo.abs().max(a.hi.abs()), p.lo.abs());
    // |a| + |p| and |a| / |p| short of 1e308 by more than their rounding (false
    // where a or p is not finite).
    if p.lo != p.hi || q == 0.0 || !(m + q < 1e300 && m / q < 1e300) {
        return v;
    }
    let e = (m + q) * 2f64.powi(-51) + f64::MIN_POSITIVE;
    interval::meet(v, I::new((p.lo.min(0.0) - e).next_down(), (p.lo.max(0.0) + e).next_up()))
}

/// Tightens `a - floor(a)` to `[0, 1]` (exact for every finite real and f64 `a`) and
/// `a - floor(a + c)` to `[-c, 1 - c]` widened for float rounding of `a + c` and `a - floor`.
#[inline]
pub(in crate::eval) fn unit_remainder_within(tape: &Tape, i: usize, a: I, v: I) -> I {
    let Some(ur) = tape.unit_remainder(i) else { return v };
    if !a.is_finite() {
        return v;
    }
    if !ur.shifted {
        return interval::meet(v, I::new(0.0, 1.0));
    }
    let sum_m = interval::add_up(interval::mag(a), ur.shift.abs());
    if !sum_m.next_up().is_finite() {
        return v;
    }
    let err = 2.0 * (sum_m.next_up() - sum_m) + f64::MIN_POSITIVE;
    let rem = interval::sub_o(I::new(0.0, 1.0), I::point(ur.shift));
    interval::meet(v, interval::add_o(rem, I::new(-err, err)))
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(in crate::eval) fn interval_ins_live(tape: &Tape, ctx: &Ctx, i: usize, code: &[crate::tape::Ins], s: &[I], b: [I; 3], slots: bool) -> I {
    let ins = &code[i];
    if let Op::Const(v) = ins.op {
        return I::point(v);
    }
    if fixed(tape, ctx, i) {
        return I::point(fixed_value(ins, |k| fixed_slot(s[k as usize]), ctx));
    }
    interval_ins_nonfixed::<false>(tape, ctx, i, code, s, b, None, None, slots)
}

/// A fixed select has a scalar value *and* a branch. Leaving it at BOTH
/// makes a switch between constants look like a seam in every spatial box.
#[inline(always)]
pub(in crate::eval) fn fixed_in(ins: &crate::tape::Ins, ctx: &Ctx, s: &[I], i: usize, choices: Option<&mut [u8]>) -> f64 {
    if let Op::Select = ins.op
        && let Some(ch) = choices
    {
        let (v, choice) = interval::select(s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
        ch[i] = choice;
        if choice != crate::tape::BOTH {
            return fixed_slot(v);
        }
    }
    fixed_value(ins, |k| fixed_slot(s[k as usize]), ctx)
}

/// Inline in the loops that run it: called, each instruction saved and restored
/// 18 registers on an M4, a third of its time on the Falcon swerve check.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(in crate::eval) fn interval_ins(
    tape: &Tape,
    ctx: &Ctx,
    i: usize,
    code: &[crate::tape::Ins],
    s: &[I],
    b: [I; 3],
    choices: Option<&mut [u8]>,
    frames: Option<&mut Frames>,
    slots: bool,
) -> I {
    let ins = &code[i];
    if let Op::Const(v) = ins.op {
        return I::point(v);
    }
    if fixed(tape, ctx, i) {
        return I::point(fixed_in(ins, ctx, s, i, choices));
    }
    interval_ins_nonfixed::<true>(tape, ctx, i, code, s, b, choices, frames, slots)
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(super) fn interval_ins_nonfixed<const OPPOSITES: bool>(
    tape: &Tape,
    ctx: &Ctx,
    i: usize,
    code: &[crate::tape::Ins],
    s: &[I],
    b: [I; 3],
    choices: Option<&mut [u8]>,
    frames: Option<&mut Frames>,
    slots: bool,
) -> I {
    let ins = &code[i];
    match ins.op {
        Op::Const(v) => I::point(v),
        Op::Var(Var::X) => b[0],
        Op::Var(Var::Y) => b[1],
        Op::Var(Var::Z) => b[2],
        Op::Var(Var::T) => ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b)),
        Op::Var(Var::Param(p)) => ctx.param(p),
        Op::Un(UnOp::Abs) => {
            let a = s[ins.a as usize];
            if let Some(ch) = choices {
                // Only record a temporary branch choice if this instruction is in `tape.abs`
                // (so the post-run reset clears it); a publicly edited `code[i].op` stays `BOTH`.
                ch[i] = if tape.abs.binary_search(&(i as u32)).is_ok() {
                    if a.lo >= 0.0 {
                        crate::tape::FIRST
                    } else if a.hi <= 0.0 {
                        crate::tape::SECOND
                    } else {
                        crate::tape::BOTH
                    }
                } else {
                    crate::tape::BOTH
                };
            }
            interval::un(UnOp::Abs, a)
        }
        Op::Un(op) => interval::un(op, s[ins.a as usize]),
        Op::Bin(BinOp::Mul) if ins.a == ins.b => interval::un(UnOp::Square, s[ins.a as usize]),
        Op::Bin(op) => {
            let (a, b) = (s[ins.a as usize], s[ins.b as usize]);
            // a and a + c: ordered by c's sign, where bounds of each may overlap.
            let apart = if slots && matches!(op, BinOp::Min | BinOp::Max) && a.is_finite() && b.is_finite() && ins.c != 0 { Some((ins.c >> 2, (ins.c & 2) != 0)) } else { None };
            let order = apart.map_or(0.0, |(c, neg)| {
                let c = s[c as usize];
                let d = if neg { I::new(-c.hi, -c.lo) } else { c };
                if d.lo > 0.0 {
                    1.0
                } else if d.hi < 0.0 {
                    -1.0
                } else {
                    0.0
                }
            });
            let (v, c) = match (op, order) {
                (BinOp::Min, 1.0) | (BinOp::Max, -1.0) => (a, crate::tape::FIRST),
                (BinOp::Min, -1.0) | (BinOp::Max, 1.0) => (b, crate::tape::SECOND),
                // `interval::bin`'s product, inlined.
                (BinOp::Mul, _) => (interval::mul_o_inline(a, b), crate::tape::BOTH),
                _ => interval::bin(op, a, b),
            };
            let mut v = v;
            if let Some(ch) = choices {
                ch[i] = c;
                // One branch on all four, not one each: whether a max's bound straddles 0 is
                // as good as random.
                if OPPOSITES && op == BinOp::Max && (c == crate::tape::BOTH) & (v.lo < 0.0) & (v.hi >= 0.0) & (a.hi + b.hi > 2.0 * v.lo) {
                    v = tape.opposite_max_ch(ctx, ch, i, a, b, v);
                }
            }
            if OPPOSITES
                && !tape.opposites.is_empty()
                && matches!(op, BinOp::Min | BinOp::Max)
                && c == crate::tape::BOTH
                && let Some(opp) = tape.opposite(i)
            {
                v = opp.tighten(ctx, a, b, v);
            }
            if op == BinOp::Sub {
                if slots && ins.c != 0 {
                    remainder_within_slot(a, s[(ins.c - 1) as usize], v)
                } else if !tape.unit_remainders.is_empty() {
                    unit_remainder_within(tape, i, a, v)
                } else {
                    v
                }
            } else {
                v
            }
        }
        Op::Select => {
            let (v, c) = interval::select(s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
            if let Some(ch) = choices {
                ch[i] = c;
            }
            v
        }
        Op::Lipschitz => {
            let (v, k) = (s[ins.a as usize], s[ins.b as usize]);
            // A promise's bound is at least k times its frame's extent wide (`promised`).
            if let Some(f) = frames
                && k.lo > 0.0
                && f.widths.get(ins.c as usize).is_some_and(|e| v.hi - v.lo > k.lo * e)
            {
                promised(tape, ctx, i, b, f).map_or(v, |p| interval::meet(v, p))
            } else {
                v
            }
        }
        Op::Tag(_) | Op::Read | Op::Deriv(_) | Op::Real => s[ins.a as usize],
        Op::Within(_) => I::new(s[ins.a as usize].lo, s[ins.b as usize].hi),
        Op::Frame => {
            if let Some(f) = frames {
                if f.widths.len() < s.len() {
                    f.widths.resize(s.len(), 0.0);
                }
                f.widths[ins.out as usize] = interval::norm([ins.a, ins.b, ins.c].map(|k| s[k as usize].hi - s[k as usize].lo));
            }
            I::point(0.0)
        }
        Op::Grid(gi, m) => {
            let (g, b) = (&tape.grids[gi as usize], [s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]]);
            g.component_bound(b, m)
        }
        Op::CornerReach(fa, fb) => {
            let f = &code[tape.ssa[i].b as usize];
            let q = [s[f.a as usize], s[f.b as usize], s[f.c as usize]];
            corner_reach_interval(&tape.forms[fa as usize], &tape.forms[fb as usize], ctx, s[ins.a as usize], q, s[ins.c as usize])
        }
    }
}
