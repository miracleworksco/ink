use super::{Grad, GradPair, SavedG, grad_ins_into, grad_slot, picked, put_picked};
use crate::eval::context::Ctx;
use crate::eval::fork::{Fork, Gap, PAIRED, unique_window_ins};
use crate::graph::{BinOp, UnOp};
use crate::interval::{self, I};
use crate::tape::{Ins, Op, Tape};

impl Grad<'_, '_> {
    fn gap(&self, ins: &Ins, k: usize) -> Option<Gap> {
        let (args, na) = ins.args();
        let g = |s: u32| self.g[s as usize][k];
        if args[..na].iter().all(|&s| g(s).is_none()) {
            return None;
        }
        let zero = I::point(0.0);
        let gap = |s: u32| g(s).unwrap_or(Gap::of(zero));
        let v = |s: u32| self.s[s as usize].v;
        let unknown = Gap::of(I::ENTIRE);
        let x = Gap::exact(ins, g).unwrap_or(match ins.op {
            Op::Bin(op @ (BinOp::Add | BinOp::Sub)) => Gap::sum(op, gap(ins.a), gap(ins.b)),
            Op::Un(UnOp::Neg) => Gap::sum(BinOp::Sub, Gap::of(zero), gap(ins.a)),
            Op::Bin(BinOp::Mul) if g(ins.b).is_none() && gap(ins.a).turns == 0 => Gap::of(interval::mul_o(gap(ins.a).v, v(ins.b))),
            Op::Bin(BinOp::Mul) if g(ins.a).is_none() && gap(ins.b).turns == 0 => Gap::of(interval::mul_o(v(ins.a), gap(ins.b).v)),
            Op::Bin(BinOp::Div) if g(ins.b).is_none() && gap(ins.a).turns == 0 => Gap::of(interval::bin(BinOp::Div, gap(ins.a).v, v(ins.b)).0),
            // floor(u + n) = floor(u) + n for a whole n.
            Op::Un(UnOp::Floor) => Grad::whole(gap(ins.a)).unwrap_or(unknown),
            // A promise's constants bound slopes, not the value.
            Op::Tag(_) | Op::Read | Op::Real | Op::Lipschitz if args[1..na].iter().all(|&s| g(s).is_none()) => gap(ins.a),
            _ => unknown,
        });
        (x != Gap::of(zero)).then_some(x)
    }

    fn whole(x: Gap) -> Option<Gap> {
        (x.turns == 0 && x.v.lo == x.v.hi && x.v.lo == x.v.lo.trunc()).then_some(x)
    }
}

impl Fork for Grad<'_, '_> {
    type Out = (interval::G, [Option<Gap>; PAIRED]);
    type Args = ((I, [I; 3]), (I, [I; 3]));
    type Keep = (usize, usize, usize);

