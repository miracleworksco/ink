use super::*;
use std::collections::BTreeMap;

pub(super) type Atom = u32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum What {
    Axis(usize),
    Time,
    /// A node that is no polynomial of its parts.
    Node(u32),
    /// What a floor node takes off its argument.
    Frac(u32),
}

#[derive(Clone, Copy)]
pub(super) struct Info {
    pub(super) what: What,
    pub(super) range: I,
    /// Reads no coordinate.
    pub(super) still: bool,
    pub(super) moves: bool,
    /// Reads t itself, not through another atom.
    pub(super) base: bool,
}

pub(super) type Mono = Vec<(Atom, u8)>;

#[derive(Clone, Default, Debug)]
pub(super) struct Form(pub(super) BTreeMap<Mono, I>);

const TERMS: usize = 96;

const DEGREE: u32 = 6;

/// A form that reads no coordinate and is this narrow, by its size, is its range.
const NARROW: f64 = 1e-9;

/// The least size a number of a model's has (the graph's `wild`).
pub(super) const LEAST: f64 = 1e-100;

impl Form {
    pub(super) fn constant(c: I) -> Form {
        let mut f = Form::default();
        f.term(Vec::new(), c);
        f
    }

    pub(super) fn atom(a: Atom) -> Form {
        Form(BTreeMap::from([(vec![(a, 1)], I::point(1.0))]))
    }

    pub(super) fn term(&mut self, m: Mono, c: I) {
        let s = match self.0.get(&m) {
            Some(&d) => interval::add_o(d, c),
            None => c,
        };
        if s == I::point(0.0) {
            self.0.remove(&m);
        } else {
            self.0.insert(m, s);
        }
    }

    pub(super) fn plus(&self, o: &Form, sign: f64) -> Option<Form> {
        let mut f = self.clone();
        for (m, &c) in &o.0 {
            f.term(m.clone(), if sign < 0.0 { -c } else { c });
        }
        (f.0.len() <= TERMS).then_some(f)
    }

    pub(super) fn scaled(&self, k: I) -> Form {
        let mut f = Form::default();
        for (m, &c) in &self.0 {
            f.term(m.clone(), interval::mul_o(c, k));
        }
        f
    }

    pub(super) fn times(&self, o: &Form) -> Option<Form> {
        let mut f = Form::default();
        for (m, &c) in &self.0 {
            for (n, &d) in &o.0 {
                f.term(mono_times(m, n)?, interval::mul_o(c, d));
                if f.0.len() > TERMS {
                    return None;
                }
            }
        }
        Some(f)
    }

    /// Its range, each atom ranged as given.
    fn over(&self, of: impl Fn(Atom) -> I) -> I {
        self.0.iter().fold(I::point(0.0), |s, (m, &c)| interval::add_o(s, m.iter().fold(c, |t, &(a, k)| interval::mul_o(t, power(of(a), k)))))
    }

    pub(super) fn atoms(&self) -> impl Iterator<Item = Atom> + '_ {
        self.0.keys().flat_map(|m| m.iter().map(|&(a, _)| a))
    }
}

fn mono_times(m: &Mono, n: &Mono) -> Option<Mono> {
    let mut out: Mono = Vec::with_capacity(m.len() + n.len());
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
    (out.iter().map(|x| x.1 as u32).sum::<u32>() <= DEGREE).then_some(out)
}

pub(super) fn power(x: I, k: u8) -> I {
    match k {
        0 => I::point(1.0),
        1 => x,
        _ if k.is_multiple_of(2) => power(interval::un(UnOp::Square, x), k / 2),
        _ => interval::mul_o(x, power(x, k - 1)),
    }
}

pub(super) fn finite(x: I) -> bool {
    x.lo.is_finite() && x.hi.is_finite()
}

/// Finite, and narrow by its size.
fn thin(r: I) -> bool {
    finite(r) && r.hi - r.lo <= NARROW * (1.0 + interval::mag(r))
}

