use super::context::Ctx;
use super::range::interval_ins;
use crate::graph::Var;
use crate::interval::{self, I, add_o, sub_o};
use crate::tape::{Op, Tape};

/// Promise values hold throughout forks: a promise reads its own plain bounds
/// for this region and its centre, whatever a fork's side.
#[derive(Default)]
pub(super) struct Frames {
    pub(super) widths: Vec<f64>,
    values: Option<PromiseMemo>,
    promises_ok: Checked,
}

/// What a pass over one `(tape, ctx)` has found of its promises.
#[derive(Default)]
pub(super) struct Checked {
    /// `all_non_leaping_real`.
    all_real: Option<bool>,
    /// Whether the context is the one the tape's promises were first asked in: what the tape keeps
    /// is this pass's.
    asked: Option<bool>,
    /// `promises_valid_everywhere`, in another context.
    everywhere: Option<Box<[bool]>>,
}

impl Drop for Frames {
    fn drop(&mut self) {
        if let Some(mut values) = self.values.take() {
            let bytes = (values.at.bounds.capacity() + values.over.bounds.capacity()) * size_of::<I>();
            if bytes <= 8 << 20 {
                values.at.read.fill(false);
                values.over.read.fill(false);
                values.walk.clear(); // a run a panic cut short leaves its walk
                let _ = PROMISE_MEMO.try_with(|scratch| scratch.set(values));
            }
        }
    }
}

#[derive(Default)]
struct PromiseMemo {
    over: PromiseValues,
    at: PromiseValues,
    walk: Vec<(u32, bool)>,
}

thread_local! {
    static PROMISE_MEMO: std::cell::Cell<PromiseMemo> = Default::default();
}

#[derive(Default)]
struct PromiseValues {
    bounds: Vec<I>,
    read: Vec<bool>,
}

impl PromiseValues {
    fn read(&mut self, tape: &Tape, ctx: &Ctx, b: [I; 3], root: u32, walk: &mut Vec<(u32, bool)>) -> I {
        let n = root as usize + 1;
        if self.bounds.len() < n {
            self.bounds.resize(n, I::point(0.0));
            self.read.resize(n, false);
        }
        if !self.read[root as usize] {
            walk.clear();
            walk.push((root, false));
            while let Some((j, operands_ready)) = walk.pop() {
                if self.read[j as usize] {
                    continue;
                }
                let ins = &tape.ssa[j as usize];
                if operands_ready {
                    self.bounds[j as usize] = cone_ins(tape, ctx, j, ins, &self.bounds, b);
                    self.read[j as usize] = true;
                } else {
                    let (args, k) = ins.args();
                    walk.push((j, true));
                    walk.extend(args[..k].iter().filter(|&&a| !self.read[a as usize]).map(|&a| (a, false)));
                }
            }
        }
        self.bounds[root as usize]
    }
}

/// (lipschitz k f) moves f by at most k times as far as its frame's coordinates,
/// so over the box f lies within k d of its value at the centre. Its formula's
/// bound can stay wide however small the box; this falls with it.
#[cold]
#[inline(never)]
pub(super) fn promised(tape: &Tape, ctx: &Ctx, i: usize, b: [I; 3], frames: &mut Frames) -> Option<I> {
    let centre = b.map(|x| I::point(x.mid()));
    if !centre.iter().all(|c| c.lo.is_finite()) {
        return None;
    }
    let values = frames.values.get_or_insert_with(|| PROMISE_MEMO.with(std::cell::Cell::take));
    let ins = tape.ssa[i];
    debug_assert!(matches!(ins.op, Op::Lipschitz), "a promise");
    let f = tape.ssa[ins.c as usize];
    let coords = [f.a, f.b, f.c];
    let k = values.over.read(tape, ctx, b, ins.b, &mut values.walk);
    if !(k.lo > 0.0 && promise_valid_cached(tape, ctx, i, b, &mut frames.promises_ok)) {
        return None;
    }
    let over = coords.map(|j| values.over.read(tape, ctx, b, j, &mut values.walk));
    // A point is its own centre: what is read at it is read over it, once.
    let PromiseMemo { over: all, at, walk } = values;
    let at = if (0..3).all(|j| [b[j].hi, centre[j].lo].iter().all(|x| x.to_bits() == b[j].lo.to_bits())) { all } else { at };
    let middle = coords.map(|j| at.read(tape, ctx, centre, j, walk));
    let d = interval::norm(std::array::from_fn(|j| interval::mag(sub_o(over[j], middle[j]))));
    let r = interval::mul_up(k.hi, d);
    let f = add_o(at.read(tape, ctx, centre, ins.a, walk), I::new(-r, r));
    f.is_finite().then_some(f)
}

