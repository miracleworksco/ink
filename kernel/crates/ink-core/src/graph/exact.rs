use super::{BinOp, EXACT, Fingerprint, Graph, Node, NodeId, OWNED, REAL, UnOp, WRITTEN, bin_f64, exact_bin, exact_un, un_f64};
use crate::exact::{Exact, Fraction, Ratio};
use std::sync::Arc;

crate::saved! {
#[derive(Clone, PartialEq)]
pub(super) struct RealConstant {
    exact: Exact,
    folded_ratio: bool,
    decimal: Option<Arc<Fraction>>,
}
}

impl Graph {
    pub(super) fn real_of(&self, n: NodeId) -> Option<&RealConstant> {
        let n = self.numeric(n);
        if self.flagged(n, REAL) { self.reals.get(&n) } else { None }
    }

    /// Moving a constant next to a parameter can recover a fraction that was
    /// rounded in a static expression. Guard changes of coordinates that rely
    /// on retaining the same coefficients on both sides of that rewrite.
    pub fn motion_sensitive_fractions(&self, roots: &[NodeId]) -> bool {
        self.reachable(roots).into_iter().any(|n| self.has_folded_fraction(self.numeric(n)))
    }

    pub(super) fn has_folded_fraction(&self, a: NodeId) -> bool {
        let Some(RealConstant { exact: Exact { ratio: Some(Ratio { n, d }), .. }, folded_ratio: true, .. }) = self.real_of(a).cloned() else {
            return false;
        };
        let whole = |x| Ratio::of_f64(x as f64).is_some_and(|r| r.n == x && r.d == 1);
        !(d as u128).is_power_of_two() && whole(n) && whole(d)
    }

    pub(super) fn recover_folded_fraction(&mut self, a: NodeId) -> NodeId {
        if !self.has_folded_fraction(a) {
            return a;
        }
        let Some(RealConstant { exact: Exact { ratio: Some(Ratio { n, d }), .. }, .. }) = self.real_of(a).cloned() else { return a };
        let (n, d) = (self.number(n as f64), self.number(d as f64));
        let n = self.real(n);
        self.intern(Node::Bin(BinOp::Div, n, d))
    }

    // Written decimal literals retain their float values; only folded fractions recover for motion.
    pub(super) fn motion_fraction(&mut self, a: NodeId, other: NodeId) -> NodeId {
        if !self.has_folded_fraction(a) || self.fixed_scalar(other) || !self.value_depends_on(other, |var| matches!(var, super::Var::T | super::Var::Param(_))) {
            return a;
        }
        self.recover_folded_fraction(a)
    }
    pub fn real(&mut self, a: NodeId) -> NodeId {
        if self.fixed_scalar(a) { self.intern(Node::Real(a)) } else { a }
    }

    /// `a` as a node of its own: the same number, that two readers can tell apart.
    pub fn again(&mut self, a: NodeId) -> NodeId {
        self.intern(Node::Real(a))
    }

    /// `id` hashes what defines the exact number, never its bounds (two can round
    /// alike) nor when it was made: one identity is one number, so x - x folds to 0.
    /// Bounds hold however near 0 they come, so a finite one is never `wild`.
    pub fn within(&mut self, lo: f64, hi: f64, v: f64, id: u64) -> NodeId {
        assert!(lo <= v && v <= hi, "within: {lo} <= {v} <= {hi}");
        if lo == hi {
            return self.constant(v);
        }
        let [l, h, c] = [lo, hi, v].map(|x| if x.is_finite() { self.own(x) } else { self.constant(x) });
        self.intern(Node::Within(l, h, c, id))
    }

    /// Keep the real angle for identities such as sin(a)^2 + cos(a)^2, and its
    /// enclosure for numeric evaluation.
    pub fn turn_components(&mut self, angle: NodeId) -> [NodeId; 2] {
        use crate::interval::{I, un};
        let Some(degrees) = self.as_const(angle).filter(|d| d.is_finite() && *d != 0.0) else {
            let radians = self.un_real(UnOp::Rad, angle);
            return [self.un_real(UnOp::Sin, radians), self.un_real(UnOp::Cos, radians)];
        };
        let magnitude = degrees.abs();
        let positive = self.constant(magnitude);
        let radians = self.un_real(UnOp::Rad, positive);
        let angle_bound = un(UnOp::Rad, I::point(magnitude));
        let [sin, cos] = [UnOp::Sin, UnOp::Cos].map(|op| {
            // The 30-60-90 and 45-45-90 triangles give tighter (sometimes exact)
            // coefficients for the turns common in circular patterns.
            let (bound, value) = match (magnitude, op) {
                (30.0, UnOp::Sin) => (I::point(0.5), 0.5),
                (30.0, UnOp::Cos) => (un(UnOp::Sqrt, I::point(0.75)), 0.75f64.sqrt()),
                (45.0, _) => (un(UnOp::Sqrt, I::point(0.5)), 0.5f64.sqrt()),
                _ => (un(op, angle_bound), un_f64(op, un_f64(UnOp::Rad, magnitude))),
            };
            let id = Fingerprint::default().str("constant turn").word(op as u64).f64(magnitude).value() as u64;
            // Keep even the singleton's trig identity for symbolic proofs.
            let (l, h, v) = (self.constant(bound.lo), self.constant(bound.hi), self.constant(value));
            let n = self.intern(Node::Within(l, h, v, id));
            self.constructions.insert(n, Node::Un(op, radians));
            n
        });
        [if degrees < 0.0 { self.neg(sin) } else { sin }, cos]
    }

