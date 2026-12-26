//! Plain interval bounds: a tape run once over a box, every instruction's
//! enclosure in its slot.

mod clamped;
mod far;
mod ins;
#[cfg(test)]
mod tests;

use super::context::{Ctx, fixed};
use super::fork::{Fork, fork, may_fork, unique_window_ins};
use super::gradient::Slopes;
use super::promise::Frames;
use crate::graph::{BinOp, UnOp, Var, bin_f64, un_f64};
use crate::interval::{self, I};
use crate::tape::{Op, Tape};
pub use clamped::{eval_interval_clamped, eval_interval_clamped_ssa, eval_interval_clamped_while, eval_interval_rounded_while};
pub use far::{Rates, Rays, eval_interval_rounded_far};
use ins::interval_ins_nonfixed;
pub(super) use ins::{fixed_in, interval_ins, interval_ins_live, remainder_within_slot, unit_remainder_within};

/// `u² + v² + sum(rest leaves)` for each rotation on the tape, in rotation
/// order. Empty vec means no rotations. θ's bound must stay finite over the
/// box — else `cos(θ)` or `sin(θ)` is undefined and collapses to 0 under the
/// `defined` rule, and `(c·u + s·v)² + (c·v - s·u)²` would be 0 while `u² + v²`
/// is not; return I::ENTIRE for such a rotation so meet keeps the loose bound.
pub fn rotation_tights(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Vec<I> {
    if tape.rotations.is_empty() {
        return Vec::new();
    }
    let mut floats = Floats::new(tape, ctx, b);
    tape.rotations.iter().map(|rot| rotation_tight(tape, ctx, &mut floats, rot)).collect()
}

fn rotation_tight(tape: &Tape, ctx: &Ctx, floats: &mut Floats, rot: &crate::tape::Rotation) -> I {
    // A fixed cos/sin/θ (or a fixed x- or y-squared sum) takes its f64 value
    // under IR.md:456, so `cos² + sin²` differs from 1 by the trig's rounding
    // and the real-number identity `A + B = u² + v²` drops that error. Only
    // fire when all four are read as real-valued intervals.
    if fixed(tape, ctx, rot.cos as usize)
        || fixed(tape, ctx, rot.sin as usize)
        || fixed(tape, ctx, rot.theta as usize)
        || fixed(tape, ctx, rot.a as usize)
        || fixed(tape, ctx, rot.b as usize)
    {
        return I::ENTIRE;
    }
    let (theta, _) = floats.all(rot.theta as usize);
    let (u, _) = floats.all(rot.u as usize);
    let (v, _) = floats.all(rot.v as usize);
    if !(theta.is_finite() && u.is_finite() && v.is_finite()) {
        return I::ENTIRE;
    }
    let mut tight = interval::add_o(interval::un(UnOp::Square, u), interval::un(UnOp::Square, v));
    if !tight.is_finite() {
        return I::ENTIRE;
    }
    for &leaf in &*rot.rest {
        let (vl, _) = floats.all(leaf as usize);
        if !vl.is_finite() {
            return I::ENTIRE;
        }
        tight = interval::add_o(tight, vl);
        if !tight.is_finite() {
            return I::ENTIRE;
        }
    }
    tight
}

/// Intersect `v` with the rotation's tight bound where `i` sits at an Add
/// dominating a `cos/sin` pair's squared sum. Untwisted tapes pay one branch —
/// `rotations.is_empty()` hoists above `plain_run`'s hot loop.
#[inline(always)]
fn tighten_rotation(tape: &Tape, i: usize, v: I, rot_tight: &[I]) -> I {
    if rot_tight.is_empty() {
        return v;
    }
    match tape.rotations.binary_search_by_key(&(i as u32), |r| r.lca) {
        Ok(k) => interval::meet(v, rot_tight[k]),
        Err(_) => v,
    }
}

pub fn eval_interval(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: Option<&mut [u8]>) -> I {
    with_slots(&SLOTS, |slots| eval_interval_in(tape, ctx, b, choices, slots))
}

/// `f` on the slots kept in `kept` between calls, kept again unless past 1 MB.
#[inline(always)]
fn with_slots<R>(kept: &'static std::thread::LocalKey<std::cell::Cell<Vec<I>>>, f: impl FnOnce(&mut Vec<I>) -> R) -> R {
    let mut slots = kept.with(std::cell::Cell::take);
    let out = f(&mut slots);
    if slots.capacity() * size_of::<I>() <= 1 << 20 {
        kept.with(|scratch| scratch.set(slots));
    }
    out
}

/// Fast plain-first interval sign enclosure: runs cheap plain interval first, and if the
/// result straddles zero on a finite non-point affine-eligible box, tightens with first-order
/// affine arithmetic to break wrapping on rotated geometry.
pub fn eval_interval_sign(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> I {
    sign_from_plain(tape, ctx, b, None)
}

pub(crate) fn sign_from_plain(tape: &Tape, ctx: &Ctx, b: [I; 3], plain: Option<I>) -> I {
    thread_local! {
        static SLOTS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    }
    with_slots(&SLOTS, |slots| {
        let out = plain.unwrap_or_else(|| eval_interval_plain_in(tape, ctx, b, None, slots));
        if out.lo <= 0.0 && out.hi >= 0.0 && tape.affine_eligible() && b.iter().all(|i| i.is_finite()) && b.iter().any(|i| i.lo < i.hi) {
            if slots.len() < tape.nslots {
                slots.resize(tape.nslots, I::point(0.));
            }
            return interval::meet(out, super::affine::eval_interval_affine(tape, ctx, b, None, slots));
        }
        out
    })
}

thread_local! {
    static SLOTS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    static FLOATS_SCRATCH: std::cell::Cell<(Vec<I>, Vec<u8>, Vec<usize>)> = const { std::cell::Cell::new((Vec::new(), Vec::new(), Vec::new())) };
}

/// Each instruction's plain bound, made when first asked for: its float value's
/// at every point too, an overflow's infinity with it, where a scope's bound is
/// the real number's.
pub(super) struct Floats<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    b: [I; 3],
    v: Vec<I>,
    /// 0 until bounded, then whether it and all it is made of are finite.
    state: Vec<u8>,
    stack: Vec<usize>,
}

impl Drop for Floats<'_> {
    fn drop(&mut self) {
        if self.v.capacity() <= 65536 {
            let v = std::mem::take(&mut self.v);
            let state = std::mem::take(&mut self.state);
            let stack = std::mem::take(&mut self.stack);
            let _ = FLOATS_SCRATCH.try_with(|c| c.set((v, state, stack)));
        }
    }
}

