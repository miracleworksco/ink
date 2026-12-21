//! A tape bounded over a box: by the kernel (`eval_interval`), or where its steps are plain
//! algebra by the FMA-rounded rules (`rounded`), to the same bounds and choices, faster.

#[cfg(target_arch = "x86_64")]
use super::rounded;
use ink::eval::{Ctx, eval_interval};
use ink::graph::{BinOp, UnOp, Var};
#[cfg(target_arch = "x86_64")]
use ink::interval;
use ink::interval::I;
#[cfg(target_arch = "x86_64")]
use ink::tape::{FIRST, SECOND};
use ink::tape::{Op, Tape};

/// True iff `tape` uses only plain algebraic ops with no jumps, corners, slopes, rotations,
/// or opposite-sign min/max pairs, so x86_64 FMA plain interval evaluation is bit-identical
/// to `ink::eval::eval_interval_plain_in`.
pub(super) fn is_fast_plain(tape: &Tape) -> bool {
    if !tape.jumps.is_empty()
        || !tape.forms.is_empty()
        || !tape.apart.is_empty()
        || !tape.remainders.is_empty()
        || !tape.grids.is_empty()
        || !tape.opaque.is_empty()
        || tape.slopes.iter().any(|&s| s)
    {
        return false;
    }
    let ssa = &tape.ssa;
    let peel_neg = |mut i: u32| -> bool {
        let mut neg = false;
        while let Op::Un(UnOp::Neg) = ssa[i as usize].op {
            neg = !neg;
            i = ssa[i as usize].a;
        }
        neg
    };
    for (i, ins) in ssa.iter().enumerate() {
        if tape.fixed[i] && !matches!(ins.op, Op::Const(_)) {
            return false;
        }
        match ins.op {
            Op::Const(_) | Op::Var(Var::X | Var::Y | Var::Z) | Op::Tag(_) | Op::Real | Op::Within(_) => {}
            Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square) => {}
            Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Emax) => {}
            Op::Bin(BinOp::Min | BinOp::Max) => {
                if peel_neg(ins.a) != peel_neg(ins.b) {
                    return false;
                }
            }
            Op::Select => {}
            _ => return false,
        }
    }
    true
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "fma")]
unsafe fn eval_tape_plain_fma(tape: &Tape, bx: [I; 3], mut choices: Option<&mut [u8]>, slots: &mut Vec<I>) -> I {
    if slots.len() < tape.nslots {
        slots.resize(tape.nslots, I::point(0.0));
    }
    let s = &mut slots[..tape.nslots];
    for (i, ins) in tape.code.iter().enumerate() {
        let r = match ins.op {
            Op::Const(v) => I::point(v),
            Op::Var(Var::X) => bx[0],
            Op::Var(Var::Y) => bx[1],
            Op::Var(Var::Z) => bx[2],
            Op::Tag(_) | Op::Real => s[ins.a as usize],
            Op::Within(_) => I::new(s[ins.a as usize].lo, s[ins.b as usize].hi),
            Op::Un(UnOp::Neg) => rounded::neg(s[ins.a as usize]),
            Op::Un(UnOp::Abs) => rounded::abs(s[ins.a as usize]),
            Op::Un(UnOp::Sqrt) => rounded::sqrt(s[ins.a as usize]),
            Op::Un(UnOp::Square) => rounded::square(s[ins.a as usize]),
            Op::Bin(BinOp::Add) => rounded::add(s[ins.a as usize], s[ins.b as usize]),
            Op::Bin(BinOp::Sub) => rounded::sub(s[ins.a as usize], s[ins.b as usize]),
            Op::Bin(BinOp::Mul) if ins.a == ins.b => rounded::square(s[ins.a as usize]),
            Op::Bin(BinOp::Mul) => rounded::mul(s[ins.a as usize], s[ins.b as usize]),
            Op::Bin(BinOp::Div) => rounded::div(s[ins.a as usize], s[ins.b as usize]),
            Op::Bin(BinOp::Min) => {
                let (a, b) = (s[ins.a as usize], s[ins.b as usize]);
                if a.hi < b.lo {
                    if let Some(ch) = choices.as_deref_mut() {
                        ch[i] = FIRST;
                    }
                    a
                } else if b.hi < a.lo {
                    if let Some(ch) = choices.as_deref_mut() {
                        ch[i] = SECOND;
                    }
                    b
                } else {
                    I::new(a.lo.min(b.lo), a.hi.min(b.hi))
                }
            }
            Op::Bin(BinOp::Max) => {
                let (a, b) = (s[ins.a as usize], s[ins.b as usize]);
                if a.lo > b.hi {
                    if let Some(ch) = choices.as_deref_mut() {
                        ch[i] = FIRST;
                    }
                    a
                } else if b.lo > a.hi {
                    if let Some(ch) = choices.as_deref_mut() {
                        ch[i] = SECOND;
                    }
                    b
                } else {
                    I::new(a.lo.max(b.lo), a.hi.max(b.hi))
                }
            }
            Op::Bin(BinOp::Emax) => {
                let (r, c) = interval::bin(BinOp::Emax, s[ins.a as usize], s[ins.b as usize]);
                if let Some(ch) = choices.as_deref_mut() {
                    ch[i] = c;
                }
                r
            }
            Op::Select => {
                let (c, a, b) = (s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
                if c.hi < 0.0 {
                    if let Some(ch) = choices.as_deref_mut() {
                        ch[i] = FIRST;
                    }
                    a
                } else if c.lo >= 0.0 {
                    if let Some(ch) = choices.as_deref_mut() {
                        ch[i] = SECOND;
                    }
                    b
                } else {
                    I::new(a.lo.min(b.lo), a.hi.max(b.hi))
                }
            }
            _ => unreachable!(),
        };
        s[ins.out as usize] = r;
    }
    s[tape.out_slot()]
}

#[inline]
pub(super) fn eval_tape_plain(tape: &Tape, ctx: &Ctx, bx: [I; 3], choices: Option<&mut [u8]>) -> I {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("fma") {
            thread_local! {
                static SLOTS: std::cell::RefCell<Vec<I>> = const { std::cell::RefCell::new(Vec::new()) };
            }
            return SLOTS.with(|cell| {
                let (mut spare, mut lent) = (Vec::new(), cell.try_borrow_mut());
                let slots = lent.as_deref_mut().unwrap_or(&mut spare);
                // SAFETY: CPU support for `fma` was checked immediately above.
                let r = unsafe { eval_tape_plain_fma(tape, bx, choices, slots) };
                if slots.capacity() > 65_536 {
                    *slots = Vec::new();
                }
                r
            });
        }
    }
    eval_interval(tape, ctx, bx, choices)
}