    fn step(&mut self, i: usize, _: Option<&mut [u8]>, skip: Option<(&[u8], &[bool])>) -> I {
        if let Some(live) = self.live_only
            && !live[i]
        {
            return I::point(0.0);
        }
        if let Some((picks, live_exec)) = skip
            && !self.keep_every
            && self.choices.is_none()
        {
            if !live_exec[i] {
                return I::point(0.0);
            }
            let ins = &self.code[i];
            if let Some(a) = picked(ins, picks[i]) {
                let o = ins.out as usize;
                if !self.g.is_empty() {
                    let mut d = self.g[o];
                    for (k, p) in self.pairs.iter().enumerate().take(PAIRED) {
                        if p.second {
                            d[k] = self.g[a][k];
                        }
                    }
                    self.g[o] = d;
                }
                put_picked(self.s, matches!(ins.op, Op::Select), a, o);
                return self.s[o].v;
            }
        }
        if let Some((ch, live)) = self.choices {
            if !live[i] {
                return I::point(0.0);
            }
            if let Some(a) = self.tape.pick(ch, i) {
                let o = self.code[i].out as usize;
                if !self.g.is_empty() {
                    let mut d = self.g[o];
                    for (k, p) in self.pairs.iter().enumerate().take(PAIRED) {
                        if p.second {
                            d[k] = self.g[a as usize][k];
                        }
                    }
                    self.g[o] = d;
                }
                let a = a as usize;
                if a != o {
                    let (below, rest) = self.s.split_at_mut(o);
                    interval::g_copy(&below[a], &mut rest[0]);
                }
                return self.s[o].v;
            }
        }
        let ins = &self.code[i];
        let o = ins.out as usize;
        // From its arguments' differences, before the output's slot (maybe one's) is
        // written.
        if !self.g.is_empty() {
            let mut d = self.g[o];
            for (k, p) in self.pairs.iter().enumerate().take(PAIRED) {
                if p.second {
                    d[k] = self.gap(ins, k);
                }
            }
            self.g[o] = d;
        }
        if self.ssa_slots {
            let (below, rest) = self.s.split_at_mut(o);
            if self.choices.is_some() {
                grad_ins_into::<false>(self.tape, self.ctx, i, self.code, below, self.b, false, &mut self.promises_ok, &mut rest[0]);
            } else {
                grad_ins_into::<true>(self.tape, self.ctx, i, self.code, below, self.b, false, &mut self.promises_ok, &mut rest[0]);
            }
        } else {
            grad_slot::<false>(self.tape, self.ctx, i, self.code, self.s, self.b, &mut self.promises_ok, &mut self.tmp);
        }
        self.s[o].v
    }
    fn step_range(&mut self, from: usize, to: usize, _: Option<&mut [u8]>, skip: Option<(&[u8], &[bool])>) {
        if self.g.is_empty() && !self.ssa_slots && self.live_only.is_none() && self.choices.is_none() && self.ctx.p_spans.is_empty() {
            match skip {
                None => {
                    for i in from..to {
                        grad_slot::<true>(self.tape, self.ctx, i, self.code, self.s, self.b, &mut self.promises_ok, &mut self.tmp);
                    }
                    return;
                }
                Some((picks, live_exec)) => {
                    for i in from..to {
                        if !live_exec[i] {
                            continue;
                        }
                        let ins = &self.code[i];
                        let o = ins.out as usize;
                        if let Some(a) = picked(ins, picks[i]) {
                            put_picked(self.s, matches!(ins.op, Op::Select), a, o);
                            continue;
                        }
                        grad_slot::<true>(self.tape, self.ctx, i, self.code, self.s, self.b, &mut self.promises_ok, &mut self.tmp);
                    }
                    return;
                }
            }
        }
        (from..to).for_each(|k| _ = self.step(k, None, skip));
    }
    fn args(&self, i: usize) -> Self::Args {
        let ins = &self.code[i];
        let (a, b) = (&self.s[ins.a as usize], &self.s[ins.b as usize]);
        ((a.v, a.d), (b.v, b.d))
    }
    fn bounds(args: &Self::Args) -> (I, I) {
        (args.0.0, args.1.0)
    }
    fn ctx(&self) -> &Ctx {
        self.ctx
    }
    fn code(&self) -> &[Ins] {
        self.code
    }
    fn value(&self, k: u32) -> I {
        self.s[k as usize].v
    }
    fn side(&mut self, i: usize, ((yv, yd), (xv, xd)): &Self::Args, k: usize, side: I) {
        use interval::G;
        let ins = &self.code[i];
        let o = ins.out as usize;
        let zero = I::point(0.0);
        let (s, flat) = match ins.op {
            Op::Un(UnOp::Floor) => (G { v: side, d: [zero; 3], l: 0.0, s2: None, m: interval::NO_GRAM }, yd.map(|d| d == zero)),
            Op::Bin(BinOp::Atan2) => {
                let d = interval::d_atan2(*yv, *xv, *yd, *xd).unwrap_or([I::ENTIRE; 3]);
                (G { d, ..G::unbounded(side) }, std::array::from_fn(|j| yd[j] == zero && xd[j] == zero))
            }
            _ => unreachable!("jump_sides takes floors and atan2"),
        };
        interval::g_copy(&s, &mut self.s[o]);
        let outer = if k == 0 { self.pairs.len() } else { self.pairs.len() - 1 };
        if !self.g.is_empty() {
            for q in 0..outer.min(PAIRED) {
                if self.pairs[q].second {
                    let (ga, gb) = (self.g[ins.a as usize][q], self.g[ins.b as usize][q]);
                    self.g[o][q] = match ins.op {
                        Op::Un(UnOp::Floor) => ga.map(|x| Grad::whole(x).unwrap_or(Gap::of(I::ENTIRE))),
                        _ => (ga.is_some() || gb.is_some()).then_some(Gap::of(I::ENTIRE)),
                    };
                }
            }
        }
        if k == 0 {
            let r = self.tape.rejoin(i);
            let seam = match ins.op {
                Op::Un(UnOp::Floor) => Some(I::new(side.lo + 1.0, side.hi + 1.0)),
                _ => Some(I::point(0.0)),
            };
            self.pairs.push(GradPair { i, r, second: false, flat, seam, same: None });
        } else {
            self.pairs[outer].second = true;
            if outer < PAIRED {
                if self.g.len() < self.s.len() {
                    self.g.resize(self.s.len(), [None; PAIRED]);
                }
                self.g.iter_mut().for_each(|g| g[outer] = None);
                self.g[o][outer] = Some(match ins.op {
                    Op::Un(UnOp::Floor) if side.lo != side.hi => Gap::of(I::ENTIRE),
                    Op::Un(UnOp::Floor) => Gap::of(I::point(1.0)),
                    _ => Gap { v: zero, turns: 1 },
                });
            }
        }
    }
    fn out(&self, i: usize) -> Self::Out {
        let o = self.code[i].out as usize;
        (self.s[o], self.g.get(o).copied().unwrap_or([None; PAIRED]))
    }
    fn put(&mut self, i: usize, (s, g): Self::Out) {
        let o = self.code[i].out as usize;
        interval::g_copy(&s, &mut self.s[o]);
        if let Some(x) = self.g.get_mut(o) {
            *x = g;
        }
    }
    fn save_window(&mut self, tape: &Tape, from: usize, to: usize) -> Self::Keep {
        let mark = (self.save.s.len(), self.save.m.len(), self.save.g.len());
        let code = self.code;
        let slot_count = self.slot_count(tape);
        let s_buf = &*self.s;
        let g_buf = &*self.g;
        let save = &mut *self.save;
        unique_window_ins(code, slot_count, from, to, |k| {
            let o = code[k].out;
            let cur = &s_buf[o as usize];
            save.s.push(SavedG { o, v: cur.v, d: cur.d, l: cur.l, s2: cur.s2 });
            if cur.s2.is_some_and(|x| x != 0.0) {
                save.m.push((o, cur.m));
            }
            if let Some(&gg) = g_buf.get(o as usize) {
                save.g.push((o, gg));
            }
        });
        mark
    }
    fn restore_window(&mut self, (ms, mm, mg): Self::Keep) {
        for &sg in &self.save.s[ms..] {
            let dst = &mut self.s[sg.o as usize];
            dst.v = sg.v;
            dst.d = sg.d;
            dst.l = sg.l;
            if dst.s2.is_some_and(|x| x != 0.0) && !sg.s2.is_some_and(|x| x != 0.0) {
                dst.m = interval::NO_GRAM;
            }
            dst.s2 = sg.s2;
        }
        for &(o, m) in &self.save.m[mm..] {
            self.s[o as usize].m = m;
        }
        if !self.g.is_empty() {
            for &(o, gg) in &self.save.g[mg..] {
                self.g[o as usize] = gg;
            }
        }
        self.save.s.truncate(ms);
        self.save.m.truncate(mm);
        self.save.g.truncate(mg);
    }
    fn join(&mut self, i: usize, a: Self::Out, b: Self::Out) {
        let o = self.code[i].out as usize;
        let depth = self.pairs.len() - 1;
        let same = (depth < PAIRED && b.1[depth].is_none()) || {
            let (tape, ctx, p) = (self.tape, self.ctx, &mut self.pairs[depth]);
            let (pi, r) = (p.i, p.r);
            p.seam.is_some_and(|m| p.same.get_or_insert_with(|| crate::eval::seam::same_at(tape, ctx, pi, r, m)).get(i - pi))
        };
        let p = &self.pairs[depth];
        self.s[o] = if same && a.0.same_bits(&b.0) {
            // One bound from both sides, its sum of squares kept (the hull drops it).
            a.0
        } else if same {
            a.0.hull(&b.0)
        } else {
            let d = std::array::from_fn(|k| if p.flat[k] { interval::hull(a.0.d[k], b.0.d[k]) } else { I::ENTIRE });
            interval::G { d, ..interval::G::unbounded(interval::hull(a.0.v, b.0.v)) }
        };
        if let Some(g) = self.g.get_mut(o) {
            *g = std::array::from_fn(|k| match (a.1[k], b.1[k]) {
                _ if k >= depth => None,
                (x, y) if x == y => x,
                _ => Some(Gap::of(I::ENTIRE)),
            });
        }
        if i == p.r {
            self.pairs.pop();
        }
    }
    fn every_value(&self) -> bool {
        self.keep_every
    }
    fn slot_count(&self, tape: &Tape) -> usize {
        if self.ssa_slots { tape.ssa.len() } else { tape.nslots }
    }
    fn many(&self) -> bool {
        true
    }
}
