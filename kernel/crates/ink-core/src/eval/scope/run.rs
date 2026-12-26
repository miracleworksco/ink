use super::{Pair, Scope};
use crate::eval::cases::moment;
use crate::eval::context::{Ctx, Inputs, MAX_INPUTS, fixed, input_at, input_in};
use crate::eval::fork::{Fork, Gap, PAIRED, same_branches, unique_window_ins};
use crate::eval::join;
use crate::eval::range::{Floats, eval_interval, interval_ins};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I, sub_o};
use crate::tape::{Ins, Op, Tape};

fn input_span(ctx: &Ctx, var: Var) -> Option<(f64, f64)> {
    match var {
        Var::T => ctx.t_span,
        Var::Param(k) => ctx.p_spans.get(k),
        _ => None,
    }
}

/// True when every non-fixed op in `cone` is provably continuous and every
/// intermediate stays finite on `(ctx, b)`, so its value at `m.at` equals its
/// one-sided limit along `ctx`'s side of `m.at`.
fn branch_continuous(cone: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    let mut floats = Floats::new(cone, ctx, b);
    if !floats.all(cone.ssa.len() - 1).1 {
        return false;
    }
    cone.ssa.iter().enumerate().all(|(k, ins)| {
        fixed(cone, ctx, k)
            || match ins.op {
                Op::Const(_) | Op::Var(_) | Op::Tag(_) | Op::Real | Op::Frame => true,
                Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Sin | UnOp::Cos | UnOp::Rad | UnOp::Deg) => true,
                Op::Un(UnOp::Floor | UnOp::Tan | UnOp::Ln) => false,
                Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax) => true,
                Op::Bin(BinOp::Div) => {
                    let (dv, finite) = floats.all(ins.b as usize);
                    finite && (dv.lo > 0.0 || dv.hi < 0.0)
                }
                Op::Bin(BinOp::Atan2 | BinOp::Pow) => false,
                Op::Select | Op::Grid(..) | Op::Read | Op::Lipschitz | Op::Deriv(_) | Op::Within(_) | Op::CornerReach(..) => false,
            }
    })
}

fn reach<const N: usize>(du: &[I; N], hw: &[f64; MAX_INPUTS], k: usize) -> f64 {
    (0..k).fold(0.0, |e, j| {
        let r = interval::mag(du[j]);
        if r == 0.0 { e } else { interval::add_up(e, interval::mul_up(r, hw[j])) }
    })
}

fn around(over: I, m: I, e: f64) -> I {
    interval::meet(over, I::new((m.lo - e).next_down(), (m.hi + e).next_up()))
}

fn off_turns(x: I) -> I {
    use std::f64::consts::TAU;
    let k = (x.mid() / TAU).round();
    if k == 0.0 || !k.is_finite() {
        return x;
    }
    sub_o(x, interval::mul_o(I::point(k), I::new(TAU, TAU.next_up())))
}

type ScopeSlot<const N: usize> = (I, I, Option<[I; N]>, f64, Option<interval::G>, [Option<Gap>; PAIRED]);

