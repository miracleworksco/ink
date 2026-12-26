//! Bounds along rays from a middle, where a value is told by how it grows.
//!
//! A point far away is the middle and s steps of a direction. Two outlines are each about s wide there, so as plain
//! ranges, every s at once, one less the other is anything. Held over s they are two numbers near 1, and what is left of
//! them is known. So each value is bounded three ways here: as it is, over s, and over s² (a distance is the root of a sum
//! of squares), whichever says more cutting the others down.
//!
//! What is bounded is the float the point evaluator makes, rounding, overflow and all: of anything a value may be that is
//! no number of its size, an infinity among them, its bounds are open to that side.

use super::clamped::{Clamps, rounded_step};
use crate::eval::context::Ctx;
use crate::graph::{BinOp, UnOp};
use crate::interval::{I, add_o, div_o, hull, mul_o, sub_o};
use crate::tape::{Ins, Op, Tape};

/// The steps `from` to `to` that are read at once, both positive, and what some instructions are known to be over s.
pub struct Rays<'a> {
    pub from: f64,
    pub to: f64,
    pub sums: &'a [(usize, I)],
}

/// A value over s, and over s².
pub type Rates = [I; 2];

fn cut(a: I, b: I) -> Option<I> {
    let r = I { lo: a.lo.max(b.lo), hi: a.hi.min(b.hi) };
    (r.lo <= r.hi).then_some(r)
}

/// Both ends as `f` leaves the low one of a range, out by a float: `f(end, whether it is not below 0)`. What is not below 0 stays so.
fn ends(a: I, f: impl Fn(f64, bool) -> f64) -> I {
    let low = |x: f64| if x >= 0.0 { f(x, true).next_down().max(0.0) } else { f(x, false).next_down() };
    I::new(low(a.lo), -low(-a.hi))
}

impl Rays<'_> {
    fn steps(&self, k: usize) -> (f64, f64) {
        if k == 0 { (self.from, self.to) } else { ((self.from * self.from).next_down(), (self.to * self.to).next_up()) }
    }

    fn over(&self, v: I, k: usize) -> I {
        let (from, to) = self.steps(k);
        ends(v, |x, up| x / if up { to } else { from })
    }

    fn times(&self, r: I, k: usize) -> I {
        let (from, to) = self.steps(k);
        ends(r, |x, up| x * if up { from } else { to })
    }
}

/// What rounding leaves of a value with these rates that is in `v`: a float within an ulp of it, or an infinity past the
/// largest, or the least float for one too small to hold.
fn rounded(r: Rates, v: I) -> Rates {
    r.map(|r| {
        let r = ends(r, |x, up| x * if up { 1.0 - f64::EPSILON } else { 1.0 + f64::EPSILON });
        I::new(if v.lo == f64::NEG_INFINITY { v.lo } else { r.lo }, if v.hi == f64::INFINITY { v.hi } else { r.hi })
    })
}

fn abs(a: I) -> I {
    if a.lo >= 0.0 {
        a
    } else if a.hi <= 0.0 {
        -a
    } else {
        I::new(0.0, (-a.lo).max(a.hi))
    }
}

