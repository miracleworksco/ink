use super::{BUDGET, fixed_q, small};
use crate::eval::context::{Ctx, fixed};
use crate::eval::seam::{float, int, quarter_turn, zero};
use crate::graph::{BinOp, UnOp, Var};
use crate::tape::{Op, Tape};
use num_rational::BigRational as Q;
use std::collections::HashMap;

/// Degree conversion keeps pi exact; sine and cosine at quarter turns give
/// rationals back.
#[derive(Clone, PartialEq, Eq)]
struct Exact {
    q: Q,
    pi: i16,
}

impl Exact {
    fn new(q: Q, pi: i16) -> Self {
        let pi = if q == *zero() { 0 } else { pi };
        Self { q, pi }
    }

    fn integer(n: i128) -> Self {
        Self::new(int(n), 0)
    }

    fn bin(&self, op: BinOp, b: &Self) -> Option<Self> {
        let (p, q) = (&self.q, &b.q);
        Some(match op {
            BinOp::Add | BinOp::Sub if *q == *zero() => self.clone(),
            BinOp::Add if *p == *zero() => b.clone(),
            BinOp::Sub if *p == *zero() => Self::new(-q, b.pi),
            BinOp::Add if self.pi == b.pi => Self::new(p + q, self.pi),
            BinOp::Sub if self.pi == b.pi => Self::new(p - q, self.pi),
            BinOp::Mul => Self::new(p * q, self.pi.checked_add(b.pi)?),
            BinOp::Div if *q != *zero() => Self::new(p / q, self.pi.checked_sub(b.pi)?),
            _ => return None,
        })
    }

    fn un(&self, op: UnOp) -> Option<Self> {
        let a = &self.q;
        Some(match op {
            UnOp::Neg => Self::new(-a, self.pi),
            UnOp::Abs => Self::new(if *a < *zero() { -a } else { a.clone() }, self.pi),
            UnOp::Square => self.bin(BinOp::Mul, self)?,
            UnOp::Rad => Self::new(a / int(180), self.pi.checked_add(1)?),
            UnOp::Deg => Self::new(a * int(180), self.pi.checked_sub(1)?),
            UnOp::Sin | UnOp::Cos if *a == *zero() || self.pi == 1 => Self::integer(quarter_turn(a, op == UnOp::Cos)?.into()),
            _ => return None,
        })
    }
}

#[derive(Clone)]
struct Limits {
    ends: [Option<Exact>; 2],
    affine: bool,
}

impl Limits {
    fn constant(x: Exact) -> Self {
        Self { ends: [Some(x.clone()), Some(x)], affine: true }
    }

    fn constant_value(&self) -> Option<&Exact> {
        let a = self.ends[0].as_ref()?;
        (self.affine && self.ends[1].as_ref() == Some(a)).then_some(a)
    }

    fn affine_ends(&self) -> Result<[&Exact; 2], Unproved> {
        match &self.ends {
            [Some(a), Some(b)] if self.affine => Ok([a, b]),
            _ => Err(Unsupported),
        }
    }

    fn bin_ends(&self, op: BinOp, b: &Self) -> [Option<Exact>; 2] {
        std::array::from_fn(|k| {
            let (a, b) = (self.ends[k].as_ref(), b.ends[k].as_ref());
            // Even an unknown limit here is finite: the open piece is built only from
            // finite, continuous operations.
            if op == BinOp::Mul && a.into_iter().chain(b).any(|x| x.q == *zero()) {
                return Some(Exact::integer(0));
            }
            a?.bin(op, b?)
        })
    }
}

enum Unproved {
    Split(Q),
    Unsupported,
}

use Unproved::{Split, Unsupported};

/// The open run takes the branch inside the interval even where an end takes
/// another.
struct Piece<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    time: &'a [Q; 2],
    seen: Vec<Option<Limits>>,
    fixed: &'a mut HashMap<usize, f64>,
    budget: &'a mut usize,
    /// Only at a switch can the point value differ from the open limit.
    checks: [bool; 2],
}

impl<'a> Piece<'a> {
    fn new(tape: &'a Tape, ctx: &'a Ctx, time: &'a [Q; 2], fixed: &'a mut HashMap<usize, f64>, budget: &'a mut usize) -> Self {
        Self { tape, ctx, time, seen: vec![None; tape.ssa.len()], fixed, budget, checks: [false; 2] }
    }

    fn read(&mut self, i: u32) -> Result<Limits, Unproved> {
        let i = i as usize;
        if let Some(v) = &self.seen[i] {
            return Ok(v.clone());
        }
        *self.budget = self.budget.checked_sub(1).ok_or(Unsupported)?;
        let mut v = self.expression(i)?;
        // An end too large to compare is dropped, not the piece: a switch or check
        // there then fails as unproved.
        for end in &mut v.ends {
            if end.as_ref().is_some_and(|x| !small(&x.q)) {
                *end = None;
                v.affine = false;
            }
        }
        self.seen[i] = Some(v.clone());
        Ok(v)
    }

