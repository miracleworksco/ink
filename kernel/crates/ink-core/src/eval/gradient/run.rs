use super::{Grad, GradPair, GradSave, grad_ins_into, grad_slot, picked, put_picked};
use crate::eval::context::{Ctx, fixed, fixed_slot, fixed_value};
use crate::eval::corner::corner_reach_interval;
use crate::eval::fork::{Fork, Gap, PAIRED, forked, forked_live, forked_skip, may_fork, unique_window_ins};
use crate::eval::promise::Checked;
use crate::eval::range::{interval_ins, interval_ins_live, remainder_within_slot, unit_remainder_within};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I};
use crate::tape::{Ins, Op, Tape};

pub(super) fn eval_every_run_in(tape: &Tape, ctx: &Ctx, b: [I; 3], picked: Option<(&[u8], &[bool])>, out: &mut Vec<I>) {
    let promise_and_corner = || {
        let has = |f: fn(&Op) -> bool| tape.ssa.iter().any(|ins| f(&ins.op));
        has(|op| matches!(op, Op::CornerReach(..))) && has(|op| matches!(op, Op::Lipschitz))
    };
    if !tape.slopes.is_empty() || (!tape.forms.is_empty() && promise_and_corner()) {
        let mut g = Vec::new();
        grad_run_in(tape, &tape.ssa, tape.ssa.len(), true, ctx, b, picked, &mut g);
        out.clear();
        out.extend(g.iter().map(|x| x.v));
        return;
    }
    let n = tape.ssa.len();
    if out.len() < n {
        out.resize(n, I::point(0.0));
    } else {
        out.truncate(n);
    }
    if tape.jumps.is_empty() {
        match picked {
            None => {
                for i in 0..n {
                    out[i] = interval_ins(tape, ctx, i, &tape.ssa, out, b, None, None, false);
                }
            }
            Some((ch, live)) => {
                for i in 0..n {
                    if !live[i] {
                        continue;
                    }
                    if let Some(a) = tape.pick(ch, i) {
                        out[i] = out[a as usize];
                    } else {
                        out[i] = interval_ins_live(tape, ctx, i, &tape.ssa, out, b, false);
                    }
                }
            }
        }
        return;
    }
    let mut run = Values { tape, ctx, b, s: out, choices: picked };
    match picked {
        Some((_, live)) => forked(tape, &mut run, 0, n, None, live),
        None => forked_live(tape, &mut run, None),
    }
}

struct Values<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    b: [I; 3],
    s: &'a mut [I],
    choices: Option<(&'a [u8], &'a [bool])>,
}

impl Fork for Values<'_> {
    type Out = I;
    type Args = (I, I);
    type Keep = Vec<(usize, I)>;

    fn step(&mut self, i: usize, _: Option<&mut [u8]>, _: Option<(&[u8], &[bool])>) -> I {
        if let Some((ch, live)) = self.choices {
            if !live[i] {
                return I::point(0.0);
            }
            if let Some(a) = self.tape.pick(ch, i) {
                let v = self.s[a as usize];
                self.s[self.tape.ssa[i].out as usize] = v;
                return v;
            }
        }
        let ins = &self.tape.ssa[i];
        let v = if self.choices.is_some() {
            interval_ins_live(self.tape, self.ctx, i, &self.tape.ssa, self.s, self.b, false)
        } else {
            interval_ins(self.tape, self.ctx, i, &self.tape.ssa, self.s, self.b, None, None, false)
        };
        self.s[ins.out as usize] = v;
        v
    }
    fn args(&self, i: usize) -> Self::Args {
        let ins = &self.tape.ssa[i];
        (self.s[ins.a as usize], self.s[ins.b as usize])
    }
    fn bounds(args: &Self::Args) -> (I, I) {
        *args
    }
    fn ctx(&self) -> &Ctx {
        self.ctx
    }
    /// The SSA form is this run's code: every value is kept.
    #[allow(clippy::misnamed_getters)]
    fn code(&self) -> &[Ins] {
        &self.tape.ssa
    }
    fn value(&self, k: u32) -> I {
        self.s[k as usize]
    }
    fn side(&mut self, i: usize, _: &Self::Args, _: usize, side: I) {
        self.s[self.tape.ssa[i].out as usize] = side;
    }
    fn out(&self, i: usize) -> I {
        self.s[self.tape.ssa[i].out as usize]
    }
    fn put(&mut self, i: usize, o: I) {
        self.s[self.tape.ssa[i].out as usize] = o;
    }
    fn save_window(&mut self, tape: &Tape, from: usize, to: usize) -> Self::Keep {
        let mut out = Vec::new();
        unique_window_ins(&self.tape.ssa, self.slot_count(tape), from, to, |k| out.push((k, self.out(k))));
        out
    }
    fn restore_window(&mut self, keep: Self::Keep) {
        for (k, o) in keep {
            self.put(k, o);
        }
    }
    fn join(&mut self, i: usize, a: I, b: I) {
        self.s[self.tape.ssa[i].out as usize] = interval::hull(a, b);
    }
    fn every_value(&self) -> bool {
        true
    }
    fn many(&self) -> bool {
        true
    }
}

