use super::context::{Ctx, fixed, fixed_slot, fixed_value};
use super::corner::corner_reach_interval;
use super::fork::{Gap, PAIRED, same_branches};
use super::promise::{Checked, promise_valid_cached};
use super::range::{remainder_within_slot, unit_remainder_within};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I};
use crate::tape::{FIRST, Ins, Op, SECOND, Tape};

mod cache;
mod grad;
mod run;

pub use cache::{CubeEvalCache, GradTimeCache};
use run::{eval_every_run_in, grad_run_in};

/// The gradient bound is a Lipschitz constant there: |f(p) - f(q)| <= L |p - q|.
pub fn eval_interval_grad(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> interval::G {
    thread_local! {
        static GRAD_SLOTS: std::cell::Cell<Vec<interval::G>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut s = GRAD_SLOTS.with(std::cell::Cell::take);
    grad_run_in(tape, &tape.code, tape.nslots, false, ctx, b, None, &mut s);
    let out = s[tape.out_slot()];
    if s.capacity() * size_of::<interval::G>() <= 4 << 20 {
        GRAD_SLOTS.with(|scratch| scratch.set(s));
    }
    out
}

pub fn eval_interval_grad_every(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Vec<interval::G> {
    let mut s = Vec::new();
    grad_run_in(tape, &tape.ssa, tape.ssa.len(), true, ctx, b, None, &mut s);
    s
}

pub fn eval_interval_grad_every_in(tape: &Tape, ctx: &Ctx, b: [I; 3], out: &mut Vec<interval::G>) {
    grad_run_in(tape, &tape.ssa, tape.ssa.len(), true, ctx, b, None, out);
}

/// Evaluates only instructions marked live under `choices`, substituting picked branches.
/// Entries for live instructions soundly enclose the values and gradients of the tape
/// simplified by `choices`; they need not match bit-for-bit, because `simplify` can alias
/// operands (e.g. rewriting `x * min(x, 2)` into `square`), whereas live evaluation keeps
/// distinct SSA slots and evaluates general `mul`.
pub fn eval_interval_grad_live(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: &[u8], live: &[bool]) -> Vec<interval::G> {
    let mut s = Vec::new();
    grad_run_in(tape, &tape.ssa, tape.ssa.len(), true, ctx, b, Some((choices, live)), &mut s);
    s
}

pub fn eval_interval_grad_live_in(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: &[u8], live: &[bool], out: &mut Vec<interval::G>) {
    grad_run_in(tape, &tape.ssa, tape.ssa.len(), true, ctx, b, Some((choices, live)), out);
}

/// Bit for bit the gradient run's values. A tape with a derivative, or a promise
/// and a corner test (whose check can keep a corner bound a throttled fork then
/// reads), runs the gradient run itself.
pub fn eval_interval_every(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Vec<I> {
    let mut s = Vec::new();
    eval_every_run_in(tape, ctx, b, None, &mut s);
    s
}

pub fn eval_interval_every_in(tape: &Tape, ctx: &Ctx, b: [I; 3], out: &mut Vec<I>) {
    eval_every_run_in(tape, ctx, b, None, out);
}

/// Live-only counterpart of [`eval_interval_every`]: matches [`eval_interval_grad_live`]'s
/// values bit for bit on live instructions and soundly encloses the simplified tape's
/// values (subject to the same operand-aliasing caveat as [`eval_interval_grad_live`]).
pub fn eval_interval_every_live(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: &[u8], live: &[bool]) -> Vec<I> {
    let mut s = Vec::new();
    eval_every_run_in(tape, ctx, b, Some((choices, live)), &mut s);
    s
}

pub fn eval_interval_every_live_in(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: &[u8], live: &[bool], out: &mut Vec<I>) {
    eval_every_run_in(tape, ctx, b, Some((choices, live)), out);
}

#[derive(Clone, Copy)]
struct SavedG {
    o: u32,
    v: I,
    d: [I; 3],
    l: f64,
    s2: Option<f64>,
}

#[derive(Default)]
struct GradSave {
    s: Vec<SavedG>,
    m: Vec<(u32, [[I; 3]; 3])>,
    g: Vec<(u32, [Option<Gap>; PAIRED])>,
}

impl GradSave {
    fn clear(&mut self) {
        self.s.clear();
        self.m.clear();
        self.g.clear();
    }
}

struct GradPair<'a> {
    i: usize,
    r: usize,
    second: bool,
    flat: [bool; 3],
    seam: Option<I>,
    same: Option<super::seam::SameRef<'a>>,
}

struct Grad<'t, 'a> {
    tape: &'t Tape,
    code: &'t [Ins],
    ctx: &'a Ctx,
    b: [I; 3],
    s: &'a mut [interval::G],
    ssa_slots: bool,
    keep_every: bool,
    g: &'a mut Vec<[Option<Gap>; PAIRED]>,
    pairs: &'a mut Vec<GradPair<'t>>,
    save: &'a mut GradSave,
    tmp: interval::G,
    promises_ok: Checked,
    choices: Option<(&'a [u8], &'a [bool])>,
    live_only: Option<&'a [bool]>,
}

impl<'t, 'a> Grad<'t, 'a> {
    fn new(
        tape: &'t Tape,
        code: &'t [Ins],
        ctx: &'a Ctx,
        b: [I; 3],
        s: &'a mut [interval::G],
        g: &'a mut Vec<[Option<Gap>; PAIRED]>,
        pairs: &'a mut Vec<GradPair<'t>>,
        save: &'a mut GradSave,
    ) -> Self {
        let (ssa_slots, keep_every, choices, live_only) = (false, false, None, None);
        let (tmp, promises_ok) = (interval::G::unbounded(I::point(0.0)), Checked::default());
        Grad { tape, code, ctx, b, s, ssa_slots, keep_every, g, pairs, save, tmp, promises_ok, choices, live_only }
    }
}

/// The argument a decided min, max or select passes on.
#[inline(always)]
fn picked(ins: &Ins, pick: u8) -> Option<usize> {
    let a = match (ins.op, pick) {
        (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), FIRST) => ins.a,
        (Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax), SECOND) => ins.b,
        (Op::Lipschitz, FIRST) => ins.a,
        (Op::Select, FIRST) => ins.b,
        (Op::Select, SECOND) => ins.c,
        _ => return None,
    };
    Some(a as usize)
}

/// Slot `o` takes picked slot `a`: a select's branch whole; a min's or max's value,
/// slopes and (finite where it was NaN) Lipschitz bound.
#[inline(always)]
fn put_picked(s: &mut [interval::G], select: bool, a: usize, o: usize) {
    if !select {
        let sa = &s[a];
        let l = interval::lipschitz(sa);
        let (v, d, l) = (sa.v, sa.d, if l.is_nan() { f64::INFINITY } else { l });
        interval::g_set_plain(&mut s[o], v, d, l);
    } else if a != o {
        let (src, dst) = if a < o {
            let (lo, hi) = s.split_at_mut(o);
            (&lo[a], &mut hi[0])
        } else {
            let (lo, hi) = s.split_at_mut(a);
            (&hi[0], &mut lo[o])
        };
        interval::g_copy(src, dst);
    }
}

/// Instruction `i` into its slot, in place where every slot it reads lies below its
/// own (no corner test or slot remainder reads above), else through `tmp`.
#[inline(always)]
fn grad_slot<const NO_PSPANS: bool>(tape: &Tape, ctx: &Ctx, i: usize, code: &[Ins], s: &mut [interval::G], b: [I; 3], promises_ok: &mut Checked, tmp: &mut interval::G) {
    let ins = &code[i];
    let o = ins.out as usize;
    let (args, na) = ins.args();
    if args[..na].iter().all(|&a| (a as usize) < o) && !matches!(ins.op, Op::CornerReach(..)) && !(matches!(ins.op, Op::Bin(BinOp::Sub)) && ins.c != 0) {
        let (below, rest) = s.split_at_mut(o);
        grad_ins_into_fast::<true, NO_PSPANS>(tape, ctx, i, code, below, b, true, promises_ok, &mut rest[0]);
    } else {
        grad_ins_into_fast::<true, NO_PSPANS>(tape, ctx, i, code, s, b, true, promises_ok, tmp);
        interval::g_copy(tmp, &mut s[o]);
    }
}

#[inline(always)]
fn grad_ins_into<const OPPOSITES: bool>(
    tape: &Tape,
    ctx: &Ctx,
    i: usize,
    code: &[Ins],
    s: &[interval::G],
    b: [I; 3],
    slots: bool,
    promises_ok: &mut Checked,
    out: &mut interval::G,
) {
    grad_ins_into_fast::<OPPOSITES, false>(tape, ctx, i, code, s, b, slots, promises_ok, out);
}

#[inline(always)]
fn grad_ins_into_fast<const OPPOSITES: bool, const NO_PSPANS: bool>(
    tape: &Tape,
    ctx: &Ctx,
    i: usize,
    code: &[Ins],
    s: &[interval::G],
    b: [I; 3],
    slots: bool,
    promises_ok: &mut Checked,
    out: &mut interval::G,
) {
    let ins = &code[i];
    if let Op::Const(v) = ins.op {
        interval::g_set_const_range(out, I::point(v));
        return;
    }
    if (NO_PSPANS && tape.fixed[i]) || (!NO_PSPANS && fixed(tape, ctx, i)) {
        interval::g_set_const_range(out, I::point(fixed_value(ins, |k| fixed_slot(s[k as usize].v), ctx)));
        return;
    }
    match ins.op {
        Op::Const(v) => interval::g_set_const_range(out, I::point(v)),
        Op::Var(Var::X) => interval::g_set_plain(out, b[0], [I::point(1.0), I::point(0.0), I::point(0.0)], 1.0),
        Op::Var(Var::Y) => interval::g_set_plain(out, b[1], [I::point(0.0), I::point(1.0), I::point(0.0)], 1.0),
        Op::Var(Var::Z) => interval::g_set_plain(out, b[2], [I::point(0.0), I::point(0.0), I::point(1.0)], 1.0),
        Op::Var(Var::T) => interval::g_set_plain(out, ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b)), [I::point(0.0); 3], 0.0),
        Op::Var(Var::Param(p)) => interval::g_set_const_range(out, ctx.param(p)),
        Op::Un(op) => interval::g_un_into(op, &s[ins.a as usize], out),
        // A value times itself is its square: a sum of products a a is a sum of squares,
        // whose root's slope is bounded (G::s2, G::m).
        Op::Bin(BinOp::Mul) if ins.a == ins.b => interval::g_un_into(UnOp::Square, &s[ins.a as usize], out),
        Op::Bin(op) => {
            interval::g_bin_into(op, &s[ins.a as usize], &s[ins.b as usize], out);
            if OPPOSITES && !tape.opposites.is_empty() && matches!(op, BinOp::Min | BinOp::Max) {
                let (av, bv) = (s[ins.a as usize].v, s[ins.b as usize].v);
                let undecided = match op {
                    BinOp::Min => !(av.hi < bv.lo || bv.hi < av.lo),
                    BinOp::Max => !(av.lo > bv.hi || bv.lo > av.hi),
                    _ => false,
                };
                if undecided && let Some(opp) = tape.opposite(i) {
                    out.v = opp.tighten(ctx, av, bv, out.v);
                }
            }
            if op == BinOp::Sub {
                if slots {
                    if ins.c != 0 {
                        out.v = remainder_within_slot(s[ins.a as usize].v, s[(ins.c - 1) as usize].v, out.v);
                    } else if !tape.unit_remainders.is_empty() {
                        out.v = unit_remainder_within(tape, i, s[ins.a as usize].v, out.v);
                    }
                } else if tape.remainder(i).is_some() {
                    let mul = &tape.ssa[ins.b as usize];
                    if matches!(mul.op, Op::Bin(BinOp::Mul)) {
                        let p_idx = if matches!(tape.ssa[mul.a as usize].op, Op::Un(UnOp::Floor)) { mul.b } else { mul.a };
                        let (a, p) = (s[ins.a as usize].v, s[p_idx as usize].v);
                        let (m, q) = (a.lo.abs().max(a.hi.abs()), p.lo.abs());
                        if p.lo == p.hi && q != 0.0 && m + q < 1e300 && m / q < 1e300 {
                            let e = (m + q) * 2f64.powi(-51) + f64::MIN_POSITIVE;
                            out.v = interval::meet(out.v, I::new((p.lo.min(0.0) - e).next_down(), (p.lo.max(0.0) + e).next_up()));
                        }
                    }
                } else if !tape.unit_remainders.is_empty() {
                    out.v = unit_remainder_within(tape, i, s[ins.a as usize].v, out.v);
                }
            }
        }
        Op::Select => interval::g_select_into(&s[ins.a as usize], &s[ins.b as usize], &s[ins.c as usize], same_branches(tape, i), out),
        Op::Tag(_) | Op::Read | Op::Real => interval::g_copy(&s[ins.a as usize], out),
        Op::Within(_) => interval::g_set_const_range(out, I::new(s[ins.a as usize].v.lo, s[ins.b as usize].v.hi)),
        // Trusted only where its field's, k's and frame's constants are real.
        Op::Lipschitz if !promise_valid_cached(tape, ctx, i, b, promises_ok) => interval::g_copy(&s[ins.a as usize], out),
        Op::Lipschitz => interval::g_lipschitz_into(&s[ins.a as usize], &s[ins.b as usize], &s[ins.c as usize], out),
        Op::Frame => interval::g_frame_into([&s[ins.a as usize], &s[ins.b as usize], &s[ins.c as usize]], out),
        Op::Grid(gi, m) => interval::g_grid_into(&tape.grids[gi as usize], m, [&s[ins.a as usize], &s[ins.b as usize], &s[ins.c as usize]], out),
        Op::CornerReach(fa, fb) => {
            let f = &code[tape.ssa[i].b as usize];
            let q = [s[f.a as usize].v, s[f.b as usize].v, s[f.c as usize].v];
            let v = corner_reach_interval(&tape.forms[fa as usize], &tape.forms[fb as usize], ctx, s[ins.a as usize].v, q, s[ins.c as usize].v);
            interval::g_set_plain(out, v, [I::ENTIRE; 3], f64::INFINITY);
        }
        Op::Deriv(k) => {
            interval::g_copy(&s[ins.a as usize], out);
            if k < 3 {
                out.v = interval::meet(out.v, s[ins.b as usize].d[k as usize]);
            }
        }
    }
}