impl<'a> Floats<'a> {
    const FINITE: u8 = 1;
    const INFINITE: u8 = 2;

    pub(super) fn new(tape: &'a Tape, ctx: &'a Ctx, b: [I; 3]) -> Floats<'a> {
        let (v, mut state, mut stack) = FLOATS_SCRATCH.try_with(std::cell::Cell::take).unwrap_or_default();
        state.clear();
        stack.clear();
        Floats { tape, ctx, b, v, state, stack }
    }

    /// `i`'s bound, and whether floats follow real numbers up to it: it and every
    /// value it is made of finite anywhere in the box. An instruction is bounded
    /// once, for 1 of `work`: None past it.
    pub(super) fn of(&mut self, i: usize, work: &mut usize) -> Option<(I, bool)> {
        let ssa = &self.tape.ssa;
        if self.state.get(i).is_some_and(|&state| state != 0) {
            return Some((self.v[i], self.state[i] == Self::FINITE));
        }
        *work = work.checked_sub(1)?;
        if self.state.is_empty() {
            if self.v.len() < ssa.len() {
                self.v.resize(ssa.len(), I::point(0.0));
            }
            self.state.resize(ssa.len(), 0);
        }
        // A stack, not recursion: a chain may be the tape's length deep.
        self.stack.clear();
        self.stack.push(i);
        while let Some(&j) = self.stack.last() {
            let (args, n) = ssa[j].args();
            if let Some(child) = args[..n].iter().map(|&a| a as usize).find(|&a| self.state[a] == 0) {
                *work = work.checked_sub(1)?;
                self.stack.push(child);
                continue;
            }
            let v = interval_ins(self.tape, self.ctx, j, ssa, &self.v, self.b, None, None, false);
            let finite = v.is_finite() && args[..n].iter().all(|&a| self.state[a as usize] == Self::FINITE);
            (self.v[j], self.state[j]) = (v, if finite { Self::FINITE } else { Self::INFINITE });
            self.stack.pop();
        }
        Some((self.v[i], self.state[i] == Self::FINITE))
    }

    /// Whatever the work.
    pub(super) fn all(&mut self, i: usize) -> (I, bool) {
        self.of(i, &mut { usize::MAX }).expect("more instructions than usize holds")
    }
}

