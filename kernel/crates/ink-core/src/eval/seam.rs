//! Exact values are a + b pi, a and b rational, compared by an enclosure of pi:
//! a + b pi is 0 only where a and b are, so where the enclosure leaves a sign or
//! floor open nothing is shown.

use super::context::{Ctx, eval_fixed, fixed};
use crate::graph::{BinOp, UnOp};
use crate::interval::I;
use crate::tape::{Op, Tape};
use num_rational::BigRational as Q;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub(super) fn int(n: i128) -> Q {
    Q::from_integer(n.into())
}

/// 0, made once: a comparison with it allocates nothing.
pub(super) fn zero() -> &'static Q {
    static ZERO: std::sync::OnceLock<Q> = std::sync::OnceLock::new();
    ZERO.get_or_init(|| int(0))
}

/// `Q::from_float`'s value without its gcd, which a search paid for at every
/// constant of every box (numbers up to 2^1074): a finite float is an odd
/// integer times a power of two, so the integer over (or times) the power is
/// already in lowest terms.
pub(super) fn float(x: f64) -> Option<Q> {
    if !x.is_finite() {
        return None;
    }
    if x == 0.0 {
        return Some(int(0));
    }
    let bits = x.to_bits();
    let (exp, frac) = (((bits >> 52) & 0x7ff) as i32, bits & ((1 << 52) - 1));
    let (m, e) = if exp == 0 { (frac, -1074) } else { (frac | 1 << 52, exp - 1075) };
    let z = m.trailing_zeros();
    let (m, e) = (i128::from(m >> z), e + z as i32);
    let n = int(if bits >> 63 == 1 { -m } else { m }).numer().clone();
    Some(match e >= 0 {
        true => Q::from_integer(n << e as usize),
        false => Q::new_raw(n, int(1).numer().clone() << -e as usize),
    })
}

pub(super) fn quarter_turn(pi_coeff: &Q, cos: bool) -> Option<i8> {
    let quarters = pi_coeff * int(2);
    if !quarters.is_integer() {
        return None;
    }
    let k = usize::try_from((quarters.to_integer() % 4 + 4) % 4).ok()?;
    Some([0, 1, 0, -1][(k + usize::from(cos)) % 4])
}

/// pi to 37 places, below and above.
fn pi() -> (Q, Q) {
    static PI: std::sync::OnceLock<(Q, Q)> = std::sync::OnceLock::new();
    PI.get_or_init(|| {
        let ten = int(10).pow(37);
        let digits = 31_415_926_535_897_932_384_626_433_832_795_028_841;
        (int(digits) / ten.clone(), int(digits + 1) / ten)
    })
    .clone()
}

#[derive(Clone, PartialEq)]
struct X {
    a: Q,
    b: Q,
    /// Coefficient of a symbolic integer seam index `N` (`a + b*pi + n*N`).
    /// When `n` cancels out (e.g. `u - p * floor(u / p)`), a single symbolic run proves
    /// continuity across EVERY integer seam `N ∈ Z` simultaneously instead of looping over `m.lo..=m.hi`.
    n: Q,
}