impl<const N: usize> Scope<'_, N> {
    fn rule<const M: usize>(&self, i: usize, over: I, choice: u8, d: impl Fn(usize) -> [I; M], t: Option<usize>) -> Option<[I; M]> {
        let (tape, ins, v) = (self.tape, &self.code[i], &self.v);
        let (a, bb, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
        match ins.op {
            Op::Un(op) => interval::d_un(op, v[a], over, d(a)),
            Op::Bin(op) => interval::d_bin(op, v[a], v[bb], over, choice, d(a), d(bb)),
            Op::Select => interval::d_select(choice, same_branches(tape, i), d(bb), d(c)),
            // Where b may jump along t, so may its derivative a, by the jump's impulse,
            // whatever a's formula.
            Op::Deriv(3) => {
                let mut r = d(a);
                if let Some(j) = t
                    && !(d(bb)[j].is_finite() && self.j[bb] == 0.0)
                {
                    r[j] = I::ENTIRE;
                }
                Some(r)
            }
            // A promise bounds slopes in space, not rates in time or params.
            Op::Tag(_) | Op::Lipschitz | Op::Deriv(_) | Op::Read | Op::Real => Some(d(a)),
            Op::Grid(gi, mk) => Some(interval::d_grid(&tape.grids[gi as usize], mk, [v[a], v[bb], v[c]], [d(a), d(bb), d(c)])),
            Op::Frame | Op::Within(_) => Some([I::point(0.0); M]),
            Op::CornerReach(..) => None,
            Op::Const(_) | Op::Var(_) => unreachable!(),
        }
    }

    fn on_seam_same(&mut self, depth: usize, k: usize) -> bool {
        let (tape, ctx) = (self.tape, self.ctx);
        let p = &mut self.pairs[depth];
        let Some(n) = p.seam else { return false };
        if k < p.i || k > p.r {
            return false;
        }
        let (i, r) = (p.i, p.r);
        p.same.get_or_insert_with(|| crate::eval::seam::same_at(tape, ctx, i, r, I::point(n))).get(k - i)
    }

    fn diff(&self, i: usize, k: usize, v: I, vals: [I; 3]) -> Option<Gap> {
        let ins = &self.code[i];
        let (args, na) = ins.args();
        let g = |s: u32| self.g[s as usize][k];
        if args[..na].iter().all(|&s| g(s).is_none()) {
            return None;
        }
        let zero = I::point(0.0);
        let gs = |s: u32| g(s).map_or(zero, Gap::bound);
        if let Some(x) = Gap::exact(ins, g) {
            return Some(x);
        }
        let (a, b, c) = (ins.a, ins.b, ins.c);
        let way = |w: I, x: I| sub_o(w, interval::hull(zero, x));
        let slope = match ins.op {
            // floor(u + x) - floor(u) lies in [floor(x), ceil(x)].
            Op::Un(UnOp::Floor) => Some([I::new(gs(a).lo.floor(), gs(a).hi.ceil())]),
            // Whole turns move neither (tan's period is half a turn).
            Op::Un(op @ (UnOp::Sin | UnOp::Cos | UnOp::Tan)) => {
                let x = off_turns(g(a).map_or(zero, |x| x.v));
                let w = way(vals[0], x);
                interval::d_un(op, w, interval::un(op, w), [x])
            }
            Op::Un(op) => {
                let w = way(vals[0], gs(a));
                interval::d_un(op, w, interval::un(op, w), [gs(a)])
            }
            Op::Bin(BinOp::Div) if g(b).is_none() => Some([interval::bin(BinOp::Div, gs(a), vals[1]).0]),
            Op::Bin(op) => {
                let (wa, wb) = (way(vals[0], gs(a)), way(vals[1], gs(b)));
                interval::d_bin(op, wa, wb, interval::bin(op, wa, wb).0, crate::tape::BOTH, [gs(a)], [gs(b)])
            }
            Op::Select if g(a).is_none() => Some([interval::hull(gs(b), gs(c))]),
            Op::Tag(_) | Op::Lipschitz | Op::Deriv(_) | Op::Read | Op::Real => Some([gs(a)]),
            Op::Grid(gi, mk) => {
                let w = [way(vals[0], gs(a)), way(vals[1], gs(b)), way(vals[2], gs(c))];
                Some(interval::d_grid(&self.tape.grids[gi as usize], mk, w, [[gs(a)], [gs(b)], [gs(c)]]))
            }
            _ => None,
        };
        let p = &self.pairs[k];
        let sides = p.first[i - p.i].map(|f| sub_o(v, f));
        Some(Gap::of(match (slope, sides) {
            (Some([x]), Some(y)) => interval::meet(x, y),
            (Some([x]), None) => x,
            (None, Some(y)) => y,
            (None, None) => I::ENTIRE,
        }))
    }

    fn pair(&mut self, i: usize, v: I, upto: usize, vals: Option<[I; 3]>) {
        let o = self.code[i].out as usize;
        for k in 0..upto {
            let p = &self.pairs[k];
            if i < p.i || i > p.r {
                continue;
            }
            if !p.second {
                self.pairs[k].record_first(i, v);
            } else if let Some(vals) = vals
                && k < PAIRED
            {
                let ins = &self.code[i];
                if matches!(ins.op, Op::Deriv(3)) && self.g[ins.b as usize][k].is_some_and(|x| x.bound() != I::point(0.0)) {
                    let b = self.tape.ssa[i].b as usize;
                    if !self.pairs[k].impulse.contains(&b) {
                        self.pairs[k].impulse.push(b);
                    }
                }
                self.g[o][k] = self.diff(i, k, v, vals);
            }
        }
    }

    // A fork continues one side of a jump all the way to the input midpoint.
    // Bounds of the original formula need not hold on that extension. Even
    // u - floor(u) can exceed one there. Use only this side's operands for
    // both the range (with choices) and the midpoint (without).
    #[inline(always)]
    fn bound(&mut self, i: usize, choices: Option<&mut [u8]>) -> I {
        let (tape, ins) = (self.tape, &self.code[i]);
        let range = choices.is_some();
        let (ctx, values, frames) = if range { (self.ctx, &self.v, &mut self.fv) } else { (&self.mid, &self.m, &mut self.fm) };
        if !self.pairs.is_empty() && !fixed(tape, ctx, i) {
            // The optional gradient evaluation also recognises tape identities.
            let slope = self.slopes.as_mut().filter(|_| range && tape.slopes[i]);
            let (a, b) = (ins.a as usize, ins.b as usize);
            match ins.op {
                // The tape recognises remainders and opposite arguments.
                Op::Bin(op @ (BinOp::Sub | BinOp::Min | BinOp::Max)) => {
                    let (v, c) = interval::bin(op, values[a], values[b]);
                    if let Some(ch) = choices {
                        ch[i] = c;
                    }
                    if let Some(sl) = slope {
                        sl.0[ins.out as usize] = interval::g_bin(op, sl.0[a], sl.0[b]);
                    }
                    return v;
                }
                // A spatial promise rereads the original formula at the box centre.
                Op::Lipschitz => {
                    if let Some(sl) = slope {
                        sl.0[ins.out as usize] = sl.0[a];
                    }
                    return values[a];
                }
                _ => {}
            }
        }
        let v = interval_ins(tape, ctx, i, self.code, values, self.b, choices, Some(frames), false);
        if range && let Some(sl) = &mut self.slopes { sl.tighten(tape, ctx, i, self.code, self.b, v, false) } else { v }
    }

    fn first_order(&mut self, i: usize, over: I, choice: u8, axis: Option<usize>) -> I {
        let (tape, ins) = (self.tape, &self.code[i]);
        let o = ins.out as usize;
        let (args, na) = ins.args();
        let args = &args[..na];
        let zero = I::point(0.0);
        let da = |k: usize| self.d[k].unwrap_or([zero; N]);
        let du = if let Some(j) = axis {
            Some(std::array::from_fn(|k| I::point(if k == j { 1.0 } else { 0.0 })))
        } else if args.iter().all(|&k| self.d[k as usize].is_none_or(|dr| dr == [zero; N])) {
            Some([zero; N])
        } else if matches!(ins.op, Op::Select)
            && choice == crate::tape::BOTH
            && tape.jumps.binary_search(&(i as u32)).is_err()
            && args.iter().all(|&k| self.j[k as usize] == 0.0)
            && join::meet(tape, self.ctx, i, self.b)
        {
            // A param can move a spatial switch omitted from the jump list.
            // Where the branches meet, each segment uses their rates in turn.
            let (a, b) = (da(ins.b as usize), da(ins.c as usize));
            Some(std::array::from_fn(|k| interval::hull(a[k], b[k])))
        } else {
            self.rule(i, over, choice, da, self.inputs.axis(Var::T))
        };
        let jump = if args.iter().all(|&k| self.j[k as usize] == 0.0) {
            0.0
        } else {
            let j = |k: usize| [I::new(-self.j[k], self.j[k])];
            self.rule(i, over, choice, j, None).map_or(f64::INFINITY, |[x]| interval::mag(x))
        };
        // Along an input no argument moves along, neither does the value, whatever the
        // rule gives: a bore's sqrt, unbounded on its axis, has no rate along its
        // diameter.
        let mut du = du.unwrap_or([I::ENTIRE; N]);
        if axis.is_none() {
            for (j, r) in du.iter_mut().enumerate() {
                if args.iter().all(|&k| self.d[k as usize].is_none_or(|dr| dr[j] == zero)) {
                    *r = zero;
                }
            }
        }
        let e = interval::add_up(reach(&du, &self.hw, self.inputs.len()), jump);
        if !e.is_finite() {
            (self.v[o], self.m[o], self.d[o], self.j[o]) = (over, over, Some(du), jump);
            return over;
        }
        let at_mid = self.bound(i, None);
        let r = around(over, at_mid, e);
        (self.v[o], self.m[o], self.d[o], self.j[o]) = (r, at_mid, Some(du), jump);
        r
    }
}

