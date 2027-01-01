//! Values followed along t as a few terms of their Taylor series: what a long formula of t is near a moment, and how it
//! moves from there, bounded far closer than rates alone bound it. Each error is a power of the stretch, so what two such
//! values share cancels.

use super::context::{Ctx, fixed, fixed_value};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::{self, I, add_o, div_o, meet, mul_o, sub_o};
use crate::tape::{Op, Tape};

/// Terms at the middle moment. One more bounds what they leave.
pub const TERMS: usize = 4;

/// A value u at a moment m + d, |d| <= w: `at[0] + at[1] d + ... + at[TERMS - 1] d^(TERMS - 1) + over[TERMS] d^TERMS`.
#[derive(Clone, Copy, Debug)]
pub struct Series {
    /// The k-th derivative at m, over k!.
    pub at: [I; TERMS],
    /// The k-th derivative at any moment of the stretch, over k!.
    pub over: [I; TERMS + 1],
    turns: Turns,
}

/// Whether a value is that of its formula, or that and some whole turns, the same all along the stretch or not: an angle
/// followed across the cut atan2 jumps at. Only what no whole turn changes may read one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Turns {
    None,
    Radians,
    Degrees,
}

const ZERO: I = I { lo: 0.0, hi: 0.0 };

fn sum(xs: impl Iterator<Item = I>) -> I {
    xs.fold(ZERO, |a, b| if a == ZERO { b } else { add_o(a, b) })
}

fn times(k: usize, x: I) -> I {
    if k == 1 { x } else { mul_o(I::point(k as f64), x) }
}

/// Of a whole number, exact.
fn over(k: usize, x: I) -> I {
    if k == 1 { x } else { div_o(x, I::point(k as f64)) }
}

/// The terms of a product.
fn product<const N: usize>(x: &[I; N], y: &[I; N]) -> [I; N] {
    std::array::from_fn(|k| sum((0..=k).filter(|&i| x[i] != ZERO && y[k - i] != ZERO).map(|i| mul_o(x[i], y[k - i]))))
}

/// `x / y`, y of no 0.
fn quotient<const N: usize>(x: &[I; N], y: &[I; N]) -> Option<[I; N]> {
    if !(y[0].lo > 0.0 || y[0].hi < 0.0) {
        return None;
    }
    let mut z = [ZERO; N];
    for k in 0..N {
        let known = sum((1..=k).map(|i| mul_o(y[i], z[k - i])));
        z[k] = div_o(if k == 0 { x[0] } else { sub_o(x[k], known) }, y[0]);
    }
    Some(z)
}

/// Of u, the terms of its sine and cosine.
fn turned<const N: usize>(x: &[I; N]) -> ([I; N], [I; N]) {
    let (mut s, mut c) = ([ZERO; N], [ZERO; N]);
    (s[0], c[0]) = (interval::un(UnOp::Sin, x[0]), interval::un(UnOp::Cos, x[0]));
    for k in 1..N {
        s[k] = over(k, sum((1..=k).map(|i| mul_o(times(i, x[i]), c[k - i]))));
        c[k] = -over(k, sum((1..=k).map(|i| mul_o(times(i, x[i]), s[k - i]))));
    }
    (s, c)
}

/// Whether an angle of (y, x) may pass the cut at x < 0.
fn across_cut<const N: usize>(y: &[I; N], x: &[I; N]) -> bool {
    x[0].hi < 0.0 && y[0].lo <= 0.0 && y[0].hi >= 0.0
}

