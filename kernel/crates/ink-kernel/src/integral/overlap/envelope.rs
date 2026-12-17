//! A field of chosen parts of a tape that is at most the tape throughout a box: under 0 wherever the tape is, so
//! what bounds its set from above bounds the tape's.

use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::I;
use ink_core::tape::{Ins, Op, Tape};

/// A field that is at most `tape`'s instruction `root` at every point of a box, built of the instructions `own`
/// gives alone; `None` where none is read off.
///
/// `own(i)` gives two instructions of `tape`, the first at most `i` throughout the box and the second at least
/// (`i` itself, twice, for one kept as it is). From those, `lower[i]` and `upper[i]` are such instructions for
/// each `i` that has them:
/// - `max(a, b)` is at least either's lower bound, so at least the greater, and one that is unknown is dropped;
///   it is at most the greater of both upper bounds. `min` likewise, the other way up.
/// - `emax(a, b)` (a `hypot` where both are over 0, else `max`) is at least `max` and rises with each: at least
///   the greater lower bound, at most the `emax` of the upper bounds.
/// - `-a` swaps the two, negated, and `|a|` is `max(a, -a)`. A tag, a promise or a real is its operand.
/// - `a + b` and `a - b` add and subtract the bounds, where `over` shows `a` and `b` finite throughout the box: a
///   lower bound is then never `inf` nor an upper one `-inf`, and no sum of them is `inf - inf`.
/// - An instruction that is not `own`, which `over` puts at or over 0, is at least that constant too (so at
///   least the greater of the two); one at or under 0 is at most it.
///
/// `over[i]` holds `i`'s every value in the box. `max` and `min` skip a `NaN`, so these hold only where no
/// instruction read is one: `over` is given only of a tape with none in the box, and the caller checks the field
/// returned for one.
pub(super) fn envelope(tape: &Tape, root: usize, over: Option<&[I]>, own: impl Fn(usize) -> Option<(u32, u32)>) -> Option<Tape> {
    let base = tape.ssa.len() as u32;
    let mut more: Vec<Ins> = Vec::new();
    let mut push = |op: Op, a: u32, b: u32| -> Option<u32> {
        let out = base + more.len() as u32;
        more.push(Ins { op, out, a, b, c: 0 });
        Some(out)
    };
    let finite = |j: usize| over.and_then(|o| o.get(j)).is_some_and(|v| v.is_finite());
    let mut env: Vec<(Option<u32>, Option<u32>)> = Vec::with_capacity(root + 1);
    for (i, ins) in tape.ssa[..=root].iter().enumerate() {
        if let Some((lower, upper)) = own(i) {
            env.push((Some(lower), Some(upper)));
            continue;
        }
        let (a, b) = (ins.a as usize, ins.b as usize);
        let mut bin = |op: BinOp, x: Option<u32>, y: Option<u32>| if x == y && matches!(op, BinOp::Max | BinOp::Min) { x } else { push(Op::Bin(op), x?, y?) };
        let (mut lower, mut upper) = match ins.op {
            Op::Tag(_) | Op::Real | Op::Lipschitz => env[a],
            Op::Un(UnOp::Neg) => (env[a].1.and_then(|x| push(Op::Un(UnOp::Neg), x, 0)), env[a].0.and_then(|x| push(Op::Un(UnOp::Neg), x, 0))),
            Op::Un(UnOp::Abs) => {
                let (lower, upper) = env[a];
                let (under, over) = (upper.and_then(|x| push(Op::Un(UnOp::Neg), x, 0)), lower.and_then(|x| push(Op::Un(UnOp::Neg), x, 0)));
                let mut max = |x: Option<u32>, y: Option<u32>| push(Op::Bin(BinOp::Max), x?, y?);
                (max(lower, under).or(lower).or(under), max(upper, over))
            }
            Op::Bin(op @ (BinOp::Max | BinOp::Emax)) => (bin(BinOp::Max, env[a].0, env[b].0).or(env[a].0).or(env[b].0), bin(op, env[a].1, env[b].1)),
            Op::Bin(BinOp::Min) => (bin(BinOp::Min, env[a].0, env[b].0), bin(BinOp::Min, env[a].1, env[b].1).or(env[a].1).or(env[b].1)),
            Op::Bin(BinOp::Add) if finite(a) && finite(b) => (bin(BinOp::Add, env[a].0, env[b].0), bin(BinOp::Add, env[a].1, env[b].1)),
            Op::Bin(BinOp::Sub) if finite(a) && finite(b) => (bin(BinOp::Sub, env[a].0, env[b].1), bin(BinOp::Sub, env[a].1, env[b].0)),
            _ => (None, None),
        };
        if let Some(v) = over.and_then(|o| o.get(i)) {
            if v.lo >= 0.0 {
                let c = push(Op::Const(v.lo), 0, 0);
                lower = lower.and_then(|l| push(Op::Bin(BinOp::Max), l, c?)).or(c);
            }
            if v.hi <= 0.0 {
                let c = push(Op::Const(v.hi), 0, 0);
                upper = upper.and_then(|u| push(Op::Bin(BinOp::Min), u, c?)).or(c);
            }
        }
        env.push((lower, upper));
    }
    let out = env[root].0? as usize;
    Some(tape.appended(&more).cone(out))
}