impl X {
    fn q(a: Q) -> X {
        X { a, b: int(0), n: int(0) }
    }
    fn rational(&self) -> Option<&Q> {
        (self.b == *zero() && self.n == *zero()).then_some(&self.a)
    }
    fn small(&self) -> bool {
        [&self.a, &self.b, &self.n].iter().all(|q| q.numer().bits().max(q.denom().bits()) <= 1024)
    }
    fn neg(&self) -> X {
        X { a: -self.a.clone(), b: -self.b.clone(), n: -self.n.clone() }
    }
    fn add(&self, o: &X) -> X {
        X { a: &self.a + &o.a, b: &self.b + &o.b, n: &self.n + &o.n }
    }
    fn sub(&self, o: &X) -> X {
        self.add(&o.neg())
    }
    fn scale(&self, c: &Q) -> X {
        X { a: &self.a * c, b: &self.b * c, n: &self.n * c }
    }
    fn mul(&self, o: &X) -> Option<X> {
        match (self.rational(), o.rational()) {
            (Some(c), _) => Some(o.scale(c)),
            (_, Some(c)) => Some(self.scale(c)),
            _ => None,
        }
    }
    /// x / 0 is 0.
    fn div(&self, o: &X) -> Option<X> {
        let c = o.rational()?;
        Some(if *c == *zero() { X::q(int(0)) } else { self.scale(&c.recip()) })
    }
    fn bounds(&self) -> (Q, Q) {
        let (lo, hi) = pi();
        let (p, q) = (&self.a + &self.b * &lo, &self.a + &self.b * &hi);
        if p <= q { (p, q) } else { (q, p) }
    }
    /// With b != 0 it is not 0: pi is irrational. With n != 0 the sign depends on N.
    fn sign(&self) -> Option<Ordering> {
        if self.n != *zero() {
            return None;
        }
        if let Some(a) = self.rational() {
            return Some(a.cmp(zero()));
        }
        let (lo, hi) = self.bounds();
        (lo > *zero() || hi < *zero()).then(|| lo.cmp(zero()))
    }
    fn floor(&self) -> Option<X> {
        if self.n != *zero() {
            // floor(a + b*pi + k*N) = floor(a + b*pi) + k*N for integer k.
            if !self.n.is_integer() {
                return None;
            }
            let base = X { a: self.a.clone(), b: self.b.clone(), n: int(0) }.floor()?;
            return Some(X { a: base.a, b: int(0), n: self.n.clone() });
        }
        if let Some(a) = self.rational() {
            return (!a.is_integer()).then(|| X::q(a.floor()));
        }
        let (lo, hi) = self.bounds();
        (lo.floor() == hi.floor()).then(|| X::q(lo.floor()))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rel {
    Same,
    Neg,
    Apart,
}

#[derive(Clone)]
struct On {
    rel: Rel,
    exact: Option<[X; 2]>,
}

impl On {
    fn exact(e: [X; 2]) -> On {
        let rel = if e[0] == e[1] {
            Rel::Same
        } else if e[0] == e[1].neg() {
            Rel::Neg
        } else {
            Rel::Apart
        };
        let exact = e.iter().all(X::small).then_some(e);
        On { rel, exact }
    }
    fn rel(rel: Rel) -> On {
        On { rel, exact: None }
    }
}

const RUN: f64 = 64.0;

pub(super) enum SameRef<'a> {
    Borrowed(&'a [bool]),
    Owned(Arc<[bool]>),
    AllFalse,
}

impl SameRef<'_> {
    #[inline(always)]
    pub(super) fn get(&self, idx: usize) -> bool {
        match self {
            SameRef::Borrowed(s) => s[idx],
            SameRef::Owned(s) => s[idx],
            SameRef::AllFalse => false,
        }
    }
}

pub(super) fn same_at<'a>(tape: &'a Tape, ctx: &Ctx, i: usize, r: usize, m: I) -> SameRef<'a> {
    let op = tape.ssa[i].op;
    if matches!(op, Op::Un(UnOp::Floor)) {
        const EXACT_INT: f64 = (1u64 << 53) as f64;
        if !(m.is_finite() && m.lo.fract() == 0.0 && m.hi.fract() == 0.0 && m.lo.abs() <= EXACT_INT && m.hi.abs() <= EXACT_INT && m.lo <= m.hi) {
            return SameRef::AllFalse;
        }
    }
    if matches!(op, Op::Un(UnOp::Floor) | Op::Bin(BinOp::Atan2))
        && r == tape.rejoin(i)
        && let Ok(ji) = tape.jumps.binary_search(&(i as u32))
    {
        let fast = tape.seams.fast.get_or_init(|| FastSeams::new(tape, ctx));
        if fast.matches(ctx) {
            let slice: &'a [bool] = fast.per_jump[ji].get_or_init(|| match op {
                Op::Un(UnOp::Floor) => run_floor_symbolic(tape, ctx, i, r).into_boxed_slice(),
                Op::Bin(BinOp::Atan2) => run(tape, ctx, i, r, m).into_boxed_slice(),
                _ => unreachable!(),
            });
            if matches!(op, Op::Bin(BinOp::Atan2)) || slice.last().copied().unwrap_or(false) || !(m.hi - m.lo < RUN) {
                return SameRef::Borrowed(slice);
            }
            return SameRef::Owned(kept(tape, ctx, [i as u64, r as u64, m.lo.to_bits(), m.hi.to_bits()], || run(tape, ctx, i, r, m)));
        }
    }
    if matches!(op, Op::Un(UnOp::Floor)) {
        // First prove symbolically for an arbitrary integer N ∈ Z (cached once per (i, r)).
        // If `N` cancels out (periodic repeat/belt), this proves continuity for ALL integer seams
        // regardless of how many periods `m` spans (even m.hi - m.lo >= 64) in a single run.
        let sym = kept(tape, ctx, [i as u64, r as u64, u64::MAX, 0], || run_floor_symbolic(tape, ctx, i, r));
        if sym.last().copied().unwrap_or(false) || !(m.hi - m.lo < RUN) {
            return SameRef::Owned(sym);
        }
    }
    SameRef::Owned(kept(tape, ctx, [i as u64, r as u64, m.lo.to_bits(), m.hi.to_bits()], || run(tape, ctx, i, r, m)))
}

