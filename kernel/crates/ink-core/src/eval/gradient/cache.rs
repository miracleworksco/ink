use super::run::{eval_every_run_in, grad_run_in};
use super::{Grad, GradPair, GradSave, grad_ins_into};
use crate::eval::context::Ctx;
use crate::eval::fork::{Gap, PAIRED, forked, may_fork};
use crate::eval::promise::Checked;
use crate::eval::range::{interval_ins, interval_ins_live};
use crate::graph::Var;
use crate::interval::{self, I};
use crate::tape::{Op, Tape};

/// Evaluates spatial-only instructions of `tape` once for a fixed box `b`, then re-evaluates
/// only time-dependent instructions (`Var::T` and any fork windows touching them) for each
/// time-slice `Ctx`. Produces sound gradient bounds identical to full `eval_interval_grad` while
/// skipping 90%+ of static spatial geometry work when bisecting periodic/phase-shifting bodies.
pub struct GradTimeCache<'a> {
    tape: &'a Tape,
    b: [I; 3],
    s: Vec<interval::G>,
    t_dep: Vec<bool>,
    t_indices: Vec<u32>,
    has_t_jumps: bool,
    first_t: usize,
    root_t_dep: bool,
    g: Vec<[Option<Gap>; PAIRED]>,
    pairs: Vec<GradPair<'a>>,
    save: GradSave,
}

fn tape_reads_t(tape: &Tape) -> bool {
    tape.ssa.iter().any(|ins| match ins.op {
        Op::Var(Var::T) => true,
        Op::CornerReach(fa, fb) => tape_reads_t(&tape.forms[fa as usize]) || tape_reads_t(&tape.forms[fb as usize]),
        _ => false,
    })
}

