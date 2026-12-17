//! Where a tape is continuous, and how far float rounding takes its values
//! from the reals they stand for.

use super::{BOTH, FIRST, Ins, Op, SECOND, Tape};
use crate::graph::{BinOp, UnOp};

/// The operations `Tape::rounding` bounds no error of, whatever their operands: its last case, for any
/// values.
fn unrounded(op: Op) -> bool {
    !matches!(
        op,
        Op::Var(_)
            | Op::Const(_)
            | Op::Frame
            | Op::Within(_)
            | Op::Tag(_)
            | Op::Lipschitz
            | Op::Real
            | Op::Read
            | Op::Deriv(_)
            | Op::Select
            | Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sin | UnOp::Cos | UnOp::Deg | UnOp::Rad | UnOp::Floor | UnOp::Square | UnOp::Sqrt)
            | Op::Bin(BinOp::Min | BinOp::Max | BinOp::Add | BinOp::Sub | BinOp::Emax | BinOp::Atan2 | BinOp::Mul | BinOp::Div)
    )
}

/// The operands `Tape::rounding` carries an instruction's rounding from.
fn carried(ins: &Ins) -> ([u32; 3], usize) {
    match ins.op {
        Op::Frame => ([0; 3], 0),
        Op::Within(_) => ([ins.c, 0, 0], 1),
        Op::Read | Op::Deriv(_) | Op::Lipschitz => ([ins.a, 0, 0], 1),
        _ => ins.args(),
    }
}

/// The most selects `Tape::sample_sides` takes each way: a tape for every way of them all.
const SWITCHES: usize = 2;

impl Tape {
    /// x and y continuous (else the condition may jump past 0, never meeting x = y),
    /// its branches g(x) and g(y): where the condition is 0 they are one value.
    pub fn continuous_select(&self, i: usize, choices: &[u8]) -> bool {
        let ssa = &self.ssa;
        let strip = |j: usize| self.through(choices, j);
        let c = strip(ssa[i].a as usize);
        let (x, y) = match ssa[c].op {
            Op::Bin(BinOp::Sub) => (strip(ssa[c].a as usize), strip(ssa[c].b as usize)),
            _ => return false,
        };
        if !self.continuous(x, choices) || !self.continuous(y, choices) {
            return false;
        }
        fn alike(ssa: &[Ins], strip: &dyn Fn(usize) -> usize, x: usize, y: usize, p: usize, q: usize, seen: &mut std::collections::HashMap<(usize, usize), bool>) -> bool {
            let (p, q) = (strip(p), strip(q));
            if p == q || (p, q) == (x, y) || (p, q) == (y, x) {
                return true;
            }
            if let Some(&r) = seen.get(&(p, q)) {
                return r;
            }
            seen.insert((p, q), false);
            let (a, b) = (&ssa[p], &ssa[q]);
            let r = Tape::op_words(a.op) == Tape::op_words(b.op) && {
                let ((pa, k), (qa, _)) = (a.args(), b.args());
                let mut go = |i: usize, j: usize| alike(ssa, strip, x, y, pa[i] as usize, qa[j] as usize, seen);
                let commutes = matches!(a.op, Op::Bin(BinOp::Add | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax));
                (0..k).all(|j| go(j, j)) || commutes && go(0, 1) && go(1, 0)
            };
            seen.insert((p, q), r);
            r
        }
        alike(ssa, &strip, x, y, ssa[i].b as usize, ssa[i].c as usize, &mut std::collections::HashMap::new())
    }