/// Piece i of n of a finite range, the n together covering it: each end a
/// weighted mean of the range's two, never a multiple of their difference,
/// which no float holds where the range is as wide as the floats.
fn piece(r: I, i: usize, n: usize) -> I {
    let at = |i: usize| match i {
        0 => r.lo,
        i if i >= n => r.hi,
        i => {
            let w = i as f64 / n as f64;
            (r.lo * (1.0 - w) + r.hi * w).max(r.lo).min(r.hi)
        }
    };
    let (a, b) = (at(i), at(i + 1));
    I::new(a.min(b), a.max(b))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Form,
    /// The node is this part of it throughout.
    Same(u32),
    Opaque,
}

#[derive(Default)]
pub(super) struct Reading {
    pub(super) atoms: Vec<Info>,
    named: HashMap<What, Atom>,
    pub(super) forms: HashMap<u32, (Form, Kind)>,
    pub(super) reads_t: std::collections::HashSet<u32>,
    /// Nodes of a remainder a - p floor(a / p), which the kernel bounds as one (in
    /// 0..p, and continuous under an abs about its middle) only as it is built.
    pub(super) remainders: std::collections::HashSet<u32>,
    asked: usize,
    /// Nodes of constants and of params that are each one number, at the floats the
    /// evaluator computes for them.
    floats: HashMap<u32, f64>,
    /// Read a derivative's mark as the rate it marks (`value_range`): the mark says
    /// what the rate is of, for who asks of jumps, and every evaluator gives the
    /// rate's value for it. A field written again keeps its marks, so it is not
    /// read so there.
    pub(super) rates: bool,
}

impl Reading {
    fn atom(&mut self, what: What, range: I, still: bool, moves: bool, base: bool) -> Atom {
        if let Some(&a) = self.named.get(&what) {
            return a;
        }
        self.atoms.push(Info { what, range, still, moves, base });
        self.named.insert(what, self.atoms.len() as Atom - 1);
        self.atoms.len() as Atom - 1
    }

    fn range(&self, f: &Form) -> I {
        f.over(|a| self.atoms[a as usize].range)
    }

    /// The range again, tighter: over each piece of a grid of the few atoms the form
    /// reads, whose hull bounds it (an expanded square is bounded term by term
    /// otherwise, as if its terms were apart).
    pub(super) fn fine(&self, f: &Form) -> I {
        let mut read: Vec<Atom> = f.atoms().collect();
        read.sort_unstable();
        read.dedup();
        let pieces = match read.len() {
            1 => 256,
            2 => 32,
            3 => 8,
            _ => return self.range(f),
        };
        if !read.iter().all(|&a| finite(self.atoms[a as usize].range)) {
            return self.range(f);
        }
        let mut out: Option<I> = None;
        let mut at = vec![0usize; read.len()];
        loop {
            let of = |a: Atom| piece(self.atoms[a as usize].range, at[read.iter().position(|&b| b == a).expect("read")], pieces);
            let x = f.over(of);
            out = Some(out.map_or(x, |o| interval::hull(o, x)));
            let Some(i) = at.iter().position(|&i| i + 1 < pieces) else { break };
            at[i] += 1;
            at[..i].fill(0);
        }
        out.expect("a piece")
    }

    fn still(&self, f: &Form) -> bool {
        f.atoms().all(|a| self.atoms[a as usize].still)
    }

    /// Every atom the form reads is a finite number throughout: only such are summed
    /// and multiplied as real numbers are.
    fn tame(&self, f: &Form) -> bool {
        f.atoms().all(|a| finite(self.atoms[a as usize].range))
    }

    /// The form, widened by what one operation's float may be from its result in
    /// real numbers: under 2^-52 of the result's size, and under the least float
    /// for a product or quotient that small (LEAST, far over it, is the least a
    /// bound can be written as). The result is in the form's range, so that is
    /// its size at most: a result that is 0 throughout is 0 in floats too. None
    /// where the range has no finite bounds: the float may overflow, and what
    /// follows an infinity is no polynomial of anything.
    fn rounded(&self, f: Option<Form>) -> Option<Form> {
        let f = f?;
        let size = interval::mag(self.range(&f));
        if size == 0.0 {
            return Some(f);
        }
        let e = interval::add_up(interval::mul_up(size, f64::EPSILON), LEAST);
        if !e.is_finite() {
            return None;
        }
        f.plus(&Form::constant(I::new(-e, e)), 1.0)
    }