    pub fn enclosed_constant(&self, n: NodeId) -> Option<(f64, crate::interval::I)> {
        use crate::interval::I;
        match self.nodes[n as usize] {
            Node::Const(v) => Some((v, I::point(v))),
            Node::Within(l, h, v, _) => Some((self.as_const(v)?, I::new(self.as_const(l)?, self.as_const(h)?))),
            Node::Un(UnOp::Neg, a) => self.enclosed_constant(a).map(|(v, b)| (-v, -b)),
            _ => None,
        }
    }

    /// Even where its bound is one float (sin 30 sin 30 is 0.25), so two composed
    /// turns keep sin^2 + cos^2 = 1.
    pub fn frame_bin(&mut self, op: BinOp, a: NodeId, b: NodeId) -> NodeId {
        let n = self.bin_real(op, a, b);
        let enclosed = |m: NodeId| match self.nodes[m as usize] {
            Node::Un(UnOp::Neg, i) => matches!(self.nodes[i as usize], Node::Within(..)),
            m => matches!(m, Node::Within(..)),
        };
        if n == a || n == b || self.as_const(n).is_some() || enclosed(n) {
            return n;
        }
        let (Some((x, u)), Some((y, v))) = (self.enclosed_constant(a), self.enclosed_constant(b)) else { return n };
        let value = bin_f64(op, x, y);
        let bound = crate::interval::bin(op, u, v).0;
        if !(bound.is_finite() && bound.contains(value)) {
            return n;
        }
        let id = Fingerprint::default().str("constant frame coefficient").key(self.shape(n)).value() as u64;
        let made = self.nodes[n as usize];
        let symbolic = |m: NodeId| {
            let m = match self.nodes[m as usize] {
                Node::Un(UnOp::Neg, i) => i,
                _ => m,
            };
            self.constructions.contains_key(&self.numeric(m))
        };
        let coefficient = match bound.lo == bound.hi && (symbolic(a) || symbolic(b)) {
            true => {
                let c = self.constant(value);
                self.intern(Node::Within(c, c, c, id))
            }
            false => self.within(bound.lo, bound.hi, value, id),
        };
        if self.constant_value(coefficient).is_none() {
            self.constructions.insert(coefficient, made);
        }
        self.with_reads_of(coefficient, n)
    }

    pub fn construction(&self, n: NodeId) -> Node {
        self.constructions.get(&self.numeric(n)).copied().unwrap_or(self.nodes[n as usize])
    }

    /// Folded where its float is its real value, else kept on its operand read as a
    /// real number, so its range is rounded outward.
    pub fn un_real(&mut self, op: UnOp, a: NodeId) -> NodeId {
        let value = self.un_real_value(op, self.numeric(a));
        self.keeping_inputs(value, &[a])
    }

    fn un_real_value(&mut self, op: UnOp, a: NodeId) -> NodeId {
        if let Some(x) = self.as_const(a)
            && let Some(v) = exact_un(op, x)
            && !(self.strict && op == UnOp::Sqrt && self.negative(a))
        {
            return self.folded(v, &[a], &[x], matches!(op, UnOp::Square | UnOp::Exp));
        }
        let a = self.real(a);
        self.un_value(op, a)
    }

    pub fn bin_real(&mut self, op: BinOp, a: NodeId, b: NodeId) -> NodeId {
        let value = self.bin_real_value(op, self.numeric(a), self.numeric(b));
        self.keeping_inputs(value, &[a, b])
    }

