//! How the field goes with each instruction over a box, and the branch a sample's centre does
//! not follow.

use super::sets::{exp_threshold, less, ln_threshold, mix_of};
use crate::cells::cell_box;
use crate::eval::{Ctx, eval_interval};
use crate::tape::{BOTH, FIRST, Op, SECOND, Tape};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::I;
use ink_core::{V3, eval, interval, v3};

/// How the field goes with an instruction over a box.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Way {
    /// 1 where the field never falls as the instruction rises, the rest held; -1 where it never
    /// rises; 2 where it may do either; 0 where it does not read it.
    pub(super) dir: i8,
    /// Whether the field's sign reaches the instruction by terms `Read::set` takes apart exactly:
    /// through no sum of terms that vary, and no term it bounds whole.
    followed: bool,
    /// Whether it goes that way whatever the instruction's value: by no term's sign over the box,
    /// which the instruction's value taken another way might not keep.
    pub(super) plain: bool,
}

/// std's smooth union at instruction `i`: `m - c w^2`, `m` the minimum of two terms, `w` their
/// weight `max(0, 1 - |a - b| / k)` (or `1 - |a - b| / k` where the box keeps it from 0 to 1),
/// with `2 c <= k`. Its minimum, its two terms, and its weight's clamp. Such a blend never falls
/// as either term rises, whatever their values: where `a < b` its rate with `a` is
/// `1 - 2 c w / k`, with `b` it is `2 c w / k`, each from 0 to 1.
pub(super) fn blend_at(tape: &Tape, across: &[I], i: usize) -> Option<(usize, Option<usize>)> {
    let ssa = &tape.ssa;
    let through = |j: u32| {
        let mut j = j as usize;
        while let Op::Tag(_) | Op::Real | Op::Lipschitz = ssa[j].op {
            j = ssa[j].a as usize;
        }
        j
    };
    // A number fixed over the box: a constant, or a parameter's value.
    let fixed = |j: usize| (across[j].lo == across[j].hi).then_some(across[j].lo);
    let Op::Bin(BinOp::Sub) = ssa[i].op else { return None };
    let m = through(ssa[i].a);
    let Op::Bin(BinOp::Min) = ssa[m].op else { return None };
    let terms = [through(ssa[m].a), through(ssa[m].b)];
    // Its fillet: fixed numbers above 0 times one square.
    let (mut c, mut j) = (1.0, through(ssa[i].b));
    let w = loop {
        let (x, y) = (through(ssa[j].a), through(ssa[j].b));
        match ssa[j].op {
            Op::Bin(BinOp::Mul) if fixed(x).is_some() && x != y => (c, j) = (c * fixed(x)?, y),
            Op::Bin(BinOp::Mul) if fixed(y).is_some() && x != y => (c, j) = (c * fixed(y)?, x),
            Op::Bin(BinOp::Mul) if x == y => break x,
            Op::Un(UnOp::Square) => break x,
            _ => return None,
        }
    };
    let (clamp, t) = match ssa[w].op {
        Op::Bin(BinOp::Max) if fixed(through(ssa[w].b)) == Some(0.0) => (Some(w), through(ssa[w].a)),
        Op::Bin(BinOp::Max) if fixed(through(ssa[w].a)) == Some(0.0) => (Some(w), through(ssa[w].b)),
        _ if across[w].lo >= 0.0 && across[w].hi <= 1.0 => (None, w),
        _ => return None,
    };
    // The weight: 1 - |a - b| / k.
    let Op::Bin(BinOp::Sub) = ssa[t].op else { return None };
    let over = through(ssa[t].b);
    let (Some(1.0), Op::Bin(BinOp::Div)) = (fixed(through(ssa[t].a)), ssa[over].op) else { return None };
    let (apart, k) = (through(ssa[over].a), fixed(through(ssa[over].b))?);
    let Op::Un(UnOp::Abs) = ssa[apart].op else { return None };
    let less = through(ssa[apart].a);
    let same = if let Op::Bin(BinOp::Sub) = ssa[less].op {
        let of = [through(ssa[less].a), through(ssa[less].b)];
        of == terms || of == [terms[1], terms[0]]
    } else {
        // The graph folds a difference with literal zero to the other arm or its negation.
        let arm = if matches!(ssa[less].op, Op::Un(UnOp::Neg)) { through(ssa[less].a) } else { less };
        [(0, 1), (1, 0)].into_iter().any(|(a, b)| terms[a] == arm && matches!(ssa[terms[b]].op, Op::Const(0.0)))
    };
    (same && c > 0.0 && k > 0.0 && 2.0 * c <= k).then_some((m, clamp))
}