    pub(super) fn moves(&self, f: &Form) -> bool {
        f.atoms().any(|a| self.atoms[a as usize].moves)
    }

    /// A form that reads no coordinate and is narrow is its range.
    fn settled(&self, f: Form) -> Form {
        if f.0.len() <= 1 && f.0.keys().all(Vec::is_empty) {
            return f;
        }
        self.narrow(&f).map_or(f, Form::constant)
    }

    fn narrow(&self, f: &Form) -> Option<I> {
        if !self.still(f) {
            return None;
        }
        let r = self.range(f);
        thin(r).then_some(r)
    }

    /// sqrt(P) as |Q| and a bound: P = Q^2 + R with Q of one sign.
    fn root(&self, p: &Form) -> Option<Form> {
        if !(self.still(p) && self.tame(p)) {
            return None;
        }
        let mut squares: Vec<(Atom, f64)> = p.0.iter().filter(|(m, _)| matches!(m[..], [(_, 2)])).map(|(m, c)| (m[0].0, c.mid())).collect();
        squares.sort_by(|a, b| b.1.total_cmp(&a.1));
        let &(pivot, lead) = squares.first()?;
        if !(lead > 0.0) {
            return None;
        }
        let at = |m: &[(Atom, u8)]| p.0.get(m).map_or(0.0, |c| c.mid());
        let qp = lead.sqrt();
        let mut q = Form::default();
        q.term(vec![(pivot, 1)], I::point(qp));
        q.term(Vec::new(), I::point(at(&[(pivot, 1)]) / (2.0 * qp)));
        for &(a, _) in &squares[1..] {
            let cross = if a < pivot { at(&[(a, 1), (pivot, 1)]) } else { at(&[(pivot, 1), (a, 1)]) };
            q.term(vec![(a, 1)], I::point(cross / (2.0 * qp)));
        }
        let left = self.range(&p.plus(&q.times(&q)?, -1.0)?);
        let (qr, r) = (self.range(&q), interval::mag(left));
        let least = if qr.lo > 0.0 {
            qr.lo
        } else if qr.hi < 0.0 {
            -qr.hi
        } else {
            return None;
        };
        // |sqrt(Q^2 + R) - |Q|| = |R| / (sqrt(Q^2 + R) + |Q|) <= r / sqrt(least^2 - r).
        // r - least^2, rounded up.
        let under = interval::add_up(r, -(least * least).next_down());
        if !(r.is_finite() && under < 0.0) {
            return None;
        }
        let off = interval::bin(BinOp::Div, I::point(r), interval::un(UnOp::Sqrt, I::new(-under, -under))).0.hi;
        let q = if qr.lo > 0.0 { q } else { q.scaled(I::point(-1.0)) };
        if !off.is_finite() {
            return None;
        }
        self.rounded(q.plus(&Form::constant(I::new(-off, off)), 1.0)).map(|q| self.settled(q))
    }

    /// N / D as a number and a bound: N = c D + R.
    fn quotient(&self, n: &Form, d: &Form) -> Option<Form> {
        if !(self.still(n) && self.still(d) && self.tame(n) && self.tame(d)) {
            return None;
        }
        let dr = self.fine(d);
        if !(finite(dr) && (dr.lo > 0.0 || dr.hi < 0.0)) {
            return None;
        }
        let (lead, by) = d.0.iter().max_by(|a, b| interval::mag(*a.1).total_cmp(&interval::mag(*b.1)))?;
        let c = n.0.get(lead).map_or(0.0, |x| x.mid()) / by.mid();
        if !c.is_finite() {
            return None;
        }
        let left = self.range(&n.plus(&d.scaled(I::point(c)), -1.0)?);
        let q = interval::add_o(I::point(c), interval::bin(BinOp::Div, left, dr).0);
        let q = self.rounded(Some(Form::constant(q))).map(|q| self.range(&q))?;
        thin(q).then(|| Form::constant(q))
    }