    fn negative(&mut self, v: &Limits) -> Result<bool, Unproved> {
        let [left, right] = v.affine_ends()?;
        let (a, b) = (&left.q, &right.q);
        let z = int(0);
        if (a < &z && b > &z) || (a > &z && b < &z) {
            if left.pi != right.pi {
                return Err(Unsupported);
            }
            return Err(Split(&self.time[0] + (&self.time[1] - &self.time[0]) * a / (a - b)));
        }
        self.checks[0] |= a == &z && b != &z;
        self.checks[1] |= b == &z && a != &z;
        Ok(a < &z || b < &z)
    }

    fn expression(&mut self, i: usize) -> Result<Limits, Unproved> {
        let ins = self.tape.ssa[i];
        match ins.op {
            Op::Var(Var::T) => Ok(Limits { ends: self.time.clone().map(|q| Some(Exact::new(q, 0))), affine: true }),
            Op::Tag(_) | Op::Real | Op::Deriv(3) => self.read(ins.a),
            _ if fixed(self.tape, self.ctx, i) => Ok(Limits::constant(Exact::new(fixed_q(self.tape, self.ctx, i, self.fixed).ok_or(Unsupported)?, 0))),
            Op::Un(op) => {
                let v = self.read(ins.a)?;
                if op == UnOp::Floor {
                    let [a, b] = v.affine_ends()?;
                    if a.pi != 0 || b.pi != 0 {
                        return Err(Unsupported);
                    }
                    let floor = (&a.q).min(&b.q).floor();
                    let next = Exact::new(&floor + int(1), 0);
                    let ends = v.ends.map(|x| x?.bin(BinOp::Sub, &next));
                    self.negative(&Limits { ends, affine: true })?;
                    return Ok(Limits::constant(Exact::new(floor, 0)));
                }
                let affine = match op {
                    UnOp::Neg | UnOp::Rad | UnOp::Deg => v.affine,
                    UnOp::Abs | UnOp::Square | UnOp::Sin | UnOp::Cos => v.constant_value().is_some(),
                    _ => return Err(Unsupported),
                };
                Ok(Limits { ends: v.ends.map(|x| x?.un(op)), affine })
            }
            Op::Bin(op) => {
                let (a, b) = (self.read(ins.a)?, self.read(ins.b)?);
                let affine = a.affine && b.affine;
                if matches!(op, BinOp::Min | BinOp::Max) {
                    let ends = a.bin_ends(BinOp::Sub, &b);
                    let below = self.negative(&Limits { ends, affine })?;
                    return Ok(if below == (op == BinOp::Min) { a } else { b });
                }
                let affine = match op {
                    BinOp::Add | BinOp::Sub => affine,
                    BinOp::Mul => a.constant_value().is_some() && b.affine || b.constant_value().is_some() && a.affine,
                    BinOp::Div if b.constant_value().is_some_and(|x| x.q != *zero()) => a.affine,
                    _ => return Err(Unsupported),
                };
                let ends = a.bin_ends(op, &b);
                Ok(Limits { ends, affine })
            }
            Op::Select => {
                let c = self.read(ins.a)?;
                let branch = if self.negative(&c)? { ins.b } else { ins.c };
                self.read(branch)
            }
            _ => Err(Unsupported),
        }
    }
}

/// Compares the exact left limit, point value and right limit of the whole
/// expression wherever its formula switches.
pub(in crate::eval) fn continuous(tape: &Tape, ctx: &Ctx, span: (f64, f64)) -> Option<()> {
    let mut time = vec![[float(span.0)?, float(span.1)?]];
    let mut fixed = HashMap::new();
    let mut budget = 4 * BUDGET;
    let roots = || std::iter::once(tape.ssa.len() as u32 - 1).chain(tape.ssa.iter().filter(|ins| matches!(ins.op, Op::Deriv(3))).map(|ins| ins.b));
    while let Some(ends) = time.pop() {
        let mut open = Piece::new(tape, ctx, &ends, &mut fixed, &mut budget);
        match roots().map(|i| open.read(i)).collect::<Result<Vec<_>, _>>() {
            Ok(limits) => {
                let checks = open.checks;
                for (k, t) in ends.iter().enumerate() {
                    if !checks[k] {
                        continue;
                    }
                    let point = [t.clone(), t.clone()];
                    let mut at = Piece::new(tape, ctx, &point, &mut fixed, &mut budget);
                    for (i, limit) in roots().zip(&limits) {
                        if at.read(i).ok()?.ends[0].as_ref()? != limit.ends[k].as_ref()? {
                            return None;
                        }
                    }
                }
            }
            Err(Split(t)) if small(&t) => time.extend([[ends[0].clone(), t.clone()], [t, ends[1].clone()]]),
            Err(_) => return None,
        }
    }
    Some(())
}