fn cone_ins(tape: &Tape, ctx: &Ctx, j: u32, ins: &crate::tape::Ins, s: &[I], b: [I; 3]) -> I {
    match ins.op {
        Op::Lipschitz => s[ins.a as usize],
        _ => interval_ins(tape, ctx, j as usize, &tape.ssa, s, b, None, None, false),
    }
}

/// Fast check across a pass over one `(tape, ctx)`: when no promise cone contains a
/// dynamic op (`Select`, `Grid`, `Read`, `CornerReach`), every non-spatial value in
/// every non-leaping promise cone is verified once; if all are finite and defined,
/// every non-leaping promise in the tape holds. Else a promise that holds over every box
/// (`promises_valid_everywhere`) holds over this one. Neither answer reads the box, so the tape keeps
/// both for the first context that asks, and a pass both for its own.
pub(super) fn promise_valid_cached(tape: &Tape, ctx: &Ctx, i: usize, b: [I; 3], cache: &mut Checked) -> bool {
    if tape.promise_leaps(i) {
        return false;
    }
    if tape.promise_always_real(i) {
        return true;
    }
    let kept = *cache.asked.get_or_insert_with(|| tape.promises_asked(ctx).same(ctx));
    let all_real = || all_non_leaping_real(tape, ctx);
    if *cache.all_real.get_or_insert_with(|| if kept { tape.promises_all_real(all_real) } else { all_real() }) {
        return true;
    }
    let find = || promises_valid_everywhere(tape, ctx);
    let everywhere = if kept { tape.promises_everywhere(find) } else { cache.everywhere.get_or_insert_with(find) };
    everywhere[tape.promise_place(i)] || promise_valid(tape, ctx, i, b)
}

fn all_non_leaping_real(tape: &Tape, ctx: &Ctx) -> bool {
    let Some(check) = tape.promise_non_spatial_check() else {
        return false;
    };
    if check.is_empty() {
        return true;
    }
    let b = [I::point(0.0); 3];
    let (mut s, mut f) = take_slots(tape.ssa.len());
    let mut ok = true;
    for &j in check {
        let j = j as usize;
        let ins = tape.ssa[j];
        let v = cone_ins(tape, ctx, j as u32, &ins, &s, b);
        s[j] = v;
        let fl = real_flags(&ins, |k| s[k as usize], &f, v);
        f[j] = fl;
        if fl & UNREAL != 0 {
            ok = false;
            break;
        }
    }
    PROMISE_SLOTS.with(|c| c.set((s, f)));
    ok
}