    fn bin_real_value(&mut self, op: BinOp, a: NodeId, b: NodeId) -> NodeId {
        if let (Some(x), Some(y)) = (self.as_const(a), self.as_const(b))
            && let Some(v) = exact_bin(op, x, y)
            && !self.no_float(a)
            && !self.no_float(b)
        {
            return self.folded(v, &[a, b], &[x, y], matches!(op, BinOp::Mul | BinOp::Div | BinOp::Pow | BinOp::Emax));
        }
        if !self.fixed_scalar(a) || !self.fixed_scalar(b) {
            return self.bin_value(op, a, b);
        }
        // Leave a literal identity (0 times a parameter) available to the simplifier.
        if a == b {
            let a = self.real(a);
            return self.bin_value(op, a, a);
        }
        let (a, b) = if self.as_const(a).is_some() && self.as_const(b).is_none() { (a, self.real(b)) } else { (self.real(a), b) };
        self.bin_value(op, a, b)
    }

    pub(super) fn exact_number(&mut self, v: f64) -> NodeId {
        let v = if v == 0.0 { 0.0 } else { v };
        if let Some(&id) = self.exact_index.get(&v.to_bits()) {
            return id;
        }
        let id = self.push_node(Node::Const(v));
        self.exact_index.insert(v.to_bits(), id);
        self.flags[id as usize] |= EXACT;
        id
    }

    /// Two numbers whose hashes collide are kept apart: the second takes the next key.
    pub fn real_constant(&mut self, plain: NodeId, exact: Exact) -> NodeId {
        self.intern_real_constant(plain, RealConstant { exact, folded_ratio: false, decimal: None })
    }

    pub fn decimal_constant(&mut self, plain: NodeId, exact: Exact, decimal: Arc<Fraction>) -> NodeId {
        self.intern_real_constant(plain, RealConstant { exact, folded_ratio: false, decimal: Some(decimal) })
    }

    pub fn decimal(&self, n: NodeId) -> Option<&Fraction> {
        self.real_of(n)?.decimal.as_deref()
    }

    fn intern_real_constant(&mut self, plain: NodeId, real: RealConstant) -> NodeId {
        use std::hash::BuildHasher;
        let RealConstant { exact: e, folded_ratio, ref decimal } = real;
        let v = self.constant_value(plain).expect("a constant");
        if (e.band.lo == v && e.band.hi == v) || (e.ratio.is_some() && e.ratio == Ratio::of_f64(v)) {
            return plain;
        }
        let owned = self.flagged(plain, OWNED);
        // Only the index reads the key: any hash finds the one constant.
        let mut key = rustc_hash::FxBuildHasher.hash_one((v.to_bits(), e.ratio.map(|r| (r.n, r.d)), e.band.lo.to_bits(), e.band.hi.to_bits(), folded_ratio, decimal));
        loop {
            match self.inexact_index.get(&key).copied() {
                Some(n) if self.constant_value(n).map(f64::to_bits) == Some(v.to_bits()) && self.real_of(n) == Some(&real) => return n,
                Some(_) => key = key.wrapping_add(1),
                None => {
                    let n = self.push_node(Node::Const(if v == 0.0 { 0.0 } else { v }));
                    self.inexact_index.insert(key, n);
                    self.reals.insert(n, real);
                    self.flags[n as usize] |= REAL;
                    if owned {
                        self.flags[n as usize] |= OWNED;
                    }
                    return n;
                }
            }
        }
    }

    /// A constant that is below 0, and not by its rounding alone.
    pub(super) fn negative(&self, n: NodeId) -> bool {
        self.real_value(n).is_some_and(|e| e.band.hi < 0.0)
    }

    /// The float a constant known more exactly is beside x, y, z or t. In a number that reads t alone, that is the
    /// float's own node where the float shows the number (0.3 written is 0.3), and else one kept apart from it (0.1 + 0.2,
    /// 8.00000000000000008 beside an 8, or a root): each knows the number it is (`stands_for`).
    pub(super) fn beside(&mut self, c: NodeId, spatial: bool) -> NodeId {
        let (v, real) = (self.constant_value(c).expect("a constant"), self.real_value(c).expect("a constant"));
        if spatial {
            return self.number(v);
        }
        // Distinct long decimals can have identical bands as well as identical floats.
        if self.decimal(c).is_some() {
            return c;
        }
        let n = if real.ratio.is_some() && Ratio::shown(v) == real.ratio {
            self.number(v)
        } else {
            let key = Self::written_as(v, real);
            if let Some(&n) = self.written.get(&key) {
                return n;
            }
            let n = self.push_node(Node::Const(v));
            self.var_mask[n as usize] |= WRITTEN;
            self.written.insert(key, n);
            n
        };
        self.stood_for.insert(n, Exact { band: crate::interval::hull(real.band, crate::interval::I::point(v)), ..real });
        n
    }