/// A seam's answer reads its instruction and the params: kept on the tape
/// under `at` and the params. For a seam answer that also reads the region
/// (the moving-select meet's `sqrt(u^2) = |u|` side condition), use
/// `kept_keyed` with the box encoded in the key.
pub(super) fn kept(tape: &Tape, ctx: &Ctx, at: [u64; 4], f: impl FnOnce() -> Vec<bool>) -> Arc<[bool]> {
    kept_keyed(tape, ctx, &at, f)
}

pub(super) fn kept_keyed(tape: &Tape, ctx: &Ctx, at: &[u64], f: impl FnOnce() -> Vec<bool>) -> Arc<[bool]> {
    let mut of = at.to_vec();
    // Every variable-length section is length-prefixed so two different
    // `Ctx` shapes can never produce the same key by fusing their sections.
    let fast = tape.seams.fast.get_or_init(|| FastSeams::new(tape, ctx));
    of.push(fast.read_params.len() as u64);
    of.extend(fast.read_params.iter().map(|&(p, _)| fixed_param(ctx, p).unwrap_or(0)));
    of.push(ctx.p_spans.iter().count() as u64);
    of.extend(ctx.p_spans.iter().map(|p| u64::from(p.k)));
    if let Some(v) = tape.seams.slow.lock().expect("seams").get(&of) {
        return v.clone();
    }
    let v: Arc<[bool]> = f().into();
    let mut seams = tape.seams.slow.lock().expect("seams");
    if seams.len() >= KEPT {
        seams.clear();
    }
    seams.insert(of, v.clone());
    v
}

const KEPT: usize = 4096;

struct FastSeams {
    /// Each param read by the tape, with its fixed value or None when ranged.
    read_params: Box<[(u32, Option<u64>)]>,
    /// One lock-free slot per jump in `tape.jumps`: caches `Atan2` or symbolic `Floor`.
    per_jump: Box<[OnceLock<Box<[bool]>>]>,
}

// Exact seam arithmetic reads values only through fixed expressions. A
// ranged parameter stays symbolic as its span and midpoint change.
fn fixed_param(ctx: &Ctx, p: u32) -> Option<u64> {
    ctx.p_spans.get(p).is_none().then(|| ctx.params.get(p as usize).copied().unwrap_or(f64::NAN).to_bits())
}