/// Does every path from this weight to the field pass through its blend?
/// This includes sharing of tags, the square, or a scaled copy of the square.
pub(super) fn private_weight(tape: &Tape, clamp: usize, blend: usize) -> bool {
    let mut outside = vec![false; tape.len()];
    outside[clamp] = true;
    for i in clamp + 1..tape.len() {
        if i != blend {
            let (args, n) = tape.ssa[i].args();
            outside[i] = args[..n].iter().any(|&j| outside[j as usize]);
        }
    }
    !outside[tape.len() - 1]
}

/// Whether instruction `j` is never under 0 by what it is, whatever its terms' values: a size, a
/// square, a root, a clamp at a number not under 0, and sums, products and choices of such. (A
/// term that is only not under 0 across a box, as a distance's offset along one axis may be,
/// is not: the field goes one way with it there by where the box lies, not by the term.)
fn never_under(tape: &Tape, across: &[I], j: usize, depth: u32) -> bool {
    let ins = tape.ssa[j];
    let (a, b) = (ins.a as usize, ins.b as usize);
    let of = |k: usize| depth > 0 && never_under(tape, across, k, depth - 1);
    let fixed = |k: usize| across[k].lo == across[k].hi && across[k].lo >= 0.0;
    match ins.op {
        _ if fixed(j) => true,
        Op::Tag(_) | Op::Real | Op::Lipschitz => of(a),
        Op::Un(UnOp::Abs | UnOp::Square | UnOp::Sqrt | UnOp::Exp) => true,
        Op::Bin(BinOp::Mul) if a == b => true,
        Op::Bin(BinOp::Max | BinOp::Emax) => of(a) || of(b),
        Op::Bin(BinOp::Min | BinOp::Add | BinOp::Mul) => of(a) && of(b),
        _ => false,
    }
}

