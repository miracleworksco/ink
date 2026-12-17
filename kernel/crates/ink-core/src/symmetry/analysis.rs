//! What each node of f is under a turn about z: invariant to some order, a
//! linear form in x and y, a sum of squares, a phase of the angle, or none.

use super::{Coupling, NONE, Order, about, pitch_of, turn_symmetry, value_children};
use crate::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use crate::interval::{self, I};
use num_rational::BigRational as Q;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Factor {
    Num(u64, bool),
    Node(NodeId, bool),
    Pi180(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Coef {
    neg: bool,
    factors: Vec<Factor>,
}

impl Coef {
    fn one() -> Coef {
        Coef { neg: false, factors: Vec::new() }
    }
    fn negated(&self) -> Coef {
        Coef { neg: !self.neg, factors: self.factors.clone() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lin {
    a: Option<Coef>,
    b: Option<Coef>,
    order: Order,
}

fn neg_coef(c: &Option<Coef>) -> Option<Coef> {
    c.as_ref().map(Coef::negated)
}

impl Lin {
    fn negated(&self) -> Lin {
        Lin { a: neg_coef(&self.a), b: neg_coef(&self.b), order: self.order }
    }
    fn scale(self, neg: bool, fs: &[Factor], order: Order) -> Lin {
        let s = |c: Option<Coef>| {
            c.map(|mut c| {
                c.neg ^= neg;
                c.factors.extend_from_slice(fs);
                c.factors.sort_unstable();
                c
            })
        };
        Lin { a: s(self.a), b: s(self.b), order: self.order.gcd(order) }
    }
    /// Either way u^2 + v^2 = (A^2 + B^2)(x^2 + y^2), and atan2 v u moves by the
    /// turn's angle.
    fn pairs(&self, v: &Lin) -> bool {
        (self.a.is_some() || self.b.is_some()) && ((v.a == neg_coef(&self.b) && v.b == self.a) || (v.a == self.b && v.b == neg_coef(&self.a)))
    }
}

fn combine_inv<'a>(items: impl IntoIterator<Item = &'a Class>) -> Option<Class> {
    let (mut all, mut drive) = (Order::Every, false);
    for c in items {
        match c {
            Class::Inv(p) => all = all.gcd(*p),
            Class::Drive => drive = true,
            _ => return None,
        }
    }
    Some(match all {
        Order::Every if drive => Class::Drive,
        _ if drive => Class::Inv(NONE),
        o => Class::Inv(o),
    })
}

#[derive(Clone, Debug)]
pub(super) enum Class {
    Inv(Order),
    Lin(Lin),
    Squares(Order, Vec<(bool, Lin)>),
    Phase(Phase),
    Raw,
    Drive,
}

/// `exact`: k exactly, where it is q (180 / pi)^e: a whole turn of an angle read
/// in degrees moves it by exactly 360 q.
#[derive(Clone, Debug)]
pub(super) struct Phase {
    k: I,
    drives: Vec<(NodeId, I)>,
    order: Order,
    fixed: bool,
    exact: Option<(Q, i8)>,
}

fn by(q: f64, e: i8) -> Option<(Q, i8)> {
    Q::from_float(q).map(|q| (q, e))
}

impl Phase {
    fn scaled(self, c: I, exact: Option<(Q, i8)>) -> Phase {
        let m = |x: I| interval::mul_o(x, c);
        let exact = match (self.exact, exact) {
            (Some((q, e)), Some((r, f))) => e.checked_add(f).map(|e| (q * r, e)).filter(|(q, _)| q.numer().bits().max(q.denom().bits()) <= 256),
            _ => None,
        };
        Phase { k: m(self.k), drives: self.drives.into_iter().map(|(s, ks)| (s, m(ks))).collect(), exact, ..self }
    }

    fn plus(mut self, s: NodeId, c: I) -> Phase {
        match self.drives.iter_mut().find(|d| d.0 == s) {
            Some(d) => d.1 = interval::add_o(d.1, c),
            None => self.drives.push((s, c)),
        }
        self
    }

    fn angle(&self) -> bool {
        self.drives.is_empty() && self.k.lo == self.k.hi && self.k.lo.abs() == 1.0
    }
}

pub(super) struct Analysis<'g> {
    g: &'g Graph,
    pub(super) class: HashMap<NodeId, Class>,
    pub(super) slack: f64,
    pub(super) folds: Vec<(NodeId, u64)>,
    pub(super) exact_folds: bool,
    centre: [f64; 2],
    drive: Option<Var>,
    pub(super) coupling: Option<(NodeId, Coupling)>,
    /// Whether a fold whose pitch overruns the circle is read as one (`cover`).
    overrun: bool,
    pub(super) overran: Vec<Overran>,
}

/// A fold node `arg - P floor(arg / P)` whose n P is over 2 pi, its arg k atan2 + h.
#[derive(Clone, Copy, Debug)]
pub(super) struct Overran {
    pub(super) fold: NodeId,
    pub(super) arg: NodeId,
    pub(super) k: f64,
    pub(super) turns: u64,
}

impl Analysis<'_> {
    /// Each of `ids` classified, ascending, so each after the nodes it reads.
    pub(super) fn run<'g>(g: &'g Graph, ids: &[NodeId], centre: [f64; 2], drive: Option<Var>, overrun: bool) -> Analysis<'g> {
        let mut a = Analysis { g, class: HashMap::new(), slack: 0.0, folds: Vec::new(), exact_folds: false, centre, drive, coupling: None, overrun, overran: Vec::new() };
        for &id in ids {
            let c = a.classify(id);
            a.class.insert(id, c);
        }
        a
    }

    fn classify(&mut self, id: NodeId) -> Class {
        let node = self.g.nodes[id as usize];
        let form = |i: usize| Class::Lin(Lin { a: (i == 0).then(Coef::one), b: (i == 1).then(Coef::one), order: Order::Every });
        match node {
            Node::Var(Var::X) => return if self.centre[0] == 0.0 { form(0) } else { Class::Raw },
            Node::Var(Var::Y) => return if self.centre[1] == 0.0 { form(1) } else { Class::Raw },
            Node::Var(v) if Some(v) == self.drive => return Class::Drive,
            Node::Const(_) | Node::Var(_) | Node::Frame(_) | Node::Within(..) => return Class::Inv(Order::Every),
            Node::Tag(..) | Node::Lipschitz(..) | Node::Deriv(..) | Node::Read(..) | Node::Real(..) => {
                return self.class[&value_children(node).0[0]].clone();
            }
            Node::CornerReach(ci, r, guard, at) => {
                // Exact ball-clearance is an isometry invariant: with the frame's coordinates
                // invariant, or (fx, fy) turning as a pair and fz invariant, the corner test
                // keeps the gcd order.
                let Node::Frame([fx, fy, fz]) = self.g.nodes[at as usize] else { return Class::Raw };
                if let (Class::Inv(_), Class::Inv(_), Class::Inv(_)) = (&self.class[&fx], &self.class[&fy], &self.class[&fz]) {
                    return combine_inv([&self.class[&r], &self.class[&guard], &self.class[&fx], &self.class[&fy], &self.class[&fz]]).unwrap_or(Class::Raw);
                }
                if let (Class::Lin(lx), Class::Lin(ly), Class::Inv(oz)) = (&self.class[&fx], &self.class[&fy], &self.class[&fz])
                    && lx.pairs(ly)
                {
                    let (a, b) = self.g.corners[ci as usize];
                    let (ca, cb) = if self.centre == [0.0, 0.0] {
                        (self.class[&a].clone(), self.class[&b].clone())
                    } else {
                        let sa = turn_symmetry(self.g, a);
                        let sb = turn_symmetry(self.g, b);
                        if sa.slack != 0.0 || sb.slack != 0.0 {
                            return Class::Raw;
                        }
                        (Class::Inv(sa.order), Class::Inv(sb.order))
                    };
                    let (olx, oly, ooz) = (Class::Inv(lx.order), Class::Inv(ly.order), Class::Inv(*oz));
                    return combine_inv([&ca, &cb, &self.class[&r], &self.class[&guard], &olx, &oly, &ooz]).unwrap_or(Class::Raw);
                }
                return Class::Raw;
            }
            _ => {}
        }
        if let Some((i, c)) = about(self.g, id)
            && c == self.centre[i]
        {
            return form(i);
        }
        let (ch, k) = value_children(node);
        if let Some(c) = combine_inv(ch[..k].iter().map(|c| &self.class[c])) {
            return c;
        }
        let class = |n: NodeId| self.class[&n].clone();
        match node {
            Node::Un(op, a) => match (op, class(a)) {
                (UnOp::Neg, c @ (Class::Lin(_) | Class::Squares(..) | Class::Phase(_))) => negate(c),
                (UnOp::Square, Class::Lin(l)) => Class::Squares(Order::Every, vec![(false, l)]),
                // A half turn negates a form; its size it keeps.
                (UnOp::Abs, Class::Lin(l)) => self.exact_inv(Order::Of(2).gcd(l.order)),
                (UnOp::Cos | UnOp::Sin, Class::Phase(p)) => self.periodic(a, p),
                (UnOp::Rad | UnOp::Deg, Class::Lin(l)) => Class::Lin(l.scale(false, &[Factor::Pi180(op == UnOp::Deg)], Order::Every)),
                (UnOp::Rad, Class::Phase(p)) => Class::Phase(p.scaled(interval::RAD, by(1.0, -1))),
                (UnOp::Deg, Class::Phase(p)) => Class::Phase(p.scaled(interval::DEG, by(1.0, 1))),
                _ => Class::Inv(NONE),
            },
            Node::Bin(op, a, b) => self.bin(id, op, a, b),
            _ => Class::Inv(NONE),
        }
    }

    fn bin(&mut self, id: NodeId, op: BinOp, a: NodeId, b: NodeId) -> Class {
        let (ca, cb) = (self.class[&a].clone(), self.class[&b].clone());
        let constant = |n: NodeId| self.g.as_const(n).map(I::point);
        match op {
            BinOp::Add | BinOp::Sub => {
                if op == BinOp::Sub
                    && let Some(c) = self.fold(id, a, b)
                {
                    return c;
                }
                let sign = I::point(if op == BinOp::Sub { -1.0 } else { 1.0 });
                match (ca, cb) {
                    (Class::Phase(p), Class::Drive) => Class::Phase(p.plus(b, sign)),
                    (Class::Drive, Class::Phase(q)) => Class::Phase(q.scaled(sign, by(sign.lo, 0)).plus(a, I::point(1.0))),
                    (ca, cb) => add(ca, if op == BinOp::Sub { negate(cb) } else { cb }),
                }
            }
            BinOp::Mul => match (ca, cb) {
                (Class::Lin(l), Class::Lin(_)) if a == b => Class::Squares(Order::Every, vec![(false, l)]),
                // Two forms a half turn negates both of: their product it keeps.
                (Class::Lin(l), Class::Lin(m)) => self.exact_inv(Order::Of(2).gcd(l.order).gcd(m.order)),
                (Class::Lin(l), Class::Inv(o)) => self.scaled(l, b, o, false),
                (Class::Inv(o), Class::Lin(l)) => self.scaled(l, a, o, false),
                (Class::Phase(p), Class::Inv(_)) if constant(b).is_some() => Class::Phase(p.scaled(constant(b).unwrap(), by(constant(b).unwrap().lo, 0))),
                (Class::Inv(_), Class::Phase(p)) if constant(a).is_some() => Class::Phase(p.scaled(constant(a).unwrap(), by(constant(a).unwrap().lo, 0))),
                _ => Class::Inv(NONE),
            },
            BinOp::Div => match (ca, cb) {
                (Class::Lin(l), Class::Inv(o)) => self.scaled(l, b, o, true),
                (Class::Phase(p), Class::Inv(_)) => match constant(b) {
                    Some(c) if c.lo != 0.0 => Class::Phase(p.scaled(interval::bin(BinOp::Div, I::point(1.0), c).0, by(c.lo, 0).map(|(q, e)| (q.recip(), e)))),
                    _ => Class::Inv(NONE),
                },
                _ => Class::Inv(NONE),
            },
            BinOp::Atan2 => match (ca, cb) {
                (Class::Lin(v), Class::Lin(u)) if u.pairs(&v) => {
                    let with = v.a == neg_coef(&u.b) && v.b == u.a;
                    let coef_iv = |c: &Coef| -> Option<I> {
                        let mut acc = I::point(1.0);
                        for f in &c.factors {
                            let (iv, recip) = match *f {
                                Factor::Num(x, r) => (I::point(f64::from_bits(x)), r),
                                Factor::Pi180(r) => (interval::un(UnOp::Rad, I::point(1.0)), r),
                                Factor::Node(k, r) => {
                                    let iv = match self.g.nodes[k as usize] {
                                        Node::Within(l, h, _, _) => {
                                            let (lo, hi) = (self.g.as_const(l)?, self.g.as_const(h)?);
                                            (lo <= hi).then(|| I::new(lo, hi))?
                                        }
                                        _ => I::point(self.g.as_const(k)?),
                                    };
                                    (iv, r)
                                }
                            };
                            if !iv.lo.is_finite() || !iv.hi.is_finite() {
                                return None;
                            }
                            if recip {
                                if iv.lo <= 0.0 && iv.hi >= 0.0 {
                                    return None;
                                }
                                acc = interval::bin(BinOp::Div, acc, iv).0;
                            } else {
                                acc = interval::mul_o(acc, iv);
                            }
                            if !acc.lo.is_finite() || !acc.hi.is_finite() {
                                return None;
                            }
                        }
                        Some(acc)
                    };
                    let ivs: Option<Vec<I>> = [&u.a, &u.b].into_iter().flatten().map(coef_iv).collect();
                    let fixed = ivs.is_some_and(|vs| vs.iter().any(|iv| iv.lo > 0.0 || iv.hi < 0.0));
                    let k = if with { 1.0 } else { -1.0 };
                    Class::Phase(Phase { k: I::point(k), drives: Vec::new(), order: u.order.gcd(v.order), fixed, exact: by(k, 0) })
                }
                _ => Class::Inv(NONE),
            },
            _ => Class::Inv(NONE),
        }
    }

    fn periodic(&mut self, arg: NodeId, p: Phase) -> Class {
        // A turn by 2 pi / |n| moves n angles by a whole turn, which sine and cosine do
        // not see. Exactly n, as written: a float n is that number.
        if p.drives.is_empty() {
            let n = p.k.lo;
            return match p.fixed && p.k.lo == p.k.hi && n != 0.0 && n.fract() == 0.0 && n.abs() < 1e9 {
                true => self.exact_inv(Order::Of(n.abs() as u64).gcd(p.order)),
                false => Class::Inv(NONE),
            };
        }
        let n = p.k.mid().round();
        let off = (p.k.lo - n).abs().max((p.k.hi - n).abs());
        if !p.fixed || p.order != Order::Every || n == 0.0 || !(off <= 1e-9) || !p.drives.iter().all(|d| d.1.is_finite()) {
            return Class::Inv(NONE);
        }
        match &self.coupling {
            None => {
                let seam = interval::mul_up(std::f64::consts::TAU.next_up(), off);
                self.coupling = Some((arg, Coupling { k: p.k, drives: p.drives, seam }));
                Class::Inv(Order::Every)
            }
            Some((a, _)) if *a == arg => Class::Inv(Order::Every),
            _ => Class::Inv(NONE),
        }
    }

    /// An exact (slack-0) rotation claim of order > 1: its angle is 2 pi / n
    /// exactly, which an inexact fold's pitch misses by at least its own slack,
    /// so the two cannot share one shifted-rotation angle.
    fn exact_inv(&mut self, o: Order) -> Class {
        if !matches!(o, Order::Of(1)) {
            self.exact_folds = true;
        }
        Class::Inv(o)
    }

    fn scaled(&self, l: Lin, k: NodeId, order: Order, recip: bool) -> Class {
        let mut neg = false;
        let mut fs = Vec::new();
        self.factors(k, recip, &mut neg, &mut fs);
        // A non-finite (infinite, NaN) or zero scale is not a real number: it
        // collapses c * x or c * y to the same value for every (x, y), so atan2
        // and len2 lose the angle and give no symmetry claim.
        for f in &fs {
            if let Factor::Num(x, _) = f {
                let v = f64::from_bits(*x);
                if v == 0.0 || !v.is_finite() {
                    return Class::Inv(NONE);
                }
            }
        }
        Class::Lin(l.scale(neg, &fs, order))
    }

    /// A product of constants and params alone is its f64 value, which reordering
    /// its factors can change (one order underflows to 0): one factor, equal only to
    /// itself.
    fn factors(&self, k: NodeId, recip: bool, neg: &mut bool, out: &mut Vec<Factor>) {
        match self.g.nodes[k as usize] {
            Node::Const(v) => {
                *neg ^= v < 0.0;
                if v.abs() != 1.0 {
                    out.push(Factor::Num(v.abs().to_bits(), recip));
                }
            }
            Node::Un(UnOp::Neg, a) => {
                *neg ^= true;
                self.factors(a, recip, neg, out);
            }
            Node::Bin(BinOp::Mul, a, b) if !recip && !self.g.fixed_scalar(k) => {
                self.factors(a, false, neg, out);
                self.factors(b, false, neg, out);
            }
            _ => out.push(Factor::Node(k, recip)),
        }
    }

    fn fold(&mut self, id: NodeId, a: NodeId, m: NodeId) -> Option<Class> {
        let p = match &self.class[&a] {
            Class::Phase(p) if p.drives.is_empty() && p.fixed => p.clone(),
            _ => return None,
        };
        let o = p.order;
        let pitch = match pitch_of(self.g, a, m)? {
            None => 1.0,
            Some(p) => self.g.as_const(p)?,
        };
        if let (Some((q, 1)), Some(pq)) = (&p.exact, Q::from_float(pitch.abs()))
            && pq != Q::from_integer(0.into())
        {
            let turns = q * Q::from_integer(360.into()) / pq;
            let turns = if turns < Q::from_integer(0.into()) { -turns } else { turns };
            let whole = turns.is_integer() && turns >= Q::from_integer(1.into()) && turns.numer().bits() < 52;
            if whole {
                return Some(self.exact_inv(Order::Of(turns.to_integer().try_into().expect("under 2^52")).gcd(o)));
            }
            return None;
        }
        if !p.angle() {
            return None;
        }
        let k = p.k.lo;
        let p = pitch.abs();
        let turns = (std::f64::consts::TAU / p).round();
        if !(turns >= 1.0 && turns < 2f64.powi(52)) {
            return None;
        }
        // |n P - 2 pi|, rounded up: n P rounds by at most half an ulp of 2 pi, TAU is
        // within half of one, and their difference is exact.
        let off = (turns * p - std::f64::consts::TAU).abs() + 2.0 * f64::EPSILON * std::f64::consts::TAU;
        if off > 1e-9 {
            return None;
        }
        if !within_the_circle(turns, p) {
            if !self.overrun {
                return None;
            }
            self.overran.push(Overran { fold: id, arg: a, k, turns: turns as u64 });
        }
        self.slack = self.slack.max(off);
        if !self.folds.contains(&(a, p.to_bits())) {
            self.folds.push((a, p.to_bits()));
        }
        Some(Class::Inv(Order::Of(turns as u64).gcd(o)))
    }
}

