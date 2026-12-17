//! Real polynomial identities propose coincident switches. For evaluated
//! conditions, each inexact operation has its own rounded value. Only shared
//! rounded values and exact scalings can cancel in that representation.

use super::context::{Ctx, eval_fixed, fixed, input_in};
use super::range::{Floats, evaluated_bound};
use super::seam::{float, int, zero};
use crate::graph::{BinOp, UnOp, Var};
use crate::interval::I;
use crate::tape::{Op, Tape};
use num_rational::BigRational as Q;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// Atoms below are x, y, z, t and the params; from here, instructions.
const NODE: u64 = 1 << 40;
const MAX_TERMS: usize = 32;
const MAX_DEGREE: u32 = 16;
const MAX_BITS: u64 = 1024;
/// One reader's proof work, over every condition read, root held, quotient
/// taken and sign bounded: instructions read, bounded or in a root's cone, terms
/// multiplied, pairings tried. A tape of many switches costs this at most, not
/// their number squared.
const MAX_WORK: usize = 1 << 14;

/// False, and nothing left, past the budget.
fn spend(work: &mut usize, n: usize) -> bool {
    let left = work.checked_sub(n);
    *work = left.unwrap_or(0);
    left.is_some()
}

fn bits(q: &Q) -> u64 {
    q.numer().bits().max(q.denom().bits())
}

/// `k` as plus or minus 2^e: a negation, or the scaling `Reader::round` keys
/// by, which then takes no gcd.
fn pow2(k: &Q) -> Option<(bool, i64)> {
    let (n, d) = (k.numer().magnitude(), k.denom().magnitude());
    let e = match (n.count_ones(), d.count_ones()) {
        (1, 1) if n.bits() == 1 => -(d.trailing_zeros()? as i64),
        (1, 1) if d.bits() == 1 => n.trailing_zeros()? as i64,
        _ => return None,
    };
    Some((*k < *zero(), e))
}

/// `q * (-1)^neg 2^e` in lowest terms: `q` is, and only twos come and go.
fn times_pow2(q: &Q, neg: bool, e: i64) -> Q {
    let (n, d) = (q.numer(), q.denom());
    let r = if e >= 0 {
        let c = d.trailing_zeros().unwrap_or(0).min(e as u64);
        Q::new_raw(n << (e as u64 - c) as usize, d >> c as usize)
    } else {
        let e = e.unsigned_abs();
        let c = n.trailing_zeros().unwrap_or(0).min(e);
        Q::new_raw(n >> c as usize, d << (e - c) as usize)
    };
    if neg { -r } else { r }
}

/// Powers of atoms, by atom.
type Mono = Vec<(u64, u32)>;

/// Lexicographic, the least atom first: an order products keep, so a quotient's
/// leading term is the quotient of the leading terms.
fn order(a: &Mono, b: &Mono) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        if x.0 != y.0 {
            return y.0.cmp(&x.0);
        }
        if x.1 != y.1 {
            return x.1.cmp(&y.1);
        }
    }
    a.len().cmp(&b.len())
}

fn times(a: &Mono, b: &Mono) -> Option<Mono> {
    let mut m: Mono = a.clone();
    for &(k, e) in b {
        match m.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += e,
            None => m.push((k, e)),
        }
    }
    m.sort_unstable_by_key(|x| x.0);
    (m.iter().map(|x| x.1).sum::<u32>() <= MAX_DEGREE).then_some(m)
}

fn over(a: &Mono, b: &Mono) -> Option<Mono> {
    let mut m = a.clone();
    for &(k, e) in b {
        let x = m.iter_mut().find(|x| x.0 == k)?;
        x.1 = x.1.checked_sub(e)?;
    }
    m.retain(|x| x.1 > 0);
    Some(m)
}

/// Terms from the greatest monomial down, none 0.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Poly(Vec<(Mono, Q)>);