/// Each instruction's way over a box whose bounds are `across`.
pub(super) fn ways(tape: &Tape, across: &[I]) -> Vec<Way> {
    const NONE: Way = Way { dir: 2, followed: false, plain: false };
    let n = tape.len();
    let mut ways = vec![Way { dir: 0, followed: false, plain: false }; n];
    ways[n - 1] = Way { dir: 1, followed: true, plain: true };
    let fixed = |j: u32| across[j as usize].lo == across[j as usize].hi;
    let sign = |j: u32| {
        let v = across[j as usize];
        i8::from(v.lo >= 0.0 && v.hi > 0.0) - i8::from(v.hi <= 0.0 && v.lo < 0.0)
    };
    // The terms with a choice under them: any other keeps its sign whatever a choice is taken as.
    let mut chooses = vec![false; n];
    for (j, ins) in tape.ssa.iter().enumerate() {
        let (args, k) = ins.args();
        chooses[j] = matches!(ins.op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select) || args[..k].iter().any(|&a| chooses[a as usize]);
    }
    let settled = |j: u32| fixed(j) || !chooses[j as usize];
    let mut ends = vec![false; n];
    for i in (0..n).rev() {
        let w = ways[i];
        if w.dir == 0 || ends[i] {
            continue;
        }
        let ins = tape.ssa[i];
        // By every way the field reads it: two that differ, either; followed, if by any.
        let mut give = |j: u32, to: Way| {
            let at = &mut ways[j as usize];
            *at = if at.dir == 0 { to } else { Way { dir: if at.dir == to.dir { to.dir } else { 2 }, followed: at.followed || to.followed, plain: at.plain && to.plain } };
        };
        let flip = |w: Way| Way { dir: if w.dir == 2 { 2 } else { -w.dir }, ..w };
        let either = Way { dir: 2, ..w };
        // Through a sum of terms that vary: it rises or falls with each, and is bounded whole.
        let summed = Way { followed: false, ..w };
        // By the sign of the instruction's rate with the argument: one no choice can change (a
        // fixed number's, a term's with no choice under it), or a term's over the box.
        let by = |s: i8, w: Way, fixed: bool| {
            let w = Way { plain: w.plain && fixed, ..w };
            match s {
                1 => w,
                -1 => flip(w),
                _ => Way { dir: 2, ..w },
            }
        };
        match ins.op {
            Op::Const(_) | Op::Var(_) => {}
            Op::Tag(_) | Op::Real | Op::Un(UnOp::Sqrt | UnOp::Exp | UnOp::Floor | UnOp::Rad | UnOp::Deg) => give(ins.a, w),
            // A logarithm rises with a term above 0; under 0 it is 0, above its values near 0.
            Op::Un(UnOp::Ln) => give(ins.a, if across[ins.a as usize].lo > 0.0 { Way { plain: false, ..w } } else { either }),
            Op::Lipschitz => {
                give(ins.a, w);
                give(ins.b, NONE);
                give(ins.c, NONE);
            }
            Op::Un(UnOp::Neg) => give(ins.a, flip(w)),
            // A size or a square rises with a term that is never under 0 by what it is.
            Op::Un(UnOp::Abs | UnOp::Square) => give(ins.a, by(i8::from(never_under(tape, across, ins.a as usize, 8)), w, false)),
            Op::Bin(BinOp::Mul) if ins.a == ins.b => give(ins.a, by(i8::from(never_under(tape, across, ins.a as usize, 8)), w, false)),
            Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) => {
                give(ins.a, w);
                give(ins.b, w);
            }
            // A blend goes with its terms as its minimum does, whatever its weight makes of them:
            // by its minimum, and no further by its weight, which it falls as rises (over the
            // box: an unclamped weight under 0 would not).
            Op::Bin(BinOp::Sub) if blend_at(tape, across, i).is_some() => {
                let (m, clamp) = blend_at(tape, across, i).expect("a blend");
                give(m as u32, summed);
                if let Some(c) = clamp {
                    give(c as u32, flip(Way { followed: false, plain: false, ..w }));
                    ends[c] = private_weight(tape, c, i);
                }
            }
            // A mix goes with both its terms, by a share no choice changes.
            Op::Bin(BinOp::Add) if mix_of(tape, across, i).is_some_and(|m| !chooses[m.1]) => {
                let (terms, _) = mix_of(tape, across, i).expect("a mix");
                terms.iter().for_each(|&t| give(t as u32, summed));
            }
            Op::Bin(BinOp::Add | BinOp::Sub) => {
                let turned = |w: Way| if matches!(ins.op, Op::Bin(BinOp::Sub)) { flip(w) } else { w };
                give(ins.a, if fixed(ins.b) { w } else { summed });
                give(ins.b, turned(if fixed(ins.a) { w } else { summed }));
            }
            Op::Bin(BinOp::Mul) => {
                give(ins.a, by(sign(ins.b), w, settled(ins.b)));
                give(ins.b, by(sign(ins.a), w, settled(ins.a)));
            }
            Op::Bin(BinOp::Div) => {
                give(ins.a, by(sign(ins.b), w, settled(ins.b)));
                give(ins.b, either);
            }
            // An angle rises with its first term right of the y axis only.
            Op::Bin(BinOp::Atan2) => {
                give(ins.a, if sign(ins.b) == 1 { Way { plain: false, ..w } } else { either });
                give(ins.b, either);
            }
            Op::Select => {
                give(ins.a, either);
                give(ins.b, w);
                give(ins.c, w);
            }
            _ => {
                let (args, k) = ins.args();
                args[..k].iter().for_each(|&j| give(j, NONE));
            }
        }
    }
    ways
}