/// Plain `I`-only pre-scan matching `grad_ins_into`'s `.v` bit-for-bit (no `apart`,
/// no dynamic `opposite_max_ch`, no `promised`). Used by `eval_interval_grad` on larger
/// tapes to prune dead branches before computing 232-byte `G` values and to detect
/// live straddled jumps in one cheap pass.
#[inline(never)]
fn plain_prescan<const NO_PSPANS: bool, const HAS_JUMPS: bool>(tape: &Tape, ctx: &Ctx, b: [I; 3], s: &mut [I], picks: &mut [u8], straddled: &mut Vec<usize>) {
    let code = &tape.code;
    let jumps = &tape.jumps;
    let mut next_jump = 0usize;
    let has_opp = !tape.opposites.is_empty();
    let has_ur = !tape.unit_remainders.is_empty();
    for (i, ins) in code.iter().enumerate() {
        let is_jump = HAS_JUMPS && jumps.get(next_jump) == Some(&(i as u32));
        if is_jump {
            next_jump += 1;
        }
        let is_fixed = if let Op::Const(_) = ins.op {
            false
        } else if NO_PSPANS {
            tape.fixed[i]
        } else {
            fixed(tape, ctx, i)
        };
        let (jy, jx) = if HAS_JUMPS && is_jump { (s[ins.a as usize], s[ins.b as usize]) } else { (I::point(0.0), I::point(0.0)) };
        let v = if let Op::Const(c) = ins.op {
            I::point(c)
        } else if is_fixed {
            I::point(fixed_value(ins, |k| fixed_slot(s[k as usize]), ctx))
        } else {
            match ins.op {
                Op::Const(c) => I::point(c),
                Op::Var(Var::X) => b[0],
                Op::Var(Var::Y) => b[1],
                Op::Var(Var::Z) => b[2],
                Op::Var(Var::T) => ctx.t_span.map_or(I::point(ctx.t), |(lo, hi)| I::new(lo, hi)),
                Op::Var(Var::Param(p)) => ctx.param(p),
                Op::Un(op) => interval::un(op, s[ins.a as usize]),
                Op::Bin(BinOp::Mul) if ins.a == ins.b => interval::un(UnOp::Square, s[ins.a as usize]),
                Op::Bin(op) => {
                    let (av, bv) = (s[ins.a as usize], s[ins.b as usize]);
                    let (mut v, c) = interval::bin(op, av, bv);
                    if matches!(op, BinOp::Min | BinOp::Max | BinOp::Emax) {
                        picks[i] = c;
                        if has_opp
                            && c == crate::tape::BOTH
                            && matches!(op, BinOp::Min | BinOp::Max)
                            && let Some(opp) = tape.opposite(i)
                        {
                            v = opp.tighten(ctx, av, bv, v);
                        }
                    } else if op == BinOp::Sub {
                        if ins.c != 0 {
                            v = remainder_within_slot(av, s[(ins.c - 1) as usize], v);
                        } else if has_ur {
                            v = unit_remainder_within(tape, i, av, v);
                        }
                    }
                    v
                }
                Op::Select => {
                    let (v, c) = interval::select(s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]);
                    picks[i] = c;
                    v
                }
                Op::Tag(_) | Op::Read | Op::Real | Op::Lipschitz | Op::Deriv(_) => s[ins.a as usize],
                Op::Within(_) => I::new(s[ins.a as usize].lo, s[ins.b as usize].hi),
                Op::Frame => I::point(0.0),
                Op::Grid(gi, m) => tape.grids[gi as usize].component_bound([s[ins.a as usize], s[ins.b as usize], s[ins.c as usize]], m),
                Op::CornerReach(fa, fb) => {
                    let f = &code[tape.ssa[i].b as usize];
                    let q = [s[f.a as usize], s[f.b as usize], s[f.c as usize]];
                    corner_reach_interval(&tape.forms[fa as usize], &tape.forms[fb as usize], ctx, s[ins.a as usize], q, s[ins.c as usize])
                }
            }
        };
        s[ins.out as usize] = v;
        if HAS_JUMPS && is_jump && !is_fixed && !matches!(ins.op, Op::Select) && may_fork(tape, ctx, i, jy, jx, v, true) {
            straddled.push(i);
        }
    }
}

