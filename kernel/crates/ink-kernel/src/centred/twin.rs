//! How far two of a tape's values are from each other over a box, where they are made alike: two parts' faces on one
//! cylinder, cone or thread, each written in its own part's frame. Where a face curves, its slopes over the box say
//! little of that difference, and the difference is a rounding.

use ink_core::graph::{BinOp, UnOp, Var};
use ink_core::interval::{G, I, add_o, div_o, hull, mag, meet, mul_o, mul_up, sub_o, sum_up, un};
use ink_core::tape::{Ins, Op, Tape};
use std::collections::HashMap;

/// The pairs of values compared for one box.
const PAIRS: usize = 256;

/// A polynomial of degree two in the offsets d from the box's centre: the constant, then of each axis, then of each
/// product `SQUARES`. One quadric is one polynomial whatever frame it is written in, to rounding.
type Quadric = [I; 10];
const SQUARES: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2)];

/// A tape's values at a box's centre, and over the box with their slopes; `hw` is half its sides, `mid` its centre.
pub(super) struct Twin<'a> {
    tape: &'a Tape,
    centre: &'a [I],
    over: &'a [G],
    mid: [f64; 3],
    hw: [f64; 3],
    apart: HashMap<(usize, usize), I>,
    quadrics: HashMap<usize, Option<Quadric>>,
}

const ZERO: I = I { lo: 0.0, hi: 0.0 };

fn neg(x: I) -> I {
    I::new(-x.hi, -x.lo)
}

fn signed(x: I, way: f64) -> I {
    if way < 0.0 { neg(x) } else { x }
}

fn within(most: f64) -> I {
    I::new(-most, most)
}

fn linear(q: &Quadric) -> bool {
    q[4..].iter().all(|x| x.lo == 0.0 && x.hi == 0.0)
}

fn times(p: &Quadric, q: &Quadric) -> Option<Quadric> {
    let constant = |p: &Quadric| p[1..].iter().all(|x| x.lo == 0.0 && x.hi == 0.0);
    if constant(p) {
        return Some(q.map(|x| mul_o(p[0], x)));
    }
    if constant(q) {
        return Some(p.map(|x| mul_o(q[0], x)));
    }
    if !(linear(p) && linear(q)) {
        return None;
    }
    let mut r = [ZERO; 10];
    r[0] = mul_o(p[0], q[0]);
    for k in 1..4 {
        r[k] = add_o(mul_o(p[0], q[k]), mul_o(p[k], q[0]));
    }
    for (k, &(i, j)) in SQUARES.iter().enumerate() {
        r[4 + k] = mul_o(p[1 + i], q[1 + j]);
        if i != j {
            r[4 + k] = add_o(r[4 + k], mul_o(p[1 + j], q[1 + i]));
        }
    }
    Some(r)
}

fn less(p: &Quadric, q: &Quadric) -> Quadric {
    std::array::from_fn(|k| sub_o(p[k], q[k]))
}