impl Poly {
    fn constant(c: Q) -> Poly {
        Poly(if c == *zero() { Vec::new() } else { vec![(Vec::new(), c)] })
    }
    fn atom(k: u64) -> Poly {
        Poly(vec![(vec![(k, 1)], int(1))])
    }
    fn scale(mut self, k: &Q) -> Poly {
        if *k == *zero() {
            return Poly(Vec::new());
        }
        match pow2(k) {
            Some((neg, e)) => self.0.iter_mut().for_each(|t| t.1 = times_pow2(&t.1, neg, e)),
            None => self.0.iter_mut().for_each(|t| t.1 *= k),
        }
        self
    }
    fn add(self, o: Poly) -> Poly {
        let mut terms: Vec<(Mono, Q)> = Vec::with_capacity(self.0.len() + o.0.len());
        let (mut x, mut y) = (self.0.into_iter().peekable(), o.0.into_iter().peekable());
        loop {
            let take_x = match (x.peek(), y.peek()) {
                (None, None) => break,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (Some(a), Some(b)) => match order(&a.0, &b.0) {
                    Ordering::Equal => {
                        let (a, b) = (x.next().unwrap(), y.next().unwrap());
                        let q = a.1 + b.1;
                        if q != *zero() {
                            terms.push((a.0, q));
                        }
                        continue;
                    }
                    o => o == Ordering::Greater,
                },
            };
            terms.extend(if take_x { x.next() } else { y.next() });
        }
        Poly(terms)
    }
    fn by_term(&self, m: &Mono, c: &Q) -> Option<Poly> {
        self.0.iter().map(|t| Some((times(&t.0, m)?, &t.1 * c))).collect::<Option<_>>().map(Poly)
    }
    fn mul(&self, o: &Poly) -> Option<Poly> {
        for (p, k) in [(self, o), (o, self)] {
            if let [(m, k)] = k.0.as_slice()
                && m.is_empty()
            {
                return Some(p.clone().scale(k));
            }
        }
        if self.0.len() * o.0.len() > MAX_TERMS {
            return None;
        }
        o.0.iter().try_fold(Poly(Vec::new()), |sum, (m, c)| Some(sum.add(self.by_term(m, c)?)))
    }
    /// The exact quotient, where there is one within `work`: a step costs the
    /// terms it multiplies and merges, and stops at a coefficient past the cap
    /// (the remainder's, a product of two that fit, twice it).
    fn divided(&self, by: &Poly, work: &mut usize) -> Option<Poly> {
        let (lead, k) = by.0.first()?;
        over(&self.0.first()?.0, lead)?;
        let (mut rest, mut out) = (self.clone(), Vec::new());
        while let Some((m, c)) = rest.0.first() {
            let (m, c) = (over(m, lead)?, c / k);
            if out.len() == MAX_TERMS || bits(&c) > MAX_BITS || !spend(work, by.0.len() + rest.0.len()) {
                return None;
            }
            rest = rest.add(by.by_term(&m, &-c.clone())?);
            if rest.0.iter().any(|t| bits(&t.1) > 2 * MAX_BITS) {
                return None;
            }
            out.push((m, c));
        }
        Some(Poly(out))
    }
    fn small(&self) -> bool {
        self.0.len() <= MAX_TERMS && self.0.iter().all(|t| bits(&t.1) <= MAX_BITS)
    }
    fn degree(&self) -> u32 {
        self.0.iter().map(|t| t.0.iter().map(|x| x.1).sum()).max().unwrap_or(0)
    }
}

/// The condition is `poly` times a positive number, or a negative one (`neg`).
pub(super) struct Form {
    poly: Poly,
    pub neg: bool,
    evaluated: Option<(Mono, bool)>,
}

type Band = [Q; 2];

fn product(a: &Band, b: &Band) -> Band {
    let p = [&a[0] * &b[0], &a[0] * &b[1], &a[1] * &b[0], &a[1] * &b[1]];
    [p.iter().min().unwrap().clone(), p.iter().max().unwrap().clone()]
}

fn power(x: &Band, e: u32) -> Band {
    let (lo, hi) = (x[0].pow(e as i32), x[1].pow(e as i32));
    if e % 2 == 1 {
        [lo, hi]
    } else if x[0] <= *zero() && *zero() <= x[1] {
        [int(0), lo.max(hi)]
    } else {
        [lo.clone().min(hi.clone()), lo.max(hi)]
    }
}