#[cfg(test)]
#[test]
fn fast_plain_with_within_tag_real_matches_kernel() {
    use ink::graph::Graph;
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let z = g.var(Var::Z);
    let w = g.within(0.49, 0.51, 0.5, 42);
    let a = g.bin(BinOp::Mul, x, w);
    let b = g.bin(BinOp::Add, a, y);
    let tagged = g.tag("arm", b);
    let c = g.bin(BinOp::Min, tagged, z);
    let tape = Tape::new(&g, c);
    assert!(is_fast_plain(&tape));
    let ctx = Ctx::new(0.0, vec![]);
    for bx in [[I::new(-2.0, 2.0), I::new(-1.0, 1.0), I::new(5.0, 6.0)], [I::new(0.0, 1.0), I::new(0.0, 1.0), I::new(-3.0, 3.0)]] {
        let mut ch_fast = vec![ink::tape::BOTH; tape.len()];
        let mut ch_ref = vec![ink::tape::BOTH; tape.len()];
        let rf = eval_tape_plain(&tape, &ctx, bx, Some(&mut ch_fast));
        let rr = eval_interval(&tape, &ctx, bx, Some(&mut ch_ref));
        assert_eq!((rf.lo.to_bits(), rf.hi.to_bits()), (rr.lo.to_bits(), rr.hi.to_bits()));
        assert_eq!(ch_fast, ch_ref);
    }
}