/// Plain enclosure of the evaluated tape. An operation on singleton operands
/// uses the same rounding as a point evaluation; all other inputs keep their
/// full ranges, including implicit inputs of a nested field.
pub(super) fn evaluated_bound(tape: &Tape, ctx: &Ctx, b: [I; 3], values: &mut Vec<I>) -> I {
    values.clear();
    for (i, ins) in tape.ssa.iter().enumerate() {
        let point = |k: u32| values.get(k as usize).filter(|v| v.lo == v.hi).map(|v| v.lo);
        let v = match ins.op {
            // Every number the band stands for, and the representative a point evaluation reads.
            Op::Within(_) => Some(interval::hull(I::new(values[ins.a as usize].lo, values[ins.b as usize].hi), values[ins.c as usize])),
            Op::Un(op) => point(ins.a).map(|x| I::point(un_f64(op, x))),
            Op::Bin(op) => point(ins.a).zip(point(ins.b)).map(|(x, y)| I::point(bin_f64(op, x, y))),
            _ => None,
        };
        let v = v.unwrap_or_else(|| {
            let plain = interval_ins(tape, ctx, i, &tape.ssa, values, b, None, None, false);
            shared_product_sum(tape, values, i, plain)
        });
        values.push(v);
    }
    values[tape.ssa.len() - 1]
}

/// The rounding of each finite product xu is x(u + du) + e with
/// |du| <= eps |u| and |e| <= the least subnormal. Keep a common factor
/// across a sum so its sign can be bounded over many orders of magnitude.
fn shared_product_sum(tape: &Tape, values: &[I], i: usize, plain: I) -> I {
    let ins = tape.ssa[i];
    let Op::Bin(op @ (BinOp::Add | BinOp::Sub)) = ins.op else { return plain };
    let [a, b] = [ins.a, ins.b].map(|j| tape.ssa[j as usize]);
    if !matches!((a.op, b.op), (Op::Bin(BinOp::Mul), Op::Bin(BinOp::Mul))) || ![ins.a, ins.b].iter().all(|&j| values[j as usize].is_finite()) {
        return plain;
    }
    for (x, u) in [(a.a, a.b), (a.b, a.a)] {
        let v = if x == b.a {
            b.b
        } else if x == b.b {
            b.a
        } else {
            continue;
        };
        let (x, u, v) = (values[x as usize], values[u as usize], values[v as usize]);
        let err = interval::mul_up(f64::EPSILON, interval::add_up(interval::mag(u), interval::mag(v)));
        let k = interval::add_o(interval::bin(op, u, v).0, I::new(-err, err));
        let tiny = f64::from_bits(2);
        return interval::meet(plain, interval::add_o(interval::mul_o(x, k), I::new(-tiny, tiny)));
    }
    plain
}

/// Plain interval bounds of one tape in one scope, at a succession of boxes.
/// Replay the slot writes and choices that cannot read the box. Forked runs
/// can change even a space-independent value, so only the first pass is shared.
pub struct SpatialIntervals<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    slots: Vec<I>,
    choices: Vec<u8>,
    fixed: Vec<Option<I>>,
    replay: bool,
}