    /// Whether a is nowhere above b on the region, by the kernel's bounds of each over
    /// the boxes of a grid of it. Only fields are asked, and only so many.
    fn below(&mut self, g: &ink_core::graph::Graph, ctx: &Ctx, region: &[I; 3], a: u32, b: u32) -> bool {
        const ASKED: usize = 512;
        const GRID: [usize; 3] = [4, 4, 2];
        let spatial = |r: &Reading, n: u32| !r.still(&r.forms[&n].0);
        if self.asked >= ASKED || !(spatial(self, a) && spatial(self, b)) || !region.iter().all(|x| finite(*x)) {
            return false;
        }
        self.asked += 1;
        let (ta, tb) = (Tape::new(g, a), Tape::new(g, b));
        (0..GRID.iter().product::<usize>()).all(|i| {
            let at = [i % GRID[0], i / GRID[0] % GRID[1], i / GRID[0] / GRID[1]];
            let bx: [I; 3] = std::array::from_fn(|k| piece(region[k], at[k], GRID[k]));
            let (ra, rb) = (ink_core::eval::eval_interval_scope(&ta, ctx, bx, None), ink_core::eval::eval_interval_scope(&tb, ctx, bx, None));
            ra.hi <= rb.lo
        })
    }

    fn opaque(&mut self, g: &ink_core::graph::Graph, ctx: &Ctx, region: &[I; 3], n: u32, range: I, parts: &[u32], spatial: bool) -> (Form, Kind) {
        // Where its parts' ranges do not bound it, the kernel's own bounds of the node do.
        let range = match finite(range) {
            true => range,
            false => {
                let found = ink_core::eval::eval_interval_scope(&Tape::new(g, n), ctx, *region, None);
                if found.lo <= found.hi { interval::meet(range, found) } else { range }
            }
        };
        let of = |r: &Reading, f: &dyn Fn(&Info) -> bool| parts.iter().any(|p| r.forms[p].0.atoms().any(|a| f(&r.atoms[a as usize])));
        let still = !spatial && !of(self, &|i| !i.still);
        let moves = of(self, &|i| i.moves);
        // One that varies across space is no drive: only its parts are written.
        let base = still && of(self, &|i| i.what == What::Time);
        (Form::atom(self.atom(What::Node(n), range, still, moves, base)), Kind::Opaque)
    }