#[inline(never)]
fn grad_run_live_in<const NO_PSPANS: bool>(tape: &Tape, code: &[Ins], ctx: &Ctx, b: [I; 3], picks: &[u8], live: &[bool], out: &mut [interval::G]) {
    let mut promises_ok = Checked::default();
    let mut tmp = interval::G::unbounded(I::point(0.0));
    for (i, ins) in code.iter().enumerate() {
        if !live[i] {
            continue;
        }
        let o = ins.out as usize;
        if let Some(a) = picked(ins, picks[i]) {
            put_picked(out, matches!(ins.op, Op::Select), a, o);
            continue;
        }
        grad_slot::<NO_PSPANS>(tape, ctx, i, code, out, b, &mut promises_ok, &mut tmp);
    }
}

/// Where the field is continuous across a jump's seam, its slope on any segment
/// is one side's or the other's, so the sides' joined bounds hold. Elsewhere its
/// partials are unbounded, except along axes the jump's arguments do not move.
pub(super) fn grad_run_in(tape: &Tape, code: &[Ins], nslots: usize, every: bool, ctx: &Ctx, b: [I; 3], choices: Option<(&[u8], &[bool])>, out: &mut Vec<interval::G>) {
    if out.len() < nslots {
        out.resize(nslots, interval::G::constant(0.0));
    } else {
        out.truncate(nslots);
    }
    if !every
        && choices.is_none()
        && tape.slopes.is_empty()
        && ((tape.jumps.is_empty() && code.len() >= 96) || (!tape.jumps.is_empty() && code.len() >= 32 && tape.forked_steps() > 2 * code.len() as u64))
    {
        thread_local! {
            static PRESCAN_SCRATCH: std::cell::Cell<(Vec<I>, Vec<u8>, Vec<usize>, Vec<bool>, Vec<u8>, Vec<bool>)> = const {
                std::cell::Cell::new((Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()))
            };
        }
        let (mut s_v, mut picks, mut straddled, mut live, mut safe_picks, mut live_exec) = PRESCAN_SCRATCH.with(std::cell::Cell::take);
        if s_v.len() < nslots {
            s_v.resize(nslots, I::point(0.0));
        }
        let n = code.len();
        picks.clear();
        picks.resize(n, crate::tape::BOTH);
        straddled.clear();
        let no_pspans = ctx.p_spans.is_empty();
        let has_jumps = !tape.jumps.is_empty();
        match (no_pspans, has_jumps) {
            (true, true) => plain_prescan::<true, true>(tape, ctx, b, &mut s_v, &mut picks, &mut straddled),
            (true, false) => plain_prescan::<true, false>(tape, ctx, b, &mut s_v, &mut picks, &mut straddled),
            (false, true) => plain_prescan::<false, true>(tape, ctx, b, &mut s_v, &mut picks, &mut straddled),
            (false, false) => plain_prescan::<false, false>(tape, ctx, b, &mut s_v, &mut picks, &mut straddled),
        }
        tape.live_into(&picks, &mut live);
        let any_live_jump = straddled.iter().any(|&j| {
            live[j] && {
                let r = tape.rejoin(j);
                r > j && r < n
            }
        });
        if !any_live_jump {
            if no_pspans {
                grad_run_live_in::<true>(tape, code, ctx, b, &picks, &live, out);
            } else {
                grad_run_live_in::<false>(tape, code, ctx, b, &picks, &live, out);
            }
        } else {
            safe_picks.clear();
            safe_picks.extend_from_slice(&picks);
            for &j in &straddled {
                if live[j] {
                    let r = tape.rejoin(j);
                    if r > j && r < n {
                        safe_picks[j..=r].fill(crate::tape::BOTH);
                    }
                }
            }
            tape.live_into(&safe_picks, &mut live_exec);
            with_grad_scratch(|g, save, pairs| forked_skip(tape, &mut Grad::new(tape, code, ctx, b, out, g, pairs, save), 0, n, None, &live, Some((&safe_picks, &live_exec))));
        }
        if s_v.capacity() <= 65536
            && picks.capacity() <= 65536
            && straddled.capacity() <= 4096
            && live.capacity() <= 65536
            && safe_picks.capacity() <= 65536
            && live_exec.capacity() <= 65536
        {
            PRESCAN_SCRATCH.with(|c| c.set((s_v, picks, straddled, live, safe_picks, live_exec)));
        }
        return;
    }
    if tape.jumps.is_empty() {
        let mut promises_ok = Checked::default();
        if let Some((ch, live)) = choices {
            debug_assert!(every);
            for i in 0..code.len() {
                if !live[i] {
                    continue;
                }
                if let Some(a) = tape.pick(ch, i) {
                    let (below, rest) = out.split_at_mut(i);
                    interval::g_copy(&below[a as usize], &mut rest[0]);
                } else {
                    let (below, rest) = out.split_at_mut(i);
                    grad_ins_into::<false>(tape, ctx, i, code, below, b, false, &mut promises_ok, &mut rest[0]);
                }
            }
        } else if every {
            for i in 0..code.len() {
                let (below, rest) = out.split_at_mut(i);
                grad_ins_into::<true>(tape, ctx, i, code, below, b, false, &mut promises_ok, &mut rest[0]);
            }
        } else {
            let mut tmp = interval::G::unbounded(I::point(0.0));
            let no_pspans = ctx.p_spans.is_empty();
            for i in 0..code.len() {
                if no_pspans {
                    grad_slot::<true>(tape, ctx, i, code, out, b, &mut promises_ok, &mut tmp);
                } else {
                    grad_slot::<false>(tape, ctx, i, code, out, b, &mut promises_ok, &mut tmp);
                }
            }
        }
        return;
    }
    with_grad_scratch(|g, save, pairs| {
        let mut run = Grad { ssa_slots: every, keep_every: every, choices, ..Grad::new(tape, code, ctx, b, out, g, pairs, save) };
        match choices {
            Some((_, live)) => forked(tape, &mut run, 0, code.len(), None, live),
            None => forked_live(tape, &mut run, None),
        }
    });
}

/// Runs `f` on this thread's fork scratch, kept for the next run unless it grew large.
fn with_grad_scratch<'t>(f: impl FnOnce(&mut Vec<[Option<Gap>; PAIRED]>, &mut GradSave, &mut Vec<GradPair<'t>>)) {
    thread_local! {
        static GRAD_SCRATCH: std::cell::Cell<(Vec<[Option<Gap>; PAIRED]>, GradSave)> = const {
            std::cell::Cell::new((Vec::new(), GradSave { s: Vec::new(), m: Vec::new(), g: Vec::new() }))
        };
    }
    let (mut g, mut save) = GRAD_SCRATCH.with(std::cell::Cell::take);
    g.clear();
    save.clear();
    f(&mut g, &mut save, &mut Vec::with_capacity(4));
    if g.capacity() <= 8192 && save.s.capacity() <= 8192 && save.m.capacity() <= 2048 && save.g.capacity() <= 8192 {
        GRAD_SCRATCH.with(|c| c.set((g, save)));
    }
}