impl FastSeams {
    fn new(tape: &Tape, ctx: &Ctx) -> FastSeams {
        let read_params = tape.params_read().into_iter().map(|p| (p, fixed_param(ctx, p))).collect();
        let per_jump = (0..tape.jumps.len()).map(|_| OnceLock::new()).collect();
        FastSeams { read_params, per_jump }
    }

    #[inline(always)]
    fn matches(&self, ctx: &Ctx) -> bool {
        self.read_params.iter().all(|&(p, bits)| fixed_param(ctx, p) == bits)
    }
}

#[derive(Default)]
pub(crate) struct Seams {
    fast: OnceLock<FastSeams>,
    slow: Mutex<HashMap<Vec<u64>, Arc<[bool]>>>,
}

impl Clone for Seams {
    fn clone(&self) -> Seams {
        Seams::default()
    }
}

impl std::fmt::Debug for Seams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Seams")
    }
}

fn run_floor_symbolic(tape: &Tape, ctx: &Ctx, i: usize, r: usize) -> Vec<bool> {
    let ins = tape.ssa[i];
    let sym_n = X { a: int(0), b: int(0), n: int(1) };
    let sides = [sym_n.sub(&X::q(int(1))), sym_n.clone()];
    same(tape, ctx, i, r, (ins.a as usize, sym_n), sides)
}

fn run(tape: &Tape, ctx: &Ctx, i: usize, r: usize, m: I) -> Vec<bool> {
    let ins = tape.ssa[i];
    match ins.op {
        Op::Bin(BinOp::Atan2) => {
            let pi = X { a: int(0), b: int(1), n: int(0) };
            same(tape, ctx, i, r, (ins.a as usize, X::q(int(0))), [pi.neg(), pi])
        }
        Op::Un(UnOp::Floor) => {
            // Past 2^53, n + 1.0 rounds back to n in f64: step in integers and refuse
            // bounds outside the exact whole-number range.
            const EXACT_INT: f64 = (1u64 << 53) as f64;
            if !(m.is_finite() && m.lo.fract() == 0.0 && m.hi.fract() == 0.0 && m.lo.abs() <= EXACT_INT && m.hi.abs() <= EXACT_INT && m.lo <= m.hi && m.hi - m.lo < RUN) {
                return vec![false; r - i + 1];
            }
            let mut all = vec![true; r - i + 1];
            for n in (m.lo as i64)..=(m.hi as i64) {
                if !all.iter().any(|&x| x) {
                    break;
                }
                let q = int(i128::from(n));
                let sides = [X::q(q.clone() - int(1)), X::q(q.clone())];
                all.iter_mut().zip(same(tape, ctx, i, r, (ins.a as usize, X::q(q)), sides)).for_each(|(a, s)| *a &= s);
            }
            all
        }
        _ => vec![false; r - i + 1],
    }
}

fn same(tape: &Tape, ctx: &Ctx, i: usize, r: usize, at: (usize, X), sides: [X; 2]) -> Vec<bool> {
    let mut s = Seam { tape, ctx, fixed: HashMap::new(), pins: HashMap::new() };
    s.pin(at.0, at.1);
    let mut window: Vec<Option<On>> = Vec::with_capacity(r - i + 1);
    window.push(Some(On::exact(sides)));
    for j in i + 1..=r {
        let ins = tape.ssa[j];
        let (args, na) = ins.args();
        let reads = |k: u32| (k as usize) >= i && window[k as usize - i].is_some();
        if !args[..na].iter().any(|&k| reads(k)) {
            window.push(None);
            continue;
        }
        let ons: Vec<On> = args[..na].iter().map(|&k| if reads(k) { window[k as usize - i].clone().expect("read") } else { s.before(k as usize) }).collect();
        window.push(Some(step(&ins.op, &ons)));
    }
    window.into_iter().map(|o| o.is_none_or(|o| o.rel == Rel::Same)).collect()
}