pub(super) struct Reader<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    b: [I; 3],
    fixed: HashMap<usize, f64>,
    bands: HashMap<u64, Option<Band>>,
    rounded: HashMap<Poly, u64>,
    tiny: HashMap<usize, f64>,
    pub(super) plain: Floats<'a>,
    work: usize,
}

impl<'a> Reader<'a> {
    pub fn new(tape: &'a Tape, ctx: &'a Ctx, b: [I; 3]) -> Reader<'a> {
        Reader { tape, ctx, b, fixed: HashMap::new(), bands: HashMap::new(), rounded: HashMap::new(), tiny: HashMap::new(), plain: Floats::new(tape, ctx, b), work: MAX_WORK }
    }

    /// False past the budget: nothing more is read, divided or bounded.
    pub fn spend(&mut self, n: usize) -> bool {
        spend(&mut self.work, n)
    }

    /// Pays for the instructions `i` is made of, before its cone is built: false,
    /// and nothing left, where they are more than the work left.
    pub fn spend_cone(&mut self, i: usize) -> bool {
        let (mut seen, mut stack) = (HashSet::from([i]), vec![i]);
        while let Some(j) = stack.pop() {
            let (args, n) = self.tape.ssa[j].args();
            for &a in &args[..n] {
                if seen.insert(a as usize) {
                    stack.push(a as usize);
                }
            }
            if seen.len() > self.work {
                break;
            }
        }
        self.spend(seen.len())
    }

    /// `i`'s plain bound, and whether every value it is made of is finite in
    /// floats, anywhere in the box. Not proof work: the bound itself rests on it,
    /// and it costs each instruction once.
    pub fn plain(&mut self, i: usize) -> (I, bool) {
        self.plain.all(i)
    }

    /// Each reading of the condition is limited to 256 instructions.
    pub fn form(&mut self, c: usize) -> Option<Form> {
        let p = self.read(c, &mut 256, false)?;
        let lead = p.0.first().filter(|t| !t.0.is_empty())?.1.clone();
        let evaluated = self.evaluated_sign(c, &mut 256);
        Some(Form { neg: lead < *zero(), poly: p.scale(&lead.recip()), evaluated })
    }

    /// None where a value read, an input or an atom among them, may be infinite
    /// in floats somewhere in the box: a plain bound holds each float value.
    fn read(&mut self, i: usize, left: &mut usize, evaluated: bool) -> Option<Poly> {
        let (tape, ctx) = (self.tape, self.ctx);
        if fixed(tape, ctx, i) {
            let before = *left;
            let x = eval_fixed(tape, ctx, i, &mut self.fixed, Some(left));
            if !self.spend(before - *left) {
                return None;
            }
            return Some(Poly::constant(float(x?)?));
        }
        *left = left.checked_sub(1)?;
        if !self.spend(1) || !self.plain.of(i, &mut self.work)?.0.is_finite() {
            return None;
        }
        let ins = tape.ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        let f = match ins.op {
            Op::Var(v) => Some(Poly::atom(match v {
                Var::X => 0,
                Var::Y => 1,
                Var::Z => 2,
                Var::T => 3,
                Var::Param(p) => 4 + u64::from(p),
            })),
            Op::Tag(_) | Op::Real => Some(self.read(a, left, evaluated)?),
            Op::Un(UnOp::Neg) => Some(self.read(a, left, evaluated)?.scale(&-int(1))),
            Op::Un(UnOp::Square) => {
                let x = self.read(a, left, evaluated)?;
                x.mul(&x)
            }
            Op::Bin(BinOp::Add) => Some(self.read(a, left, evaluated)?.add(self.read(b, left, evaluated)?)),
            Op::Bin(BinOp::Sub) => Some(self.read(a, left, evaluated)?.add(self.read(b, left, evaluated)?.scale(&-int(1)))),
            Op::Bin(BinOp::Mul) => self.read(a, left, evaluated)?.mul(&self.read(b, left, evaluated)?),
            // x / 0 is 0: only a quotient by a nonzero constant is x / k.
            Op::Bin(BinOp::Div) => match self.read(b, left, evaluated)?.0.as_slice() {
                [(m, k)] if m.is_empty() => Some(self.read(a, left, evaluated)?.scale(&k.recip())),
                _ => None,
            },
            _ => None,
        };
        let Some(p) = f.filter(Poly::small) else { return Some(Poly::atom(NODE | i as u64)) };
        Some(if evaluated { self.round(i, p) } else { p })
    }

    /// Round to 53 bits with unbounded exponents. Here rounding commutes with
    /// any signed power of two. Track separately where subnormal rounding may
    /// change the actual result: both values must then be within `tiny` of zero.
    fn round(&mut self, i: usize, p: Poly) -> Poly {
        let ins = self.tape.ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        let tiny = |k| self.tiny.get(&k).copied().unwrap_or(0.0);
        let (ua, ub) = (tiny(a), tiny(b));
        let u = match ins.op {
            Op::Tag(_) | Op::Real | Op::Un(UnOp::Neg) => ua,
            Op::Bin(BinOp::Add | BinOp::Sub) => {
                // A tiny mismatched addend disappears identically beside a
                // float larger than 2^55 times it. Otherwise both sums are small.
                let reach = |u: f64, v: I| {
                    let big = u * 2f64.powi(55);
                    if v.lo.max(-v.hi) > big { 0.0 } else { 2.0 * big }
                };
                reach(ua, self.plain(b).0).max(reach(ub, self.plain(a).0))
            }
            Op::Bin(BinOp::Mul | BinOp::Div) | Op::Un(UnOp::Square) => {
                let b = if matches!(ins.op, Op::Un(_)) { a } else { b };
                if ua != 0.0 || tiny(b) != 0.0 {
                    // A product can amplify a subnormal discrepancy. Its
                    // evaluated result remains an atom shared by all its uses.
                    return Poly::atom(NODE | i as u64);
                }
                let integer = |v: I| v.lo == v.hi && v.lo.fract() == 0.0;
                if !matches!(ins.op, Op::Bin(BinOp::Div)) && (integer(self.plain(a).0) || integer(self.plain(b).0)) { 0.0 } else { f64::MIN_POSITIVE }
            }
            _ => 0.0,
        };
        let v = self.plain(i).0;
        if u > 0.0 && v.lo.max(-v.hi) <= u {
            self.tiny.insert(i, u);
        }
        let Some((_, lead)) = p.0.first() else { return p };
        let shift = |q: &Q| q.numer().trailing_zeros().unwrap() as i32 - q.denom().trailing_zeros().unwrap() as i32;
        let exponent = p.0.iter().filter(|(m, _)| !m.is_empty()).map(|(_, q)| shift(q)).min().unwrap_or_else(|| shift(lead));
        let sign = if lead < zero() { -int(1) } else { int(1) };
        let scale = sign * int(2).pow(exponent);
        let key = p.scale(&scale.recip());
        if let [(m, c)] = key.0.as_slice()
            && *c == int(1)
            && (m.is_empty() || matches!(m.as_slice(), [(_, 1)]))
        {
            return key.scale(&scale);
        }
        let next = 2 * NODE + self.rounded.len() as u64;
        Poly::atom(*self.rounded.entry(key).or_insert(next)).scale(&scale)
    }

    /// Lower bound on the magnitude of a nonzero float from this instruction.
    /// A sum close to zero has two nearly equal magnitudes. If one is at least
    /// m, both are then at least m/2 and their spacing is at least m * 2^-54.
    fn least_nonzero(&mut self, i: usize) -> f64 {
        let away = |v: I| v.lo.max(-v.hi).max(0.0);
        let mut least = away(self.plain(i).0).max(f64::from_bits(1));
        let ins = self.tape.ssa[i];
        if matches!(ins.op, Op::Bin(BinOp::Add | BinOp::Sub)) {
            let m = away(self.plain(ins.a as usize).0).max(away(self.plain(ins.b as usize).0));
            least = least.max((m * (0.25 * f64::EPSILON)).next_down());
        }
        least
    }

    fn evaluated_sign(&mut self, i: usize, left: &mut usize) -> Option<(Mono, bool)> {
        *left = left.checked_sub(1)?;
        if !self.spend(1) || !self.plain(i).0.is_finite() {
            return None;
        }
        let ins = self.tape.ssa[i];
        let (a, b) = (ins.a as usize, ins.b as usize);
        match ins.op {
            Op::Tag(_) | Op::Real => return self.evaluated_sign(a, left),
            Op::Un(UnOp::Neg) => return self.evaluated_sign(a, left).map(|(atom, neg)| (atom, !neg)),
            Op::Bin(op @ (BinOp::Mul | BinOp::Div)) => {
                for (v, k) in [(a, b), (b, a)] {
                    let factor = self.plain(k).0;
                    if !factor.is_finite() || !self.plain(v).0.is_finite() || factor.contains(0.0) || (op == BinOp::Div && v != a) {
                        continue;
                    }
                    let least = self.least_nonzero(v);
                    let nonzero = if op == BinOp::Mul { least * factor.lo.max(-factor.hi) } else { least / crate::interval::mag(factor) };
                    if nonzero > 0.0 {
                        return self.evaluated_sign(v, left).map(|(atom, neg)| (atom, neg ^ (factor.hi < 0.0)));
                    }
                }
            }
            _ => {}
        }
        let p = self.read(i, left, true)?;
        if self.tiny.contains_key(&i) {
            return Some((vec![(NODE | i as u64, 1)], false));
        }
        let (atom, coefficient) = p.0.first()?;
        Some((atom.clone(), coefficient < zero()))
    }

    /// Both normalized real forms may have been turned to face their groups.
    /// Compare the signs of the original evaluated expressions first.
    pub fn same_evaluation(x: &Form, y: &Form, opposed: bool) -> bool {
        x.evaluated.as_ref().zip(y.evaluated.as_ref()).is_some_and(|((a, an), (b, bn))| a == b && (an ^ bn) == opposed)
    }

    /// A real identity can couple branches which round differently. Cover the
    /// evaluated tape independently with every select free. For a single ranged
    /// input, refine only where the plain bound extends past the real one.
    pub fn include_floats(&mut self, mut bound: I) -> I {
        let out = self.tape.ssa.len() - 1;
        let wide = self.plain(out).0;
        let contained = |v: I, outer: I| outer.lo <= v.lo && v.hi <= outer.hi;
        if contained(wide, bound) {
            return bound;
        }
        let mut ranged = None;
        for ins in &self.tape.ssa {
            let Op::Var(var) = ins.op else { continue };
            let v = match var {
                Var::T => self.ctx.t_span.map_or(I::point(self.ctx.t), |(lo, hi)| I::new(lo, hi)),
                Var::Param(k) => self.ctx.param(k),
                _ => self.b[var.axis().unwrap()],
            };
            if !v.is_finite() {
                return crate::interval::hull(bound, wide);
            }
            if v.lo != v.hi {
                if ranged.is_some_and(|(other, _)| other != var) || matches!(var, Var::Param(k) if self.ctx.p_spans.is_derived(k)) {
                    return crate::interval::hull(bound, wide);
                }
                ranged = Some((var, v));
            }
        }
        let Some((var, range)) = ranged else { return crate::interval::hull(bound, wide) };
        let mut pending = vec![range];
        let mut values = Vec::new();
        while let Some(r) = pending.pop() {
            let mut b = self.b;
            let ctx = if let Some(axis) = var.axis() {
                b[axis] = r;
                std::borrow::Cow::Borrowed(self.ctx)
            } else {
                std::borrow::Cow::Owned(input_in(self.ctx, var, (r.lo, r.hi)))
            };
            if !self.spend(self.tape.ssa.len()) {
                return crate::interval::hull(bound, wide);
            }
            let v = evaluated_bound(self.tape, &ctx, b, &mut values);
            if r.lo == r.hi {
                bound = crate::interval::hull(bound, v);
                continue;
            }
            if contained(v, bound) {
                continue;
            }
            // Halve the number of floats, including for spans across hundreds
            // of binades or just a handful of subnormals.
            let m = if r.lo < 0.0 && r.hi >= 0.0 {
                0.0
            } else {
                let mid = r.lo.abs().to_bits().midpoint(r.hi.abs().to_bits());
                f64::from_bits(mid).copysign(r.lo + 0.0)
            }
            .clamp(r.lo, r.hi.next_down());
            pending.push(I::new(m.next_up(), r.hi));
            pending.push(I::new(r.lo, m));
        }
        bound
    }

    /// None where it is not known finite, or past the budget. An atom that is an
    /// instruction has its plain bound, never a scope's: 1 + ((3t - 2t) - t) held
    /// between 0 and 1 is 1 for real numbers and 0 at t = 2^1023, where 3t and 2t
    /// are both inf.
    fn band(&mut self, k: u64) -> Option<Band> {
        if let Some(v) = self.bands.get(&k) {
            return v.clone();
        }
        let v = match k {
            0..=2 => self.b[k as usize],
            3 => self.ctx.t_span.map_or(I::point(self.ctx.t), |(lo, hi)| I::new(lo, hi)),
            _ if k >= NODE => self.plain.of((k - NODE) as usize, &mut self.work)?.0,
            _ => self.ctx.param((k - 4) as u32),
        };
        let band = float(v.lo).zip(float(v.hi)).map(|(lo, hi)| [lo, hi]);
        self.bands.insert(k, band.clone());
        band
    }

    /// Some(negative): one sign over the box, its bound strictly to one side of 0.
    fn sign(&mut self, p: &Poly) -> Option<bool> {
        let mut sum = [int(0), int(0)];
        for (m, c) in &p.0 {
            let mut term = [c.clone(), c.clone()];
            for &(k, e) in m {
                if !self.spend(e as usize) {
                    return None;
                }
                term = product(&term, &power(&self.band(k)?, e));
            }
            sum = [&sum[0] + &term[0], &sum[1] + &term[1]];
        }
        if sum[0] > *zero() {
            Some(false)
        } else if sum[1] < *zero() {
            Some(true)
        } else {
            None
        }
    }

    /// In real arithmetic the two have one sign or opposite signs, and
    /// are zero together. Every factor removed must keep a strict sign.
    pub fn real_relation(&mut self, x: &Form, y: &Form) -> Option<bool> {
        let (p, q) = (&x.poly, &y.poly);
        let (m, n) = (p.degree(), q.degree());
        let opposed = if p == q {
            false
        } else if m != n {
            let (larger, smaller) = if m > n { (p, q) } else { (q, p) };
            let cofactor = larger.divided(smaller, &mut self.work)?;
            self.sign(&cofactor)?
        } else {
            // For (3t - 1)(t + 2) and (3t - 1)(t + 5), subtracting
            // the monic forms exposes the common factor. Check it by
            // exact division before using either cofactor's sign.
            if m < 2 || p.0[0].0 != q.0[0].0 || !self.spend(p.0.len() + q.0.len()) {
                return None;
            }
            let common = p.clone().add(q.clone().scale(&-int(1)));
            if !common.small() || common.degree() + 1 != m {
                return None;
            }
            let a = p.divided(&common, &mut self.work)?;
            let b = q.divided(&common, &mut self.work)?;
            self.sign(&a)? ^ self.sign(&b)?
        };
        Some(opposed ^ x.neg ^ y.neg)
    }
}