    pub fn continuous(&self, j: usize, choices: &[u8]) -> bool {
        let n = self.ssa.len();
        let mut seen = vec![false; n];
        let mut stack = vec![j];
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            if let Some(a) = self.pick(choices, i) {
                stack.push(a as usize);
                continue;
            }
            let ins = &self.ssa[i];
            let next: &[u32] = match ins.op {
                // A number known within bounds is one constant (its identity's), whatever its
                // bounds' width.
                Op::Var(_) | Op::Const(_) | Op::Frame | Op::Within(_) => &[],
                Op::Tag(_) | Op::Lipschitz | Op::Real => &[ins.a],
                Op::Un(UnOp::Neg | UnOp::Abs | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Sin | UnOp::Cos | UnOp::Rad | UnOp::Deg) => &[ins.a],
                Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Min | BinOp::Max | BinOp::Emax) => &[ins.a, ins.b],
                _ => return false,
            };
            stack.extend(next.iter().map(|&a| a as usize));
        }
        true
    }

    /// Whether instruction j and every value it is computed from keep within bounds that end (`v`). Its
    /// operations are then the real numbers', none of them undefined (inf - inf and 0 times inf are 0:
    /// docs/IR.md, Value rules), so its rates, each operation's taken in turn, are its own.
    pub fn bounded(&self, j: usize, v: &dyn Fn(usize) -> crate::interval::I) -> bool {
        let mut seen = vec![false; self.ssa.len()];
        let mut stack = vec![j];
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            if !(v(i).lo.is_finite() && v(i).hi.is_finite()) {
                return false;
            }
            let (args, k) = self.ssa[i].args();
            stack.extend(args[..k].iter().map(|&a| a as usize));
        }
        true
    }

    /// How far instruction i's value as computed, each operation rounded to a double, may lie from the real
    /// number it is proven as (docs/IR.md, Value rules), wherever each instruction's value is within `v`.
    /// None if the operands or their error cannot be bounded. Round every positive contribution
    /// outward, including errors smaller than the least subnormal before they are added.
    pub fn rounding(&self, i: usize, v: &dyn Fn(usize) -> Option<crate::interval::I>) -> Option<f64> {
        self.rounding_in(i, &self.rounding_reads(i), v, None)
    }

    /// The instructions a sample's rounding is carried from, read once for every box of a tape. None where
    /// no box of the tape has a bound, so none need be bounded to find that: one of them is an operation
    /// no rounding is bounded for (a grid, a corner's reach).
    pub fn sample_cone(&self) -> Option<Vec<bool>> {
        let reads = self.rounding_reads(self.len() - 1);
        let bounded = self.ssa.iter().zip(&reads).all(|(ins, &read)| !read || !unrounded(ins.op));
        bounded.then_some(reads)
    }

    /// Whether the rounding carried through `cone` passes an atan2 of an operand that is rounded
    /// (`rounded`: its error is above 0 over any box). It is bounded off the atan2's cut alone: over no
    /// box the operand's error may cross the cut in.
    pub fn sample_turned(&self, cone: &[bool]) -> bool {
        let mut rounded = vec![false; self.len()];
        for (j, ins) in self.ssa.iter().enumerate().filter(|&(j, _)| cone[j]) {
            let r = |k: u32| rounded[k as usize];
            rounded[j] = match ins.op {
                Op::Bin(BinOp::Atan2) if r(ins.a) || r(ins.b) => return true,
                Op::Var(_) | Op::Const(_) | Op::Frame | Op::Un(UnOp::Floor) => false,
                Op::Within(_) => r(ins.c),
                Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Read | Op::Deriv(_) | Op::Un(UnOp::Neg | UnOp::Abs) => r(ins.a),
                Op::Bin(BinOp::Min | BinOp::Max) => r(ins.a) || r(ins.b),
                Op::Select => r(ins.b) && r(ins.c),
                // Each adds an ulp or more of its value, or a library's error.
                _ => true,
            };
        }
        false
    }

    /// The tapes whose samples show this one's sign at a point, each with its `sample_cone`: the tape
    /// itself where its rounding has a bound, else the tape with each select whose condition has none (a
    /// corner's reach decides a fillet's fill) taken each way. Whichever way the real condition falls at
    /// a point, the field there is one of theirs: where every one's sample is past its own rounding
    /// bound on one side of 0, the field is on that side. None where a value no rounding is bounded for
    /// is read past such selects, or by more than `SWITCHES` of them.
    pub fn sample_sides(&self) -> Option<Vec<(std::borrow::Cow<'_, Tape>, Vec<bool>)>> {
        self.sample_sides_with_switches().map(|(sides, _)| sides)
    }

    /// Like [`Self::sample_sides`], also returning the `Op::Select` SSA indices that were split on
    /// (bit `k` of side index `ways` is `0` for `FIRST` and `1` for `SECOND` on `switches[k]`).
    pub fn sample_sides_with_switches(&self) -> Option<(Vec<(std::borrow::Cow<'_, Tape>, Vec<bool>)>, Vec<usize>)> {
        use std::borrow::Cow;
        let reads = self.rounding_reads(self.len() - 1);
        // A value no box bounds the rounding of. A switch is read as either branch may be: a tape that
        // still reads such a value under its choices has no cone, found below.
        let mut loose = vec![false; self.len()];
        let mut switches = Vec::new();
        for (j, ins) in self.ssa.iter().enumerate().filter(|&(j, _)| reads[j]) {
            let (args, n) = carried(ins);
            loose[j] = match ins.op {
                Op::Select if loose[ins.a as usize] => {
                    switches.push(j);
                    false
                }
                op => unrounded(op) || args[..n].iter().any(|&a| loose[a as usize]),
            };
        }
        if loose[self.len() - 1] || switches.len() > SWITCHES {
            return None;
        }
        if switches.is_empty() {
            return Some((vec![(Cow::Borrowed(self), reads)], switches));
        }
        let sides: Option<Vec<_>> = (0..1usize << switches.len())
            .map(|ways| {
                let mut choices = vec![BOTH; self.len()];
                for (k, &j) in switches.iter().enumerate() {
                    choices[j] = if ways >> k & 1 == 0 { FIRST } else { SECOND };
                }
                let side = self.simplify(&choices);
                let cone = side.sample_cone()?;
                Some((Cow::Owned(side), cone))
            })
            .collect();
        sides.map(|s| (s, switches))
    }

    /// Conditional bound for point sampling, over the tape's `sample_cone`. Check the marked operands per
    /// lane before trusting a select's branch or a floor's integer.
    pub fn sample_rounding(&self, cone: &[bool], vals: &[crate::interval::I]) -> (f64, Vec<f64>) {
        let mut guards = Vec::new();
        let error = self.rounding_in(self.len() - 1, cone, &|i| Some(vals[i]), Some(&mut guards));
        match error {
            Some(error) => (error, guards),
            None => (f64::INFINITY, Vec::new()),
        }
    }

    /// Instruction i and each value its rounding is carried from.
    fn rounding_reads(&self, i: usize) -> Vec<bool> {
        let mut need = vec![false; i + 1];
        let mut stack = vec![i];
        while let Some(k) = stack.pop() {
            if need[k] {
                continue;
            }
            need[k] = true;
            let (args, n) = carried(&self.ssa[k]);
            for &a in &args[..n] {
                if (a as usize) <= i && !need[a as usize] {
                    stack.push(a as usize);
                }
            }
        }
        need
    }

    fn rounding_in(&self, i: usize, need: &[bool], v: &dyn Fn(usize) -> Option<crate::interval::I>, mut guards: Option<&mut Vec<f64>>) -> Option<f64> {
        use crate::interval::{I, add_up, div_o, mag, mul_up, sqrt_up, sub_o};
        let mut err = vec![0.0; i + 1];
        for (j, ins) in self.ssa[..=i].iter().enumerate() {
            if !need[j] {
                continue;
            }
            let vj = v(j).filter(|r| r.is_finite() && r.lo <= r.hi)?;
            let e = |k: u32| err[k as usize];
            let arg = |k: u32| v(k as usize);
            // Error carried through the real operation, and ulps allowed for its implementation.
            let (carried, ulps) = match ins.op {
                Op::Var(_) | Op::Const(_) | Op::Frame => (0.0, 0),
                Op::Within(_) => (add_up(mag(sub_o(vj, arg(ins.c)?)), e(ins.c)), 0),
                Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Read | Op::Deriv(_) | Op::Un(UnOp::Neg | UnOp::Abs) => (e(ins.a), 0),
                Op::Bin(BinOp::Min | BinOp::Max) => (e(ins.a).max(e(ins.b)), 0),
                Op::Bin(BinOp::Add | BinOp::Sub) => (add_up(e(ins.a), e(ins.b)), 1),
                // emax is 1-Lipschitz in each argument, including where max meets hypot.
                Op::Bin(BinOp::Emax) => (add_up(e(ins.a), e(ins.b)), 4),
                Op::Un(UnOp::Sin | UnOp::Cos) => (e(ins.a), 4),
                // libm's atan2 uses argument reduction around pi. Bound its
                // absolute library error at pi even for angles near zero.
                Op::Bin(BinOp::Atan2) => {
                    let library = 4.0 * (std::f64::consts::PI.next_up() - std::f64::consts::PI);
                    let (ey, ex) = (e(ins.a), e(ins.b));
                    if ey == 0.0 && ex == 0.0 {
                        (library, 0)
                    } else {
                        // The operands as read and as proven both lie in their bounds widened by their
                        // errors: a box. Right of the y axis, or above or below the x axis, it is off the
                        // cut (y = 0, x <= 0) and the origin, the angle is smooth over it and turns at
                        // 1 / r radians a unit: between the two, at most the step (within ey + ex) over
                        // the box's least distance from the origin, at least its distance from an axis.
                        let wide = |r: I, e: f64| I::new(sub_o(I::point(r.lo), I::point(e)).lo, add_up(r.hi, e));
                        let (y, x) = (wide(arg(ins.a)?, ey), wide(arg(ins.b)?, ex));
                        let off = x.lo.max(y.lo).max(-y.hi);
                        if !(off > 0.0) {
                            return None;
                        }
                        (add_up(div_o(I::point(add_up(ey, ex)), I::point(off)).hi, library), 0)
                    }
                }
                Op::Un(op @ (UnOp::Deg | UnOp::Rad)) => {
                    let factor = if op == UnOp::Deg { crate::interval::DEG } else { crate::interval::RAD };
                    let carried = add_up(mul_up(factor.hi, e(ins.a)), mul_up(factor.hi - factor.lo, mag(arg(ins.a)?)));
                    (carried, 1)
                }
                Op::Un(UnOp::Floor) => {
                    let error = e(ins.a);
                    if error > 0.0 {
                        let guard = guards.as_deref_mut()?;
                        guard.resize(self.len(), 0.0);
                        guard[j] = error;
                    }
                    (0.0, 0)
                }
                Op::Bin(BinOp::Mul) => {
                    let (a, b) = (e(ins.a), e(ins.b));
                    (add_up(add_up(mul_up(a, mag(arg(ins.b)?)), mul_up(b, mag(arg(ins.a)?))), mul_up(a, b)), 1)
                }
                Op::Un(UnOp::Square) => {
                    let a = e(ins.a);
                    (add_up(mul_up(2.0, mul_up(mag(arg(ins.a)?), a)), mul_up(a, a)), 1)
                }
                Op::Un(UnOp::Sqrt) => {
                    let a = e(ins.a);
                    let lower = arg(ins.a)?.lo.max(0.0).sqrt().next_down();
                    let mut bound = sqrt_up(a);
                    if lower > 0.0 {
                        bound = bound.min(div_o(I::point(a), I::point(lower)).hi);
                    }
                    (bound, 1)
                }
                // (a' / b') - (a / b) = ((a' - a) - (a / b)(b' - b)) / b'.
                Op::Bin(BinOp::Div) => {
                    let den = arg(ins.b)?;
                    let lower = sub_o(I::point(den.lo.max(-den.hi)), I::point(e(ins.b))).lo;
                    if lower <= 0.0 {
                        return None;
                    }
                    let top = add_up(e(ins.a), mul_up(mag(vj), e(ins.b)));
                    (div_o(I::point(top), I::point(lower)).hi, 1)
                }
                Op::Select => {
                    let c = arg(ins.a)?;
                    let ec = e(ins.a);
                    let selected = if c.hi < -ec {
                        e(ins.b)
                    } else if c.lo >= ec {
                        e(ins.c)
                    } else if ec == 0.0 {
                        e(ins.b).max(e(ins.c))
                    } else if let Some(guards) = guards.as_deref_mut() {
                        guards.resize(self.len(), 0.0);
                        guards[j] = ec;
                        e(ins.b).max(e(ins.c))
                    } else {
                        add_up(e(ins.b).max(e(ins.c)), mag(sub_o(arg(ins.b)?, arg(ins.c)?)))
                    };
                    (selected, 0)
                }
                _ => return None,
            };
            let error = if ulps == 0 {
                carried
            } else {
                let size = add_up(mag(vj), carried);
                // ULP spacing can double within four steps at a binade boundary.
                let upper = (0..ulps).fold(size, |x, _| x.next_up());
                if !upper.is_finite() {
                    return None;
                }
                add_up(carried, upper - size)
            };
            if !error.is_finite() {
                return None;
            }
            err[j] = error;
        }
        Some(err[i])
    }
}