/// Every bound that trusts a promise asks this.
pub fn promise_valid(tape: &Tape, ctx: &Ctx, i: usize, b: [I; 3]) -> bool {
    // k read at the frame's image bounds no slope along a way that leaves it.
    if tape.promise_leaps(i) {
        return false;
    }
    if tape.promise_always_real(i) {
        return true;
    }
    let p = tape.promise(i);
    let (mut s, mut f) = take_slots(tape.ssa.len());
    for (n, &j) in p.ins.iter().enumerate() {
        let ins = tape.ssa[j as usize];
        let j = j as usize;
        s[j] = I::point(0.0);
        if p.cond[n] || real_flags(&ins, |k| s[k as usize], &f, I::point(0.0)) & SPATIAL == 0 {
            s[j] = cone_ins(tape, ctx, j as u32, &ins, &s, b);
        }
        f[j] = real_flags(&ins, |k| s[k as usize], &f, s[j]);
    }
    let ins = tape.ssa[i];
    let holds = (f[ins.a as usize] | f[ins.b as usize] | f[ins.c as usize]) & UNREAL == 0;
    PROMISE_SLOTS.with(|c| c.set((s, f)));
    holds
}

/// `promise_valid` of each promise, in the tape's order, for every box at once: a select on a condition that reads
/// space is taken both ways. One pass for all of them: a routed cable's hundred share the ten thousand steps of its
/// motion, and asked one by one over each interval of it cost a hundred times the bound they serve.
/// Whether a value reads space is the same in each box, a value that does not is the same number in
/// each, and a box's select keeps one branch's flags or both: what holds here holds in every box.
fn promises_valid_everywhere(tape: &Tape, ctx: &Ctx) -> Box<[bool]> {
    let (mut s, mut f) = take_slots(tape.ssa.len());
    // No value bounded here reads it.
    let b = [I::point(0.0); 3];
    for &j in tape.promise_cones() {
        let ins = tape.ssa[j as usize];
        let j = j as usize;
        s[j] = I::point(0.0);
        let both = matches!(ins.op, Op::Select) && f[ins.a as usize] & SPATIAL != 0;
        let flags = |s: &[I], f: &[u8], v: I| if both { f[ins.a as usize] | f[ins.b as usize] | f[ins.c as usize] } else { real_flags(&ins, |k| s[k as usize], f, v) };
        if flags(&s, &f, I::point(0.0)) & SPATIAL == 0 {
            s[j] = cone_ins(tape, ctx, j as u32, &ins, &s, b);
        }
        f[j] = flags(&s, &f, s[j]);
    }
    let holds = tape.promise_places().map(|i| {
        let ins = tape.ssa[i];
        (f[ins.a as usize] | f[ins.b as usize] | f[ins.c as usize]) & UNREAL == 0
    });
    let holds = holds.collect();
    PROMISE_SLOTS.with(|c| c.set((s, f)));
    holds
}

thread_local! {
    static PROMISE_SLOTS: std::cell::Cell<(Vec<I>, Vec<u8>)> = const { std::cell::Cell::new((Vec::new(), Vec::new())) };
}

/// Taken out of the thread's scratch while in use: a nested call takes an empty
/// one.
fn take_slots(n: usize) -> (Vec<I>, Vec<u8>) {
    let (mut s, mut f) = PROMISE_SLOTS.with(std::cell::Cell::take);
    if s.len() < n {
        s.resize(n, I::point(0.0));
        f.resize(n, 0);
    }
    (s, f)
}

// `real_flags`: the value reads x, y or z; or, in space alone, it is not the
// real number it stands for.
const SPATIAL: u8 = 1;
const UNREAL: u8 = 2;