/// The rates of what `ins` makes of values in `vals` with `rates`, itself in `v`.
fn made(ins: &Ins, vals: &[I], rates: &[Rates], v: I) -> Rates {
    const ANY: Rates = [I::ENTIRE; 2];
    let (a, b, c) = (ins.a as usize, ins.b as usize, ins.c as usize);
    let each = |f: fn(I, I) -> I| std::array::from_fn(|k| f(rates[a][k], rates[b][k]));
    // (Both are sound; where rounding puts them apart, neither says anything.)
    let both = |x: I, y: I| cut(x, y).unwrap_or(I::ENTIRE);
    match ins.op {
        Op::Tag(_) | Op::Read | Op::Deriv(_) | Op::Real | Op::Lipschitz => rates[a],
        Op::Select if vals[a].hi < 0.0 => rates[b],
        Op::Select if vals[a].lo >= 0.0 => rates[c],
        Op::Select => std::array::from_fn(|k| hull(rates[b][k], rates[c][k])),
        Op::Un(UnOp::Neg) => rates[a].map(|r| -r),
        Op::Un(UnOp::Abs) => rates[a].map(abs),
        Op::Un(UnOp::Sqrt) => rounded([I::new(rates[a][1].lo.max(0.0).sqrt(), rates[a][1].hi.max(0.0).sqrt()), I::ENTIRE], v),
        Op::Un(UnOp::Square) | Op::Bin(BinOp::Mul) if matches!(ins.op, Op::Un(_)) || a == b => {
            let (size, rate) = (abs(vals[a]), rates[a].map(abs));
            rounded([mul_o(rate[0], size), both(mul_o(rate[0], rate[0]), mul_o(rate[1], size))], v)
        }
        Op::Bin(BinOp::Mul) => {
            let ((x, y), (p, q)) = ((vals[a], vals[b]), (rates[a], rates[b]));
            let square = both(mul_o(p[0], q[0]), both(mul_o(p[1], y), mul_o(x, q[1])));
            rounded([both(mul_o(p[0], y), mul_o(x, q[0])), square], v)
        }
        Op::Bin(BinOp::Div) if vals[b].is_finite() && (vals[b].lo > 0.0 || vals[b].hi < 0.0) => rounded(rates[a].map(|r| div_o(r, vals[b])), v),
        Op::Bin(BinOp::Add) => rounded(each(add_o), v),
        Op::Bin(BinOp::Sub) => rounded(each(sub_o), v),
        Op::Bin(BinOp::Min) => each(|x, y| I::new(x.lo.min(y.lo), x.hi.min(y.hi))),
        Op::Bin(BinOp::Max) => each(|x, y| I::new(x.lo.max(y.lo), x.hi.max(y.hi))),
        // The larger of them, or their hypotenuse: no less than either, and no more than both.
        Op::Bin(BinOp::Emax) => rounded(each(|x, y| I::new(x.lo.max(y.lo), x.hi.max(y.hi).max(add_o(x, y).hi))), v),
        _ => ANY,
    }
}