impl<'a> SpatialIntervals<'a> {
    pub fn new(tape: &'a Tape, ctx: &'a Ctx) -> Self {
        // The same motion or parameter bounds are costly at every point.
        // Constants alone seldom repay a second buffer.
        let varying = !ctx.p_spans.is_empty() || tape.code.iter().any(|ins| matches!(ins.op, Op::Var(Var::T)));
        let replay = varying && tape.slopes.is_empty() && tape.rotations.is_empty();
        Self { tape, ctx, slots: Vec::new(), choices: Vec::new(), fixed: Vec::new(), replay }
    }

    pub fn eval(&mut self, b: [I; 3]) -> I {
        let (tape, ctx) = (self.tape, self.ctx);
        if !self.replay {
            return eval_interval_in(tape, ctx, b, None, &mut self.slots);
        }
        let mut frames = Frames::default();
        let initial = self.fixed.is_empty();
        if initial {
            self.slots.resize(tape.nslots, I::point(0.0));
            self.choices.resize(tape.len(), crate::tape::BOTH);
            self.fixed.reserve(tape.len());
        }
        let mut jumps = tape.jumps.iter().copied().peekable();
        let mut fork = false;
        for (i, ins) in tape.code.iter().enumerate() {
            let jump = jumps.next_if_eq(&(i as u32)).is_some();
            if !initial && let Some(v) = self.fixed[i] {
                self.slots[ins.out as usize] = v;
                continue;
            }
            let v = interval_ins(tape, ctx, i, &tape.code, &self.slots, b, Some(&mut self.choices), Some(&mut frames), true);
            let straddles = jump && may_fork(tape, ctx, i, self.slots[ins.a as usize], self.slots[ins.b as usize], v, false);
            fork |= straddles;
            self.slots[ins.out as usize] = v;
            if initial {
                // Frames write widths too. A straddled jump must request
                // the ordinary evaluation on every pass, even if constant.
                let (args, n) = Tape::reads(&tape.ssa, i);
                let keep =
                    !straddles && !matches!(ins.op, Op::Var(Var::X | Var::Y | Var::Z) | Op::Frame | Op::Lipschitz) && args[..n].iter().all(|&j| self.fixed[j as usize].is_some());
                self.fixed.push(keep.then_some(v));
            }
        }
        if fork { eval_interval(tape, ctx, b, None) } else { self.slots[tape.out_slot()] }
    }
}

pub fn eval_interval_in(tape: &Tape, ctx: &Ctx, b: [I; 3], mut choices: Option<&mut [u8]>, s: &mut Vec<I>) -> I {
    if s.len() < tape.nslots {
        s.resize(tape.nslots, I::point(0.0));
    }
    if tape.affine_eligible()
        && b.iter().all(|i| i.is_finite())
        && b.iter().any(|i| i.lo < i.hi)
        && let Some(ch) = choices.as_deref_mut()
    {
        return super::affine::eval_interval_affine(tape, ctx, b, Some(ch), s);
    }
    eval_interval_plain_in(tape, ctx, b, choices, s)
}

/// Plain interval evaluation (without affine forms), recording branch choices if provided.
pub fn eval_interval_plain_in(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: Option<&mut [u8]>, s: &mut Vec<I>) -> I {
    plain_bounds(tape, ctx, b, choices, s).0
}

/// For a moving obstacle, first try the plain bound. Where it cannot
/// show a cell empty, use the bound from one run over the scope.
pub fn obstacle_bounds<'a>(tape: &'a Tape, ctx: &'a Ctx) -> impl Fn([I; 3]) -> I + 'a {
    let both = obstacle_ranges(tape, ctx);
    move |b| both(b).0
}

/// Keep the plain bound for the sign test, even when motion calls for a different enclosure.
pub(crate) fn obstacle_ranges<'a>(tape: &'a Tape, ctx: &'a Ctx) -> impl Fn([I; 3]) -> (I, I) + 'a {
    // A held field has no inputs left to differentiate. Scope::step
    // then runs interval_ins once, exactly the first pass of plain_bounds
    // before any forks, except for rotations and extra slot identities.
    let same = ctx.t_span.is_some()
        && tape.rotations.is_empty()
        && tape.apart.is_empty()
        && tape.remainders.is_empty()
        && tape.forms.is_empty()
        && tape.slopes.is_empty()
        && !tape.ssa.iter().any(|i| matches!(i.op, Op::Var(Var::T | Var::Param(_))));
    move |b| {
        if !same {
            let v = eval_interval(tape, ctx, b, None);
            return (if ctx.t_span.is_some() && !(v.lo > 0.) { super::eval_interval_scope_once(tape, ctx, b) } else { v }, v);
        }
        with_slots(&SLOTS, |s| {
            let (v, first) = plain_bounds(tape, ctx, b, None, s);
            (if v.lo > 0. { v } else { first }, v)
        })
    }
}