/// The terms of one step of a formula, of those it reads. None where they may not be: a jump, a corner, or a formula with no
/// rule here.
fn step<const N: usize>(op: Op, a: Option<&[I; N]>, b: Option<&[I; N]>, c: Option<&[I; N]>) -> Option<[I; N]> {
    let mut z = [ZERO; N];
    Some(match op {
        Op::Tag(_) | Op::Real | Op::Lipschitz => *a?,
        Op::Un(op) => {
            let x = a?;
            match op {
                UnOp::Neg => x.map(|x| -x),
                UnOp::Rad | UnOp::Deg => x.map(|x| if x == ZERO { x } else { interval::un(op, x) }),
                UnOp::Square => {
                    z = product(x, x);
                    z[0] = interval::un(op, x[0]);
                    z
                }
                UnOp::Abs if x[0].lo > 0.0 => *x,
                UnOp::Abs if x[0].hi < 0.0 => x.map(|x| -x),
                UnOp::Sqrt if x[0].lo > 0.0 => {
                    z[0] = interval::un(op, x[0]);
                    for k in 1..N {
                        z[k] = div_o(sub_o(x[k], sum((1..k).map(|i| mul_o(z[i], z[k - i])))), times(2, z[0]));
                    }
                    z
                }
                UnOp::Exp => {
                    z[0] = interval::un(op, x[0]);
                    for k in 1..N {
                        z[k] = over(k, sum((1..=k).map(|i| mul_o(times(i, x[i]), z[k - i]))));
                    }
                    z
                }
                UnOp::Ln if x[0].lo > 0.0 => {
                    z[0] = interval::un(op, x[0]);
                    for k in 1..N {
                        z[k] = div_o(sub_o(x[k], over(k, sum((1..k).map(|i| mul_o(times(i, z[i]), x[k - i]))))), x[0]);
                    }
                    z
                }
                UnOp::Sin => turned(x).0,
                UnOp::Cos => turned(x).1,
                UnOp::Tan => {
                    let (s, c) = turned(x);
                    quotient(&s, &c)?
                }
                UnOp::Floor if x[0].lo.floor() == x[0].hi.floor() => {
                    z[0] = interval::un(op, x[0]);
                    z
                }
                UnOp::Abs | UnOp::Sqrt | UnOp::Ln | UnOp::Floor => return None,
            }
        }
        Op::Bin(op) => {
            let (x, y) = (a?, b?);
            match op {
                BinOp::Add => std::array::from_fn(|k| add_o(x[k], y[k])),
                BinOp::Sub => std::array::from_fn(|k| sub_o(x[k], y[k])),
                BinOp::Mul => product(x, y),
                BinOp::Div => quotient(x, y)?,
                BinOp::Min if x[0].hi < y[0].lo => *x,
                BinOp::Min if y[0].hi < x[0].lo => *y,
                BinOp::Max if x[0].lo > y[0].hi => *x,
                BinOp::Max if y[0].lo > x[0].hi => *y,
                // Across the cut it jumps at, followed on. The angle's rate r^2 u' = q p' - p q', of a point (q, p).
                BinOp::Atan2 if y[0].lo > 0.0 || x[0].lo > 0.0 || x[0].hi < 0.0 || y[0].hi < 0.0 => {
                    let rate = |v: &[I; N]| -> [I; N] { std::array::from_fn(|k| if k + 1 < N { times(k + 1, v[k + 1]) } else { ZERO }) };
                    let (px, py) = (product(y, &rate(x)), product(x, &rate(y)));
                    let (xx, yy) = (product(x, x), product(y, y));
                    let (turn, far): ([I; N], [I; N]) = (std::array::from_fn(|k| sub_o(px[k], py[k])), std::array::from_fn(|k| add_o(xx[k], yy[k])));
                    let r = quotient(&turn, &far)?;
                    z[0] = if across_cut(x, y) { interval::atan2_branch(x[0], y[0], true) } else { interval::bin(op, x[0], y[0]).0 };
                    for k in 1..N {
                        z[k] = over(k, r[k - 1]);
                    }
                    z
                }
                BinOp::Min | BinOp::Max | BinOp::Atan2 | BinOp::Pow | BinOp::Emax => return None,
            }
        }
        Op::Select => match a?[0] {
            a if a.hi < 0.0 => *b?,
            a if a.lo >= 0.0 => *c?,
            _ => return None,
        },
        // One number, the same at every moment, known only to lie between two.
        Op::Within(_) => {
            z[0] = interval::hull(a?[0], b?[0]);
            z
        }
        Op::Const(_) | Op::Var(_) | Op::Grid(..) | Op::Read | Op::Frame | Op::Deriv(_) | Op::CornerReach(..) => return None,
    })
}

impl Series {
    pub fn constant(x: I) -> Series {
        Series { at: std::array::from_fn(|k| if k == 0 { x } else { ZERO }), over: std::array::from_fn(|k| if k == 0 { x } else { ZERO }), turns: Turns::None }
    }

    /// Each derivative over the stretch is also what it is at the middle and what the next moves it by.
    fn tightened(mut self, w: f64) -> Series {
        let d = I::new(-w, w);
        for k in (0..TERMS).rev() {
            self.over[k] = meet(self.over[k], add_o(self.at[k], mul_o(times(k + 1, self.over[k + 1]), d)));
        }
        self
    }