impl<'a> Twin<'a> {
    pub fn new(tape: &'a Tape, centre: &'a [I], over: &'a [G], mid: [f64; 3], hw: [f64; 3]) -> Twin<'a> {
        Twin { tape, centre, over, mid, hw, apart: HashMap::new(), quadrics: HashMap::new() }
    }

    /// Value i less value j, over the box.
    pub fn apart(&mut self, i: usize, j: usize) -> I {
        if i == j {
            return ZERO;
        }
        if let Some(&d) = self.apart.get(&(i, j)) {
            return d;
        }
        let (a, b) = (&self.over[i], &self.over[j]);
        let turns = std::array::from_fn(|k| sub_o(a.d[k], b.d[k]));
        let d = meet(sub_o(a.v, b.v), self.by_the_mean(self.centre[i], self.centre[j], turns));
        if self.apart.len() >= PAIRS {
            return d;
        }
        // Met again on the way down it is no better known than this.
        self.apart.insert((i, j), d);
        let d = [Self::one_quadric, Self::made_alike, Self::but_for_a_shift].iter().filter_map(|by| by(self, i, j)).filter(|x| !x.lo.is_nan() && !x.hi.is_nan()).fold(d, meet);
        self.apart.insert((i, j), d);
        d
    }

    /// The least a weighed sum of values, each with what is added to it, comes to over the box: of what each is made of by adding
    /// and scaling, so what the weights take away of one is gone, a round face's radius and all it curves by.
    pub fn sum_lower(&mut self, of: impl IntoIterator<Item = (usize, f64, I)>) -> f64 {
        const STEPS: usize = 96;
        let (mut rest, mut slopes) = (ZERO, [ZERO; 3]);
        let mut parts: Vec<(usize, I)> = Vec::new();
        let mut left: Vec<(usize, I)> = Vec::new();
        for (i, w, shift) in of {
            rest = add_o(rest, shift);
            left.push((i, I::point(w)));
        }
        let mut steps = 0;
        while let Some((i, w)) = left.pop() {
            steps += 1;
            if steps > STEPS {
                return f64::NEG_INFINITY;
            }
            let x = self.tape.ssa[i];
            let (a, b) = (x.a as usize, x.b as usize);
            let level = |k: usize| {
                let g = &self.over[k];
                (g.l == 0.0 && g.d.iter().all(|d| d.lo == 0.0 && d.hi == 0.0)).then_some(g.v)
            };
            if let Some(v) = level(i) {
                rest = add_o(rest, mul_o(w, v));
                continue;
            }
            match x.op {
                Op::Var(v @ (Var::X | Var::Y | Var::Z)) => {
                    let k = [Var::X, Var::Y, Var::Z].iter().position(|&u| u == v).expect("an axis");
                    rest = add_o(rest, mul_o(w, I::point(self.mid[k])));
                    slopes[k] = add_o(slopes[k], w);
                }
                Op::Tag(_) | Op::Lipschitz | Op::Real => left.push((a, w)),
                Op::Un(UnOp::Neg) => left.push((a, neg(w))),
                Op::Un(UnOp::Abs) if self.over[a].v.lo >= 0.0 => left.push((a, w)),
                Op::Un(UnOp::Abs) if self.over[a].v.hi <= 0.0 => left.push((a, neg(w))),
                Op::Bin(BinOp::Add) => left.extend([(a, w), (b, w)]),
                Op::Bin(BinOp::Sub) => left.extend([(a, w), (b, neg(w))]),
                Op::Bin(BinOp::Mul) if level(b).is_some() => left.push((a, mul_o(w, level(b).expect("level")))),
                Op::Bin(BinOp::Mul) if level(a).is_some() => left.push((b, mul_o(w, level(a).expect("level")))),
                Op::Bin(BinOp::Div) if level(b).is_some_and(|v| v.lo > 0.0 || v.hi < 0.0) => left.push((a, div_o(w, level(b).expect("level")))),
                _ => match parts.iter_mut().find(|p| p.0 == i) {
                    Some(p) => p.1 = add_o(p.1, w),
                    None => parts.push((i, w)),
                },
            }
        }
        // Each as the one weighed most, but for how far it is from it.
        if let Some(&(most, _)) = parts.iter().max_by(|a, b| mag(a.1).total_cmp(&mag(b.1))) {
            let mut all = ZERO;
            for (i, w) in parts {
                all = add_o(all, w);
                if i != most {
                    let d = self.apart(i, most);
                    rest = add_o(rest, mul_o(w, d));
                }
            }
            let g = &self.over[most];
            let range = meet(g.v, self.by_the_mean(self.centre[most], ZERO, g.d));
            rest = add_o(rest, mul_o(all, range));
        }
        let v = (0..3).fold(rest, |v, k| add_o(v, mul_o(slopes[k], within(self.hw[k])))).lo;
        if v.is_nan() { f64::NEG_INFINITY } else { v }
    }

    /// The mean value theorem, of a difference `turns` steep over the box, of two values at its centre.
    fn by_the_mean(&self, a: I, b: I, turns: [I; 3]) -> I {
        let most = sum_up((0..3).map(|k| match mag(turns[k]) {
            0.0 => 0.0,
            s => mul_up(s, self.hw[k]),
        }));
        if most.is_finite() { add_o(sub_o(a, b), within(most)) } else { I::ENTIRE }
    }

    fn one_quadric(&mut self, i: usize, j: usize) -> Option<I> {
        let (p, q) = (self.quadric(i)?, self.quadric(j)?);
        Some(self.range(&less(&p, &q)))
    }

    fn range(&self, q: &Quadric) -> I {
        let mut v = q[0];
        for k in 0..3 {
            v = add_o(v, mul_o(q[1 + k], within(self.hw[k])));
        }
        for (k, &(i, j)) in SQUARES.iter().enumerate() {
            let most = mul_up(self.hw[i], self.hw[j]);
            v = add_o(v, mul_o(q[4 + k], I::new(if i == j { 0.0 } else { -most }, most)));
        }
        v
    }

    fn quadric(&mut self, i: usize) -> Option<Quadric> {
        if let Some(q) = self.quadrics.get(&i) {
            return *q;
        }
        let x = self.tape.ssa[i];
        let (a, b) = (x.a as usize, x.b as usize);
        let g = &self.over[i];
        let q = if g.l == 0.0 && g.d.iter().all(|d| d.lo == 0.0 && d.hi == 0.0) {
            Some(std::array::from_fn(|k| if k == 0 { g.v } else { ZERO }))
        } else {
            match x.op {
                Op::Var(v @ (Var::X | Var::Y | Var::Z)) => {
                    let at = [Var::X, Var::Y, Var::Z].iter().position(|&w| w == v)?;
                    Some(std::array::from_fn(|k| if k == 0 { I::point(self.mid[at]) } else { I::point(f64::from(u8::from(k == 1 + at))) }))
                }
                Op::Tag(_) | Op::Lipschitz | Op::Real => self.quadric(a),
                Op::Un(UnOp::Neg) => self.quadric(a).map(|q| q.map(neg)),
                Op::Un(UnOp::Square) => self.quadric(a).and_then(|q| times(&q, &q)),
                Op::Bin(BinOp::Add) => self.quadric(a).zip(self.quadric(b)).map(|(p, q)| std::array::from_fn(|k| add_o(p[k], q[k]))),
                Op::Bin(BinOp::Sub) => self.quadric(a).zip(self.quadric(b)).map(|(p, q)| less(&p, &q)),
                Op::Bin(BinOp::Mul) => self.quadric(a).zip(self.quadric(b)).and_then(|(p, q)| times(&p, &q)),
                _ => None,
            }
        }
        .filter(|q| q.iter().all(|x| x.is_finite()));
        self.quadrics.insert(i, q);
        q
    }

    /// i less j, where either is another value and what reads no point: an allowance, or a face moved along itself.
    fn but_for_a_shift(&mut self, i: usize, j: usize) -> Option<I> {
        let of = |i: usize| -> Option<(usize, I)> {
            let x = self.tape.ssa[i];
            let level = |k: u32| {
                let g = &self.over[k as usize];
                (g.l == 0.0 && g.d.iter().all(|d| d.lo == 0.0 && d.hi == 0.0)).then_some(g.v)
            };
            match x.op {
                Op::Bin(BinOp::Add) => level(x.b).map(|v| (x.a as usize, v)).or_else(|| level(x.a).map(|v| (x.b as usize, v))),
                Op::Bin(BinOp::Sub) => level(x.b).map(|v| (x.a as usize, neg(v))),
                _ => None,
            }
        };
        let (a, b) = (of(i), of(j));
        let (d, by) = match (a, b) {
            (Some((a, u)), _) => (self.apart(a, j), u),
            (_, Some((b, v))) => (self.apart(i, b), neg(v)),
            _ => return None,
        };
        Some(add_o(d, by))
    }

    /// i less j, by what each is made of.
    fn made_alike(&mut self, i: usize, j: usize) -> Option<I> {
        let (x, y) = (self.tape.ssa[i], self.tape.ssa[j]);
        let through = |op: Op| matches!(op, Op::Tag(_) | Op::Lipschitz | Op::Real);
        let (a, b, c, e) = (x.a as usize, x.b as usize, y.a as usize, y.b as usize);
        if through(x.op) {
            return Some(self.apart(a, j));
        }
        if through(y.op) {
            return Some(self.apart(i, c));
        }
        match (x.op, y.op) {
            (Op::Un(p), Op::Un(q)) if p == q => {
                let d = self.apart(a, c);
                let [u, v, r, s] = [a, c, i, j].map(|k| self.over[k].v);
                match p {
                    UnOp::Neg => Some(neg(d)),
                    UnOp::Deg | UnOp::Rad => Some(un(p, d)),
                    // u^2 - v^2 = (u - v) (u + v), and so of their roots.
                    UnOp::Square => Some(mul_o(d, add_o(u, v))),
                    UnOp::Sqrt => (u.lo >= 0.0 && v.lo >= 0.0 && add_o(r, s).lo > 0.0).then(|| div_o(d, add_o(r, s))),
                    UnOp::Abs => Some(meet(within(mag(d)), self.one_thread(a, c).unwrap_or(I::ENTIRE))),
                    UnOp::Sin | UnOp::Cos => Some(within(mag(d))),
                    UnOp::Floor => (r.lo == r.hi && s.lo == s.hi).then(|| sub_o(r, s)),
                    _ => None,
                }
            }
            (Op::Bin(BinOp::Atan2), Op::Bin(BinOp::Atan2)) => {
                let cut = |x: Ins| (self.over[x.b as usize].v.lo <= 0.0) && self.over[x.a as usize].v.contains(0.0);
                if cut(x) || cut(y) { None } else { self.one_angle(i, j, 1.0) }
            }
            (Op::Bin(p), Op::Bin(q)) if p == q => {
                let mut by = |c: usize, e: usize| -> Option<I> {
                    Some(match p {
                        BinOp::Add => add_o(self.apart(a, c), self.apart(b, e)),
                        BinOp::Sub => sub_o(self.apart(a, c), self.apart(b, e)),
                        // a b - c e = (a - c) b + c (b - e)
                        BinOp::Mul => add_o(mul_o(self.apart(a, c), self.over[b].v), mul_o(self.over[c].v, self.apart(b, e))),
                        BinOp::Div => {
                            let (v, w) = (self.over[b].v, self.over[e].v);
                            let whole = |v: I| v.lo > 0.0 || v.hi < 0.0;
                            if !(whole(v) && whole(w)) {
                                return None;
                            }
                            // a / b - c / e = ((a - c) - (c / e) (b - e)) / b
                            div_o(sub_o(self.apart(a, c), mul_o(self.over[j].v, self.apart(b, e))), v)
                        }
                        BinOp::Min | BinOp::Max => hull(self.apart(a, c), self.apart(b, e)),
                        _ => return None,
                    })
                };
                let straight = by(c, e)?;
                match p {
                    BinOp::Add | BinOp::Mul | BinOp::Min | BinOp::Max => Some(meet(straight, by(e, c)?)),
                    _ => Some(straight),
                }
            }
            _ => None,
        }
    }

    /// |a - floor(a) - 1/2|, a thread's height at a turns: it repeats each turn, is the same either way round and
    /// climbs no faster than a, so two of them are no further apart than their turns are, whole ones aside, told
    /// the same way round (one axis up the thread, the other down it).
    fn one_thread(&mut self, i: usize, j: usize) -> Option<I> {
        let turns = |i: usize| -> Option<usize> {
            let ssa = &self.tape.ssa;
            let (x, half) = (ssa[i], |k: u32| matches!(ssa[k as usize].op, Op::Const(0.5)));
            let y = ssa[x.a as usize];
            let whole = ssa[y.b as usize];
            let sub = |op: Op| matches!(op, Op::Bin(BinOp::Sub));
            (sub(x.op) && half(x.b) && sub(y.op) && matches!(whole.op, Op::Un(UnOp::Floor)) && whole.a == y.a).then_some(y.a as usize)
        };
        let (a, b) = (turns(i)?, turns(j)?);
        let but_whole = |d: I| {
            let whole = d.mid().round();
            if whole.is_finite() { mag(sub_o(d, I::point(whole))) } else { f64::INFINITY }
        };
        let most = [1.0, -1.0].into_iter().filter_map(|way| self.but_for_turns(a, b, way)).filter(|x| x.1 == 1.0).map(|x| but_whole(x.0)).fold(f64::INFINITY, f64::min);
        Some(within(most.min(but_whole(self.apart(a, b)))))
    }

    /// i less `way` (1 or -1) times j but for whole turns, and what a turn is in them: an angle jumps by one across
    /// its cut.
    fn but_for_turns(&mut self, i: usize, j: usize, way: f64) -> Option<(I, f64)> {
        let (x, y) = (self.tape.ssa[i], self.tape.ssa[j]);
        let (a, b, c, e) = (x.a as usize, x.b as usize, y.a as usize, y.b as usize);
        match (x.op, y.op) {
            // A turn in radians is no float: only its degrees are told.
            (Op::Un(UnOp::Deg), Op::Un(UnOp::Deg)) => Some((un(UnOp::Deg, self.one_angle(a, c, way)?), 360.0)),
            (Op::Bin(BinOp::Div), Op::Bin(BinOp::Div)) => match (self.tape.ssa[b].op, self.tape.ssa[e].op) {
                (Op::Const(k), Op::Const(l)) if k == l && k > 0.0 => {
                    let (d, turn) = self.but_for_turns(a, c, way)?;
                    (turn % k == 0.0).then(|| (div_o(d, I::point(k)), turn / k))
                }
                _ => None,
            },
            (Op::Bin(op @ (BinOp::Add | BinOp::Sub)), Op::Bin(q)) if op == q => {
                let (d, turn) = self.but_for_turns(a, c, way)?;
                let (p, q) = (self.quadric(b)?, self.quadric(e)?.map(|x| signed(x, way)));
                let rest = self.range(&less(&p, &q));
                Some((if op == BinOp::Add { add_o(d, rest) } else { sub_o(d, rest) }, turn))
            }
            _ => None,
        }
    }

    /// Two angles about one axis but for whole turns, from two directions square to it, told `way` round: their slopes,
    /// (u grad v - v grad u) / (u^2 + v^2), are one whichever way u and v are turned about it.
    fn one_angle(&mut self, i: usize, j: usize, way: f64) -> Option<I> {
        let mut of = |i: usize| -> Option<([Quadric; 3], I, Quadric)> {
            let x = self.tape.ssa[i];
            if !matches!(x.op, Op::Bin(BinOp::Atan2)) {
                return None;
            }
            let (sin, cos) = (self.over[x.a as usize].v, self.over[x.b as usize].v);
            let (v, u) = (self.quadric(x.a as usize).filter(linear)?, self.quadric(x.b as usize).filter(linear)?);
            let across = std::array::from_fn(|k| {
                let slope = |q: &Quadric| std::array::from_fn(|n| if n == 0 { q[1 + k] } else { ZERO });
                less(&times(&u, &slope(&v)).unwrap_or([I::ENTIRE; 10]), &times(&v, &slope(&u)).unwrap_or([I::ENTIRE; 10]))
            });
            let (uu, vv) = (times(&u, &u)?, times(&v, &v)?);
            let square = std::array::from_fn(|k| add_o(uu[k], vv[k]));
            let r = add_o(un(UnOp::Square, sin), un(UnOp::Square, cos));
            (r.lo > 0.0).then_some((across, r, square))
        };
        let ((a, r, rr), (b, s, ss)) = (of(i)?, of(j)?);
        let b = b.map(|q| q.map(|x| signed(x, way)));
        let wide = self.range(&less(&rr, &ss));
        // a / r - b / s = ((a - b) - (b / s) (r - s)) / r
        let turns = std::array::from_fn(|k| div_o(sub_o(self.range(&less(&a[k], &b[k])), mul_o(div_o(self.range(&b[k]), s), wide)), r));
        Some(self.by_the_mean(self.centre[i], signed(self.centre[j], way), turns))
    }
}