/// The ordinary bound and the one before following both sides of a jump.
fn plain_bounds(tape: &Tape, ctx: &Ctx, b: [I; 3], choices: Option<&mut [u8]>, s: &mut Vec<I>) -> (I, I) {
    thread_local! {
        static PLAIN_SCRATCH: std::cell::Cell<(Vec<u8>, Vec<usize>)> = const { std::cell::Cell::new((Vec::new(), Vec::new())) };
    }
    if s.len() < tape.nslots {
        s.resize(tape.nslots, I::point(0.0));
    }
    let n = tape.code.len();
    let (mut slopes, mut frames) = (Slopes::of(tape, tape.nslots), Frames::default());
    let rot_tight = rotation_tights(tape, ctx, b);
    if tape.jumps.is_empty() {
        match choices {
            Some(ch) => {
                plain_run(tape, ctx, b, 0, n, s, &mut slopes, &mut frames, Some(ch), &rot_tight);
                tape.abs.iter().for_each(|&i| ch[i as usize] = crate::tape::BOTH);
            }
            None => {
                let (mut own, straddled) = PLAIN_SCRATCH.with(std::cell::Cell::take);
                own.clear();
                own.resize(n, crate::tape::BOTH);
                plain_run(tape, ctx, b, 0, n, s, &mut slopes, &mut frames, Some(&mut own), &rot_tight);
                if own.capacity() <= 65536 {
                    PLAIN_SCRATCH.with(|c| c.set((own, straddled)));
                }
            }
        }
        let v = s[tape.out_slot()];
        return (v, v);
    }
    let (mut own, mut straddled) = PLAIN_SCRATCH.with(std::cell::Cell::take);
    straddled.clear();
    let caller_choices = choices.is_some();
    let ch: &mut [u8] = match choices {
        Some(c) => c,
        None => {
            own.clear();
            own.resize(n, crate::tape::BOTH);
            &mut own
        }
    };
    let mut save_v = Vec::new();
    let mut save_g = Vec::new();
    let mut i = 0;
    for &j in &tape.jumps {
        let j = j as usize;
        plain_run(tape, ctx, b, i, j, s, &mut slopes, &mut frames, Some(&mut *ch), &rot_tight);
        let mut run = Plain { tape, ctx, b, s, slopes: &mut slopes, frames: &mut frames, rot_tight: &rot_tight, save_v: &mut save_v, save_g: &mut save_g };
        let (y, x) = run.args(j);
        let v = run.step(j, Some(&mut *ch), None);
        if may_fork(tape, ctx, j, y, x, v, false) {
            straddled.push(j);
        }
        i = j + 1;
    }
    plain_run(tape, ctx, b, i, n, s, &mut slopes, &mut frames, Some(&mut *ch), &rot_tight);
    let first = s[tape.out_slot()];
    let out = if straddled.is_empty() {
        first
    } else {
        let live = tape.live(ch);
        if !straddled.iter().any(|&j| {
            live[j] && {
                let r = tape.rejoin(j);
                r > j && r < n
            }
        }) {
            first
        } else {
            let mask: &[bool] = if tape.forked_steps() <= 2 * n as u64 { &[] } else { &live };
            forked_now(tape, ctx, b, Some(ch), s, &mut slopes, &mut frames, mask, &rot_tight)
        }
    };
    if caller_choices {
        tape.abs.iter().for_each(|&i| ch[i as usize] = crate::tape::BOTH);
    }
    if own.capacity() <= 65536 && straddled.capacity() <= 4096 {
        PLAIN_SCRATCH.with(|c| c.set((own, straddled)));
    }
    (out, first)
}