impl<const N: usize> Fork for Scope<'_, N> {
    type Out = ScopeSlot<N>;
    type Args = [(I, I, Option<[I; N]>, f64, [Option<Gap>; PAIRED]); 3];
    type Keep = Vec<(usize, Self::Out)>;

    #[inline(always)]
    fn step(&mut self, i: usize, choices: Option<&mut [u8]>, _: Option<(&[u8], &[bool])>) -> I {
        let (tape, ctx, ins) = (self.tape, self.ctx, &self.code[i]);
        let ch = choices.expect("scope evaluation always tracks choices");
        let o = ins.out as usize;
        let over = self.bound(i, Some(&mut *ch));
        let (args, na) = ins.args();
        let axis = match ins.op {
            Op::Var(x) => self.inputs.axis(x),
            _ => None,
        };
        // Before the output's slot (maybe one's) is written.
        let vals = (!self.pairs.is_empty()).then(|| args.map(|k| self.v[k as usize]));
        let link = match ins.op {
            Op::Var(Var::Param(k)) => self.chain.iter().find(|c| c.0 == k).map(|c| (c.1, c.2)),
            _ => None,
        };
        let (d, j) = (&self.d, &self.j);
        let r = if let Op::CornerReach(fa, fb) = ins.op {
            // Sub-tapes and frame coordinates may move with the inputs though Op::Frame has
            // zero rate: identically 0 where guard >= 0 over the scope, else unbounded.
            if self.v[ins.c as usize].lo >= 0.0 {
                (self.v[o], self.m[o], self.d[o], self.j[o]) = (over, over, None, 0.0);
            } else {
                let zero = I::point(0.0);
                let f = &self.code[tape.ssa[i].b as usize];
                let deps = [ins.a, ins.c, f.a, f.b, f.c];
                let sub = Inputs::read([&*tape.forms[fa as usize], &*tape.forms[fb as usize]], ctx);
                let any_jump = deps.iter().any(|&s| j[s as usize] > 0.0);
                let mut du = [zero; N];
                let mut any_varies = false;
                for (k, slot) in du.iter_mut().enumerate().take(self.inputs.len()) {
                    let sub_reads = if self.inputs.t && k == 0 { sub.t } else { sub.params.contains(&self.inputs.params[k - self.inputs.t as usize]) };
                    let dep_moves = deps.iter().any(|&s| j[s as usize] > 0.0 || d[s as usize].is_some_and(|dr| dr[k] != zero));
                    if sub_reads || dep_moves {
                        *slot = I::ENTIRE;
                        any_varies = true;
                    }
                }
                if any_varies || any_jump {
                    (self.v[o], self.m[o], self.d[o], self.j[o]) = (over, over, Some(du), if any_jump { f64::INFINITY } else { 0.0 });
                } else {
                    (self.v[o], self.m[o], self.d[o], self.j[o]) = (over, over, None, 0.0);
                }
            }
            over
        } else if let Some((m, du)) = link {
            let e = reach(&du, &self.hw, self.inputs.len());
            let v = if e.is_finite() { around(over, m, e) } else { over };
            let m = if e.is_finite() { interval::meet(m, over) } else { over };
            (self.v[o], self.m[o], self.d[o], self.j[o]) = (v, m, Some(du), 0.0);
            v
        } else if fixed(tape, ctx, i) || !(axis.is_some() || args[..na].iter().any(|&k| d[k as usize].is_some() || j[k as usize] > 0.0)) {
            (self.v[o], self.m[o], self.d[o], self.j[o]) = (over, over, None, 0.0);
            over
        } else {
            self.first_order(i, over, ch[i], axis)
        };
        if !self.pairs.is_empty() {
            self.pair(i, r, self.pairs.len(), vals);
        }
        r
    }
    fn args(&self, i: usize) -> Self::Args {
        let (args, _) = self.code[i].args();
        args.map(|k| {
            let k = k as usize;
            (self.v[k], self.m[k], self.d[k], self.j[k], self.g.get(k).copied().unwrap_or([None; PAIRED]))
        })
    }
    fn select_sides(&mut self, i: usize, args: &Self::Args) -> Option<[I; 2]> {
        let (tape, c) = (self.tape, args[0].0);
        if !(c.lo < 0.0 && 0.0 <= c.hi) || same_branches(tape, i) || fixed(tape, self.ctx, i) {
            return None;
        }
        let ins = &tape.ssa[i];
        let (gap, from_meet) = if join::meet(tape, self.ctx, i, self.b) {
            (I::point(0.0), true)
        } else {
            let m = moment(tape, self.ctx, ins.a as usize, self.b)?;
            let (s0, s1) = input_span(self.ctx, m.var)?;
            let at = m.at + 0.0;
            // Enclose each branch on its side of `at` within the input span (1 ULP
            // into its side, including `at`): this encloses both the value at `at`
            // and every one-sided limit approaching `at` from that branch's side.
            let left = (at.next_down().max(s0), at);
            let right = (at, at.next_up().min(s1));
            let (lt_span, ge_span) = if m.rising { (left, right) } else { (right, left) };
            let branch = |k: u32, part: (f64, f64)| {
                let cone = tape.cone(k as usize);
                let side = input_in(self.ctx, m.var, part);
                if branch_continuous(&cone, &side, self.b) { eval_interval(&cone, &input_at(self.ctx, m.var, at), self.b, None) } else { eval_interval(&cone, &side, self.b, None) }
            };
            (sub_o(branch(ins.c, ge_span), branch(ins.b, lt_span)), false)
        };
        self.next_gap = Some((Gap::of(gap), from_meet));
        Some([args[1].0, args[2].0])
    }
    /// Joining where the forked select does, no value reading this one but the join
    /// is read past the window, so the second side overwrites nothing the run reads.
    fn ride(&mut self, i: usize, args: &Self::Args) -> bool {
        let tape = self.tape;
        if !matches!(tape.ssa[i].op, Op::Select) {
            return false;
        }
        let (c, r) = (tape.ssa[i].a, tape.rejoin(i));
        let Some(q) = self.pairs.iter().rposition(|p| p.r == r && p.i < i && matches!(tape.ssa[p.i].op, Op::Select) && tape.ssa[p.i].a == c) else { return false };
        if self.select_sides(i, args).is_none() {
            return false;
        }
        let (gap, from_meet) = self.next_gap.take().expect("select_sides set it");
        let k = self.pairs[q].second as usize;
        let o = self.code[i].out as usize;
        let w = &args[1 + k];
        let v = w.0;
        (self.v[o], self.m[o], self.d[o], self.j[o]) = (w.0, w.1, w.2, w.3);
        if let Some(sl) = &mut self.slopes {
            sl.0[o].v = v;
        }
        let y = &args[0];
        for p in 0..self.pairs.len() {
            let pair = &self.pairs[p];
            let at = i - pair.i;
            if i > pair.r {
                continue;
            }
            if !pair.second {
                self.pairs[p].record_first(i, v);
            } else if p < PAIRED {
                self.g[o][p] = if p == q {
                    // `join::meet` proved b1 == b0 holding outer selects fixed, so the
                    // jump across the seam is b0's own jump; the `moment` fallback
                    // already evaluates each branch's cone on its own side of the seam.
                    Some(if from_meet { args[1].4[q].map_or(gap, |b| Gap::sum(BinOp::Add, gap, b)) } else { gap })
                } else if y.4[p].is_none() {
                    w.4[p]
                } else {
                    Some(Gap::of(pair.first[at].map_or(I::ENTIRE, |f| sub_o(v, f))))
                };
            }
        }
        true
    }
    fn bounds(args: &Self::Args) -> (I, I) {
        (args[0].0, args[1].0)
    }
    fn ctx(&self) -> &Ctx {
        self.ctx
    }
    fn code(&self) -> &[Ins] {
        self.code
    }
    fn value(&self, k: u32) -> I {
        self.v[k as usize]
    }
    fn side(&mut self, i: usize, args: &Self::Args, k: usize, side: I) {
        let (ins, zero) = (&self.code[i], [I::point(0.0); N]);
        let o = ins.out as usize;
        let moves = |&(_, _, d, j, _): &(I, I, Option<[I; N]>, f64, [Option<Gap>; PAIRED])| j > 0.0 || d.is_some_and(|d| d != zero);
        let [y, x, _] = args;
        let (v, m, d, j, moving) = match ins.op {
            Op::Select => {
                let w = &args[1 + k];
                (w.0, w.1, w.2, w.3, moves(y))
            }
            Op::Un(UnOp::Floor) => (side, side, y.2.map(|_| zero), 0.0, moves(y)),
            Op::Bin(BinOp::Atan2) if !moves(y) && !moves(x) && y.2.is_none() && x.2.is_none() => {
                let v = interval::atan2_branch(y.0, x.0, k == 1);
                (v, v, None, 0.0, false)
            }
            Op::Bin(BinOp::Atan2) => {
                let up = k == 1;
                let v = interval::atan2_branch(y.0, x.0, up);
                let (yc, xc) = (interval::meet(y.1, y.0), interval::meet(x.1, x.0));
                let m = if xc.hi < 0.0 { interval::meet(v, interval::atan2_branch(yc, xc, up)) } else { v };
                let du = interval::d_atan2(y.0, x.0, y.2.unwrap_or(zero), x.2.unwrap_or(zero)).unwrap_or([I::ENTIRE; N]);
                let j = if y.3 == 0.0 && x.3 == 0.0 {
                    0.0
                } else {
                    interval::d_atan2(y.0, x.0, [I::new(-y.3, y.3)], [I::new(-x.3, x.3)]).map_or(f64::INFINITY, |[x]| interval::mag(x))
                };
                let e = interval::add_up(reach(&du, &self.hw, self.inputs.len()), j);
                let moving = moves(y) | moves(x);
                if e.is_finite() { (around(v, m, e), m, Some(du), j, moving) } else { (v, v, Some(du), j, moving) }
            }
            _ => unreachable!("jump_sides takes floors and atan2, select_sides selects"),
        };
        (self.v[o], self.m[o], self.d[o], self.j[o]) = (v, m, d, j);
        // This side's range, not a meet: the bound across the cut is not this branch's.
        if let Some(sl) = &mut self.slopes {
            sl.0[o].v = v;
        }
        let outer = if k == 0 { self.pairs.len() } else { self.pairs.len() - 1 };
        for q in 0..outer {
            let p = &self.pairs[q];
            if !p.second {
                self.pairs[q].record_first(i, v);
            } else if q < PAIRED {
                self.g[o][q] = match ins.op {
                    Op::Select if y.4[q].is_none() => args[1 + k].4[q],
                    Op::Un(UnOp::Floor) if y.4[q].is_none() => None,
                    Op::Bin(BinOp::Atan2) if y.4[q].is_none() && x.4[q].is_none() => None,
                    _ => {
                        let sides = p.first[i - p.i].map_or(I::ENTIRE, |f| sub_o(v, f));
                        Some(Gap::of(match (ins.op, y.4[q].map(Gap::bound)) {
                            (Op::Un(UnOp::Floor), Some(x)) => interval::meet(sides, I::new(x.lo.floor(), x.hi.ceil())),
                            _ => sides,
                        }))
                    }
                };
            }
        }
        let depth = outer;
        if k == 0 {
            let r = self.tape.rejoin(i);
            let mut first = vec![None; r - i + 1];
            first[0] = Some(v);
            let gap = match ins.op {
                Op::Un(UnOp::Floor) => Gap::of(I::point(1.0)),
                Op::Select => self.next_gap.take().expect("select_sides set it").0,
                _ => Gap { v: I::point(0.0), turns: 1 },
            };
            let seam = match ins.op {
                Op::Un(UnOp::Floor) => (side.lo == side.hi).then_some(side.lo + 1.0),
                Op::Bin(BinOp::Atan2) => Some(0.0),
                _ => None,
            };
            self.pairs.push(Pair { i, r, moving, second: false, first, impulse: Vec::new(), gap, seam, same: None });
        } else {
            self.pairs[depth].second = true;
            if depth < PAIRED {
                if self.g.is_empty() {
                    self.g = vec![[None; PAIRED]; self.v.len()];
                }
                self.g.iter_mut().for_each(|g| g[depth] = None);
                self.g[o][depth] = Some(self.pairs[depth].gap);
            }
        }
    }
    fn out(&self, i: usize) -> Self::Out {
        let o = self.code[i].out as usize;
        let g = self.g.get(o).copied().unwrap_or([None; PAIRED]);
        (self.v[o], self.m[o], self.d[o], self.j[o], self.slopes.as_ref().map(|sl| sl.0[o]), g)
    }
    fn put(&mut self, i: usize, (v, m, d, j, s, g): Self::Out) {
        let o = self.code[i].out as usize;
        (self.v[o], self.m[o], self.d[o], self.j[o]) = (v, m, d, j);
        if let (Some(sl), Some(s)) = (&mut self.slopes, s) {
            sl.0[o] = s;
        }
        if let Some(x) = self.g.get_mut(o) {
            *x = g;
        }
    }
    fn save_window(&mut self, tape: &Tape, from: usize, to: usize) -> Self::Keep {
        let mut out = Vec::new();
        unique_window_ins(self.code, self.slot_count(tape), from, to, |k| out.push((k, self.out(k))));
        out
    }
    fn restore_window(&mut self, keep: Self::Keep) {
        for (k, o) in keep {
            self.put(k, o);
        }
    }
    fn join(&mut self, i: usize, a: Self::Out, b: Self::Out) {
        let o = self.code[i].out as usize;
        let zero = I::point(0.0);
        let depth = self.pairs.len() - 1;
        let p = &self.pairs[depth];
        let gap = match if depth < PAIRED { b.5[depth] } else { Some(Gap::of(I::ENTIRE)) } {
            Some(x) if p.moving => interval::mag(interval::meet(x.bound(), sub_o(b.0, a.0))),
            _ => 0.0,
        };
        // Sides that agree where the seam is do not jump as it crosses.
        let gap = if gap > 0.0 && self.on_seam_same(depth, i) { 0.0 } else { gap };
        let impulse = self.pairs[depth].impulse.clone();
        let impulse = impulse.into_iter().any(|k| !self.on_seam_same(depth, k));
        let p = &self.pairs[depth];
        let j = interval::add_up(a.3.max(b.3), gap);
        let (v, m) = (interval::hull(a.0, b.0), interval::hull(a.1, b.1));
        let mut d = match (a.2, b.2) {
            (None, None) if j == 0.0 => None,
            (da, db) => {
                let (da, db) = (da.unwrap_or([zero; N]), db.unwrap_or([zero; N]));
                Some(std::array::from_fn(|k| interval::hull(da[k], db[k])))
            }
        };
        // A speed of what jumps where t moves the seam: unbounded along t.
        if let (Some(t), true) = (self.inputs.axis(Var::T), p.moving && impulse) {
            d.get_or_insert([zero; N])[t] = I::ENTIRE;
        }
        (self.v[o], self.m[o], self.d[o], self.j[o]) = (v, m, d, j);
        if let (Some(sl), Some(ga), Some(gb)) = (&mut self.slopes, a.4, b.4) {
            sl.0[o] = ga.hull(&gb);
        }
        if let Some(g) = self.g.get_mut(o) {
            *g = std::array::from_fn(|k| match (a.5[k], b.5[k]) {
                _ if k >= depth => None,
                (None, None) => None,
                (Some(x), Some(y)) if x.turns == y.turns => Some(Gap { v: interval::hull(x.v, y.v), turns: x.turns }),
                (x, y) => Some(Gap::of(interval::hull(x.map_or(zero, Gap::bound), y.map_or(zero, Gap::bound)))),
            });
        }
        let r = p.r;
        self.pair(i, v, depth, None);
        if i == r {
            self.pairs.pop();
        }
    }
    fn every_value(&self) -> bool {
        self.every
    }
}