/// Whether n P <= 2 pi in real numbers, for n P within 1e-9 of it. n P is
/// hi + lo exactly (the product and what its rounding dropped, by fma), hi - TAU
/// is exact (the two are within a factor of 2), and 2 pi is TAU and a tail of
/// 2.4492935982947063545e-16: so n P - TAU, rounded up, is at most a float under
/// that tail.
fn within_the_circle(n: f64, p: f64) -> bool {
    const TAU_TAIL: f64 = 2.4492935982947064e-16;
    let hi = n * p;
    let lo = n.mul_add(p, -hi);
    interval::add_up(hi - std::f64::consts::TAU, lo) <= TAU_TAIL.next_down()
}

fn negate(c: Class) -> Class {
    match c {
        Class::Lin(l) => Class::Lin(l.negated()),
        Class::Squares(o, t) => Class::Squares(o, t.into_iter().map(|(s, l)| (!s, l)).collect()),
        Class::Phase(p) => Class::Phase(p.scaled(I::point(-1.0), by(-1.0, 0))),
        c => c,
    }
}

fn add(a: Class, b: Class) -> Class {
    match (a, b) {
        (Class::Lin(p), Class::Lin(q)) => {
            // Coefficients are not added: one side's, where the other has none.
            let slot = |x: Option<Coef>, y: Option<Coef>| match (x, y) {
                (Some(_), Some(_)) => Err(()),
                (x, y) => Ok(x.or(y)),
            };
            match (slot(p.a, q.a), slot(p.b, q.b)) {
                (Ok(a), Ok(b)) => Class::Lin(Lin { a, b, order: p.order.gcd(q.order) }),
                _ => Class::Inv(NONE),
            }
        }
        (Class::Phase(q), Class::Inv(p)) | (Class::Inv(p), Class::Phase(q)) => Class::Phase(Phase { order: q.order.gcd(p), ..q }),
        (Class::Squares(o, t), Class::Inv(p)) | (Class::Inv(p), Class::Squares(o, t)) => squares(o.gcd(p), t),
        (Class::Squares(o, mut t), Class::Squares(p, u)) => {
            t.extend(u);
            squares(o.gcd(p), t)
        }
        _ => Class::Inv(NONE),
    }
}

fn squares(mut order: Order, terms: Vec<(bool, Lin)>) -> Class {
    let mut left: Vec<(bool, Lin)> = Vec::new();
    for (s, l) in terms {
        match left.iter().position(|(s2, l2)| *s2 == s && l2.pairs(&l)) {
            Some(i) => {
                let (_, l2) = left.swap_remove(i);
                order = order.gcd(l.order).gcd(l2.order);
            }
            None => left.push((s, l)),
        }
    }
    if left.is_empty() { Class::Inv(order) } else { Class::Squares(order, left) }
}