impl<'a> GradTimeCache<'a> {
    pub fn new(tape: &'a Tape, ctx0: &Ctx, b: [I; 3]) -> Self {
        let n = tape.ssa.len();
        let form_t: Vec<bool> = tape.forms.iter().map(|f| tape_reads_t(f)).collect();
        let mut t_dep = vec![false; n];
        for (i, ins) in tape.ssa.iter().enumerate() {
            let dep = match ins.op {
                Op::Var(Var::T) => true,
                Op::CornerReach(fa, fb) => {
                    let (args, na) = Tape::reads_of(&tape.ssa, ins);
                    form_t[fa as usize] || form_t[fb as usize] || args[..na].iter().any(|&a| t_dep[a as usize])
                }
                _ => {
                    let (args, na) = Tape::reads_of(&tape.ssa, ins);
                    args[..na].iter().any(|&a| t_dep[a as usize])
                }
            };
            t_dep[i] = dep;
        }
        // Any jump whose fork window [j..=rejoin(j)] touches a t-dependent op runs in the t-pass,
        // guaranteeing static forks are 100% independent of t and t-forks never clobber static slots.
        loop {
            let mut changed = false;
            for &j in &tape.jumps {
                let j = j as usize;
                let r = tape.rejoin(j);
                if r > j && r < n && (j..=r).any(|k| t_dep[k]) && (j..=r).any(|k| !t_dep[k]) {
                    t_dep[j..=r].fill(true);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let first_t = t_dep.iter().position(|&d| d).unwrap_or(n);
        let root_t_dep = n > 0 && t_dep[n - 1];
        let has_t_jumps = tape.jumps.iter().any(|&j| t_dep[j as usize]);
        let t_indices: Vec<u32> = if root_t_dep && !has_t_jumps { (first_t..n).filter(|&i| t_dep[i]).map(|i| i as u32).collect() } else { Vec::new() };
        let static_live: Vec<bool> = t_dep.iter().map(|&d| !d).collect();
        let mut s = vec![interval::G::constant(0.0); n];
        let mut g = Vec::new();
        let mut pairs = Vec::new();
        let mut save = GradSave::default();
        let mut run = Grad { ssa_slots: true, live_only: Some(&static_live), ..Grad::new(tape, &tape.ssa, ctx0, b, &mut s, &mut g, &mut pairs, &mut save) };
        forked(tape, &mut run, 0, n, None, &static_live);
        pairs.clear();
        Self { tape, b, s, t_dep, t_indices, has_t_jumps, first_t, root_t_dep, g, pairs, save }
    }

    pub fn eval(&mut self, ctx: &Ctx) -> interval::G {
        let n = self.tape.ssa.len();
        if !self.root_t_dep {
            return self.s[n - 1];
        }
        if !self.has_t_jumps {
            let mut promises_ok = Checked::default();
            for &idx in &self.t_indices {
                let i = idx as usize;
                let (below, rest) = self.s.split_at_mut(i);
                grad_ins_into::<true>(self.tape, ctx, i, &self.tape.ssa, below, self.b, false, &mut promises_ok, &mut rest[0]);
            }
            return self.s[n - 1];
        }
        self.pairs.clear();
        self.save.clear();
        let mut run =
            Grad { ssa_slots: true, live_only: Some(&self.t_dep), ..Grad::new(self.tape, &self.tape.ssa, ctx, self.b, &mut self.s, &mut self.g, &mut self.pairs, &mut self.save) };
        forked(self.tape, &mut run, self.first_t, n, None, &self.t_dep);
        self.s[n - 1]
    }
}

/// Reuses shared choice-independent SSA values and interval gradients across multiple
/// branch-choice evaluations (`own`, `falls`, `whole`) of the same tape over the same cube
/// box and center point. Bit-for-bit identical to running `eval_interval_grad_live_in` /
/// `eval_interval_every_live_in` separately.
#[derive(Default)]
pub struct CubeEvalCache {
    g: Vec<interval::G>,
    g_done: Vec<bool>,
    v: Vec<I>,
    v_done: Vec<bool>,
    dirty: Vec<bool>,
}

impl CubeEvalCache {
    pub fn reset(&mut self, n: usize) {
        if self.g.len() < n {
            self.g.resize(n, interval::G::constant(0.0));
        }
        self.g_done.clear();
        self.g_done.resize(n, false);
        if self.v.len() < n {
            self.v.resize(n, I::point(0.0));
        }
        self.v_done.clear();
        self.v_done.resize(n, false);
    }

    pub fn capacity(&self) -> usize {
        self.g.capacity()
    }

    pub fn eval_grad_into(&mut self, tape: &Tape, ctx: &Ctx, b: [I; 3], picked: Option<(&[u8], &[bool])>, out: &mut Vec<interval::G>) {
        let n = tape.ssa.len();
        if !tape.forms.is_empty() {
            grad_run_in(tape, &tape.ssa, n, true, ctx, b, picked, out);
            return;
        }
        if out.len() < n {
            out.resize(n, interval::G::constant(0.0));
        } else {
            out.truncate(n);
        }
        let mut promises_ok = Checked::default();
        let has_jumps = !tape.jumps.is_empty();
        let mut next_jump = 0usize;
        let mut straddled = false;
        match picked {
            None => {
                for i in 0..n {
                    if !self.g_done[i] {
                        grad_ins_into::<true>(tape, ctx, i, &tape.ssa, &out[..i], b, false, &mut promises_ok, &mut self.g[i]);
                        self.g_done[i] = true;
                    }
                    interval::g_copy(&self.g[i], &mut out[i]);
                    if has_jumps && tape.jumps.get(next_jump) == Some(&(i as u32)) {
                        next_jump += 1;
                        let ins = &tape.ssa[i];
                        if !matches!(ins.op, Op::Select) && may_fork(tape, ctx, i, out[ins.a as usize].v, out[ins.b as usize].v, out[i].v, true) {
                            straddled = true;
                            break;
                        }
                    }
                }
            }
            Some((ch, live)) => {
                self.dirty.clear();
                self.dirty.resize(n, false);
                for i in 0..n {
                    let is_jump = has_jumps && tape.jumps.get(next_jump) == Some(&(i as u32));
                    if is_jump {
                        next_jump += 1;
                    }
                    if !live[i] {
                        continue;
                    }
                    if let Some(a) = tape.pick(ch, i) {
                        self.dirty[i] = true;
                        let (below, rest) = out.split_at_mut(i);
                        interval::g_copy(&below[a as usize], &mut rest[0]);
                    } else {
                        let (args, na) = tape.ssa[i].args();
                        if args[..na].iter().any(|&a| self.dirty[a as usize]) || (!tape.opposites.is_empty() && tape.opposite(i).is_some()) {
                            self.dirty[i] = true;
                            let (below, rest) = out.split_at_mut(i);
                            grad_ins_into::<false>(tape, ctx, i, &tape.ssa, below, b, false, &mut promises_ok, &mut rest[0]);
                        } else {
                            if !self.g_done[i] {
                                grad_ins_into::<true>(tape, ctx, i, &tape.ssa, &out[..i], b, false, &mut promises_ok, &mut self.g[i]);
                                self.g_done[i] = true;
                            }
                            interval::g_copy(&self.g[i], &mut out[i]);
                        }
                        if is_jump {
                            let ins = &tape.ssa[i];
                            if !matches!(ins.op, Op::Select) && may_fork(tape, ctx, i, out[ins.a as usize].v, out[ins.b as usize].v, out[i].v, true) {
                                straddled = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
        if straddled {
            grad_run_in(tape, &tape.ssa, n, true, ctx, b, picked, out);
        }
    }

    pub fn eval_every_into(&mut self, tape: &Tape, ctx: &Ctx, b: [I; 3], picked: Option<(&[u8], &[bool])>, out: &mut Vec<I>) {
        let n = tape.ssa.len();
        if !tape.slopes.is_empty() || !tape.forms.is_empty() {
            eval_every_run_in(tape, ctx, b, picked, out);
            return;
        }
        if out.len() < n {
            out.resize(n, I::point(0.0));
        } else {
            out.truncate(n);
        }
        let has_jumps = !tape.jumps.is_empty();
        let mut next_jump = 0usize;
        let mut straddled = false;
        match picked {
            None => {
                for i in 0..n {
                    if !self.v_done[i] {
                        self.v[i] = interval_ins(tape, ctx, i, &tape.ssa, out, b, None, None, false);
                        self.v_done[i] = true;
                    }
                    out[i] = self.v[i];
                    if has_jumps && tape.jumps.get(next_jump) == Some(&(i as u32)) {
                        next_jump += 1;
                        let ins = &tape.ssa[i];
                        if !matches!(ins.op, Op::Select) && may_fork(tape, ctx, i, out[ins.a as usize], out[ins.b as usize], out[i], true) {
                            straddled = true;
                            break;
                        }
                    }
                }
            }
            Some((ch, live)) => {
                self.dirty.clear();
                self.dirty.resize(n, false);
                for i in 0..n {
                    let is_jump = has_jumps && tape.jumps.get(next_jump) == Some(&(i as u32));
                    if is_jump {
                        next_jump += 1;
                    }
                    if !live[i] {
                        continue;
                    }
                    if let Some(a) = tape.pick(ch, i) {
                        self.dirty[i] = true;
                        out[i] = out[a as usize];
                    } else {
                        let (args, na) = tape.ssa[i].args();
                        if args[..na].iter().any(|&a| self.dirty[a as usize]) || (!tape.opposites.is_empty() && tape.opposite(i).is_some()) {
                            self.dirty[i] = true;
                            out[i] = interval_ins_live(tape, ctx, i, &tape.ssa, out, b, false);
                        } else {
                            if !self.v_done[i] {
                                self.v[i] = interval_ins(tape, ctx, i, &tape.ssa, out, b, None, None, false);
                                self.v_done[i] = true;
                            }
                            out[i] = self.v[i];
                        }
                        if is_jump {
                            let ins = &tape.ssa[i];
                            if !matches!(ins.op, Op::Select) && may_fork(tape, ctx, i, out[ins.a as usize], out[ins.b as usize], out[i], true) {
                                straddled = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
        if straddled {
            eval_every_run_in(tape, ctx, b, picked, out);
        }
    }
}