fn grad_ins(tape: &Tape, ctx: &Ctx, i: usize, code: &[Ins], s: &[interval::G], b: [I; 3], slots: bool, promises_ok: &mut Checked) -> interval::G {
    let mut out = interval::G::constant(0.0);
    grad_ins_into::<true>(tape, ctx, i, code, s, b, slots, promises_ok, &mut out);
    out
}

thread_local! {
    static SLOPE_SLOTS: std::cell::Cell<Vec<interval::G>> = const { std::cell::Cell::new(Vec::new()) };
}

/// d/dx sqrt(u1^2 + u2^2 + ...) <= sqrt(sum (du_i/dx)^2) (Cauchy-Schwarz): a
/// distance's derivative stays in [-1, 1] where its formula is 0/0-like. These
/// bound the real value, never the f64 one: at (2.7e-162, 0) the squares underflow
/// and floats give 1.21. A tie's da/2 + db/2 rounds below 2^-1021: tie_slack.
pub(super) struct Slopes(pub(super) Vec<interval::G>, Checked);

impl Drop for Slopes {
    fn drop(&mut self) {
        if self.0.capacity() * size_of::<interval::G>() <= 4 << 20 {
            let v = std::mem::take(&mut self.0);
            let _ = SLOPE_SLOTS.try_with(|c| c.set(v));
        }
    }
}

impl Slopes {
    pub(super) fn of(tape: &Tape, n: usize) -> Option<Slopes> {
        (!tape.slopes.is_empty()).then(|| {
            let mut v = SLOPE_SLOTS.try_with(std::cell::Cell::take).unwrap_or_default();
            if v.len() < n {
                v.resize(n, interval::G::constant(0.0));
            }
            Slopes(v, Checked::default())
        })
    }

    pub(super) fn tighten(&mut self, tape: &Tape, ctx: &Ctx, i: usize, code: &[Ins], b: [I; 3], v: I, slots: bool) -> I {
        let ins = &code[i];
        let mut v = v;
        if let Op::Deriv(k) = ins.op
            && k < 3
        {
            v = interval::meet(v, self.0[ins.b as usize].d[k as usize]);
        }
        if tape.slopes[i] {
            let g = grad_ins(tape, ctx, i, code, &self.0, b, slots, &mut self.1);
            v = interval::meet(v, g.v);
            self.0[ins.out as usize] = interval::G { v, ..g };
        }
        v
    }
}