/// `eval_interval_rounded_while`, of the points of `b` along `rays`. None also where no point can be all it is held to.
#[allow(clippy::too_many_arguments)]
pub fn eval_interval_rounded_far<E>(
    tape: &Tape,
    ctx: &Ctx,
    b: [I; 3],
    clamps: &[(usize, I)],
    rays: &Rays,
    vals: &mut Vec<I>,
    rates: &mut Vec<Rates>,
    check: impl Fn() -> Result<(), E>,
) -> Result<Option<I>, E> {
    vals.clear();
    rates.clear();
    let (mut by, mut known) = (Clamps::of(clamps), Clamps::of(rays.sums));
    for (i, ins) in tape.ssa.iter().enumerate() {
        if i & 255 == 0 {
            check()?;
        }
        let held = by.at(i).iter().try_fold(rounded_step(tape, ctx, ins, vals, b), |v, &(_, c)| cut(v, c));
        let Some(mut v) = held else { return Ok(None) };
        let mut rate = made(ins, vals, rates, v);
        let sums = known.at(i).iter().try_fold(rate[0], |r, &(_, c)| cut(r, c));
        let Some(sum) = sums else { return Ok(None) };
        rate[0] = sum;
        for k in 0..2 {
            let Some(r) = cut(rate[k], rays.over(v, k)) else { return Ok(None) };
            let Some(cut_down) = cut(v, rays.times(r, k)) else { return Ok(None) };
            (rate[k], v) = (r, cut_down);
        }
        vals.push(v);
        rates.push(rate);
    }
    Ok(vals.last().copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::eval_interval_rounded_while;
    use crate::graph::{Graph, NodeId, Var};

    struct R(u64);
    impl R {
        fn n(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
            let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            (z ^ (z >> 31)) % n
        }
        /// Few enough bits that a power of two times it is a float.
        fn way(&mut self) -> f64 {
            let v = [0.0, 1.0, 0.5, self.n(1 << 20) as f64 / (1u64 << 20) as f64, self.n(1 << 40) as f64 / (1u64 << 60) as f64][self.n(5) as usize];
            if self.n(2) == 0 { v } else { -v }
        }
        fn number(&mut self) -> f64 {
            let any = self.n(1 << 52) as f64 / (1u64 << 52) as f64;
            let v = [0.0, 1.0, 0.1, any, 1e3 * any, 1e160 * any, 1e300 * any, 1e-310 * any][self.n(8) as usize];
            if self.n(2) == 0 { v } else { -v }
        }
        fn node(&mut self, g: &mut Graph, p: &[NodeId]) -> NodeId {
            // (The later ones more often, so that what is made of what is made is read.)
            let mut one = || p[p.len() - 1 - (self.n(p.len() as u64).min(self.n(p.len() as u64))) as usize];
            let (a, b, c) = (one(), one(), one());
            match self.n(18) {
                0 => g.un(UnOp::Neg, a),
                1 => g.un(UnOp::Abs, a),
                2 | 3 => g.un(UnOp::Square, a),
                4 | 5 => g.un(UnOp::Sqrt, a),
                6 => g.un(UnOp::Floor, a),
                7 | 8 => g.bin(BinOp::Add, a, b),
                9 | 10 => g.bin(BinOp::Sub, a, b),
                11 | 12 => g.bin(BinOp::Mul, a, b),
                13 => g.bin(BinOp::Div, a, b),
                14 => g.bin(BinOp::Min, a, b),
                15 => g.bin(BinOp::Max, a, b),
                16 => g.bin(BinOp::Emax, a, b),
                _ => g.select(c, a, b),
            }
        }
    }

    /// Along a ray from 0, at a step of few bits, whether a value over the step is in its bounds is known to the bit: it is,
    /// for every instruction of a random formula, near and past where its squares are infinite.
    #[test]
    fn a_value_over_its_step_is_where_it_is_said_to_be() {
        let (mut told, mut cut_down) = (0, 0);
        for seed in 0..240_000 {
            let mut r = R(seed * 7919);
            let mut g = Graph::new();
            let mut p: Vec<NodeId> = [Var::X, Var::Y, Var::Z].map(|v| g.var(v)).to_vec();
            for _ in 0..3 {
                let c = r.number();
                p.push(g.constant(c));
            }
            for _ in 0..4 + r.n(14) {
                let n = r.node(&mut g, &p);
                p.push(n);
            }
            let tape = Tape::new(&g, *p.last().unwrap());
            let way = [r.way(), r.way(), r.way()];
            let (from, more) = (4 + r.n(4) as i32, [8, 60, 520, 980][r.n(4) as usize]);
            let (two, more_than) = (2f64.powi(from + r.n(more as u64) as i32), 1.0 + r.n(1 << 12) as f64 / (1u64 << 12) as f64);
            let step = two * more_than;
            let (from, to) = (2f64.powi(from), 2f64.powi(from + more));
            let room = [0.0, 0.0, 1e-3, 0.3][r.n(4) as usize];
            let ways = way.map(|d| I::new(d - room * r.n(2) as f64, d + room * r.n(2) as f64));
            let cell = ways.map(|d| hull(mul_o(d, I::point(from)), mul_o(d, I::point(to))));
            let axis = |i: usize| match tape.ssa[i].op {
                Op::Var(v) => v.axis(),
                _ => None,
            };
            let sums: Vec<(usize, I)> = (0..tape.len()).filter_map(|i| Some((i, ways[axis(i)?]))).collect();
            let (ctx, never) = (Ctx::new(0.0, vec![]), || Ok::<(), ()>(()));
            let (mut at, mut vals, mut rates) = (Vec::new(), Vec::new(), Vec::new());
            eval_interval_rounded_while(&tape, &ctx, way.map(|d| I::point(d * step)), &[], &mut at, never).unwrap();
            let rays = Rays { from, to, sums: &sums };
            let root = eval_interval_rounded_far(&tape, &ctx, cell, &[], &rays, &mut vals, &mut rates, never).unwrap();
            assert!(root.is_some(), "seed {seed}: nothing at step {step:e} of {way:?}");
            // (A constant that stands for a band of them has no one value here.)
            for (i, v) in at.iter().enumerate().filter(|(_, v)| v.lo == v.hi).map(|(i, v)| (i, v.lo)) {
                assert!(vals[i].contains(v), "seed {seed} {i} {:?}: {v:e} not in {:?}", tape.ssa[i], vals[i]);
                for (k, rate) in rates[i].iter().enumerate() {
                    let (over, by) = if k == 0 { (v / two, more_than) } else { (v / two / two, more_than * more_than) };
                    // (Divided by a power of two it is the same number, unless it is too small for one.)
                    let exact = over.abs() >= 1e-300 || v == 0.0;
                    assert!(
                        !exact || !(rate.lo.mul_add(by, -over) > 0.0 || rate.hi.mul_add(by, -over) < 0.0),
                        "seed {seed} {i} {:?}: {v:e} over step {step:e}, {k}: {over:e} not in {rate:?}",
                        tape.ssa[i]
                    );
                    told += usize::from(exact && rate.is_finite());
                }
            }
            let mut plain = Vec::new();
            eval_interval_rounded_while(&tape, &ctx, cell, &[], &mut plain, never).unwrap();
            cut_down += usize::from(vals.last().unwrap().lo >= 0.0 && plain.last().unwrap().lo < 0.0);
        }
        assert!(told > 1_000_000 && cut_down > 500, "{told} told, {cut_down} shown to be air that plain ranges do not");
    }
}