struct Seam<'a> {
    tape: &'a Tape,
    ctx: &'a Ctx,
    fixed: HashMap<usize, f64>,
    pins: HashMap<usize, X>,
}

impl Seam<'_> {
    fn constant(&mut self, k: usize) -> Option<Q> {
        if !fixed(self.tape, self.ctx, k) {
            return None;
        }
        eval_fixed(self.tape, self.ctx, k, &mut self.fixed, None).and_then(float)
    }

    fn pin(&mut self, mut k: usize, mut v: X) {
        loop {
            if fixed(self.tape, self.ctx, k) || !v.small() {
                return;
            }
            self.pins.insert(k, v.clone());
            let ins = self.tape.ssa[k];
            let (a, b) = (ins.a as usize, ins.b as usize);
            let (ca, cb) = match ins.op {
                Op::Bin(_) => (self.constant(a), self.constant(b)),
                _ => (None, None),
            };
            (k, v) = match (ins.op, ca, cb) {
                (Op::Tag(_) | Op::Real, ..) => (a, v),
                (Op::Un(UnOp::Neg), ..) => (a, v.neg()),
                (Op::Bin(BinOp::Add), None, Some(c)) => (a, v.sub(&X::q(c))),
                (Op::Bin(BinOp::Add), Some(c), None) => (b, v.sub(&X::q(c))),
                (Op::Bin(BinOp::Sub), None, Some(c)) => (a, v.add(&X::q(c))),
                (Op::Bin(BinOp::Sub), Some(c), None) => (b, X::q(c).sub(&v)),
                (Op::Bin(BinOp::Mul), None, Some(c)) if c != *zero() => (a, v.scale(&c.recip())),
                (Op::Bin(BinOp::Mul), Some(c), None) if c != *zero() => (b, v.scale(&c.recip())),
                // x / 0 is 0, so a quotient by c != 0 is v where x is v c.
                (Op::Bin(BinOp::Div), None, Some(c)) if c != *zero() => (a, v.scale(&c)),
                _ => return,
            };
        }
    }

    fn before(&mut self, k: usize) -> On {
        match self.pins.get(&k).cloned().or_else(|| self.constant(k).map(X::q)) {
            Some(x) => On { rel: Rel::Same, exact: Some([x.clone(), x]) },
            None => On::rel(Rel::Same),
        }
    }
}

fn step(op: &Op, ons: &[On]) -> On {
    use Rel::{Apart, Neg, Same};
    if let Some(e) = exact(op, ons) {
        return On::exact(e);
    }
    if ons.iter().all(|o| o.rel == Same) {
        return On::rel(Same);
    }
    let r = |k: usize| ons[k].rel;
    On::rel(match *op {
        Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Deriv(_) => r(0),
        Op::Un(UnOp::Neg | UnOp::Sin | UnOp::Rad | UnOp::Deg) if r(0) == Neg => Neg,
        Op::Un(UnOp::Abs | UnOp::Square | UnOp::Cos) if r(0) == Neg => Same,
        Op::Bin(BinOp::Add | BinOp::Sub) if (r(0), r(1)) == (Neg, Neg) => Neg,
        Op::Bin(BinOp::Mul | BinOp::Div) => match (r(0), r(1)) {
            (Neg, Same) | (Same, Neg) => Neg,
            (Neg, Neg) => Same,
            _ => Apart,
        },
        Op::Select if r(0) == Same && r(1) == r(2) => r(1),
        _ => Apart,
    })
}

