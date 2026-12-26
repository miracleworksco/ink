use super::{BinOp, Graph, Node, NodeId, UnOp, Var};
use rustc_hash::FxHashMap as HashMap;

/// `Node::Deriv`'s axis for a derivative along a param (`Graph::along_param`): after x, y, z and t.
pub const ALONG_PARAM: u8 = 4;

/// The most a share's power of e is read as (`Graph::share`): 700, and a hair no design would write, so that a cap of a
/// design's own is never taken for it.
const MOST_POWER: f64 = 700.0 + 1.0 / (1u64 << 40) as f64;

impl Graph {
    /// Halving each first: the sum of constant sides can overflow where their mean
    /// does not (1e308 and 1.5e308). Below 2^-1021 the halves round (the mean of
    /// 5e-324 and 5e-324 is 0).
    fn d_branch(&mut self, op: BinOp, a: NodeId, b: NodeId, da: NodeId, db: NodeId) -> NodeId {
        if da == db && self.as_const(da).is_some_and(|v| 0.5 * v + 0.5 * v == v) {
            return da;
        }
        let (lo, hi) = if op == BinOp::Min { (da, db) } else { (db, da) };
        let c = self.bin_real(BinOp::Sub, a, b);
        let nc = self.neg(c);
        let half = self.constant(0.5);
        let (ha, hb) = (self.d_mul(half, da), self.d_mul(half, db));
        let mean = self.bin_real(BinOp::Add, ha, hb);
        let tie_or_hi = self.select(nc, hi, mean);
        self.select(c, lo, tie_or_hi)
    }

    /// Where the derivative is the constant 0 the term is that 0, not a dropped value
    /// (`zero_of`): a slope of 0 is exact.
    fn d_mul(&mut self, l: NodeId, r: NodeId) -> NodeId {
        let zero = |g: &Self, n: NodeId, o: NodeId| g.as_const(n) == Some(0.0) && !g.hides(o);
        if zero(self, l, r) {
            return l;
        }
        if zero(self, r, l) {
            return r;
        }
        self.bin_real(BinOp::Mul, l, r)
    }

    /// The slope along time of ln (e^u + e^v): u' and v' each by its share. A move eased by ln cosh or a logistic step
    /// then slopes by next to nothing away from its ease, where a quotient of numbers past e^100 has slopes that
    /// cancel only in real numbers.
    fn log_slope(&mut self, a: NodeId, d: &HashMap<NodeId, NodeId>) -> Option<NodeId> {
        let [u, v] = self.powers(a)?;
        let terms = [(u, v), (v, u)].map(|(own, other)| {
            let slope = self.power_slope(own, d);
            let share = self.share(own, other);
            self.d_mul(share, slope)
        });
        Some(self.bin_real(BinOp::Add, terms[0], terms[1]))
    }

    /// The slope along time of `id`, a / (e^u + e^v). Where a is e^u it is `id` by the other's share by u' - v'.
    fn quotient_slope(&mut self, id: NodeId, [a, b]: [NodeId; 2], da: NodeId, d: &HashMap<NodeId, NodeId>) -> Option<NodeId> {
        if let Some(ahead) = self.share_of(a, b) {
            let (rest, slope) = (self.share(Some(ahead), None), d[&ahead]);
            let slope = self.d_mul(rest, slope);
            let slope = self.d_mul(id, slope);
            return Some(self.neg(slope));
        }
        let [u, v] = self.powers(b)?;
        let Some((own, other)) = self.power(a).and_then(|own| if own == u { Some((own, v)) } else { (own == v).then_some((own, u)) }) else {
            let share = self.log_slope(b, d)?;
            let (own, whole) = (self.bin_real(BinOp::Div, da, b), self.d_mul(id, share));
            return Some(self.bin_real(BinOp::Sub, own, whole));
        };
        let (of_own, of_other) = (self.power_slope(own, d), self.power_slope(other, d));
        let apart = self.bin_real(BinOp::Sub, of_own, of_other);
        let rest = self.share(other, own);
        let slope = self.d_mul(rest, apart);
        Some(self.d_mul(id, slope))
    }

