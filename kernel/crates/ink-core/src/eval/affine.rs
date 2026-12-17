//! First-order outward-rounded affine interval evaluator for tight branch pruning.
//!
//! Plain interval arithmetic treats the two operands of `min(a, b)` and `max(a, b)`
//! independently, so neighbouring smooth edges sharing a tangent direction overlap
//! across a box even when one strictly dominates the other at every point in the box.
//! Tracking each value as `c + g · e + [-r, r]` with `e ∈ [-1, 1]^3` preserves the
//! shared first-order slope across `add`, `sub`, `mul`, `div`, `square`, `sqrt`,
//! `sin`, `cos`, `min`, and `max`, letting strict real-valued dominance
//! (`(b - a).hi < 0`) drop dominated neighbours across the box.

mod form;
mod nonlinear;

use super::context::{Ctx, fixed};
use super::gradient::Slopes;
use super::promise::Frames;
use super::range::{fixed_in, interval_ins, remainder_within_slot};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I};
use crate::tape::{FIRST, Op, SECOND, Tape};
use form::A;

thread_local! {
    static AFF_SLOTS: std::cell::Cell<Vec<A>> = const { std::cell::Cell::new(Vec::new()) };
}

/// Evaluate a jump-free tape with outward-rounded first-order affine forms.
pub(super) fn eval_interval_affine(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: Option<&mut [u8]>, s: &mut [I]) -> I {
    debug_assert!(tape.jumps.is_empty());
    let mut a = AFF_SLOTS.with(std::cell::Cell::take);
    if a.len() < tape.nslots {
        a.resize(tape.nslots, A::ANY);
    }
    let (mut slopes, mut frames) = (Slopes::of(tape, tape.nslots), Frames::default());
    affine_run(tape, ctx, b, s, &mut a, &mut slopes, &mut frames, choices);
    let out_slot = tape.out_slot();
    let out = interval::meet(s[out_slot], a[out_slot].bounds());
    if a.capacity() * std::mem::size_of::<A>() <= 2 << 20 {
        AFF_SLOTS.with(|scratch| scratch.set(a));
    }
    out
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn affine_run(tape: &Tape, ctx: &Ctx, b: [I; 3], s: &mut [I], a: &mut [A], slopes: &mut Option<Slopes>, frames: &mut Frames, choices: Option<&mut [u8]>) {
    match (slopes.is_some(), choices) {
        (false, None) => affine_run_inner::<false, false>(tape, ctx, b, s, a, slopes, frames, &mut []),
        (false, Some(ch)) => affine_run_inner::<false, true>(tape, ctx, b, s, a, slopes, frames, ch),
        (true, None) => affine_run_inner::<true, false>(tape, ctx, b, s, a, slopes, frames, &mut []),
        (true, Some(ch)) => affine_run_inner::<true, true>(tape, ctx, b, s, a, slopes, frames, ch),
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn affine_run_inner<const HAS_SLOPES: bool, const HAS_CHOICES: bool>(
    tape: &Tape,
    ctx: &Ctx,
    b: [I; 3],
    s: &mut [I],
    a: &mut [A],
    slopes: &mut Option<Slopes>,
    frames: &mut Frames,
    choices: &mut [u8],
) {
    let no_pspans = ctx.p_spans.is_empty();
    for (i, ins) in tape.code.iter().enumerate() {
        let o = ins.out as usize;
        let (mut v, mut af) = if let Op::Const(c) = ins.op {
            (I::point(c), A::constant(c))
        } else if (no_pspans && tape.fixed[i]) || (!no_pspans && fixed(tape, ctx, i)) {
            let fv = fixed_in(ins, ctx, s, i, HAS_CHOICES.then_some(&mut *choices));
            (I::point(fv), A::constant(fv))
        } else {
            match ins.op {
                Op::Const(c) => (I::point(c), A::constant(c)),
                Op::Var(Var::X) => (b[0], A::coord(b[0], 0)),
                Op::Var(Var::Y) => (b[1], A::coord(b[1], 1)),
                Op::Var(Var::Z) => (b[2], A::coord(b[2], 2)),
                Op::Var(Var::T) => {
                    let iv = ctx.t_span.map_or(I::point(ctx.t), |(lo, hi)| I::new(lo, hi));
                    (iv, A::from_interval(iv))
                }
                Op::Var(Var::Param(p)) => {
                    let iv = ctx.param(p);
                    (iv, A::from_interval(iv))
                }
                Op::Tag(_) | Op::Read | Op::Real => (s[ins.a as usize], a[ins.a as usize]),
                Op::Un(op) => {
                    let (ia, aa) = (s[ins.a as usize], a[ins.a as usize]);
                    let iv = interval::un(op, ia);
                    match op {
                        UnOp::Neg => (iv, aa.neg()),
                        UnOp::Square => (iv, aa.square(iv)),
                        UnOp::Sqrt => {
                            let af = aa.sqrt(ia, iv);
                            (interval::meet(iv, af.bounds()), af)
                        }
                        UnOp::Sin | UnOp::Cos => {
                            let af = aa.un_trig(op, ia, iv);
                            (interval::meet(iv, af.bounds()), af)
                        }
                        UnOp::Abs => {
                            let af = if ia.lo >= 0.0 {
                                aa
                            } else if ia.hi <= 0.0 {
                                aa.neg()
                            } else {
                                A::from_interval(iv)
                            };
                            (iv, af)
                        }
                        UnOp::Rad => (iv, aa.mul(A::from_interval(interval::RAD), iv)),
                        UnOp::Deg => (iv, aa.mul(A::from_interval(interval::DEG), iv)),
                        _ => (iv, A::from_interval(iv)),
                    }
                }
                Op::Bin(BinOp::Mul) if ins.a == ins.b => {
                    let (ia, aa) = (s[ins.a as usize], a[ins.a as usize]);
                    let iv = interval::un(UnOp::Square, ia);
                    (iv, aa.square(iv))
                }
                Op::Bin(op) => {
                    let (ia, ib) = (s[ins.a as usize], s[ins.b as usize]);
                    let (aa, ab) = (a[ins.a as usize], a[ins.b as usize]);
                    match op {
                        BinOp::Add => {
                            let iv = interval::add_o(ia, ib);
                            let af = aa.add(ab).checked_or(iv);
                            (interval::meet(iv, af.bounds()), af)
                        }
                        BinOp::Sub => {
                            let mut iv = interval::sub_o(ia, ib);
                            let af = aa.sub(ab).checked_or(iv);
                            iv = interval::meet(iv, af.bounds());
                            if ins.c != 0 {
                                iv = remainder_within_slot(ia, s[(ins.c - 1) as usize], iv);
                            }
                            (iv, af)
                        }
                        BinOp::Mul => {
                            let iv = interval::mul_o(ia, ib);
                            let af = aa.mul(ab, iv);
                            (interval::meet(iv, af.bounds()), af)
                        }
                        BinOp::Div => {
                            let iv = interval::div_o(ia, ib);
                            let af = aa.div(ab, iv);
                            (interval::meet(iv, af.bounds()), af)
                        }
                        BinOp::Min | BinOp::Max => {
                            let apart = if ia.is_finite() && ib.is_finite() && ins.c != 0 { Some((ins.c >> 2, (ins.c & 2) != 0)) } else { None };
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
                            let (iv, pc) = match (op, order) {
                                (BinOp::Min, 1.0) | (BinOp::Max, -1.0) => (ia, FIRST),
                                (BinOp::Min, -1.0) | (BinOp::Max, 1.0) => (ib, SECOND),
                                _ => interval::bin(op, ia, ib),
                            };
                            let (af, c) = A::minmax(op, aa, ab, iv, pc);
                            if HAS_CHOICES {
                                choices[i] = c;
                            }
                            let iv = match c {
                                FIRST => interval::meet(iv, ia),
                                SECOND => interval::meet(iv, ib),
                                _ => interval::meet(iv, af.bounds()),
                            };
                            (iv, af)
                        }
                        BinOp::Emax => {
                            let (iv, mut c) = interval::bin(BinOp::Emax, ia, ib);
                            let af = if c == FIRST {
                                aa.checked_or(iv)
                            } else if c == SECOND {
                                ab.checked_or(iv)
                            } else if aa.ok() && ab.ok() {
                                let d = ab.sub_bounds(aa);
                                if ib.hi <= 0.0 && d.hi < 0.0 {
                                    c = FIRST;
                                    aa
                                } else if ia.hi <= 0.0 && d.lo > 0.0 {
                                    c = SECOND;
                                    ab
                                } else {
                                    A::from_interval(iv)
                                }
                            } else {
                                A::from_interval(iv)
                            };
                            if HAS_CHOICES {
                                choices[i] = c;
                            }
                            let iv = match c {
                                FIRST => interval::meet(iv, ia),
                                SECOND => interval::meet(iv, ib),
                                _ => interval::meet(iv, af.bounds()),
                            };
                            (iv, af)
                        }
                        BinOp::Atan2 | BinOp::Pow => {
                            let iv = interval::bin(op, ia, ib).0;
                            (iv, A::from_interval(iv))
                        }
                    }
                }
                Op::Select => {
                    let (iv, c) = interval::select(s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
                    if HAS_CHOICES {
                        choices[i] = c;
                    }
                    let af = match c {
                        FIRST => a[ins.b as usize].checked_or(iv),
                        SECOND => a[ins.c as usize].checked_or(iv),
                        _ => a[ins.b as usize].hull(a[ins.c as usize], iv),
                    };
                    (interval::meet(iv, af.bounds()), af)
                }
                Op::Lipschitz => {
                    let iv = interval_ins(tape, ctx, i, &tape.code, s, b, None, Some(frames), true);
                    (iv, a[ins.a as usize])
                }
                _ => {
                    let ch = if HAS_CHOICES { Some(&mut *choices) } else { None };
                    let iv = interval_ins(tape, ctx, i, &tape.code, s, b, ch, Some(frames), true);
                    (iv, A::from_interval(iv))
                }
            }
        };
        if HAS_SLOPES && let Some(sl) = slopes {
            v = sl.tighten(tape, ctx, i, &tape.code, b, v, true);
            if matches!(ins.op, Op::Deriv(_)) || (!af.ok() && v.is_finite()) {
                af = A::from_interval(v);
            }
        }
        s[o] = v;
        a[o] = af;
    }
}

#[cfg(test)]
mod tests;