#[allow(clippy::too_many_arguments)]
fn forked_now(
    tape: &Tape,
    ctx: &Ctx,
    b: [I; 3],
    mut choices: Option<&mut [u8]>,
    s: &mut Vec<I>,
    slopes: &mut Option<Slopes>,
    frames: &mut Frames,
    live: &[bool],
    rot_tight: &[I],
) -> I {
    thread_local! {
        static PLAIN_SAVE: std::cell::Cell<(Vec<(u32, I)>, Vec<(u32, interval::G)>)> = const { std::cell::Cell::new((Vec::new(), Vec::new())) };
    }
    let (mut save_v, mut save_g) = PLAIN_SAVE.with(std::cell::Cell::take);
    save_v.clear();
    save_g.clear();
    let (n, mut i) = (tape.code.len(), 0);
    for &j in &tape.jumps {
        let j = j as usize;
        if j >= i {
            plain_run(tape, ctx, b, i, j, s, slopes, frames, choices.as_deref_mut(), rot_tight);
            i = fork(tape, &mut Plain { tape, ctx, b, s, slopes, frames, rot_tight, save_v: &mut save_v, save_g: &mut save_g }, j, n, choices.as_deref_mut(), live);
        }
    }
    plain_run(tape, ctx, b, i, n, s, slopes, frames, choices, rot_tight);
    let out = s[tape.out_slot()];
    if save_v.capacity() <= 8192 && save_g.capacity() <= 2048 {
        PLAIN_SAVE.with(|c| c.set((save_v, save_g)));
    }
    out
}

/// Plain's step written out so the slots stay in registers, not reloaded
/// through the run's fields.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn plain_run(
    tape: &Tape,
    ctx: &Ctx,
    b: [I; 3],
    from: usize,
    to: usize,
    s: &mut [I],
    slopes: &mut Option<Slopes>,
    frames: &mut Frames,
    choices: Option<&mut [u8]>,
    rot_tight: &[I],
) {
    if slopes.is_none() && rot_tight.is_empty() {
        let no_pspans = ctx.p_spans.is_empty();
        match (choices, no_pspans) {
            (Some(ch), true) => plain_run_fast::<true, true>(tape, ctx, b, from, to, s, frames, ch),
            (Some(ch), false) => plain_run_fast::<true, false>(tape, ctx, b, from, to, s, frames, ch),
            (None, true) => plain_run_fast::<false, true>(tape, ctx, b, from, to, s, frames, &mut []),
            (None, false) => plain_run_fast::<false, false>(tape, ctx, b, from, to, s, frames, &mut []),
        }
        return;
    }
    let mut choices = choices;
    let mut rot_cur = if rot_tight.is_empty() { 0 } else { tape.rotations.partition_point(|r| (r.lca as usize) < from) };
    for (i, ins) in tape.code[from..to].iter().enumerate() {
        let i = from + i;
        let mut v = interval_ins(tape, ctx, i, &tape.code, s, b, choices.as_deref_mut(), Some(frames), true);
        if let Some(sl) = slopes {
            v = sl.tighten(tape, ctx, i, &tape.code, b, v, true);
        }
        if !rot_tight.is_empty() && rot_cur < tape.rotations.len() && tape.rotations[rot_cur].lca as usize == i {
            v = interval::meet(v, rot_tight[rot_cur]);
            rot_cur += 1;
        }
        s[ins.out as usize] = v;
    }
}

#[allow(clippy::too_many_arguments)]
fn plain_run_fast<const HAS_CHOICES: bool, const NO_PSPANS: bool>(tape: &Tape, ctx: &Ctx, b: [I; 3], from: usize, to: usize, s: &mut [I], frames: &mut Frames, ch: &mut [u8]) {
    let code = &tape.code;
    for (off, ins) in code[from..to].iter().enumerate() {
        let i = from + off;
        let v = if let Op::Const(c) = ins.op {
            I::point(c)
        } else if (NO_PSPANS && tape.fixed[i]) || (!NO_PSPANS && fixed(tape, ctx, i)) {
            I::point(fixed_in(ins, ctx, s, i, HAS_CHOICES.then_some(&mut *ch)))
        } else {
            let choices = if HAS_CHOICES { Some(&mut *ch) } else { None };
            interval_ins_nonfixed::<true>(tape, ctx, i, code, s, b, choices, Some(frames), true)
        };
        s[ins.out as usize] = v;
    }
}