    /// e^own / (e^own + e^other), as 1 / (1 + e^(other - own)) so that a share of nearly all is exact. The power stops
    /// at 700, short of an overflow that would leave its slope no bound: a share there is under 1e-304.
    fn share(&mut self, own: Option<NodeId>, other: Option<NodeId>) -> NodeId {
        let ahead = match (own, other) {
            (None, None) => return self.constant(0.5),
            (None, Some(other)) => other,
            (Some(own), None) => self.neg(own),
            (Some(own), Some(other)) => self.bin_real(BinOp::Sub, other, own),
        };
        let (one, most) = (self.constant(1.0), self.constant(MOST_POWER));
        let ahead = self.min(ahead, most);
        let ratio = self.un_real(UnOp::Exp, ahead);
        let whole = self.bin_real(BinOp::Add, one, ratio);
        self.bin_real(BinOp::Div, one, whole)
    }

    /// The `ahead` of a / b where that is a share's own quotient, whose slope past its cap, under 1e-304 of `ahead`'s, is
    /// bounded all over a step that crosses it, as the slope of a cap is not.
    fn share_of(&self, a: NodeId, b: NodeId) -> Option<NodeId> {
        let the_other = |c: f64, x: NodeId, y: NodeId| match (self.as_const(x) == Some(c), self.as_const(y) == Some(c)) {
            (true, _) => Some(y),
            (_, true) => Some(x),
            _ => None,
        };
        let Node::Bin(BinOp::Add, x, y) = self.nodes[b as usize] else { return None };
        let Node::Un(UnOp::Exp, capped) = self.nodes[the_other(1.0, x, y)? as usize] else { return None };
        let Node::Bin(BinOp::Min, x, y) = self.nodes[capped as usize] else { return None };
        the_other(MOST_POWER, x, y).filter(|_| self.as_const(a) == Some(1.0))
    }

    fn power_slope(&mut self, power: Option<NodeId>, d: &HashMap<NodeId, NodeId>) -> NodeId {
        power.map_or_else(|| self.constant(0.0), |u| d[&u])
    }

    /// The power of e that `n` is: None of it for the constant 1.
    fn power(&self, n: NodeId) -> Option<Option<NodeId>> {
        match self.nodes[n as usize] {
            Node::Un(UnOp::Exp, u) => Some(Some(u)),
            _ => (self.as_const(n) == Some(1.0)).then_some(None),
        }
    }

    /// The powers of e that `a`, or what a constant scales to it, is the sum of two of.
    fn powers(&self, a: NodeId) -> Option<[Option<NodeId>; 2]> {
        let mut a = a;
        while let Node::Bin(BinOp::Mul, x, y) = self.nodes[a as usize] {
            a = match (self.as_const(x), self.as_const(y)) {
                (Some(k), None) if k != 0.0 => y,
                (None, Some(k)) if k != 0.0 => x,
                _ => return None,
            };
        }
        let Node::Bin(BinOp::Add, x, y) = self.nodes[a as usize] else { return None };
        Some([self.power(x)?, self.power(y)?])
    }