    pub(super) fn read(&mut self, g: &ink_core::graph::Graph, ctx: &Ctx, n: u32, region: &[I; 3], span: (f64, f64)) {
        let form = |r: &Reading, a: u32| r.forms[&a].0.clone();
        let made = |f: Option<Form>| f.map(|f| (f, Kind::Form));
        // What the evaluator computes in floats (eval's `fixed_value`), as it does.
        let float = |r: &Reading, a: u32| r.floats.get(&a).copied();
        let fixed: Option<f64> = match g.nodes[n as usize] {
            Node::Const(v) => Some(v),
            Node::Var(Var::Param(k)) if ctx.p_spans.get(k).is_none() => ctx.params.get(k as usize).copied(),
            Node::Un(op, a) => float(self, a).map(|x| ink_core::graph::un_f64(op, x)),
            Node::Bin(op, a, b) => float(self, a).zip(float(self, b)).map(|(x, y)| ink_core::graph::bin_f64(op, x, y)),
            Node::Select(c, a, b) => float(self, c).zip(float(self, a)).zip(float(self, b)).map(|((c, a), b)| if c < 0.0 { a } else { b }),
            Node::Tag(_, a) => float(self, a),
            _ => None,
        };
        if let Some(x) = fixed {
            self.floats.insert(n, x);
        }
        let out: Option<(Form, Kind)> = match g.nodes[n as usize] {
            _ if fixed.is_some() => fixed.map(|x| (Form::constant(I::point(x)), Kind::Form)),
            Node::Within(..) => g.enclosed_constant(n).map(|(_, b)| (Form::constant(b), Kind::Form)),
            Node::Var(v) => Some(match v {
                Var::X | Var::Y | Var::Z => {
                    let i = v.axis().expect("an axis");
                    (Form::atom(self.atom(What::Axis(i), region[i], false, false, false)), Kind::Form)
                }
                Var::T => (Form::atom(self.atom(What::Time, I::new(span.0, span.1), true, true, true)), Kind::Form),
                Var::Param(k) => match ctx.p_spans.get(k) {
                    Some((lo, hi)) => (Form::atom(self.atom(What::Node(n), I::new(lo, hi), true, false, false)), Kind::Opaque),
                    None => (Form::constant(I::point(ctx.params.get(k as usize).copied().unwrap_or(f64::NAN))), Kind::Form),
                },
            }),
            Node::Tag(_, a) | Node::Real(a) => Some((form(self, a), Kind::Same(a))),
            Node::Un(op, a) => {
                let fa = form(self, a);
                let ra = self.range(&fa);
                match op {
                    _ if !self.tame(&fa) => None,
                    UnOp::Neg => Some((fa.scaled(I::point(-1.0)), Kind::Form)),
                    UnOp::Rad => made(self.rounded(Some(fa.scaled(interval::RAD)))),
                    UnOp::Deg => made(self.rounded(Some(fa.scaled(interval::DEG)))),
                    UnOp::Square => made(self.rounded(fa.times(&fa))),
                    UnOp::Abs if ra.lo >= 0.0 => Some((fa, Kind::Same(a))),
                    UnOp::Abs if ra.hi <= 0.0 => Some((fa.scaled(I::point(-1.0)), Kind::Form)),
                    UnOp::Floor if finite(ra) => {
                        let whole = interval::un(UnOp::Floor, ra);
                        match self.narrow(&fa).filter(|_| whole.lo == whole.hi) {
                            Some(_) => Some((Form::constant(whole), Kind::Form)),
                            None => {
                                let info = (self.still(&fa), self.moves(&fa), fa.atoms().any(|a| self.atoms[a as usize].what == What::Time));
                                let frac = self.atom(What::Frac(n), I::new(0.0, 1.0), info.0, info.1, info.2);
                                made(fa.plus(&Form::atom(frac), -1.0))
                            }
                        }
                    }
                    UnOp::Sqrt => made(self.root(&fa)).or_else(|| self.narrow(&fa).filter(|r| r.lo > 0.0).map(|r| (Form::constant(interval::un(op, r)), Kind::Form))),
                    UnOp::Sin | UnOp::Cos | UnOp::Tan | UnOp::Exp | UnOp::Ln => {
                        self.narrow(&fa).map(|r| interval::un(op, r)).filter(|r| finite(*r)).map(|r| (Form::constant(r), Kind::Form))
                    }
                    _ => None,
                }
                .or_else(|| Some(self.opaque(g, ctx, region, n, interval::un(op, ra), &[a], false)))
            }
            Node::Bin(op, a, b) => {
                let (fa, fb) = (form(self, a), form(self, b));
                let (ra, rb) = (self.range(&fa), self.range(&fb));
                let apart = || fa.plus(&fb, -1.0).map(|d| self.range(&d));
                match op {
                    _ if !(self.tame(&fa) && self.tame(&fb)) => None,
                    BinOp::Add => made(self.rounded(fa.plus(&fb, 1.0))),
                    BinOp::Sub => made(self.rounded(fa.plus(&fb, -1.0))),
                    BinOp::Mul => made(self.rounded(fa.times(&fb))),
                    BinOp::Div => match self.narrow(&fb).filter(|r| r.lo > 0.0 || r.hi < 0.0) {
                        Some(r) => made(self.rounded(Some(fa.scaled(interval::bin(BinOp::Div, I::point(1.0), r).0)))),
                        None => made(self.quotient(&fa, &fb)),
                    },
                    BinOp::Min | BinOp::Max => match apart() {
                        Some(d) if d.hi <= 0.0 => Some(if op == BinOp::Min { (fa, Kind::Same(a)) } else { (fb, Kind::Same(b)) }),
                        Some(d) if d.lo >= 0.0 => Some(if op == BinOp::Min { (fb, Kind::Same(b)) } else { (fa, Kind::Same(a)) }),
                        // Where the forms do not order them, the kernel's own bounds may, box by box
                        // of the region: a route's far piece against the near ones.
                        Some(_) if self.below(g, ctx, region, a, b) => Some(if op == BinOp::Min { (fa, Kind::Same(a)) } else { (fb, Kind::Same(b)) }),
                        Some(_) if self.below(g, ctx, region, b, a) => Some(if op == BinOp::Min { (fb, Kind::Same(b)) } else { (fa, Kind::Same(a)) }),
                        // Two that read no coordinate and are the same to a rounding: a, and how far b may be past it.
                        Some(d) if self.still(&fa) && self.still(&fb) && finite(d) && d.hi - d.lo <= NARROW * (1.0 + interval::mag(ra)) => {
                            let past = if op == BinOp::Min { I::new((-d.hi).min(0.0), 0.0) } else { I::new(0.0, (-d.lo).max(0.0)) };
                            made(fa.plus(&Form::constant(past), 1.0))
                        }
                        _ => None,
                    },
                    BinOp::Atan2 | BinOp::Pow | BinOp::Emax => {
                        self.narrow(&fa).zip(self.narrow(&fb)).map(|(x, y)| interval::bin(op, x, y).0).filter(|r| thin(*r)).map(|r| (Form::constant(r), Kind::Form))
                    }
                }
                .or_else(|| Some(self.opaque(g, ctx, region, n, interval::bin(op, ra, rb).0, &[a, b], false)))
            }
            Node::Select(c, a, b) => {
                let rc = self.range(&form(self, c));
                if rc.hi < 0.0 {
                    Some((form(self, a), Kind::Same(a)))
                } else if rc.lo >= 0.0 {
                    Some((form(self, b), Kind::Same(b)))
                } else {
                    let (ra, rb) = (self.range(&form(self, a)), self.range(&form(self, b)));
                    Some(self.opaque(g, ctx, region, n, interval::hull(ra, rb), &[c, a, b], false))
                }
            }
            Node::Lipschitz(a, k, f) => {
                let ra = self.range(&form(self, a));
                Some(self.opaque(g, ctx, region, n, ra, &[a, k, f], true))
            }
            Node::Deriv(a, ..) if self.rates => Some((form(self, a), Kind::Same(a))),
            node => {
                let (c, k) = node.children();
                Some(self.opaque(g, ctx, region, n, I::ENTIRE, &c[..k], true))
            }
        };
        let (f, kind) = out.unwrap_or_else(|| {
            let (c, k) = g.nodes[n as usize].children();
            self.opaque(g, ctx, region, n, I::ENTIRE, &c[..k], true)
        });
        // A coefficient without finite bounds (an estimate's value, an overflow) is no
        // number to write: the node stands as itself, one atom.
        let (f, kind) = match kind == Kind::Form && !f.0.values().all(|c| finite(*c)) {
            true => {
                let (c, k) = g.nodes[n as usize].children();
                self.opaque(g, ctx, region, n, I::ENTIRE, &c[..k], false)
            }
            false => (f, kind),
        };
        let f = if kind == Kind::Form { self.settled(f) } else { f };
        self.forms.insert(n, (f, kind));
        let node = g.nodes[n as usize];
        if matches!(node, Node::Var(Var::T)) || node_reads(g, n).any(|p| self.reads_t.contains(&p)) {
            self.reads_t.insert(n);
        }
        if let Node::Bin(BinOp::Sub, a, m) = node
            && let Node::Bin(BinOp::Mul, x, y) = g.nodes[m as usize]
        {
            for (p, f) in [(x, y), (y, x)] {
                if let Node::Un(UnOp::Floor, q) = g.nodes[f as usize]
                    && matches!(g.nodes[q as usize], Node::Bin(BinOp::Div, a2, p2) if a2 == a && p2 == p)
                {
                    self.remainders.extend([n, m, f, q]);
                }
            }
        }
    }
}