#[cfg(test)]
mod tests {
    use super::{Poly, float, int, pow2};

    #[test]
    fn a_scaling_by_a_power_of_two_is_the_product_in_lowest_terms() {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let q = |a: u64, b: u64| int(a as i64 as i128 >> (a % 40)) / int((b >> (b % 60)).max(1) as i128);
        for _ in 0..3000 {
            let p = Poly(vec![(vec![(0, 1)], q(next(), next())), (Vec::new(), float(f64::from_bits(next() >> 2)).unwrap_or(int(3)))]);
            for e in -70i32..=70 {
                for sign in [1, -1] {
                    let k = int(sign) * if e >= 0 { int(1 << e.min(126)) } else { int(1) / int(1 << (-e).min(126)) };
                    assert!(pow2(&k).is_some());
                    let fast = p.clone().scale(&k);
                    let slow = Poly(p.0.iter().map(|(m, c)| (m.clone(), c * &k)).collect());
                    for (a, b) in fast.0.iter().zip(&slow.0) {
                        assert_eq!((a.1.numer(), a.1.denom()), (b.1.numer(), b.1.denom()));
                    }
                }
            }
        }
        for k in [int(3), int(-6), int(1) / int(12), int(5) / int(4), int(3) / int(2)] {
            assert!(pow2(&k).is_none(), "{k}");
        }
    }
}
