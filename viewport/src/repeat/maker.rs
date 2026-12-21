use super::{ATAN2, Bound, INDICES, OVERFLOW, ROUND, TURN, UNDERFLOW, UNKNOWN, bound, least, mag, neg};
use crate::compiled::{BINARY, value_of};
use crate::fit::Step;
use ink_core::interval::{self, I};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};

/// p times the step `at`, plus q: a step's value through the constants it is scaled and
/// offset by since `at` (itself: p 1, q 0). `err_p * |at| + err_q` bounds f64 rounding error
/// accumulated along the affine chain so catastrophic cancellation (e.g. `(atan2 + 1e16) - 1e16`)
/// is never mistaken for an exact rotation.
#[derive(Clone, Copy)]
pub(super) struct Ang {
    pub at: u32,
    pub y: u32,
    pub x: u32,
    pub p: f64,
    pub q: f64,
    pub err_p: f64,
    pub err_q: f64,
}

impl Ang {
    pub(super) fn error_at(self, max_at: f64) -> f64 {
        self.err_p * max_at + self.err_q
    }
}

/// The steps made so far for one outcome: each of the formula's steps as a step made (`id`),
/// and each step made, its bound over the cell given the outcome's indices and side.
#[derive(Clone)]
pub(super) struct State {
    pub id: Vec<u32>,
    pub val: Vec<Bound>,
}

impl State {
    pub(super) fn get(&self, i: u32) -> Bound {
        self.val.get(i as usize).copied().unwrap_or(UNKNOWN)
    }

    pub(super) fn set(&mut self, i: u32, b: Bound) {
        if self.val.len() <= i as usize {
            self.val.resize(i as usize + 1, UNKNOWN);
        }
        self.val[i as usize] = b;
    }
}

/// Inline root tuple for <= 6 roots (all `fit` and `paint` callers), avoiding per-leaf `Vec` heap allocations.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum LeafRoots {
    Inline([u32; 6], u8),
    Heap(Vec<u32>),
}

impl LeafRoots {
    pub(super) fn empty() -> Self {
        Self::Inline([0; 6], 0)
    }

    pub(super) fn from_slice(roots: &[u32], id: &[u32]) -> Self {
        if roots.len() <= 6 {
            let mut arr = [0u32; 6];
            for (dst, &r) in arr.iter_mut().zip(roots) {
                *dst = id[r as usize];
            }
            Self::Inline(arr, roots.len() as u8)
        } else {
            Self::Heap(roots.iter().map(|&r| id[r as usize]).collect())
        }
    }

    pub(super) fn as_slice(&self) -> &[u32] {
        match self {
            Self::Inline(arr, len) => &arr[..*len as usize],
            Self::Heap(v) => v,
        }
    }
}

/// The outcomes: the roots where nothing more is tried; under a floor one per index from
/// `first` (`line`: its seams are rays, used only where adjacent branches prove continuous there);
/// under atan2's cut, negative and non-negative angle sides.
pub(super) enum Tree {
    Leaf(LeafRoots),
    Floor { arg: u32, first: f64, line: Option<Ang>, continuous: Vec<bool>, kids: Vec<Tree> },
    Cut { cond: u32, y: u32, continuous: bool, kids: Vec<Tree> },
}

impl Tree {
    pub(super) fn leaves<'a>(&'a self, out: &mut Vec<&'a [u32]>) {
        match self {
            Tree::Leaf(r) => {
                let s = r.as_slice();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
            Tree::Floor { kids, .. } | Tree::Cut { kids, .. } => kids.iter().for_each(|k| k.leaves(out)),
        }
    }
}