/// Whether choice `i` can add material where it falls the other way than a point has it, by a
/// way the field's sign can be followed. A select can. A minimum, a maximum or an emax can
/// unless taking either of its terms for it only lowers the field whatever their values (a
/// maximum the field never falls with, a minimum it never rises with), which adds none to what
/// that term's own field holds. A choice the field neither rises nor falls with, read only
/// through terms bounded whole (a segment's clamp inside its distance's sum of squares,
/// anything under a sine, a power or a grid), is that term's own shape: no bound here is of it.
pub(super) fn adds(tape: &Tape, ways: &[Way], i: usize) -> bool {
    let w = ways[i];
    let choice = matches!(tape.ssa[i].op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select);
    choice
        && match (tape.ssa[i].op, w.dir) {
            (_, 0) => false,
            (_, 2) => w.followed,
            // The way holds over the box only: either term taken for it may leave it.
            _ if !w.plain => true,
            (Op::Bin(BinOp::Min), d) => d != -1,
            (Op::Bin(BinOp::Max | BinOp::Emax), d) => d != 1,
            _ => true,
        }
}

/// What tells a point of the branch a sample's centre does not follow, at the innermost choice
/// its box leaves open that can add material: instruction `of` below `level` (`below`) or above it (None: not known which),
/// and of a select its condition's side.
pub(super) struct Other {
    of: usize,
    level: f64,
    below: Option<bool>,
    when: Option<(usize, bool)>,
}

impl Other {
    pub(super) fn of(whole: &Tape, ctx: &Ctx, mid: V3, step: f64) -> Option<Other> {
        let n = whole.len();
        let (mut over, mut at) = (vec![BOTH; n], vec![BOTH; n]);
        eval_interval(whole, ctx, cell_box(mid, step), Some(&mut over));
        eval_interval(whole, ctx, mid.map(I::point), Some(&mut at));
        let across = eval::eval_interval_every(whole, ctx, cell_box(mid, step));
        Self::of_with_evals(whole, &over, &at, &across)
    }