    fn of(op: Op, w: f64, a: Option<&Series>, b: Option<&Series>, c: Option<&Series>) -> Option<Series> {
        let of = [a, b, c].map(|s| s.map_or(Turns::None, |s| s.turns));
        let turns = match (op, of) {
            (Op::Bin(BinOp::Atan2), [Turns::None, Turns::None, Turns::None]) if across_cut(&a?.over, &b?.over) => Turns::Radians,
            (_, [Turns::None, Turns::None, Turns::None]) => Turns::None,
            (Op::Un(UnOp::Deg), [Turns::Radians, ..]) => Turns::Degrees,
            (Op::Un(UnOp::Rad), [Turns::Degrees, ..]) => Turns::Radians,
            (Op::Un(UnOp::Sin | UnOp::Cos | UnOp::Tan), [Turns::Radians, ..]) => Turns::None,
            (Op::Un(UnOp::Neg) | Op::Tag(_) | Op::Real, [t, ..]) => t,
            (Op::Bin(BinOp::Add | BinOp::Sub), [t, Turns::None, _] | [Turns::None, t, _]) => t,
            (Op::Bin(BinOp::Add | BinOp::Sub), [s, t, _]) if s == t => t,
            _ => return None,
        };
        let over = step(op, a.map(|s| &s.over), b.map(|s| &s.over), c.map(|s| &s.over))?;
        let mut at = step(op, a.map(|s| &s.at), b.map(|s| &s.at), c.map(|s| &s.at))?;
        if turns == Turns::Radians && matches!(op, Op::Bin(BinOp::Atan2)) {
            at[0] = interval::atan2_branch(a?.at[0], b?.at[0], true);
        }
        let s = Series { at, over, turns }.tightened(w);
        (s.at.iter().chain(&s.over).all(|x| x.is_finite())).then_some(s)
    }

    /// All it is over the stretch, by its terms: what they take from each other is gone already.
    pub fn reach(&self, w: f64) -> I {
        let mut power = I::point(1.0);
        let mut all = self.at[0];
        for k in 1..=TERMS {
            power = mul_o(power, I::point(w));
            let d = if k % 2 == 0 { I::new(0.0, power.hi) } else { I::new(-power.hi, power.hi) };
            all = add_o(all, mul_o(if k < TERMS { self.at[k] } else { self.over[k] }, d));
        }
        meet(all, self.over[0])
    }

    pub fn plus(&self, o: &Series, w: f64) -> Option<Series> {
        Series::of(Op::Bin(BinOp::Add), w, Some(self), Some(o), None)
    }

    pub fn less(&self, o: &Series, w: f64) -> Option<Series> {
        Series::of(Op::Bin(BinOp::Sub), w, Some(self), Some(o), None)
    }

    pub fn by(&self, o: &Series, w: f64) -> Option<Series> {
        Series::of(Op::Bin(BinOp::Mul), w, Some(self), Some(o), None)
    }
}

/// Each instruction of `tape` along t over m - w .. m + w, at every value of the ranged params: None where one that `wanted`
/// reads jumps there, or may, or reads space.
pub fn eval_series(tape: &Tape, ctx: &Ctx, at: (f64, f64), wanted: &[usize]) -> Option<Vec<Series>> {
    let out = eval_series_every(tape, ctx, Var::T, at);
    wanted.iter().map(|&i| out[i]).collect()
}