pub(super) struct Maker<'a> {
    pub code: &'a [Step],
    pub roots: &'a [u32],
    pub need: &'a [bool],
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    pub out: Vec<Step>,
    pub seen: HashMap<(u8, u32, u32, u32, u64), u32, ink_core::hash::MixHash>,
    pub ang: Vec<Ang>,
    pub turns: Vec<(f64, f64)>,
    /// A row's floor is left a floor: its steps are every copy's (a turn's are its own).
    pub shared: bool,
    /// A min, max or select of one operand over the cell is that operand.
    pub decide: bool,
    /// How many more outcomes may be tried.
    pub left: usize,
    /// A floor of a few indices, or the cut, was met with none left to try it.
    pub wide: bool,
    /// Whether to prove polar seam continuity (`polar_seam_continuous`). Unneeded when `cases <= 1`
    /// because `join` only emits seam selects when multiple distinct leaves survive.
    pub prove_seams: bool,
    /// When `Some(cap)`, abort DFS immediately once more than `cap` distinct leaf root tuples appear.
    pub max_leaves: Option<usize>,
    pub leaf_set: Vec<LeafRoots>,
    pub aborted: bool,
    pub changed: bool,
}

impl Maker<'_> {
    pub(super) fn constant(&self, i: u32) -> Option<f64> {
        let s = &self.out[i as usize];
        (s.op == 0).then_some(s.v)
    }

    fn intern(&mut self, s: Step) -> u32 {
        let key = (s.op, s.a, s.b, s.c, s.v.to_bits());
        if let Some(&i) = self.seen.get(&key) {
            return i;
        }
        let id = self.out.len() as u32;
        self.ang.push(self.ang_of(&s, id));
        self.out.push(s);
        self.seen.insert(key, id);
        id
    }

    fn ang_of(&self, s: &Step, id: u32) -> Ang {
        const ULP: f64 = f64::EPSILON;
        let k = |i: u32| self.constant(i);
        let g = |i: u32| self.ang[i as usize];
        let (a, b) = (if s.op >= 5 { Some(s.a) } else { None }, if s.op >= 15 { Some(s.b) } else { None });
        let (ga, gb, ka, kb) = (a.map(g), b.map(g), a.and_then(k), b.and_then(k));
        let made = match (s.op, ga, kb, ka, gb) {
            (5, Some(g), ..) => Some((g, -g.p, -g.q, g.err_p, g.err_q)),
            (15, Some(g), Some(c), ..) | (15, .., Some(c), Some(g)) => Some((g, g.p, g.q + c, g.err_p, g.err_q + ULP * (g.q.abs() + c.abs()))),
            (16, Some(g), Some(c), ..) => Some((g, g.p, g.q - c, g.err_p, g.err_q + ULP * (g.q.abs() + c.abs()))),
            (16, .., Some(c), Some(g)) => Some((g, -g.p, c - g.q, g.err_p, g.err_q + ULP * (g.q.abs() + c.abs()))),
            (17, Some(g), Some(c), ..) | (17, .., Some(c), Some(g)) => {
                let ac = c.abs();
                Some((g, g.p * c, g.q * c, (g.err_p + ULP * g.p.abs()) * ac, (g.err_q + ULP * g.q.abs()) * ac))
            }
            (18, Some(g), Some(c), ..) if c != 0.0 => {
                let ac = c.abs();
                Some((g, g.p / c, g.q / c, (g.err_p + ULP * g.p.abs()) / ac, (g.err_q + ULP * g.q.abs()) / ac))
            }
            _ => None,
        };
        match made.filter(|m| {
            m.1.is_finite()
                && m.2.is_finite()
                && m.3.is_finite()
                && m.4.is_finite()
                && (self.out[m.0.at as usize].op != 21 || m.1.abs() * PI + m.2.abs() + m.3 * PI + m.4 < OVERFLOW * 0.5)
        }) {
            Some((g, p, q, err_p, err_q)) => Ang { p, q, err_p, err_q, ..g },
            None => Ang { at: id, y: s.a, x: s.b, p: 1.0, q: 0.0, err_p: 0.0, err_q: 0.0 },
        }
    }

    /// The step as an angle: p atan2(y, x) + q.
    pub(super) fn angle(&self, i: u32) -> Option<Ang> {
        let g = self.ang[i as usize];
        (self.out[g.at as usize].op == 21).then_some(g)
    }

    fn konst(&mut self, st: &mut State, v: f64) -> u32 {
        let id = self.intern(Step { op: 0, v, ..Default::default() });
        let ftz = if v.abs() < UNDERFLOW { v.abs() } else { 0.0 };
        let e = (v - (v as f32) as f64).abs() + ftz;
        let e = if e.is_nan() || (v.abs() + e).partial_cmp(&OVERFLOW) != Some(std::cmp::Ordering::Less) { f64::INFINITY } else { e };
        st.set(id, (I::point(v), e));
        id
    }

    /// A turn's cosine and sine: 0 and 1 where within rounding of them, and one turn's where
    /// within rounding of one made before (a turn more is the same turn).
    fn turn(&mut self, q: f64) -> (f64, f64) {
        const SNAP: f64 = 64.0 * f64::EPSILON;
        let snap = |v: f64| if v.abs() <= SNAP { 0.0 } else { v };
        let (mut c, mut s) = (snap(q.cos()), snap(q.sin()));
        if c == 0.0 || s == 0.0 {
            (c, s) = (c.round(), s.round());
        }
        if let Some(&t) = self.turns.iter().find(|t| (t.0 - c).abs() + (t.1 - s).abs() <= SNAP) {
            return t;
        }
        self.turns.push((c, s));
        (c, s)
    }

    /// The two squared under a square root: a radius.
    fn radius(&self, r: u32) -> Option<(u32, u32)> {
        let s = self.out[r as usize];
        let sum = self.out[s.a as usize];
        if s.op != 7 || sum.op != 15 {
            return None;
        }
        let squared = |i: u32| {
            let q = self.out[i as usize];
            (q.op == 8 || (q.op == 17 && q.a == q.b)).then_some(q.a)
        };
        let (a, b) = (squared(sum.a)?, squared(sum.b)?);
        Some((a.min(b), a.max(b)))
    }

    /// r cos(theta + q) or r sin(theta + q), r the radius of theta's own y and x: a turn of them.
    fn turned(&mut self, st: &mut State, a: u32, b: u32) -> Option<u32> {
        for (t, r) in [(a, b), (b, a)] {
            let s = self.out[t as usize];
            if s.op != 11 && s.op != 12 {
                continue;
            }
            let Some(g) = self.angle(s.a) else { continue };
            if !((g.p - 1.0).abs() <= TURN && g.error_at(PI) <= TURN) || self.radius(r) != Some((g.y.min(g.x), g.y.max(g.x))) {
                continue;
            }
            let (c_val, sn_val) = self.turn(g.q);
            let (c, sn) = (self.konst(st, c_val), self.konst(st, sn_val));
            self.changed = true;
            let res = if s.op == 12 {
                let (xc, ys) = (self.node(st, 17, g.x, c, 0), self.node(st, 17, g.y, sn, 0));
                self.node(st, 16, xc, ys, 0)
            } else {
                let (yc, xs) = (self.node(st, 17, g.y, c, 0), self.node(st, 17, g.x, sn, 0));
                self.node(st, 15, yc, xs, 0)
            };
            if !st.val.is_empty() {
                let (rv, re) = st.get(r);
                let delta = (c_val - g.q.cos()).abs() + (sn_val - g.q.sin()).abs() + (g.p - 1.0).abs() * PI + g.error_at(PI);
                let (v, e) = st.get(res);
                st.set(res, (v, e + delta * (mag(rv) + re)));
            }
            return Some(res);
        }
        None
    }

    /// Fold a constant operation only when f32 error stays within the constant's own rounding
    /// scale, preserving any accumulated f32 error on `st` so downstream `select`/`floor` stay sound.
    fn fold_const(&mut self, st: &mut State, op: u8, a: u32, b: u32, r: f64) -> Option<u32> {
        if st.val.is_empty() {
            return Some(self.konst(st, r));
        }
        let (va, vb) = (st.get(a), if op >= 15 { st.get(b) } else { st.get(a) });
        let (vr, er) = match op {
            19 | 20 => (interval::bin(BINARY[op as usize - 15], va.0, vb.0).0, va.1.max(vb.1)),
            _ => bound(op, va, vb),
        };
        if op == 14 && (vr.lo != vr.hi || er != 0.0) {
            return None;
        }
        let exact = va.1 == 0.0
            && (op < 15 || vb.1 == 0.0)
            && matches!(op, 5 | 6 | 8 | 14 | 15 | 16 | 17 | 19 | 20)
            && (r == 0.0 || (r.abs() >= UNDERFLOW && r.abs() < OVERFLOW && (r as f32) as f64 == r));
        if !exact && (!r.is_finite() || !er.is_finite() || er > 4.0 * (ROUND * r.abs() + UNDERFLOW)) {
            return None;
        }
        let id = self.konst(st, r);
        if !exact {
            st.set(id, (I::point(r), st.get(id).1.max(er)));
        }
        Some(id)
    }

    /// A step of the steps made: folded where its operands are constants or leave it nothing
    /// to do (program.rs's own rules: what a tape of the same steps lowers to), a turn where
    /// it is one, else itself, once.
    pub(super) fn node(&mut self, st: &mut State, op: u8, a: u32, b: u32, c: u32) -> u32 {
        let (ka, kb) = (self.constant(a), if op >= 15 { self.constant(b) } else { None });
        let (ea_zero, eb_zero) = (st.val.is_empty() || st.get(a).1 == 0.0, st.val.is_empty() || op < 15 || st.get(b).1 == 0.0);
        match op {
            5..=14 => {
                if let Some(x) = ka
                    && let Some(id) = self.fold_const(st, op, a, 0, value_of(op as u32, x, 0.0, 0.0))
                {
                    return id;
                }
                // (-(-a) is a; |-a| and (-a)^2 are a's: exactly.)
                let inner = self.out[a as usize];
                if inner.op == 5 && matches!(op, 5 | 6 | 8) {
                    return if op == 5 { inner.a } else { self.node(st, op, inner.a, 0, 0) };
                }
            }
            15..=23 => {
                if let (Some(x), Some(y)) = (ka, kb)
                    && let Some(id) = self.fold_const(st, op, a, b, value_of(op as u32, x, y, 0.0))
                {
                    return id;
                }
                match op {
                    15 if ka == Some(0.0) && ea_zero => return b,
                    15 | 16 if kb == Some(0.0) && eb_zero => return a,
                    16 if a == b && (st.val.is_empty() || st.get(a).1.is_finite()) => return self.konst(st, 0.0),
                    16 if ka == Some(0.0) && ea_zero => return self.node(st, 5, b, 0, 0),
                    17 | 18 if (ka == Some(0.0) && ea_zero) || (kb == Some(0.0) && eb_zero) => return self.konst(st, 0.0),
                    17 if ka == Some(1.0) && ea_zero => return b,
                    17 | 18 if kb == Some(1.0) && eb_zero => return a,
                    17 if ka == Some(-1.0) && ea_zero => return self.node(st, 5, b, 0, 0),
                    17 | 18 if kb == Some(-1.0) && eb_zero => return self.node(st, 5, a, 0, 0),
                    19 | 20 if a == b => return a,
                    _ => {}
                }
                if op == 17
                    && let Some(r) = self.turned(st, a, b)
                {
                    return r;
                }
            }
            _ => {
                if b == c {
                    return b;
                }
                if let Some(x) = ka {
                    let e = if st.val.is_empty() { 0.0 } else { st.get(a).1 };
                    if x + e < 0.0 {
                        return b;
                    }
                    if x - e >= 0.0 {
                        return c;
                    }
                }
            }
        }
        let id = self.intern(Step { op, a, b, c, v: 0.0 });
        let (va, vb, vc) = (st.get(a), st.get(b), st.get(c));
        let val = match op {
            19 | 20 => (interval::bin(BINARY[op as usize - 15], va.0, vb.0).0, va.1.max(vb.1)),
            24 => (interval::select(I::new(va.0.lo - va.1, va.0.hi + va.1), vb.0, vc.0).0, vb.1.max(vc.1)),
            17 if a == b => bound(8, va, va),
            _ => bound(op, va, if op >= 15 { vb } else { va }),
        };
        st.set(id, val);
        id
    }

    /// The floor's operand as an angle, where each of its seams in the cell is a ray within a
    /// quarter turn of every point of the cell and `g` has no significant affine rounding error.
    fn line(&self, st: &State, arg: u32, first: f64, count: f64) -> Option<Ang> {
        let g = self.angle(arg).filter(|g| g.p != 0.0 && g.error_at(PI) <= TURN * g.p.abs())?;
        let (t, e) = st.get(g.at);
        (1..count as usize)
            .all(|i| {
                let b = (first + i as f64 - g.q) / g.p;
                t.lo - e >= b - FRAC_PI_2 && t.hi + e <= b + FRAC_PI_2
            })
            .then_some(g)
    }

    /// Negative where the floor of `arg` is below k. Uses a ray predicate only when `line` is
    /// `Some(g)` AND the two adjacent copies are proved continuous along that ray; otherwise keeps
    /// exact `arg - k`.
    fn below(&mut self, st: &mut State, arg: u32, k: f64, line: Option<Ang>, continuous: bool) -> u32 {
        if continuous && let Some(g) = line {
            let (c, s) = self.turn((k - g.q) / g.p);
            let sign = if g.p < 0.0 { -1.0 } else { 1.0 };
            let (c, s) = (self.konst(st, sign * c), self.konst(st, sign * s));
            let (yc, xs) = (self.node(st, 17, g.y, c, 0), self.node(st, 17, g.x, s, 0));
            return self.node(st, 16, yc, xs, 0);
        }
        let k = self.konst(st, k);
        self.node(st, 16, arg, k, 0)
    }

    pub(super) fn run(&mut self, st: &mut State, from: usize) -> Tree {
        if self.aborted {
            return Tree::Leaf(LeafRoots::empty());
        }
        for k in from..self.code.len() {
            if !self.need[k] {
                continue;
            }
            let s = self.code[k];
            let (a, b, c) = (st.id[s.a as usize], st.id[s.b as usize], st.id[s.c as usize]);
            let id = match s.op {
                0 => self.konst(st, s.v),
                // (A point f32 puts in the cell may be a rounding outside it.)
                1..=3 => {
                    let id = self.intern(Step { op: s.op, ..Default::default() });
                    let v = I::new(self.lo[s.op as usize - 1], self.hi[s.op as usize - 1]);
                    let e = if mag(v) < OVERFLOW { ROUND * mag(v) + UNDERFLOW } else { f64::INFINITY };
                    st.set(id, (v, e));
                    id
                }
                4 => {
                    let id = self.intern(Step { op: 4, v: s.v, ..Default::default() });
                    st.set(id, UNKNOWN);
                    id
                }
                14 => {
                    let (v, e) = st.get(a);
                    let (first, last) = ((v.lo - e).floor(), (v.hi + e).floor());
                    let count = last - first + 1.0;
                    if count == 1.0 && first.abs() < (1u64 << 52) as f64 && (!self.shared || self.angle(a).is_some() || self.constant(a).is_some()) {
                        self.changed |= self.constant(a).is_none();
                        self.konst(st, first)
                    } else if (2.0..=INDICES).contains(&count) && count as usize - 1 > self.left {
                        self.wide = true;
                        self.node(st, 14, a, 0, 0)
                    } else if (2.0..=INDICES).contains(&count) {
                        let count_n = count as usize;
                        self.left -= count_n - 1;
                        let line = self.line(st, a, first, count);
                        let continuous: Vec<bool> = if self.prove_seams {
                            (1..count_n)
                                .map(|i| {
                                    line.is_some_and(|g| {
                                        let seam = first + i as f64;
                                        let ray = (seam - g.q) / g.p;
                                        let ray_err = g.error_at(PI) / g.p.abs() + 4.0 * f64::EPSILON * ray.abs();
                                        self.polar_seam_continuous(st, k, g.at, (ray, ray, ray_err), Some((seam - 1.0, seam)))
                                    })
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let mut kids = Vec::with_capacity(count_n);
                        for i in 0..count_n {
                            if self.aborted {
                                break;
                            }
                            if i + 1 < count_n {
                                let mut t = st.clone();
                                t.id[k] = self.konst(&mut t, first + i as f64);
                                kids.push(self.run(&mut t, k + 1));
                            } else {
                                st.id[k] = self.konst(st, first + i as f64);
                                kids.push(self.run(st, k + 1));
                            }
                        }
                        return Tree::Floor { arg: a, first, line, continuous, kids };
                    } else {
                        // (Of one index, kept: `bound` gives its range the index, no error.)
                        self.node(st, 14, a, 0, 0)
                    }
                }
                21 => {
                    let id = self.node(st, 21, a, b, 0);
                    let ((y, ey), (x, ex)) = (st.get(a), st.get(b));
                    let far = least(x) - ey - ex;
                    let cut = self.out[id as usize].op == 21 && far > 0.0 && x.hi < 0.0 && y.lo - ey < 0.0 && y.hi + ey >= 0.0;
                    self.wide |= cut && self.left == 0;
                    if cut && self.left > 0 {
                        self.left -= 1;
                        let e = (ey + ex) / far + ATAN2;
                        let side = |y: I| interval::bin(BINARY[6], y, x).0;
                        let sides = [neg(side(I::new(0.0, ey - y.lo))), side(I::new(0.0, y.hi + ey))];
                        let continuous = self.prove_seams && self.polar_seam_continuous(st, k, id, (-PI, PI, 0.0), None);
                        let mut kids = Vec::with_capacity(2);
                        let mut t = st.clone();
                        t.set(id, (sides[0], e));
                        t.id[k] = id;
                        kids.push(self.run(&mut t, k + 1));
                        if !self.aborted {
                            st.set(id, (sides[1], e));
                            st.id[k] = id;
                            kids.push(self.run(st, k + 1));
                        }
                        return Tree::Cut { cond: id, y: a, continuous, kids };
                    }
                    id
                }
                19 | 20 => {
                    let ((va, ea), (vb, eb)) = (st.get(a), st.get(b));
                    let (x, y) = if s.op == 19 { (va, vb) } else { (neg(va), neg(vb)) };
                    let take = if a == b || self.decide && x.hi + ea <= y.lo - eb {
                        Some(a)
                    } else if self.decide && y.hi + eb <= x.lo - ea {
                        Some(b)
                    } else {
                        None
                    };
                    self.changed |= take.is_some();
                    take.unwrap_or_else(|| self.node(st, s.op, a, b, 0))
                }
                24 => {
                    let (v, e) = st.get(a);
                    let take = if b == c || self.decide && v.hi + e < 0.0 {
                        Some(b)
                    } else if self.decide && v.lo - e >= 0.0 {
                        Some(c)
                    } else {
                        None
                    };
                    self.changed |= take.is_some();
                    take.unwrap_or_else(|| self.node(st, 24, a, b, c))
                }
                5..=23 => self.node(st, s.op, a, if s.op >= 15 { b } else { 0 }, 0),
                _ => {
                    let id = self.intern(Step { op: s.op, a, b, c, v: s.v });
                    st.set(id, UNKNOWN);
                    id
                }
            };
            st.id[k] = id;
        }
        let leaf = LeafRoots::from_slice(self.roots, &st.id);
        if let Some(cap) = self.max_leaves
            && !self.leaf_set.contains(&leaf)
        {
            if self.leaf_set.len() >= cap {
                self.aborted = true;
                return Tree::Leaf(LeafRoots::empty());
            }
            self.leaf_set.push(leaf.clone());
        }
        Tree::Leaf(leaf)
    }

    /// Root `r` over the outcomes: a select on each seam that parts two that differ.
    pub(super) fn join(&mut self, t: &Tree, r: usize) -> u32 {
        let none = &mut State { id: Vec::new(), val: Vec::new() };
        match t {
            Tree::Leaf(roots) => roots.as_slice()[r],
            Tree::Floor { arg, first, line, continuous, kids } => {
                let mut acc = self.join(&kids[kids.len() - 1], r);
                for i in (1..kids.len()).rev() {
                    let under = self.join(&kids[i - 1], r);
                    if under != acc {
                        let side = self.below(none, *arg, first + i as f64, *line, continuous.get(i - 1).copied().unwrap_or(false));
                        acc = self.node(none, 24, side, under, acc);
                    }
                }
                acc
            }
            Tree::Cut { cond, y, continuous, kids } => {
                let (under, over) = (self.join(&kids[0], r), self.join(&kids[1], r));
                let pred = if *continuous { *y } else { *cond };
                self.node(none, 24, pred, under, over)
            }
        }
    }
}