    /// Each op's derivative is written as the evaluators compute it, summed in order,
    /// so its value is theirs bit for bit.
    pub fn diff(&mut self, root: NodeId, var: Var) -> NodeId {
        let ids = self.reach(&[root], false, false);
        let mut d: HashMap<NodeId, NodeId> = HashMap::with_capacity_and_hasher(ids.len(), Default::default());
        let zero = self.constant(0.0);
        let one = self.constant(1.0);
        for &id in &ids {
            let node = self.nodes[id as usize];
            let dn = match node {
                Node::Const(_) => zero,
                Node::Var(v) => {
                    if v == var {
                        one
                    } else {
                        zero
                    }
                }
                Node::Un(op, a) => {
                    let da = d[&a];
                    if da == zero {
                        zero
                    } else {
                        match op {
                            UnOp::Neg => self.neg(da),
                            UnOp::Abs => {
                                let n = self.neg(da);
                                let na = self.neg(a);
                                let pos = self.select(na, da, zero);
                                self.select(a, n, pos)
                            }
                            UnOp::Sqrt => {
                                let half = self.constant(0.5);
                                let s = self.un_real(UnOp::Sqrt, a);
                                let f = self.bin_real(BinOp::Div, half, s);
                                let q = self.d_mul(f, da);
                                let na = self.neg(a);
                                self.select(na, q, zero)
                            }
                            UnOp::Square => {
                                let two = self.constant(2.0);
                                let t = self.bin_real(BinOp::Mul, two, a);
                                self.d_mul(t, da)
                            }
                            UnOp::Exp => self.d_mul(id, da),
                            UnOp::Ln => {
                                // ln of a non-positive is a constant (-inf, or 0).
                                let q = match (var == Var::T).then(|| self.log_slope(a, &d)).flatten() {
                                    Some(q) => q,
                                    None => {
                                        let f = self.bin_real(BinOp::Div, one, a);
                                        self.d_mul(f, da)
                                    }
                                };
                                let na = self.neg(a);
                                self.select(na, q, zero)
                            }
                            UnOp::Sin => {
                                let c = self.un_real(UnOp::Cos, a);
                                self.d_mul(c, da)
                            }
                            UnOp::Cos => {
                                let s = self.un_real(UnOp::Sin, a);
                                let n = self.neg(s);
                                self.d_mul(n, da)
                            }
                            UnOp::Tan => {
                                let t2 = self.un_real(UnOp::Square, id);
                                let f = self.bin_real(BinOp::Add, one, t2);
                                self.d_mul(f, da)
                            }
                            UnOp::Floor => zero,
                            // Linear: an exact scaling, read as a real number, never folded into a rounded
                            // coefficient.
                            UnOp::Rad | UnOp::Deg => {
                                let r = self.real(da);
                                self.un_real(op, r)
                            }
                        }
                    }
                }
                Node::Bin(op, a, b) => {
                    let (da, db) = (d[&a], d[&b]);
                    match op {
                        BinOp::Add => self.bin_real(BinOp::Add, da, db),
                        BinOp::Sub => self.bin_real(BinOp::Sub, da, db),
                        BinOp::Mul => {
                            let x = self.d_mul(da, b);
                            let y = self.d_mul(a, db);
                            self.bin_real(BinOp::Add, x, y)
                        }
                        BinOp::Div => {
                            // (1 / b) da - ((a / b) / b) db: b^2 underflows to 0 for tiny b.
                            let r = match (var == Var::T).then(|| self.quotient_slope(id, [a, b], da, &d)).flatten() {
                                Some(r) => r,
                                None => {
                                    let fa = self.bin_real(BinOp::Div, one, b);
                                    let x = self.d_mul(fa, da);
                                    let q = self.bin_real(BinOp::Div, a, b);
                                    let qb = self.bin_real(BinOp::Div, q, b);
                                    let y = self.d_mul(qb, db);
                                    self.bin_real(BinOp::Sub, x, y)
                                }
                            };
                            let nb = self.un_real(UnOp::Abs, b);
                            let nb = self.neg(nb);
                            self.select(nb, r, zero)
                        }
                        BinOp::Min | BinOp::Max => self.d_branch(op, a, b, da, db),
                        BinOp::Emax => {
                            // Dividing first, as the evaluators do (a da can overflow): each weight at most
                            // 1, as in real numbers.
                            let e = self.bin_real(BinOp::Emax, a, b);
                            let (ae, be) = (self.bin_real(BinOp::Div, a, e), self.bin_real(BinOp::Div, b, e));
                            let (ae, be) = (self.min(ae, one), self.min(be, one));
                            let x = self.d_mul(ae, da);
                            let y = self.d_mul(be, db);
                            let round = self.bin_real(BinOp::Add, x, y);
                            let sharp = self.d_branch(BinOp::Max, a, b, da, db);
                            let both = self.min(a, b);
                            let nb = self.neg(both);
                            self.select(nb, round, sharp)
                        }
                        BinOp::Atan2 => {
                            let a2 = self.un_real(UnOp::Square, a);
                            let b2 = self.un_real(UnOp::Square, b);
                            let den = self.bin_real(BinOp::Add, a2, b2);
                            let fa = self.bin_real(BinOp::Div, b, den);
                            let na = self.neg(a);
                            let fb = self.bin_real(BinOp::Div, na, den);
                            let x = self.d_mul(fa, da);
                            let y = self.d_mul(fb, db);
                            let q = self.bin_real(BinOp::Add, x, y);
                            let nd = self.neg(den);
                            self.select(nd, q, zero)
                        }
                        BinOp::Pow => {
                            // Where a < 0 and b is not a whole number the value is the constant 0: so is its
                            // derivative.
                            let fl = self.un_real(UnOp::Floor, b);
                            let fr = self.bin_real(BinOp::Sub, b, fl);
                            let fr = self.un_real(UnOp::Abs, fr);
                            let nfr = self.neg(fr);
                            let zero_here = self.max(a, nfr);
                            let bm1 = self.bin_real(BinOp::Sub, b, one);
                            let p = self.bin_real(BinOp::Pow, a, bm1);
                            let fa = self.bin_real(BinOp::Mul, b, p);
                            let x = self.d_mul(fa, da);
                            let r = if db == zero {
                                x
                            } else {
                                // The ln term only where a > 0: elsewhere a^b does not vary smoothly with b.
                                let la = self.un_real(UnOp::Ln, a);
                                let vl = self.bin_real(BinOp::Mul, id, la);
                                let na = self.neg(a);
                                let fb = self.select(na, vl, zero);
                                let y = self.d_mul(fb, db);
                                self.bin_real(BinOp::Add, x, y)
                            };
                            self.select(zero_here, zero, r)
                        }
                    }
                }
                Node::Select(c, a, b) => {
                    let (da, db) = (d[&a], d[&b]);
                    self.select(c, da, db)
                }
                Node::Tag(_, a) | Node::Lipschitz(a, _, _) | Node::Deriv(a, _, _) | Node::Real(a) => d[&a],
                // CornerReach is a condition-only predicate whose sign drives a select.
                Node::Frame(_) | Node::Within(..) | Node::CornerReach(..) => zero,
                Node::Grid(g, m, c) => {
                    let mut acc = zero;
                    for k in 0..3 {
                        let dc = d[&c[k]];
                        if dc == zero {
                            continue;
                        }
                        let Some(dm) = self.grids[g as usize].derivative(m, k) else { continue };
                        let slope = self.intern(Node::Grid(g, dm, c));
                        let term = self.bin_real(BinOp::Mul, slope, dc);
                        acc = self.bin_real(BinOp::Add, acc, term);
                    }
                    acc
                }
                Node::Read(g, path, _, at) => {
                    let Node::Frame(c) = self.nodes[at as usize] else { unreachable!("a read's coordinates are a frame") };
                    let mut acc = zero;
                    for k in 0..3 {
                        let dc = d[&c[k]];
                        if dc == zero {
                            continue;
                        }
                        let mut along = self.paths[path as usize].clone();
                        along.push(k as u8);
                        let along = self.path(along);
                        let slope = self.read(g, along, c);
                        let term = self.bin_real(BinOp::Mul, slope, dc);
                        acc = self.bin_real(BinOp::Add, acc, term);
                    }
                    acc
                }
            };
            d.insert(id, dn);
        }
        self.derivative_domain(d[&root], root, var)
    }

