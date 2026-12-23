use super::{Ins, Op, Tape};
use crate::eval::Ctx;
use crate::interval::I;

impl Tape {
    /// The tape with all that reads no x, y or z worked out: at a moment a number, over a scope an interval holding
    /// all it takes there. It costs only what varies in space, where a shape that moves by long formulas of t asks
    /// them again at every point. Itself where it reads a form.
    pub fn held(&self, ctx: &Ctx) -> Tape {
        let still = ctx.t_span.is_none() && ctx.p_spans.is_empty();
        self.with_values(&crate::eval::eval_interval_every(self, ctx, [I::point(0.0); 3]), still)
    }

    /// `held` for a proof: an interval at a moment too, its numbers' own rounding in it, and over a scope met with
    /// what their rates allow (`eval_interval_by_rates`): twice the work, for bounds that stay near the shape's own
    /// movement.
    pub fn held_in(&self, ctx: &Ctx) -> Tape {
        self.with_values(&crate::eval::eval_interval_by_rates(self, ctx, [I::point(0.0); 3]), false)
    }

    fn with_values(&self, vals: &[I], still: bool) -> Tape {
        if !self.forms.is_empty() || self.ssa.iter().any(|i| matches!(i.op, Op::Deriv(_))) {
            return self.clone();
        }
        let space = self.axes();
        let whole = |i: usize| space[i] == 0 && !matches!(self.ssa[i].op, Op::Frame);
        let outputs: Vec<u32> = if self.outputs.is_empty() { vec![self.ssa.len() as u32 - 1] } else { self.outputs.clone() };
        let mut live = vec![false; self.ssa.len()];
        outputs.iter().for_each(|&o| live[o as usize] = true);
        for i in (0..self.ssa.len()).rev().filter(|&i| !whole(i)) {
            if live[i] {
                let (args, n) = self.ssa[i].args();
                args[..n].iter().for_each(|&a| live[a as usize] = true);
            }
        }
        let (mut ssa, mut place): (Vec<Ins>, Vec<u32>) = (Vec::new(), vec![0; self.ssa.len()]);
        for (i, ins) in self.ssa.iter().enumerate().filter(|&(i, _)| live[i]) {
            let mut push = |op: Op, [a, b, c]: [u32; 3]| {
                let out = ssa.len() as u32;
                ssa.push(Ins { op, out, a, b, c });
                out
            };
            place[i] = if !whole(i) {
                let moved = ins.remap_args(|a| place[a as usize]);
                push(moved.op, [moved.a, moved.b, moved.c])
            } else if !vals[i].is_finite() {
                return self.clone();
            } else if still || vals[i].lo == vals[i].hi {
                push(Op::Const(vals[i].mid()), [0; 3])
            } else {
                let [lo, hi, mid] = [vals[i].lo, vals[i].hi, vals[i].mid()].map(|v| push(Op::Const(v), [0; 3]));
                push(Op::Within(i as u64), [lo, hi, mid])
            };
        }
        // A tape of one output is read at its last instruction.
        let outputs = if self.outputs.is_empty() { Vec::new() } else { outputs.iter().map(|&o| place[o as usize]).collect() };
        let (fixed, pmask, pread, plist) = Self::fixed_of(&ssa);
        let mut t = Self::from_ssa(ssa, outputs);
        (t.fixed, t.pmask, t.pread, t.plist) = (fixed, pmask, pread, plist);
        (t.grids, t.opaque) = (self.grids.clone(), self.opaque.clone());
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::{eval_interval, eval_point};
    use crate::graph::{BinOp, Graph, UnOp, Var};

    #[test]
    fn a_held_tape_is_the_tape_at_its_moment_and_bounds_it_over_a_span() {
        let mut g = Graph::new();
        let (x, y, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::T));
        let wave = g.un(UnOp::Sin, t);
        let (dx, tt) = (g.sub(x, wave), g.un(UnOp::Square, t));
        let r = g.bin(BinOp::Mul, dx, dx);
        let far = g.add(r, y);
        let near = g.min(far, tt);
        let tape = Tape::new(&g, near);
        for at in [0.0, 0.3, 1.7] {
            let ctx = Ctx::new(at, vec![]);
            let held = tape.held(&ctx);
            assert!(held.ssa.len() < tape.ssa.len());
            for p in [[0.2, 0.1, 0.0], [3.0, -4.0, 1.0]] {
                assert!((eval_point(&held, &ctx, p) - eval_point(&tape, &ctx, p)).abs() < 1e-12);
            }
        }
        let over = Ctx { t_span: Some((0.2, 0.4)), ..Ctx::new(0.3, vec![]) };
        let cell = [I::new(0.0, 0.5), I::new(-1.0, 0.2), I::point(0.0)];
        let [bound, by_rates] = [tape.held(&over), tape.held_in(&over)].map(|h| eval_interval(&h, &over, cell, None));
        assert!(bound.lo <= by_rates.lo && by_rates.hi <= bound.hi, "{bound:?} {by_rates:?}");
        for i in 0..=20 {
            let ctx = Ctx::new(0.2 + 0.01 * i as f64, vec![]);
            for p in [[0.0, -1.0, 0.0], [0.5, 0.2, 0.0], [0.25, -0.3, 0.0]] {
                assert!(by_rates.contains(eval_point(&tape, &ctx, p)));
            }
        }
    }
}
