use super::{add_dir, mul_dir};
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, Graph, Node, NodeId, UnOp, Var, bin_f64, un_f64};
use ink_core::interval::{self, I, add_o, mul_o};
use num_rational::BigRational as Q;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const RAT_BITS: u64 = 1024;

#[derive(Clone, Debug)]
pub(super) enum Coeff {
    F64(f64),
    Rat(Q),
    Band(I),
}

fn q_to_interval(q: &Q) -> I {
    if q.numer().bits() == 0 {
        return I::point(0.0);
    }
    let zero = Q::from_integer(0.into());
    let is_neg = *q < zero;
    let abs_q = if is_neg { -q } else { q.clone() };
    let (nm, dm) = (abs_q.numer().magnitude(), abs_q.denom().magnitude());
    let (nb, db) = (nm.bits(), dm.bits());
    let bit_diff = (nb as i64) - (db as i64);
    let (lo, hi) = if bit_diff > 1030 {
        (f64::MAX, f64::INFINITY)
    } else if bit_diff < -1080 {
        (0.0, f64::from_bits(1))
    } else {
        let n_shift = nb.saturating_sub(60);
        let d_shift = db.saturating_sub(60);
        let n_top = (nm >> n_shift).iter_u64_digits().next().unwrap_or(0) as f64;
        let d_top = (dm >> d_shift).iter_u64_digits().next().unwrap_or(0) as f64;
        let exp = (n_shift as i64) - (d_shift as i64);
        let approx = libm::ldexp(n_top / d_top, exp as i32);
        if !approx.is_finite() {
            (f64::MAX, f64::INFINITY)
        } else if approx == 0.0 {
            (0.0, f64::from_bits(1))
        } else {
            let mut v = approx;
            let qv = Q::from_float(v).unwrap();
            match abs_q.cmp(&qv) {
                std::cmp::Ordering::Equal => (v, v),
                std::cmp::Ordering::Greater => loop {
                    let next = v.next_up();
                    if !next.is_finite() {
                        break (v, f64::INFINITY);
                    }
                    match abs_q.cmp(&Q::from_float(next).unwrap()) {
                        std::cmp::Ordering::Equal => break (next, next),
                        std::cmp::Ordering::Less => break (v, next),
                        std::cmp::Ordering::Greater => v = next,
                    }
                },
                std::cmp::Ordering::Less => loop {
                    let prev = v.next_down();
                    if prev <= 0.0 {
                        break (0.0, v);
                    }
                    match abs_q.cmp(&Q::from_float(prev).unwrap()) {
                        std::cmp::Ordering::Equal => break (prev, prev),
                        std::cmp::Ordering::Greater => break (prev, v),
                        std::cmp::Ordering::Less => v = prev,
                    }
                },
            }
        }
    };
    if is_neg { I::new(-hi, -lo) } else { I::new(lo, hi) }
}

impl Coeff {
    pub(super) fn point(x: f64) -> Option<Coeff> {
        x.is_finite().then_some(Coeff::F64(if x == 0.0 { 0.0 } else { x }))
    }

    pub(super) fn band(iv: I) -> Option<Coeff> {
        if !(iv.lo.is_finite() && iv.hi.is_finite()) {
            return None;
        }
        if iv.lo == iv.hi { Coeff::point(iv.lo) } else { Some(Coeff::Band(iv)) }
    }

    fn from_rat(q: Q) -> Option<Coeff> {
        if q.numer().bits() == 0 {
            return Some(Coeff::F64(0.0));
        }
        if q.numer().bits() > RAT_BITS || q.denom().bits() > RAT_BITS {
            return Coeff::band(q_to_interval(&q));
        }
        Some(Coeff::Rat(q))
    }

    #[cfg(test)]
    pub(super) fn from_rat_for_test(q: Q) -> Coeff {
        Coeff::Rat(q)
    }

    pub(super) fn is_zero(&self) -> bool {
        match self {
            Coeff::F64(x) => *x == 0.0,
            Coeff::Rat(q) => q.numer().bits() == 0,
            Coeff::Band(iv) => iv.lo == 0.0 && iv.hi == 0.0,
        }
    }

    /// Whether its interval is finite: a fraction's is worked out only near the largest float, as it takes
    /// far longer than the sum or product that made it.
    fn is_finite(&self) -> bool {
        let finite = |iv: I| iv.lo.is_finite() && iv.hi.is_finite();
        match self {
            Coeff::F64(x) => x.is_finite(),
            Coeff::Rat(q) => q.numer().bits() < q.denom().bits() + 1022 || finite(q_to_interval(q)),
            Coeff::Band(iv) => finite(*iv),
        }
    }

    pub(super) fn is_exact(&self) -> bool {
        matches!(self, Coeff::F64(_) | Coeff::Rat(_))
    }

    pub(super) fn neg(&self) -> Coeff {
        match self {
            Coeff::F64(x) => Coeff::F64(if *x == 0.0 { 0.0 } else { -*x }),
            Coeff::Rat(q) => Coeff::Rat(-q),
            Coeff::Band(iv) => Coeff::Band(neg(*iv)),
        }
    }

    pub(super) fn to_interval(&self) -> I {
        match self {
            Coeff::F64(x) => I::point(*x),
            Coeff::Rat(q) => q_to_interval(q),
            Coeff::Band(iv) => *iv,
        }
    }