    pub(super) fn of_with_evals(whole: &Tape, over: &[u8], at: &[u8], across: &[I]) -> Option<Other> {
        let n = whole.len();
        let ways = ways(whole, across);
        let fixed = |j: u32| Some(across[j as usize].lo).filter(|lo| *lo == across[j as usize].hi);
        let below = |j: u32| match ways[j as usize].dir {
            1 => Some(true),
            -1 => Some(false),
            _ => None,
        };
        // The centre's way down from the root, and the level there the root's 0 is.
        let (mut i, mut level, mut last) = (n - 1, I::point(0.0), None);
        loop {
            let ins = whole.ssa[i];
            // A branch is certified only past the far side of the rounding interval.
            let threshold = |j| if below(j) == Some(false) { level.hi } else { level.lo };
            (i, level) = match ins.op {
                Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) => {
                    let c = if over[i] == BOTH { at[i] } else { over[i] };
                    let (followed, other) = match c {
                        FIRST => (ins.a, ins.b),
                        SECOND => (ins.b, ins.a),
                        _ => break,
                    };
                    if over[i] == BOTH && adds(whole, &ways, i) {
                        last = Some(Other { of: other as usize, level: threshold(other), below: below(other), when: None });
                    }
                    (followed as usize, level)
                }
                Op::Select => {
                    let c = if over[i] == BOTH { at[i] } else { over[i] };
                    let (followed, other) = match c {
                        FIRST => (ins.b, ins.c),
                        SECOND => (ins.c, ins.b),
                        _ => break,
                    };
                    if over[i] == BOTH {
                        last = Some(Other { of: other as usize, level: threshold(other), below: below(other), when: Some((ins.a as usize, c == SECOND)) });
                    }
                    (followed as usize, level)
                }
                Op::Tag(_) | Op::Real | Op::Lipschitz => (ins.a as usize, level),
                Op::Un(UnOp::Neg) => (ins.a as usize, -level),
                Op::Un(UnOp::Sqrt) if level.lo > 0.0 => (ins.a as usize, interval::un(UnOp::Square, interval::widen(level, 1))),
                Op::Un(UnOp::Exp) if level.lo > 0.0 => (ins.a as usize, exp_threshold(level)),
                Op::Un(UnOp::Ln) if across[ins.a as usize].lo > 0.0 => (ins.a as usize, ln_threshold(level)),
                Op::Bin(BinOp::Add) if fixed(ins.b).is_some() => (ins.a as usize, less(level, I::point(fixed(ins.b)?))),
                Op::Bin(BinOp::Add) if fixed(ins.a).is_some() => (ins.b as usize, less(level, I::point(fixed(ins.a)?))),
                Op::Bin(BinOp::Sub) if fixed(ins.b).is_some() => (ins.a as usize, less(level, I::point(-fixed(ins.b)?))),
                Op::Bin(BinOp::Sub) if fixed(ins.a).is_some() => (ins.b as usize, -less(level, I::point(fixed(ins.a)?))),
                Op::Bin(BinOp::Mul | BinOp::Div) if fixed(ins.b).is_some_and(|k| k != 0.0) => {
                    let k = fixed(ins.b)?;
                    (
                        ins.a as usize,
                        if matches!(ins.op, Op::Bin(BinOp::Mul)) {
                            interval::div_o(interval::widen(level, 1), I::point(k))
                        } else {
                            interval::mul_o(interval::widen(level, 1), I::point(k))
                        },
                    )
                }
                Op::Bin(BinOp::Mul) if fixed(ins.a).is_some_and(|k| k != 0.0) => (ins.b as usize, interval::div_o(interval::widen(level, 1), I::point(fixed(ins.a)?))),
                Op::Bin(BinOp::Atan2) if fixed(ins.b).is_some_and(|c| c > 0.0) && interval::mag(level) < 1.5 => {
                    (ins.a as usize, interval::mul_o(I::point(fixed(ins.b)?), interval::un(UnOp::Tan, interval::widen(level, 4))))
                }
                _ => break,
            };
        }
        last
    }

    /// A point inside the branch within `reach` of `from`, however thin the branch: stepped down
    /// its own field (not the part's, which the nearer branch hides it in) to its face and half as
    /// far again, so that passing through it, each step back comes nearer than the last.
    pub(super) fn lands(&self, whole: &Tape, ctx: &Ctx, from: V3, reach: f64) -> Option<V3> {
        let sign = if self.below? { 1.0 } else { -1.0 };
        let mut x = from;
        for _ in 0..32 {
            let mut g = eval::eval_grads_at(whole, ctx, &[x], &[self.of])[0][0];
            g[0] -= self.level;
            let g = g.map(|v| sign * v);
            if g[0] < 0.0 {
                return Some(x);
            }
            let slope = v3::dot([g[1], g[2], g[3]], [g[1], g[2], g[3]]);
            x = v3::sub(x, v3::scale([g[1], g[2], g[3]], 1.5 * g[0] / slope));
            if !(v3::norm(v3::sub(x, from)) <= reach) {
                return None;
            }
        }
        None
    }

    /// Whether every point of the segment is material in the branch: by the field's bounds over its pieces.
    pub(super) fn holds(&self, whole: &Tape, ctx: &Ctx, a: V3, b: V3) -> bool {
        const PIECES: usize = 16;
        (0..PIECES).all(|k| {
            let at = |t: usize| -> V3 { std::array::from_fn(|x| a[x] + (b[x] - a[x]) * t as f64 / PIECES as f64) };
            let (p, q) = (at(k), at(k + 1));
            let over = eval::eval_interval_every(whole, ctx, std::array::from_fn(|x| I::new(p[x].min(q[x]), p[x].max(q[x]))));
            let side = |j: usize, level: f64, below: bool| if below { over[j].hi < level } else { over[j].lo > level };
            // In the branch, and material of the field: a term the centre's way passes may cut the branch.
            over[whole.len() - 1].hi < 0.0 && self.below.is_some_and(|below| side(self.of, self.level, below)) && self.when.is_none_or(|(c, below)| side(c, 0.0, below))
        })
    }
}