struct Plain<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    b: [I; 3],
    s: &'a mut Vec<I>,
    slopes: &'a mut Option<Slopes>,
    frames: &'a mut Frames,
    rot_tight: &'a [I],
    save_v: &'a mut Vec<(u32, I)>,
    save_g: &'a mut Vec<(u32, interval::G)>,
}

impl Fork for Plain<'_> {
    type Out = (I, Option<interval::G>);
    type Args = (I, I);
    type Keep = (usize, usize);
    #[inline(always)]
    fn step(&mut self, i: usize, choices: Option<&mut [u8]>, _: Option<(&[u8], &[bool])>) -> I {
        let ins = &self.tape.code[i];
        let mut v = interval_ins(self.tape, self.ctx, i, &self.tape.code, self.s, self.b, choices, Some(self.frames), true);
        if let Some(sl) = self.slopes {
            v = sl.tighten(self.tape, self.ctx, i, &self.tape.code, self.b, v, true);
        }
        v = tighten_rotation(self.tape, i, v, self.rot_tight);
        self.s[ins.out as usize] = v;
        v
    }
    fn args(&self, i: usize) -> (I, I) {
        let ins = &self.tape.code[i];
        (self.s[ins.a as usize], self.s[ins.b as usize])
    }
    fn bounds(args: &(I, I)) -> (I, I) {
        *args
    }
    fn ctx(&self) -> &Ctx {
        self.ctx
    }
    fn code(&self) -> &[crate::tape::Ins] {
        &self.tape.code
    }
    fn value(&self, k: u32) -> I {
        self.s[k as usize]
    }
    fn side(&mut self, i: usize, _: &(I, I), _: usize, side: I) {
        let o = self.tape.code[i].out as usize;
        self.s[o] = side;
        if let Some(sl) = self.slopes {
            sl.0[o].v = interval::meet(sl.0[o].v, side);
        }
    }
    fn out(&self, i: usize) -> Self::Out {
        let o = self.tape.code[i].out as usize;
        (self.s[o], self.slopes.as_ref().map(|sl| sl.0[o]))
    }
    fn put(&mut self, i: usize, (v, g): Self::Out) {
        let o = self.tape.code[i].out as usize;
        self.s[o] = v;
        if let (Some(sl), Some(g)) = (&mut *self.slopes, g) {
            sl.0[o] = g;
        }
    }
    fn save_window(&mut self, tape: &Tape, from: usize, to: usize) -> Self::Keep {
        let mark = (self.save_v.len(), self.save_g.len());
        let code = &self.tape.code;
        let slot_count = self.slot_count(tape);
        let s_buf = &*self.s;
        let slopes = self.slopes.as_ref();
        let save_v = &mut *self.save_v;
        let save_g = &mut *self.save_g;
        unique_window_ins(code, slot_count, from, to, |k| {
            let o = code[k].out;
            save_v.push((o, s_buf[o as usize]));
            if let Some(sl) = slopes {
                save_g.push((o, sl.0[o as usize]));
            }
        });
        mark
    }
    fn restore_window(&mut self, (mv, mg): Self::Keep) {
        for &(o, v) in &self.save_v[mv..] {
            self.s[o as usize] = v;
        }
        if let Some(sl) = &mut *self.slopes {
            for &(o, g) in &self.save_g[mg..] {
                sl.0[o as usize] = g;
            }
        }
        self.save_v.truncate(mv);
        self.save_g.truncate(mg);
    }
    fn join(&mut self, i: usize, a: Self::Out, b: Self::Out) {
        let o = self.tape.code[i].out as usize;
        self.s[o] = interval::hull(a.0, b.0);
        if let (Some(sl), Some(ga), Some(gb)) = (&mut *self.slopes, a.1, b.1) {
            sl.0[o] = ga.hull(&gb);
        }
    }
}