/// `eval_series` of every instruction, along t or a ranged param: None of each that jumps there, or may, or reads space.
pub fn eval_series_every(tape: &Tape, ctx: &Ctx, along: Var, (m, w): (f64, f64)) -> Vec<Option<Series>> {
    let still = if along == Var::T { Ctx { t: m, t_span: None, ..ctx.clone() } } else { ctx.clone() };
    let mut out: Vec<Option<Series>> = Vec::with_capacity(tape.ssa.len());
    let mut floats: Vec<f64> = vec![f64::NAN; tape.ssa.len()];
    for (i, ins) in tape.ssa.iter().enumerate() {
        let s = if fixed(tape, &still, i) {
            floats[i] = fixed_value(ins, |a| floats[a as usize], &still);
            floats[i].is_finite().then(|| Series::constant(I::point(floats[i])))
        } else {
            match ins.op {
                Op::Var(v) if v == along => {
                    let mut s = Series::constant(I::point(m));
                    s.over[0] = I::new(interval::add_dir(m, -w, false), interval::add_dir(m, w, true));
                    (s.at[1], s.over[1]) = (I::point(1.0), I::point(1.0));
                    Some(s)
                }
                Op::Var(Var::Param(k)) if !ctx.p_spans.is_derived(k) => ctx.p_spans.get(k).map(|(lo, hi)| Series::constant(I::new(lo, hi))),
                Op::Var(Var::T) if ctx.t_span.is_none() => Some(Series::constant(I::point(ctx.t))),
                Op::Var(_) => None,
                op => {
                    let (args, n) = ins.args();
                    let arg = |j: usize| (j < n).then(|| out[args[j] as usize].as_ref()).flatten();
                    Series::of(op, w, arg(0), arg(1), arg(2))
                }
            }
        };
        out.push(s);
    }
    out.into_iter().map(|s| s.filter(|s| s.turns == Turns::None)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::eval_point;
    use crate::graph::Graph;

    /// An angle followed across the cut it jumps at turns what reads it as it does, and is no answer itself.
    #[test]
    fn an_angle_is_followed_across_its_cut() {
        let mut g = Graph::new();
        let t = g.var(Var::T);
        let (x, k) = (g.constant(-2.0), g.constant(30.0));
        let a = g.bin(BinOp::Atan2, t, x);
        let d = g.un(UnOp::Deg, a);
        let d = g.add(d, k);
        let r = g.un(UnOp::Rad, d);
        let s = g.un(UnOp::Sin, r);
        let tape = Tape::new(&g, s);
        let last = tape.ssa.len() - 1;
        let ctx = Ctx::new(0.0, vec![]);
        let s = eval_series(&tape, &ctx, (0.0, 0.125), &[last]).expect("no jump in the sine")[0];
        assert!(s.over[0].hi - s.over[0].lo < 0.2, "{s:?}");
        for t in [-0.125, -1e-9, 0.0, 1e-9, 0.1] {
            let x = eval_point(&tape, &Ctx::new(t, vec![]), [0.0; 3]);
            assert!(s.over[0].lo - 1e-12 <= x && x <= s.over[0].hi + 1e-12, "{x} of {s:?}");
        }
        let tape = Tape::new(&g, a);
        assert!(eval_series(&tape, &ctx, (0.0, 0.125), &[tape.ssa.len() - 1]).is_none());
    }

    /// Of formulas of t made at random, what the terms say at each moment of a stretch holds the value, and what they say of
    /// the rate holds the slope between near moments.
    #[test]
    fn a_series_holds_the_value_and_its_rate_all_along_the_stretch() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let (mut told, mut left) = (0, 0);
        for _ in 0..4000 {
            let mut g = Graph::new();
            let t = g.var(Var::T);
            let mut nodes = vec![t];
            for _ in 0..12 {
                let pick = |r: u64, n: &[u32]| n[(r as usize) % n.len()];
                let (a, b) = (pick(random(), &nodes), pick(random(), &nodes));
                let k = g.constant((random() % 400) as f64 / 100.0 - 2.0);
                let un = [UnOp::Neg, UnOp::Abs, UnOp::Sqrt, UnOp::Square, UnOp::Exp, UnOp::Ln, UnOp::Sin, UnOp::Cos, UnOp::Tan, UnOp::Floor, UnOp::Rad, UnOp::Deg];
                let bin = [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div, BinOp::Min, BinOp::Max, BinOp::Atan2];
                let n = match random() % 4 {
                    0 => g.un(un[random() as usize % un.len()], a),
                    1 => g.bin(bin[random() as usize % bin.len()], a, k),
                    2 => g.bin(bin[random() as usize % bin.len()], k, a),
                    _ => g.bin(bin[random() as usize % bin.len()], a, b),
                };
                nodes.push(n);
            }
            let f = *nodes.last().unwrap();
            let tape = Tape::new(&g, f);
            let (m, w) = ((random() % 1000) as f64 / 250.0 - 2.0, 10f64.powi(-((random() % 4) as i32)));
            let Some(s) = eval_series(&tape, &Ctx::new(m, vec![]), (m, w), &[tape.ssa.len() - 1]).map(|s| s[0]) else {
                left += 1;
                continue;
            };
            told += 1;
            let at = |t: f64| eval_point(&tape, &Ctx::new(t, vec![]), [0.0; 3]);
            for i in 0..=20 {
                let d = w * (i as f64 / 10.0 - 1.0);
                let powers = |k: usize| I::point(d.powi(k as i32));
                let v = add_o(sum((0..TERMS).map(|k| mul_o(s.at[k], powers(k)))), mul_o(s.over[TERMS], powers(TERMS)));
                let x = at(m + d);
                let slack = 1e-9 * (1.0 + x.abs());
                assert!(v.lo - slack <= x && x <= v.hi + slack, "{x} of {v:?} at {d} of {w}");
                assert!(s.over[0].lo - slack <= x && x <= s.over[0].hi + slack, "{x} of {:?}", s.over[0]);
                let h = 1e-6 * w;
                if i > 0 && i < 20 {
                    let rate = (at(m + d + h) - at(m + d - h)) / (2.0 * h);
                    let slack = 1e-3 * (1.0 + rate.abs() + x.abs() / w);
                    assert!(s.over[1].lo - slack <= rate && rate <= s.over[1].hi + slack, "rate {rate} of {:?}", s.over[1]);
                }
            }
        }
        assert!(told > 1000 && left > 100, "{told} told, {left} not");
    }
}