    fn add(&self, o: &Coeff) -> Option<Coeff> {
        if self.is_zero() {
            return Some(o.clone());
        }
        if o.is_zero() {
            return Some(self.clone());
        }
        match (self, o) {
            (Coeff::F64(a), Coeff::F64(b)) => {
                let (lo, hi) = add_dir(*a, *b);
                if !(lo.is_finite() && hi.is_finite()) {
                    return None;
                }
                if lo == hi {
                    return Some(Coeff::F64(if lo == 0.0 { 0.0 } else { lo }));
                }
                Coeff::from_rat(Q::from_float(*a)? + Q::from_float(*b)?)
            }
            (Coeff::Rat(a), Coeff::Rat(b)) => Coeff::from_rat(a + b),
            (Coeff::F64(a), Coeff::Rat(b)) | (Coeff::Rat(b), Coeff::F64(a)) => Coeff::from_rat(Q::from_float(*a)? + b),
            _ => Coeff::band(add_i(self.to_interval(), o.to_interval())),
        }
    }

    fn mul(&self, o: &Coeff) -> Option<Coeff> {
        if self.is_zero() || o.is_zero() {
            return Some(Coeff::F64(0.0));
        }
        match (self, o) {
            (Coeff::F64(a), Coeff::F64(b)) => {
                let (lo, hi) = mul_dir(*a, *b);
                if !(lo.is_finite() && hi.is_finite()) {
                    return None;
                }
                if lo == hi {
                    return Some(Coeff::F64(if lo == 0.0 { 0.0 } else { lo }));
                }
                Coeff::from_rat(Q::from_float(*a)? * Q::from_float(*b)?)
            }
            (Coeff::Rat(a), Coeff::Rat(b)) => Coeff::from_rat(a * b),
            (Coeff::F64(a), Coeff::Rat(b)) | (Coeff::Rat(b), Coeff::F64(a)) => Coeff::from_rat(Q::from_float(*a)? * b),
            _ => Coeff::band(mul_i(self.to_interval(), o.to_interval())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Atom {
    Cos(NodeId),
    Sin(NodeId),
    CosRad(NodeId),
    SinRad(NodeId),
    Other(NodeId),
}

impl Atom {
    pub(super) fn node(self) -> NodeId {
        match self {
            Atom::Cos(n) | Atom::Sin(n) | Atom::CosRad(n) | Atom::SinRad(n) | Atom::Other(n) => n,
        }
    }
}

pub(super) type Mono = Vec<(Atom, u8)>;

#[derive(Clone, Debug, Default)]
pub(super) struct Poly(pub(super) BTreeMap<Mono, Coeff>);

const POLY_TERMS: usize = 4096;

impl Poly {
    pub(super) fn constant(c: I) -> Poly {
        let mut p = Poly::default();
        if let Some(c) = Coeff::band(c) {
            p.term(Vec::new(), c);
        }
        p
    }

    pub(super) fn from_coeff(c: Coeff) -> Poly {
        let mut p = Poly::default();
        p.term(Vec::new(), c);
        p
    }

    pub(super) fn atom(a: Atom) -> Poly {
        Poly(BTreeMap::from([(vec![(a, 1)], Coeff::F64(1.0))]))
    }

    fn term(&mut self, m: Mono, c: Coeff) -> bool {
        let Some(s) = (match self.0.get(&m) {
            Some(d) => d.add(&c),
            None => Some(c),
        }) else {
            return false;
        };
        if !s.is_finite() {
            return false;
        }
        if s.is_zero() {
            self.0.remove(&m);
        } else {
            self.0.insert(m, s);
        }
        true
    }

    pub(super) fn add(&self, o: &Poly, sign: f64) -> Option<Poly> {
        let mut p = self.clone();
        for (m, c) in &o.0 {
            if !p.term(m.clone(), if sign < 0.0 { c.neg() } else { c.clone() }) {
                return None;
            }
        }
        (p.0.len() <= POLY_TERMS).then_some(p)
    }

    pub(super) fn mul(&self, o: &Poly) -> Option<Poly> {
        self.mul_until(o, || false)
    }

    fn mul_until(&self, o: &Poly, stopped: impl Fn() -> bool + Copy) -> Option<Poly> {
        let mut p = Poly::default();
        for (m, c) in &self.0 {
            if stopped() {
                return None;
            }
            for (n, d) in &o.0 {
                if !p.term(mono_mul(m, n)?, c.mul(d)?) || p.0.len() > POLY_TERMS {
                    return None;
                }
            }
        }
        Some(p)
    }

    pub(super) fn value(&self, of: &mut dyn FnMut(Atom) -> I) -> Option<I> {
        let v = self.0.iter().fold(I::point(0.0), |s, (m, c)| {
            let term = m.iter().fold(c.to_interval(), |t, &(a, k)| mul_o(t, ipow(of(a), k)));
            add_o(s, term)
        });
        (v.lo.is_finite() && v.hi.is_finite()).then_some(v)
    }

    pub(super) fn reduced(self, finite: &dyn Fn(NodeId) -> bool) -> Option<Poly> {
        let mut out = Poly::default();
        let mut work: Vec<(Mono, Coeff)> = self.0.into_iter().collect();
        while let Some((m, c)) = work.pop() {
            match m.iter().position(|&(a, k)| matches!(a, Atom::Sin(n) | Atom::SinRad(n) if k >= 2 && finite(n))) {
                None => {
                    if !out.term(m, c) {
                        return None;
                    }
                }
                Some(i) => {
                    let cos_atom = match m[i].0 {
                        Atom::Sin(n) => Atom::Cos(n),
                        Atom::SinRad(n) => Atom::CosRad(n),
                        _ => unreachable!(),
                    };
                    let mut less = m;
                    less[i].1 -= 2;
                    if less[i].1 == 0 {
                        less.remove(i);
                    }
                    let cos2 = mono_mul(&less, &[(cos_atom, 2)])?;
                    let neg_c = c.neg();
                    work.push((less, c));
                    work.push((cos2, neg_c));
                }
            }
            if out.0.len() + work.len() > POLY_TERMS {
                return None;
            }
        }
        Some(out)
    }

    pub(super) fn emit(&self, g: &mut Graph, mut coeff: impl FnMut(&mut Graph, usize, &Coeff) -> Option<NodeId>) -> Option<NodeId> {
        let mut terms: Vec<NodeId> = Vec::with_capacity(self.0.len());
        for (i, (m, c)) in self.0.iter().enumerate() {
            let mut term = coeff(g, i, c)?;
            for &(a, k) in m {
                let base = match a {
                    Atom::Cos(x) => g.un(UnOp::Cos, x),
                    Atom::Sin(x) => g.un(UnOp::Sin, x),
                    Atom::CosRad(x) => {
                        let r = g.un_real(UnOp::Rad, x);
                        g.un_real(UnOp::Cos, r)
                    }
                    Atom::SinRad(x) => {
                        let r = g.un_real(UnOp::Rad, x);
                        g.un_real(UnOp::Sin, r)
                    }
                    Atom::Other(x) => x,
                };
                for _ in 0..k {
                    term = g.frame_bin(BinOp::Mul, term, base);
                }
            }
            terms.push(term);
        }
        if terms.is_empty() {
            return Some(g.constant(0.0));
        }
        while terms.len() > 1 {
            let mut next = Vec::with_capacity(terms.len().div_ceil(2));
            let mut it = terms.into_iter();
            while let Some(a) = it.next() {
                match it.next() {
                    Some(b) => next.push(g.frame_bin(BinOp::Add, a, b)),
                    None => next.push(a),
                }
            }
            terms = next;
        }
        Some(terms[0])
    }
}

fn neg(c: I) -> I {
    I::new(-c.hi, -c.lo)
}

/// Exact where the floats are: 1 - cos + cos must be 1, not 1 and a cosine times 1e-324.
fn add_i(a: I, b: I) -> I {
    I::new(add_dir(a.lo, b.lo).0, add_dir(a.hi, b.hi).1)
}

fn mul_i(a: I, b: I) -> I {
    let p = [mul_dir(a.lo, b.lo), mul_dir(a.lo, b.hi), mul_dir(a.hi, b.lo), mul_dir(a.hi, b.hi)];
    I::new(p.iter().map(|x| x.0).fold(f64::INFINITY, f64::min), p.iter().map(|x| x.1).fold(f64::NEG_INFINITY, f64::max))
}

/// The product of two monomials, each a run of atoms in order with its power. None where a
/// power passes u8: a wrapped power would be another polynomial.
pub fn mono_mul<A: Copy + Ord>(m: &[(A, u8)], n: &[(A, u8)]) -> Option<Vec<(A, u8)>> {
    let mut out = Vec::with_capacity(m.len() + n.len());
    let (mut i, mut j) = (0, 0);
    while i < m.len() || j < n.len() {
        match (m.get(i), n.get(j)) {
            (Some(&(a, k)), Some(&(b, l))) if a == b => {
                out.push((a, k.checked_add(l)?));
                (i, j) = (i + 1, j + 1);
            }
            (Some(&x), Some(&(b, _))) if x.0 < b => {
                out.push(x);
                i += 1;
            }
            (Some(_), Some(&y)) | (None, Some(&y)) => {
                out.push(y);
                j += 1;
            }
            (Some(&x), None) => {
                out.push(x);
                i += 1;
            }
            (None, None) => unreachable!(),
        }
    }
    Some(out)
}

/// An interval to a whole power. Squares, so an even power is not negative.
pub fn ipow(x: I, k: u8) -> I {
    match k {
        0 => I::point(1.0),
        1 => x,
        _ if k.is_multiple_of(2) => ipow(interval::un(UnOp::Square, x), k / 2),
        _ => mul_o(x, ipow(x, k - 1)),
    }
}

/// How large a node read as a polynomial may be, every term taken apart from the
/// others (nothing cancelled): `base`, and `per` times the size of each atom that
/// has no finite bounds (a coordinate), which is in no product with another. `ops`
/// is the most float operations on the way to any one term. Each operation's float
/// is its real result to within one rounding, so the float the evaluator computes
/// for the node is within `ops` roundings of this size of the polynomial's value:
/// what a sum cancelled is still in the size, so it is still in the bound.
#[derive(Clone, Debug, Default)]
struct Size {
    base: f64,
    per: BTreeMap<NodeId, f64>,
    ops: u32,
}

/// Past this many operations a node's rounding is not bounded here.
const SIZE_OPS: u32 = 1 << 20;

/// What a product below the least normal float may lose: with it in the size, one
/// rounding of the size covers it.
const TINY: f64 = f64::MIN_POSITIVE;

/// A sine or cosine is its real value to within this many roundings of 1.
const TRIG_OPS: u32 = 2;

impl Size {
    fn fixed(v: f64) -> Size {
        Size { base: v.abs(), ..Size::default() }
    }

    fn nothing(&self) -> bool {
        self.base == 0.0 && self.per.is_empty()
    }

    fn sum(&self, o: &Size) -> Option<Size> {
        let mut per = self.per.clone();
        for (&a, &k) in &o.per {
            let e = per.entry(a).or_insert(0.0);
            *e = interval::add_up(*e, k);
        }
        Size { base: interval::add_up(self.base, o.base), per, ops: self.ops.max(o.ops).checked_add(1)? }.kept()
    }

    /// None where both read an atom without bounds: its square has no bound to
    /// write beside a coordinate.
    fn product(&self, o: &Size) -> Option<Size> {
        if self.nothing() || o.nothing() {
            return Some(Size { ops: self.ops.checked_add(o.ops)?.checked_add(1)?, ..Size::default() }).and_then(Size::kept);
        }
        let (of, by) = match (self.per.is_empty(), o.per.is_empty()) {
            (_, true) => (self, o.base),
            (true, false) => (o, self.base),
            (false, false) => return None,
        };
        let per = of.per.iter().map(|(&a, &k)| (a, interval::mul_up(k, by))).collect();
        Size { base: interval::add_up(interval::mul_up(of.base, by), TINY), per, ops: self.ops.checked_add(o.ops)?.checked_add(1)? }.kept()
    }

    /// None where a float of this size may overflow, or its operations pass the
    /// count: what follows is no polynomial of anything.
    fn kept(self) -> Option<Size> {
        let finite = |x: f64| x < f64::MAX / 4.0;
        (self.ops <= SIZE_OPS && finite(self.base) && self.per.values().all(|&k| finite(k))).then_some(self)
    }
}

/// The float the evaluator computes for a node is within `rel` times
/// `base + sum of per |atom|` of the real value of the polynomial it is read as,
/// wherever that size is a float (where it overflows, so may the node).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rounding {
    pub(super) rel: f64,
    pub(super) base: f64,
    pub(super) per: Vec<(NodeId, f64)>,
}

/// The sum of absolute coefficients is at most 2^whole. They share a denominator
/// 2^fraction times an odd number at most 2^odd. This also bounds partial sums
/// while collecting a product. Once a fraction can pass RAT_BITS, the expansion
/// can widen it to a band containing zero. Retain the original probe in that case.
#[derive(Clone, Copy, Default)]
struct Bits {
    whole: u16,
    fraction: u16,
    odd: u16,
}

impl Bits {
    fn float(x: f64) -> Self {
        let exp = (x.to_bits() >> 52) & 2047;
        let digits = (x.to_bits() & ((1 << 52) - 1)) | (u64::from(exp > 0) << 52);
        let fraction = if x == 0.0 { 0 } else { 1075u64.saturating_sub(exp.max(1) + u64::from(digits.trailing_zeros())) };
        Self { whole: exp.saturating_sub(1022) as u16, fraction: fraction as u16, odd: 0 }
    }

    fn coefficient(c: &Coeff) -> Option<Self> {
        match c {
            Coeff::F64(x) => Some(Self::float(*x)),
            Coeff::Rat(q) => {
                let fraction = q.denom().trailing_zeros()?;
                let odd = q.denom().bits() - fraction;
                let whole = (q.numer().bits() + 1).saturating_sub(q.denom().bits());
                Some(Self { whole: whole as u16, fraction: fraction as u16, odd: odd as u16 })
            }
            Coeff::Band(_) => None,
        }
    }

    // Each input is limited by binary64 (1074 places) or RAT_BITS (1024).
    fn combine(self, op: BinOp, b: Self) -> Option<Self> {
        let (whole, fraction) = match op {
            BinOp::Mul => (self.whole + b.whole, self.fraction + b.fraction),
            _ => (self.whole.max(b.whole) + 1, self.fraction.max(b.fraction)),
        };
        let odd = self.odd + b.odd;
        (u64::from(whole + fraction + odd) < RAT_BITS).then_some(Self { whole, fraction, odd })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Probe {
    points: [I; 4],
    exact: Option<Bits>,
}

impl Probe {
    fn constant(x: f64) -> Self {
        Self { points: [I::point(x); 4], exact: x.is_finite().then(|| Bits::float(x)) }
    }

    fn bin(self, op: BinOp, b: Self) -> Self {
        let points = std::array::from_fn(|i| interval::bin(op, self.points[i], b.points[i]).0);
        let exact = self.exact.zip(b.exact).and_then(|(a, b)| a.combine(op, b));
        Self { points, exact }
    }

    pub(super) fn varies(self) -> bool {
        let [a, b, c, d] = self.points;
        let apart = |x: I, y: I| x.hi < y.lo || y.hi < x.lo;
        apart(a, b) || self.exact.is_some() && apart(c, d)
    }
}

pub(super) struct Reading<'a> {
    g: &'a Graph,
    ctx: &'a Ctx,
    pub(super) memo: HashMap<NodeId, Poly>,
    /// Kept only where asked (`rounded`): None for a node whose rounding has no bound.
    sizes: Option<HashMap<NodeId, Option<Size>>>,
    fixed: HashMap<NodeId, Option<f64>>,
    constant: HashMap<NodeId, bool>,
    collapse_const: bool,
    expand_angle: bool,
    pub(super) atoms: BTreeSet<Atom>,
}

impl<'a> Reading<'a> {
    pub(super) fn new(g: &'a Graph, ctx: &'a Ctx) -> Self {
        Reading { g, ctx, memo: HashMap::new(), sizes: None, fixed: HashMap::new(), constant: HashMap::new(), collapse_const: false, expand_angle: false, atoms: BTreeSet::new() }
    }

    pub(super) fn for_simplify(g: &'a Graph, ctx: &'a Ctx) -> Self {
        Reading { expand_angle: true, ..Reading::new(g, ctx) }
    }

    /// A reading that also bounds how far each node's float is from its polynomial.
    pub(super) fn rounded(g: &'a Graph, ctx: &'a Ctx) -> Self {
        Reading { sizes: Some(HashMap::new()), ..Reading::new(g, ctx) }
    }

    /// The bound for a node read (`poly`) by a reading made `rounded`. None where
    /// there is none: a product of two atoms without bounds, a float that may
    /// overflow.
    pub(super) fn rounding(&self, n: NodeId) -> Option<Rounding> {
        let sizes = self.sizes.as_ref()?;
        let of = sizes.get(&n)?.as_ref()?;
        // Every float on the way to it is within the largest size met, so where that
        // is a float none of them overflowed.
        let (mut base, mut per, mut ops) = (of.base, of.per.clone(), of.ops);
        for s in sizes.values() {
            let s = s.as_ref()?;
            (base, ops) = (base.max(s.base), ops.max(s.ops));
            for (&a, &k) in &s.per {
                let e = per.entry(a).or_insert(0.0);
                *e = e.max(k);
            }
        }
        // (1 + u)^ops - 1 <= 2 ops u for the unit roundoff u, half of EPSILON; and the
        // sizes above are the floats' to within that.
        let rel = ops as f64 * f64::EPSILON;
        let grown = |x: f64| interval::mul_up(x, 1.0 + 1e-9);
        Some(Rounding { rel, base: grown(base), per: per.into_iter().map(|(a, k)| (a, grown(k))).collect() })
    }

    fn sized(&mut self, n: NodeId, size: impl FnOnce(&HashMap<NodeId, Option<Size>>) -> Option<Size>) {
        if let Some(sizes) = &mut self.sizes {
            let s = size(sizes);
            sizes.insert(n, s);
        }
    }

    /// An atom's own float is its value: its size is its bound, or itself.
    fn atom_size(&self, n: NodeId, a: Atom) -> Option<Size> {
        match a {
            // The real sine or cosine of the angle's float, to a rounding; one a turn was
            // built with (`Graph::turn_components`) is that to within its bounds.
            Atom::Cos(_) | Atom::Sin(_) | Atom::CosRad(_) | Atom::SinRad(_) => {
                let ops = match self.g.enclosed_constant(n) {
                    Some((_, b)) => {
                        let wide = ((b.hi - b.lo) / f64::EPSILON).ceil();
                        if !(wide < SIZE_OPS as f64) {
                            return None;
                        }
                        wide as u32 + TRIG_OPS
                    }
                    None => TRIG_OPS,
                };
                Some(Size { base: 1.0, per: BTreeMap::new(), ops })
            }
            Atom::Other(x) => {
                let b = ink_core::eval::eval_interval(&ink_core::tape::Tape::new(self.g, x), self.ctx, [I::ENTIRE; 3], None);
                match b.lo.is_finite() && b.hi.is_finite() {
                    true => Size::fixed(interval::mag(b)).kept(),
                    false if b.lo.is_nan() || b.hi.is_nan() => None,
                    false => Some(Size { base: 0.0, per: BTreeMap::from([(x, 1.0)]), ops: 0 }),
                }
            }
        }
    }

    pub(super) fn for_delta(g: &'a Graph, ctx: &'a Ctx) -> Self {
        Reading { collapse_const: true, expand_angle: true, ..Reading::new(g, ctx) }
    }

    /// Expand `cos/sin(±u + const_shifts)` (optionally wrapped in `Rad`) into a trig polynomial
    /// in the core varying angle `u`, so co-rotating placements with constant phase offsets or
    /// opposite axis signs cancel identically via `sin(u)^2 + cos(u)^2 = 1`.
    fn expand_trig(&mut self, op: UnOp, a: NodeId) -> Option<Poly> {
        let mut cur = a;
        let mut in_rad = false;
        loop {
            match self.g.construction(cur) {
                Node::Tag(_, x) | Node::Real(x) => cur = x,
                Node::Un(UnOp::Rad, x) if !in_rad => {
                    in_rad = true;
                    cur = x;
                }
                _ => break,
            }
        }
        let mut sign: i8 = 1;
        let mut shifts: Vec<(i8, NodeId)> = Vec::new();
        let mut float_err = 0.0f64;
        for _ in 0..16 {
            if shifts.len() >= 4 {
                break;
            }
            match self.g.construction(cur) {
                Node::Tag(_, x) | Node::Real(x) => cur = x,
                Node::Un(UnOp::Neg, x) => {
                    sign = -sign;
                    cur = x;
                }
                Node::Bin(bop @ (BinOp::Add | BinOp::Sub), l, r) => {
                    let lc = self.constant_node(l);
                    let rc = self.constant_node(r);
                    if lc == rc {
                        break;
                    }
                    if self.collapse_const {
                        let iv = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(self.g, cur), self.ctx, [I::point(0.0); 3], None);
                        if !(iv.lo.is_finite() && iv.hi.is_finite()) {
                            return None;
                        }
                        let step_err = interval::add_up(interval::mul_up(f64::EPSILON, interval::mag(iv)), f64::MIN_POSITIVE);
                        float_err = interval::add_up(float_err, step_err);
                    }
                    match (bop, rc) {
                        (BinOp::Add, true) => {
                            shifts.push((sign, r));
                            cur = l;
                        }
                        (BinOp::Add, false) => {
                            shifts.push((sign, l));
                            cur = r;
                        }
                        (BinOp::Sub, true) => {
                            shifts.push((-sign, r));
                            cur = l;
                        }
                        (BinOp::Sub, false) => {
                            shifts.push((sign, l));
                            sign = -sign;
                            cur = r;
                        }
                        _ => unreachable!(),
                    }
                }
                _ => break,
            }
        }
        if !in_rad && sign == 1 && shifts.is_empty() {
            return None;
        }
        let (c_atom, s_atom) = if in_rad { (Atom::CosRad(cur), Atom::SinRad(cur)) } else { (Atom::Cos(cur), Atom::Sin(cur)) };
        let mut cos_p = Poly::atom(c_atom);
        let mut sin_p = if sign < 0 { Poly::default().add(&Poly::atom(s_atom), -1.0)? } else { Poly::atom(s_atom) };
        let mut added_atoms = vec![c_atom, s_atom];
        for (csign, cnode) in shifts {
            let (cc, ss) = if self.collapse_const {
                let mut civ = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(self.g, cnode), self.ctx, [I::point(0.0); 3], None);
                if !(civ.lo.is_finite() && civ.hi.is_finite()) {
                    return None;
                }
                if in_rad {
                    civ = interval::un(UnOp::Rad, civ);
                }
                (Poly::constant(interval::un(UnOp::Cos, civ)), Poly::constant(interval::un(UnOp::Sin, civ)))
            } else {
                let (ca, sa) = if in_rad { (Atom::CosRad(cnode), Atom::SinRad(cnode)) } else { (Atom::Cos(cnode), Atom::Sin(cnode)) };
                added_atoms.push(ca);
                added_atoms.push(sa);
                (Poly::atom(ca), Poly::atom(sa))
            };
            let next_cos = cos_p.mul(&cc)?.add(&sin_p.mul(&ss)?, -(csign as f64))?;
            let next_sin = sin_p.mul(&cc)?.add(&cos_p.mul(&ss)?, csign as f64)?;
            cos_p = next_cos;
            sin_p = next_sin;
        }
        let mut out = if op == UnOp::Cos { cos_p } else { sin_p };
        if self.collapse_const && float_err > 0.0 {
            let err_rad = if in_rad { interval::mul_up(interval::un(UnOp::Rad, I::point(1.0)).hi, float_err) } else { float_err };
            if !err_rad.is_finite() {
                return None;
            }
            out = out.add(&Poly::constant(I::new(-err_rad, err_rad)), 1.0)?;
        }
        self.atoms.extend(added_atoms);
        Some(out)
    }

    fn constant_node(&mut self, root: NodeId) -> bool {
        if let Some(&c) = self.constant.get(&root) {
            return c;
        }
        let mut stack = vec![(root, false)];
        while let Some((n, done)) = stack.pop() {
            if self.constant.contains_key(&n) {
                continue;
            }
            if !done {
                match self.g.nodes[n as usize] {
                    Node::Const(_) | Node::Within(..) => {
                        self.constant.insert(n, true);
                    }
                    Node::Var(Var::Param(k)) => {
                        self.constant.insert(n, self.ctx.p_spans.get(k).is_none());
                    }
                    Node::Un(_, a) | Node::Tag(_, a) | Node::Real(a) => {
                        stack.push((n, true));
                        if !self.constant.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Bin(_, a, b) => {
                        stack.push((n, true));
                        if !self.constant.contains_key(&b) {
                            stack.push((b, false));
                        }
                        if !self.constant.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Select(c, a, b) => {
                        stack.push((n, true));
                        for ch in [b, a, c] {
                            if !self.constant.contains_key(&ch) {
                                stack.push((ch, false));
                            }
                        }
                    }
                    _ => {
                        self.constant.insert(n, false);
                    }
                }
            } else {
                let c = match self.g.nodes[n as usize] {
                    Node::Un(_, a) | Node::Tag(_, a) | Node::Real(a) => self.constant[&a],
                    Node::Bin(_, a, b) => self.constant[&a] && self.constant[&b],
                    Node::Select(c, a, b) => self.constant[&c] && self.constant[&a] && self.constant[&b],
                    _ => unreachable!("only compound nodes are pushed with done=true"),
                };
                self.constant.insert(n, c);
            }
        }
        self.constant[&root]
    }

    pub(super) fn read_reduced(g: &'a Graph, ctx: &'a Ctx, nodes: &[NodeId]) -> Option<(Vec<Poly>, HashSet<NodeId>)> {
        Self::read_reduced_in(Reading::new(g, ctx), nodes)
    }

    pub(super) fn read_reduced_in(mut read: Reading<'a>, nodes: &[NodeId]) -> Option<(Vec<Poly>, HashSet<NodeId>)> {
        let ps: Vec<Poly> = nodes.iter().map(|&n| read.poly(n)).collect::<Option<_>>()?;
        let finite = read.finite()?;
        let ps = ps.into_iter().map(|p| p.reduced(&|n| finite.contains(&n))).collect::<Option<_>>()?;
        Some((ps, finite))
    }

    fn const_reciprocal(&mut self, b: NodeId) -> Option<Coeff> {
        if let Some(c) = self.fixed(b) {
            if !(c.is_finite() && c != 0.0) {
                return None;
            }
            let inv = interval::bin(BinOp::Div, I::point(1.0), I::point(c)).0;
            if !(inv.lo.is_finite() && inv.hi.is_finite()) {
                return None;
            }
            if inv.lo == inv.hi {
                return Coeff::point(inv.lo);
            }
            return Coeff::from_rat(Q::from_float(c)?.recip());
        } else if self.collapse_const && self.constant_node(b) {
            let iv = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(self.g, b), self.ctx, [I::point(0.0); 3], None);
            if !(iv.lo.is_finite() && iv.hi.is_finite() && (iv.lo > 0.0 || iv.hi < 0.0) && iv.hi - iv.lo <= 1e-11 * (1.0 + interval::mag(iv))) {
                return None;
            }
            let inv = interval::bin(BinOp::Div, I::point(1.0), iv).0;
            return Coeff::band(inv);
        }
        None
    }

    fn fixed(&mut self, root: NodeId) -> Option<f64> {
        if let Some(&v) = self.fixed.get(&root) {
            return v;
        }
        let mut stack = vec![(root, false)];
        while let Some((n, done)) = stack.pop() {
            if self.fixed.contains_key(&n) {
                continue;
            }
            if !done {
                match self.g.nodes[n as usize] {
                    Node::Const(c) => {
                        self.fixed.insert(n, Some(c));
                    }
                    Node::Var(Var::Param(k)) if self.ctx.p_spans.get(k).is_none() => {
                        self.fixed.insert(n, self.ctx.params.get(k as usize).copied());
                    }
                    Node::Un(_, a) | Node::Tag(_, a) => {
                        stack.push((n, true));
                        if !self.fixed.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Bin(_, a, b) => {
                        stack.push((n, true));
                        if !self.fixed.contains_key(&b) {
                            stack.push((b, false));
                        }
                        if !self.fixed.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Select(c, a, b) => {
                        stack.push((n, true));
                        for ch in [b, a, c] {
                            if !self.fixed.contains_key(&ch) {
                                stack.push((ch, false));
                            }
                        }
                    }
                    _ => {
                        self.fixed.insert(n, None);
                    }
                }
            } else {
                let v = match self.g.nodes[n as usize] {
                    Node::Un(op, a) => self.fixed[&a].map(|a| un_f64(op, a)),
                    Node::Bin(op, a, b) => match (self.fixed[&a], self.fixed[&b]) {
                        (Some(a), Some(b)) => Some(bin_f64(op, a, b)),
                        _ => None,
                    },
                    Node::Select(c, a, b) => match (self.fixed[&c], self.fixed[&a], self.fixed[&b]) {
                        (Some(c), Some(a), Some(b)) => Some(if c < 0.0 { a } else { b }),
                        _ => None,
                    },
                    Node::Tag(_, a) => self.fixed[&a],
                    _ => unreachable!("only compound nodes are pushed with done=true"),
                };
                self.fixed.insert(n, v);
            }
        }
        self.fixed[&root]
    }

    /// A cheap rejection test before expanding every moving sum in a field. Try
    /// moving atoms at zero and one, then give each atom its own value so different
    /// motions (x cos t - y sin t) need not agree. A disagreement rules out
    /// cancellation. Agreement can never authorize a rewrite.
    pub(super) fn probe(&mut self, n: NodeId, moves: bool, values: &HashMap<NodeId, Probe>) -> Probe {
        if let Some(c) = self.fixed(n) {
            return Probe::constant(c);
        }
        let get = |x| values.get(&x).copied().unwrap_or(Probe { points: [I::ENTIRE; 4], exact: None });
        match self.g.construction(n) {
            Node::Tag(_, a) | Node::Real(a) => get(a),
            Node::Un(UnOp::Neg, a) => {
                let a = get(a);
                Probe { points: a.points.map(|x| -x), ..a }
            }
            Node::Un(UnOp::Square, a) => {
                let a = get(a);
                a.bin(BinOp::Mul, a)
            }
            Node::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), a, b) => get(a).bin(op, get(b)),
            Node::Bin(BinOp::Div, a, b) if let Some(inv) = self.const_reciprocal(b) => {
                get(a).bin(BinOp::Mul, Probe { points: [inv.to_interval(); 4], exact: Bits::coefficient(&inv) })
            }
            node => {
                // Sin and cos atoms are identified by the argument, including when
                // two graph nodes stand for the same atom.
                let key = match node {
                    Node::Un(UnOp::Sin, a) => (1 << 32) | u64::from(a),
                    Node::Un(UnOp::Cos, a) => (2 << 32) | u64::from(a),
                    _ => u64::from(n),
                };
                let value = I::point(0.5 + (ink_core::graph::mix64(key) >> 32) as f64 * 2f64.powi(-32));
                let (zero, one) = (I::point(0.), I::point(1.));
                let points = if moves { [zero, one, zero, value] } else { [one, one, value, value] };
                // A hidden construction need not read the same variables as the
                // stored node used to determine motion. Leave the extra test off.
                let exact = (node == self.g.nodes[n as usize]).then_some(Bits::default());
                Probe { points, exact }
            }
        }
    }

    pub(super) fn poly(&mut self, root: NodeId) -> Option<Poly> {
        self.poly_until(root, || false)
    }

    /// Iterative post-order traversal, so deep DAGs never overflow a 2 MiB thread stack.
    pub(super) fn poly_until(&mut self, root: NodeId, stopped: impl Fn() -> bool + Copy) -> Option<Poly> {
        if let Some(p) = self.memo.get(&root) {
            return Some(p.clone());
        }
        let mut stack = vec![(root, false)];
        while let Some((n, done)) = stack.pop() {
            if stopped() {
                return None;
            }
            if self.memo.contains_key(&n) {
                continue;
            }
            if !done {
                if let Some(v) = self.fixed(n) {
                    if !v.is_finite() {
                        return None;
                    }
                    self.memo.insert(n, Poly::constant(I::point(v)));
                    self.sized(n, |_| Size::fixed(v).kept());
                    continue;
                }
                if self.collapse_const && self.constant_node(n) {
                    let iv = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(self.g, n), self.ctx, [I::point(0.0); 3], None);
                    if !(iv.lo.is_finite() && iv.hi.is_finite()) {
                        return None;
                    }
                    if iv.hi - iv.lo <= 1e-11 * (1.0 + interval::mag(iv)) {
                        self.memo.insert(n, Poly::constant(iv));
                        self.sized(n, |_| Size::fixed(interval::mag(iv)).kept());
                        continue;
                    }
                }
                match self.g.construction(n) {
                    Node::Un(UnOp::Neg | UnOp::Square, a) | Node::Tag(_, a) | Node::Real(a) => {
                        stack.push((n, true));
                        if !self.memo.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, a, b) => {
                        stack.push((n, true));
                        if !self.memo.contains_key(&b) {
                            stack.push((b, false));
                        }
                        if !self.memo.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Bin(BinOp::Div, a, b) if self.const_reciprocal(b).is_some() => {
                        stack.push((n, true));
                        if !self.memo.contains_key(&a) {
                            stack.push((a, false));
                        }
                    }
                    Node::Const(c) if c.is_finite() => {
                        self.memo.insert(n, Poly::constant(I::point(c)));
                        self.sized(n, |_| Size::fixed(c).kept());
                    }
                    node => {
                        if self.expand_angle
                            && self.sizes.is_none()
                            && let Node::Un(op @ (UnOp::Cos | UnOp::Sin), a) = node
                            && let Some(expanded) = self.expand_trig(op, a)
                        {
                            self.memo.insert(n, expanded);
                            continue;
                        }
                        let atom = match node {
                            Node::Un(UnOp::Cos, a) => Atom::Cos(a),
                            Node::Un(UnOp::Sin, a) => Atom::Sin(a),
                            _ => Atom::Other(n),
                        };
                        self.atoms.insert(atom);
                        self.memo.insert(n, Poly::atom(atom));
                        if self.sizes.is_some() {
                            let size = self.atom_size(n, atom);
                            self.sized(n, |_| size);
                        }
                    }
                }
            } else {
                let p = match self.g.construction(n) {
                    Node::Un(UnOp::Neg, a) => Poly::default().add(&self.memo[&a], -1.0)?,
                    Node::Un(UnOp::Square, a) => {
                        let a = &self.memo[&a];
                        a.mul_until(a, stopped)?
                    }
                    Node::Bin(BinOp::Add, a, b) => self.memo[&a].add(&self.memo[&b], 1.0)?,
                    Node::Bin(BinOp::Sub, a, b) => self.memo[&a].add(&self.memo[&b], -1.0)?,
                    Node::Bin(BinOp::Mul, a, b) => self.memo[&a].mul_until(&self.memo[&b], stopped)?,
                    Node::Bin(BinOp::Div, a, b) => {
                        let inv = self.const_reciprocal(b)?;
                        self.memo[&a].mul_until(&Poly::from_coeff(inv), stopped)?
                    }
                    Node::Tag(_, a) | Node::Real(a) => self.memo[&a].clone(),
                    _ => unreachable!("only compound nodes are pushed with done=true"),
                };
                self.memo.insert(n, p);
                let inverse = match self.g.construction(n) {
                    Node::Bin(BinOp::Div, _, b) if self.sizes.is_some() => self.const_reciprocal(b).map(|i| Size::fixed(interval::mag(i.to_interval()))),
                    _ => None,
                };
                let node = self.g.construction(n);
                self.sized(n, |sizes| {
                    let of = |a: NodeId| sizes[&a].as_ref();
                    match node {
                        // A sign is no rounding, nor a name.
                        Node::Un(UnOp::Neg, a) | Node::Tag(_, a) | Node::Real(a) => of(a).cloned(),
                        Node::Un(UnOp::Square, a) => of(a)?.product(of(a)?),
                        Node::Bin(BinOp::Add | BinOp::Sub, a, b) => of(a)?.sum(of(b)?),
                        Node::Bin(BinOp::Mul, a, b) => of(a)?.product(of(b)?),
                        Node::Bin(BinOp::Div, a, _) => of(a)?.product(&inverse?),
                        _ => None,
                    }
                });
            }
        }
        Some(self.memo[&root].clone())
    }

    /// The polynomials' algebra is the fields' value only where every atom is finite (inf - inf is 0).
    pub(super) fn finite(&self) -> Option<HashSet<NodeId>> {
        let bounds = |n: NodeId| ink_core::eval::eval_interval(&ink_core::tape::Tape::new(self.g, n), self.ctx, [I::ENTIRE; 3], None);
        let finite = |b: I| b.lo.is_finite() && b.hi.is_finite();
        let mut angles = HashSet::new();
        for &a in &self.atoms {
            match a {
                Atom::Other(n) if !finite(bounds(n)) => return None,
                Atom::Cos(n) | Atom::Sin(n) | Atom::CosRad(n) | Atom::SinRad(n) if finite(bounds(n)) => {
                    angles.insert(n);
                }
                _ => {}
            }
        }
        Some(angles)
    }
}