fn exact(op: &Op, ons: &[On]) -> Option<[X; 2]> {
    let ex: Vec<&[X; 2]> = ons.iter().map(|o| o.exact.as_ref()).collect::<Option<_>>()?;
    let side = |s: usize| -> Option<X> {
        let a = |k: usize| &ex[k][s];
        let less = |p: &X, q: &X| p.sub(q).sign().map(|o| o == Ordering::Less);
        Some(match *op {
            Op::Tag(_) | Op::Real => a(0).clone(),
            Op::Un(UnOp::Neg) => a(0).neg(),
            Op::Un(UnOp::Abs) => match a(0).sign()? {
                Ordering::Less => a(0).neg(),
                _ => a(0).clone(),
            },
            Op::Un(UnOp::Square) => a(0).mul(a(0))?,
            Op::Un(UnOp::Floor) => a(0).floor()?,
            Op::Un(UnOp::Rad) => X { a: int(0), b: a(0).rational()? / int(180), n: int(0) },
            Op::Un(UnOp::Deg) if a(0).a == *zero() && a(0).n == *zero() => X::q(&a(0).b * int(180)),
            Op::Un(op @ (UnOp::Sin | UnOp::Cos)) if a(0).a == *zero() && a(0).n == *zero() => X::q(int(quarter_turn(&a(0).b, op == UnOp::Cos)?.into())),
            Op::Bin(BinOp::Add) => a(0).add(a(1)),
            Op::Bin(BinOp::Sub) => a(0).sub(a(1)),
            Op::Bin(BinOp::Mul) => a(0).mul(a(1))?,
            Op::Bin(BinOp::Div) => a(0).div(a(1))?,
            Op::Bin(BinOp::Min) => (if less(a(1), a(0))? { a(1) } else { a(0) }).clone(),
            Op::Bin(BinOp::Max) => (if less(a(0), a(1))? { a(1) } else { a(0) }).clone(),
            // At its own switch it is a jump of its own: not compared.
            Op::Select => match a(0).sign()? {
                Ordering::Equal => return None,
                Ordering::Less => a(1).clone(),
                Ordering::Greater => a(2).clone(),
            },
            _ => return None,
        })
    };
    Some([side(0)?, side(1)?])
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_float_is_the_rational_num_rational_makes_of_it() {
        use super::{Q, float};
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut floats = vec![0.0, -0.0, 1.0, -1.0, 0.1, -3.75, 2.5e-310, -5e-324, f64::MIN_POSITIVE, f64::MAX, -f64::MAX, 1e300, 2f64.powi(53), 3.0 * 2f64.powi(60)];
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            floats.push(f64::from_bits(x));
        }
        floats.extend([f64::NAN, f64::INFINITY, f64::NEG_INFINITY]);
        for f in floats {
            let (mine, theirs) = (float(f), Q::from_float(f));
            assert_eq!(mine, theirs, "{f:e}");
            if let Some(q) = mine {
                // Lowest terms, the sign on the numerator: as `Ratio::new` leaves it.
                assert_eq!((q.numer(), q.denom()), (theirs.as_ref().unwrap().numer(), theirs.as_ref().unwrap().denom()), "{f:e}");
            }
        }
    }
}

#[test]
fn exact_seams_share_only_the_same_fixed_inputs() {
    use crate::graph::{Graph, Var};
    let mut g = Graph::new();
    let p = g.var(Var::Param(1));
    let tape = Tape::new(&g, p);
    let cached = |ctx: &Ctx| kept(&tape, ctx, [0; 4], || vec![false]);
    let a = Ctx::new(0.0, vec![1.0, 0.0]);
    let mut b = a.clone();
    b.params[0] = 2.0;
    assert!(Arc::ptr_eq(&cached(&a), &cached(&b)));
    b.params[1] = -0.0;
    assert!(!Arc::ptr_eq(&cached(&a), &cached(&b)));
    let ranged = a.with_band(1, (-1.0, 1.0));
    let half = ranged.with_param(1, (0.0, 1.0));
    assert!(!Arc::ptr_eq(&cached(&a), &cached(&ranged)));
    assert!(Arc::ptr_eq(&cached(&ranged), &cached(&half)));
    let fast = FastSeams::new(&tape, &ranged);
    assert!(fast.matches(&half) && !fast.matches(&a));
}