    /// Along t, marked even where constant, so a claim on a speed checks the motion
    /// for jumps.
    pub fn derivative(&mut self, root: NodeId, var: Var) -> NodeId {
        let a = self.diff(root, var);
        let axis = match var {
            Var::X => 0,
            Var::Y => 1,
            Var::Z => 2,
            // A speed whose formula is constant still marks its own drive, so an
            // acceleration checks both.
            Var::T if self.depends_on_t(root) => 3,
            _ => return a,
        };
        if axis < 3 && self.as_const(a).is_some() {
            return a;
        }
        self.intern(Node::Deriv(a, root, axis))
    }

    /// `rate`, marked as `root`'s derivative along a param where root can switch branch (a select, a floor).
    /// Its formula is each branch's own slope and drops the jump between them, as along t: an 80 mm step
    /// reads 0 either side. A claim over a range of the param asks root for that jump (`ALONG_PARAM`).
    pub fn along_param(&mut self, rate: NodeId, root: NodeId) -> NodeId {
        let switches = self.reachable(&[root]).iter().any(|&n| matches!(self.nodes[n as usize], Node::Select(..) | Node::Un(UnOp::Floor, _)));
        if !switches {
            return rate;
        }
        // The mark is no read of root's inputs (a time derivative's is, of its drive): the rate keeps them itself.
        let rate = self.with_reads_of(rate, root);
        self.intern(Node::Deriv(rate, root, ALONG_PARAM))
    }

    pub fn speed_read(&mut self, root: NodeId, read: &[NodeId]) -> NodeId {
        let a = self.diff(root, Var::T);
        if !self.depends_on_t(root) {
            // The rate folds to zero, but evaluating the reads can still require another
            // drive to be defined.
            return read.iter().fold(a, |n, &f| self.with_reads_of(n, f));
        }
        self.mark_speed(a, read)
    }

    pub fn mark_speed(&mut self, rate: NodeId, drives: &[NodeId]) -> NodeId {
        drives.iter().fold(rate, |m, &f| self.intern(Node::Deriv(m, f, 3)))
    }
}