    /// What tells the constants of one float apart: the fraction written, or else its bounds, which no fraction is.
    pub(super) fn written_as(v: f64, real: Exact) -> (u64, i128, i128) {
        let (n, d) = real.ratio.map_or((real.band.lo.to_bits() as i128, -1 - real.band.hi.to_bits() as i128), |r| (r.n, r.d));
        (v.to_bits(), n, d)
    }

    /// Whether the constant `n` is known more nearly than its float, and stays so in what is worked out of it: 0.6 times
    /// 6, plus 0 times t.
    pub(super) fn no_float(&self, n: NodeId) -> bool {
        self.flagged(n, REAL) || self.stood_for.contains_key(&n)
    }

    /// `real_value`, of a constant in a number that reads t: the one written, which its float took the place of there.
    pub fn stands_for(&self, n: NodeId) -> Option<Exact> {
        self.stood_for.get(&self.numeric(n)).copied().or_else(|| self.real_value(n))
    }

    pub fn real_value(&self, n: NodeId) -> Option<Exact> {
        let v = self.constant_value(n)?;
        Some(match self.real_of(n) {
            Some(real) => real.exact,
            None => Exact { ratio: Ratio::of_f64(v), band: crate::interval::I::point(v) },
        })
    }

    /// What `op` of constants is, of the numbers written that they stand for: 1.1 times 3 is 3.3 in a derivative too.
    pub(super) fn fold_real(&mut self, plain: NodeId, op: Result<UnOp, BinOp>, args: &[NodeId]) -> Option<NodeId> {
        self.constant_value(plain)?;
        let (a, b) = (self.stands_for(args[0])?, args.get(1).and_then(|&b| self.stands_for(b)));
        let ratio = match (op, b) {
            // (A step is where its float stands: 0.3 / 0.1 is a hair under 3, and what is built of it is built at 2.)
            (Ok(op), None) if op != UnOp::Floor => a.ratio.and_then(|a| a.un(op)),
            (Err(op), Some(b)) => a.ratio.zip(b.ratio).and_then(|(a, b)| a.bin(op, b)),
            _ => None,
        };
        let e = match (ratio, op, b) {
            (Some(x), ..) => Exact::of(x),
            (None, Ok(u), None) => Exact { ratio: None, band: crate::interval::un(u, a.band) },
            (None, Err(o), Some(b)) => Exact { ratio: None, band: crate::interval::bin(o, a.band, b.band).0 },
            _ => return None,
        };
        let folded_ratio = ratio.is_some() && args.iter().all(|&n| self.real_of(n).is_none_or(|real| real.folded_ratio));
        let decimal = if ratio.is_none() && args.iter().any(|&n| self.decimal(n).is_some()) {
            let read = |n| self.decimal(n).cloned().or_else(|| self.stands_for(n)?.ratio.map(Fraction::from));
            match op {
                Ok(u) => read(args[0]).and_then(|a| a.un(u)),
                Err(o) => read(args[0]).zip(read(args[1])).and_then(|(a, b)| a.bin(o, &b)),
            }
            .map(Arc::new)
        } else {
            None
        };
        Some(self.intern_real_constant(plain, RealConstant { exact: e, folded_ratio, decimal }))
    }

    pub fn is_exact(&self, n: NodeId) -> bool {
        self.flagged(n, EXACT)
    }

    pub(super) fn exact_band(&mut self, b: crate::interval::I, v: f64, made: Node) -> Option<NodeId> {
        if !(b.is_finite() && b.contains(v)) {
            return None;
        }
        // By the numbers it is made of, as each is kept apart, not by their places in the graph: it is the same number
        // in a model with a line more, and what was found of a formula that reads it is found again.
        let (op, args) = match made {
            Node::Un(op, a) => (op as u64, vec![a]),
            Node::Bin(op, a, b) => (1 << 32 | op as u64, vec![a, b]),
            _ => return None,
        };
        let mut id = Fingerprint::default();
        id.str("exact band").word(op).f64(v);
        for n in args {
            id.f64(self.constant_value(n)?).word(self.flagged(n, EXACT) as u64);
            if let Some(RealConstant { exact: Exact { ratio, band }, folded_ratio, .. }) = self.real_of(n).cloned() {
                let (n, d) = ratio.map_or((0, 0), |r| (r.n, r.d));
                id.key(n as u128).key(d as u128).f64(band.lo).f64(band.hi).word(folded_ratio as u64);
            }
        }
        Some(self.within(b.lo, b.hi, v, id.value() as u64 | 1 << 63))
    }
}