/// A promise holds for its constants as computed in real numbers: one infinite
/// or of an undefined case is not (a param at 1e200 made k = 1 + inf / inf).
fn real_flags(ins: &crate::tape::Ins, s: impl Fn(u32) -> I, f: &[u8], v: I) -> u8 {
    let (args, n) = ins.args();
    let of = |k: usize| f[args[k] as usize];
    let mut out = match ins.op {
        Op::Var(Var::X | Var::Y | Var::Z) => return SPATIAL,
        Op::Select => {
            let c = s(ins.a);
            of(0)
                | if c.hi < 0.0 {
                    of(1)
                } else if c.lo >= 0.0 {
                    of(2)
                } else {
                    of(1) | of(2)
                }
        }
        _ => (0..n).fold(0, |acc, k| acc | of(k)),
    };
    if out & SPATIAL == 0 {
        let arg = |k: usize| {
            let r = s(args[k]);
            [r.lo, r.hi]
        };
        let undefined = match ins.op {
            Op::Un(op) => crate::graph::undefined_un_over(op, arg(0)).is_some(),
            Op::Bin(op) => crate::graph::undefined_bin_over(op, arg(0), arg(1)).is_some(),
            _ => false,
        };
        if undefined || !v.is_finite() {
            out |= UNREAL;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{BinOp, Graph, UnOp};

    /// k = 1 + 1 / p where x < 0 and 2 elsewhere: at p = 0 the promise holds only over boxes right of
    /// x = 0. Found not to hold everywhere, it is still asked box by box; found to hold everywhere at
    /// p = 2, it is not taken to hold in another context.
    #[test]
    fn a_promise_found_to_hold_everywhere_is_one_that_holds_in_each_box() {
        let mut g = Graph::new();
        let (x, p) = (g.var(Var::X), g.var(Var::Param(0)));
        let (one, two) = (g.constant(1.0), g.constant(2.0));
        let over = g.bin(BinOp::Div, one, p);
        let steep = g.add(one, over);
        let k = g.select(x, steep, two);
        let lip = g.lipschitz(x, k);
        let tape = Tape::new(&g, lip);
        let i = tape.ssa.iter().position(|ins| matches!(ins.op, Op::Lipschitz)).expect("a promise");
        let boxes = [I::new(-2.0, -1.0), I::new(-1.0, 1.0), I::new(1.0, 2.0), I::point(0.0)].map(|x| [x, I::point(0.0), I::point(0.0)]);
        for (first, then) in [(2.0, 0.0), (0.0, 2.0)] {
            let tape = tape.clone();
            for (val, right_only) in [(first, first == 0.0), (then, then == 0.0), (first, first == 0.0)] {
                let ctx = Ctx::new(0.0, vec![val]);
                assert_eq!(promises_valid_everywhere(&tape, &ctx)[tape.promise_place(i)], !right_only);
                for b in boxes {
                    let direct = promise_valid(&tape, &ctx, i, b);
                    assert_eq!(direct, !right_only || b[0].lo >= 0.0, "p = {val} over {:?}", b[0]);
                    assert_eq!(promise_valid_cached(&tape, &ctx, i, b, &mut Checked::default()), direct, "p = {val} over {:?}", b[0]);
                }
            }
        }
    }

    #[test]
    fn cached_promise_validity_matches_direct_check() {
        let mut g = Graph::new();
        let p = g.var(Var::Param(0));
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let sx = g.un(UnOp::Square, x);
        let sy = g.un(UnOp::Square, y);
        let s = g.add(sx, sy);
        let d = g.un(UnOp::Sqrt, s);
        let one = g.constant(1.0);
        let r = g.bin(BinOp::Div, one, p);
        let f = g.sub(d, r);
        let lip = g.lipschitz(f, one);
        let tape = Tape::new(&g, lip);
        let lip_idx = tape.ssa.iter().position(|ins| matches!(ins.op, Op::Lipschitz)).expect("lipschitz");
        let b = [I::new(-1.0, 1.0), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
        for val in [2.0, 0.0, f64::INFINITY] {
            let ctx = Ctx::new(0.0, vec![val]);
            let mut cache = Checked::default();
            let cached_a = promise_valid_cached(&tape, &ctx, lip_idx, b, &mut cache);
            let cached_b = promise_valid_cached(&tape, &ctx, lip_idx, b, &mut cache);
            let direct = promise_valid(&tape, &ctx, lip_idx, b);
            assert_eq!(cached_a, direct, "val={val}");
            assert_eq!(cached_b, direct, "val={val}");
            assert_eq!(direct, val == 2.0, "val={val}");
        }
    }
}
