use crate::query::sym_eigen;
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use ink_core::interval::{self, I, add_o, mul_o, sub_o};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

mod poly;
#[cfg(test)]
mod tests;

use poly::{Atom, Mono, Poly, Reading, Rounding};
pub use poly::{ipow, mono_mul};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rigid {
    pub r: [[f64; 3]; 3],
    pub t: V3,
}

impl Rigid {
    pub const IDENTITY: Rigid = Rigid { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };

    pub fn from_entries(v: [f64; 12]) -> Rigid {
        Rigid { r: [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]], t: [v[9], v[10], v[11]] }
    }

    pub fn apply(&self, p: V3) -> V3 {
        std::array::from_fn(|i| self.r[i][0] * p[0] + self.r[i][1] * p[1] + self.r[i][2] * p[2] + self.t[i])
    }

    pub fn det(&self) -> f64 {
        let r = &self.r;
        r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0]) + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
    }

    /// Rounded outward. An instance's world field uses R^T as its inverse map: callers must first widen for R^-T - R.
    pub fn aabb(&self, lo: V3, hi: V3) -> (V3, V3) {
        let (mut a, mut b) = (self.t, self.t);
        for i in 0..3 {
            for k in 0..3 {
                let (p, q) = (mul_dir(self.r[i][k], lo[k]), mul_dir(self.r[i][k], hi[k]));
                a[i] = add_dir(a[i], p.0.min(q.0)).0;
                b[i] = add_dir(b[i], p.1.max(q.1)).1;
            }
        }
        (a, b)
    }

    pub fn moments(&self, m: &Moments) -> Moments {
        let r = self.r;
        let turn = |v: V3| -> V3 { std::array::from_fn(|i| (0..3).map(|k| r[i][k] * v[k]).sum()) };
        let s = second(&m.m);
        let sw: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| (0..3).map(|l| r[i][k] * s[k][l] * r[j][l]).sum::<f64>()).sum()));
        let f = turn([m.m[1], m.m[2], m.m[3]]);
        Moments { about: self.apply(m.about), m: [m.m[0], f[0], f[1], f[2], sw[0][0], sw[1][1], sw[2][2], sw[0][1], sw[1][2], sw[2][0]] }
    }
}

/// Kept about a point near the body: about the origin its distance squared would round them away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moments {
    pub about: V3,
    pub m: [f64; 10],
}

impl Moments {
    pub fn about(&self, to: V3) -> Moments {
        let (m, d) = (&self.m, std::array::from_fn::<f64, 3, _>(|k| self.about[k] - to[k]));
        let f = [m[1], m[2], m[3]];
        let s = |i: usize, j: usize| d[i] * f[j] + f[i] * d[j] + m[0] * d[i] * d[j];
        Moments {
            about: to,
            m: [m[0], f[0] + m[0] * d[0], f[1] + m[0] * d[1], f[2] + m[0] * d[2], m[4] + s(0, 0), m[5] + s(1, 1), m[6] + s(2, 2), m[7] + s(0, 1), m[8] + s(1, 2), m[9] + s(2, 0)],
        }
    }

    pub fn plus(&self, o: &Moments) -> Moments {
        let o = o.about(self.about);
        Moments { about: self.about, m: std::array::from_fn(|k| self.m[k] + o.m[k]) }
    }
}

fn second(m: &[f64; 10]) -> [[f64; 3]; 3] {
    [[m[4], m[7], m[9]], [m[7], m[5], m[8]], [m[9], m[8], m[6]]]
}

/// Exact by the fma residual away from underflow and overflow; 0 times anything is 0.
fn mul_dir(a: f64, b: f64) -> (f64, f64) {
    if a == 0.0 || b == 0.0 {
        return (0.0, 0.0);
    }
    let p = a * b;
    let e = if p.is_finite() && p.abs() >= f64::MIN_POSITIVE * 2f64.powi(54) { a.mul_add(b, -p) } else { f64::NAN };
    (if e >= 0.0 { p } else { p.next_down() }, if e <= 0.0 { p } else { p.next_up() })
}

/// The two-sum error is exact unless the sum overflows.
fn add_dir(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    if s.is_nan() {
        return (f64::NEG_INFINITY, f64::INFINITY);
    }
    if a.is_infinite() || b.is_infinite() {
        return (s, s);
    }
    let bb = s - a;
    let e = if s.is_finite() { (a - (s - bb)) + (b - bb) } else { f64::NAN };
    (if e >= 0.0 { s } else { s.next_down() }, if e <= 0.0 { s } else { s.next_up() })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MassProps {
    pub mass: f64,
    pub center: V3,
    pub inertia: [[f64; 3]; 3],
    pub principal_moments: [f64; 3],
    pub principal_axes: [V3; 3],
}

pub fn mass_props(m: &Moments) -> Option<MassProps> {
    let mass = m.m[0];
    if mass == 0.0 {
        return None;
    }
    let off = [m.m[1] / mass, m.m[2] / mass, m.m[3] / mass];
    let c = std::array::from_fn(|k| m.about[k] + off[k]);
    let s = m.about(c).m;
    let (sxx, syy, szz, sxy, syz, szx) = (s[4], s[5], s[6], s[7], s[8], s[9]);
    let inertia = [[syy + szz, -sxy, -szx], [-sxy, sxx + szz, -syz], [-szx, -syz, sxx + syy]];
    let (vals, vecs) = sym_eigen(inertia);
    let mut order = [0, 1, 2];
    order.sort_by(|&i, &j| vals[i].total_cmp(&vals[j]));
    Some(MassProps { mass, center: c, inertia, principal_moments: order.map(|i| vals[i]), principal_axes: order.map(|i| [vecs[0][i], vecs[1][i], vecs[2][i]]) })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurnBounds {
    pub det: I,
    pub skew: f64,
}

impl TurnBounds {
    /// Neumann series bound; exact zero stays zero.
    pub fn slack(&self) -> Option<f64> {
        if !(self.skew < 1.0) {
            return None;
        }
        Some(if self.skew == 0.0 { 0.0 } else { interval::bin(BinOp::Div, I::point(self.skew), sub_o(I::point(1.0), I::point(self.skew))).0.hi })
    }

    /// E_k = r_k^T E_(k-1) r_k + (r_k^T r_k - I), so 1 + |E| <= prod (1 + s_k); a 3x3 infinity norm is at most
    /// sqrt 3 times its 2-norm. Rotations exactly compose to one exactly.
    pub fn composed(links: &[TurnBounds]) -> TurnBounds {
        let (mut det, mut grown) = (I::point(1.0), 1.0);
        for b in links {
            det = mul_o(det, b.det);
            if b.skew != 0.0 {
                grown = interval::mul_up(grown, interval::add_up(1.0, b.skew));
            }
        }
        TurnBounds { det, skew: interval::mul_up(2.0, sub_o(I::point(grown), I::point(1.0)).hi) }
    }
}

/// A rotation alone is not an isometry (a translation may be infinite at a moment). Made only by `over`,
/// so a weaker check cannot stand in for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Isometry {
    r: [[NodeId; 3]; 3],
    t: [NodeId; 3],
}

impl Isometry {
    pub fn over(g: &Graph, r: &[[NodeId; 3]; 3], t: &[NodeId; 3], scope: &Ctx) -> Option<Isometry> {
        if !finite_over(g, r.iter().flatten().chain(t), scope) {
            return None;
        }
        let b = turn_bounds(g, r, scope)?;
        (b.skew == 0.0 && b.det.lo == 1.0 && b.det.hi == 1.0).then_some(Isometry { r: *r, t: *t })
    }

    pub fn r(&self) -> &[[NodeId; 3]; 3] {
        &self.r
    }

    pub fn t(&self) -> &[NodeId; 3] {
        &self.t
    }
}

pub fn finite_over<'a>(g: &Graph, nodes: impl IntoIterator<Item = &'a NodeId>, scope: &Ctx) -> bool {
    nodes.into_iter().all(|&n| {
        let x = ink_core::eval::eval_interval_scope(&ink_core::tape::Tape::new(g, n), scope, [I::point(0.0); 3], None);
        x.lo.is_finite() && x.hi.is_finite()
    })
}

/// Constants and fixed params read as their f64 value before any algebra; sin^2 + cos^2 = 1 is used only
/// where an angle's bounds over the scope are finite (sin and cos of an infinite angle are 0).
pub fn turn_bounds(g: &Graph, r: &[[NodeId; 3]; 3], ctx: &Ctx) -> Option<TurnBounds> {
    let mut read = Reading::new(g, ctx);
    let mut e = Vec::with_capacity(9);
    for row in r {
        for &n in row {
            e.push(read.poly(n)?);
        }
    }
    let at = |i: usize, j: usize| &e[3 * i + j];
    let minor = |a: (usize, usize), b: (usize, usize), c: (usize, usize), d: (usize, usize)| at(a.0, a.1).mul(at(b.0, b.1))?.add(&at(c.0, c.1).mul(at(d.0, d.1))?, -1.0);
    let det = at(0, 0)
        .mul(&minor((1, 1), (2, 2), (1, 2), (2, 1))?)?
        .add(&at(0, 1).mul(&minor((1, 0), (2, 2), (1, 2), (2, 0))?)?, -1.0)?
        .add(&at(0, 2).mul(&minor((1, 0), (2, 1), (1, 1), (2, 0))?)?, 1.0)?;
    let mut gram = Vec::with_capacity(6);
    for i in 0..3 {
        for j in i..3 {
            let mut s = Poly::constant(I::point(if i == j { -1.0 } else { 0.0 }));
            for k in 0..3 {
                s = s.add(&at(k, i).mul(at(k, j))?, 1.0)?;
            }
            gram.push(s);
        }
    }
    let finite = read.finite()?;
    let mut atoms = HashMap::new();
    let mut value = |p: Poly| bound(g, ctx, &finite, &mut atoms, p);
    let det = value(det)?;
    let gram: Vec<I> = gram.into_iter().map(&mut value).collect::<Option<_>>()?;
    let index = |i: usize, j: usize| {
        let (i, j) = (i.min(j), i.max(j));
        [0, 3, 5][i] + j - i
    };
    let skew = (0..3).map(|i| (0..3).fold(0.0, |s, j| interval::add_up(s, interval::mag(gram[index(i, j)])))).fold(0.0, f64::max);
    skew.is_finite().then_some(TurnBounds { det, skew })
}

/// How near a turn every matrix with these entries is, the entries taken apart: what can be said of one the algebra
/// does not read as a turn, over a span so short that its entries hardly move.
pub fn turn_within(r: &[I]) -> TurnBounds {
    let column = |i: usize, j: usize| {
        (0..3).fold(I::point(if i == j { -1.0 } else { 0.0 }), |s, k| add_o(s, if i == j { interval::un(UnOp::Square, r[3 * k + i]) } else { mul_o(r[3 * k + i], r[3 * k + j]) }))
    };
    let minor = |a: usize, b: usize| sub_o(mul_o(r[3 + a], r[6 + b]), mul_o(r[3 + b], r[6 + a]));
    let det = add_o(sub_o(mul_o(r[0], minor(1, 2)), mul_o(r[1], minor(0, 2))), mul_o(r[2], minor(0, 1)));
    let skew = (0..3).map(|i| (0..3).fold(0.0, |s, j| interval::add_up(s, interval::mag(column(i, j))))).fold(0.0, f64::max);
    TurnBounds { det, skew }
}

/// True iff `R^T R - I` (and `det(R) - 1` when `proper` is true) reduces
/// identically to the zero polynomial using only `sin(a)^2 + cos(a)^2 = 1` for
/// finite angles `a`, with no remaining symbolic atoms evaluated via scope
/// intervals. Such orthogonality survives replacing every finite angle `a`
/// with its binary64 value `a_f64`.
pub fn algebraic_orthogonal(g: &Graph, r: &[[NodeId; 3]; 3], ctx: &Ctx, proper: bool) -> bool {
    let mut read = Reading::new(g, ctx);
    let mut e = Vec::with_capacity(9);
    for row in r {
        for &n in row {
            let Some(p) = read.poly(n) else { return false };
            e.push(p);
        }
    }
    let at = |i: usize, j: usize| &e[3 * i + j];
    let Some(finite) = read.finite() else { return false };
    let is_zero = |p: Poly| p.reduced(&|n| finite.contains(&n)).is_some_and(|r| r.0.is_empty());
    for i in 0..3 {
        for j in i..3 {
            let mut s = Poly::constant(I::point(if i == j { -1.0 } else { 0.0 }));
            for k in 0..3 {
                let Some(prod) = at(k, i).mul(at(k, j)) else { return false };
                let Some(sum) = s.add(&prod, 1.0) else { return false };
                s = sum;
            }
            if !is_zero(s) {
                return false;
            }
        }
    }
    if proper {
        let minor = |a: (usize, usize), b: (usize, usize), c: (usize, usize), d: (usize, usize)| at(a.0, a.1).mul(at(b.0, b.1))?.add(&at(c.0, c.1).mul(at(d.0, d.1))?, -1.0);
        let Some(det_minus_1) = (|| {
            at(0, 0)
                .mul(&minor((1, 1), (2, 2), (1, 2), (2, 1))?)?
                .add(&at(0, 1).mul(&minor((1, 0), (2, 2), (1, 2), (2, 0))?)?, -1.0)?
                .add(&at(0, 2).mul(&minor((1, 0), (2, 1), (1, 1), (2, 0))?)?, 1.0)?
                .add(&Poly::constant(I::point(-1.0)), 1.0)
        })() else {
            return false;
        };
        if !is_zero(det_minus_1) {
            return false;
        }
    }
    true
}

fn bound(g: &Graph, ctx: &Ctx, finite: &HashSet<NodeId>, atoms: &mut HashMap<Atom, I>, p: Poly) -> Option<I> {
    let p = p.reduced(&|n| finite.contains(&n))?;
    let mut of = |a: Atom| -> I { *atoms.entry(a).or_insert_with(|| atom_bounds(a, &ink_core::tape::Tape::new(g, a.node()), ctx)) };
    p.value(&mut of)
}

fn atom_bounds(a: Atom, node: &ink_core::tape::Tape, ctx: &Ctx) -> I {
    let x = ink_core::eval::eval_interval(node, ctx, [I::ENTIRE; 3], None);
    match a {
        Atom::Cos(_) => interval::un(UnOp::Cos, x),
        Atom::Sin(_) => interval::un(UnOp::Sin, x),
        Atom::CosRad(_) => interval::un(UnOp::Cos, interval::un(UnOp::Rad, x)),
        Atom::SinRad(_) => interval::un(UnOp::Sin, interval::un(UnOp::Rad, x)),
        Atom::Other(_) => x,
    }
}

/// A bound is written only as a number a model may hold (the graph's `wild`): one
/// under the least is the least, and one over the most is not written.
const WRITTEN: (f64, f64) = (1e-100, 1e100);

fn written(x: f64) -> Option<f64> {
    (x <= WRITTEN.1).then_some(if x > 0.0 { x.max(WRITTEN.0) } else { 0.0 })
}

impl Rounding {
    /// The bound as one number: None where the node reads an atom without bounds.
    fn bound(&self) -> Option<f64> {
        self.per.is_empty().then(|| interval::mul_up(self.rel, self.base)).filter(|e| e.is_finite())
    }

    /// `at`, the real value written, as what the evaluator computes for `of` may be:
    /// plus a number within the bound, which a search ranges over whole (one number at
    /// each point and moment, so what holds for every value of it holds of the float).
    /// None where the bound is no number to write.
    fn beside(&self, g: &mut Graph, at: NodeId, of: NodeId) -> Option<NodeId> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ("rounding", of).hash(&mut h);
        let off = match self.bound() {
            Some(e) => {
                let e = written(e)?;
                g.within(-e, e, 0.0, h.finish())
            }
            None => {
                let base = g.constant(written(self.base)?);
                let size = self.per.iter().try_fold(base, |size, &(a, k)| {
                    let (k, a) = (g.constant(written(k)?), g.un(UnOp::Abs, a));
                    let term = g.mul(k, a);
                    Some(g.add(size, term))
                })?;
                let rel = g.within(-self.rel, self.rel, 0.0, h.finish());
                g.frame_bin(BinOp::Mul, rel, size)
            }
        };
        Some(g.frame_bin(BinOp::Add, at, off))
    }
}

/// Each node as the polynomial it is in real numbers: what a placement's entries
/// are read as. A drive is the number written, not the steps its floats take
/// (docs/IR.md, "proven as a real number"; ink-cli tests/cli/motion/drives.rs), so
/// a slide of (2^53 + q) - 2^53 is q. A field's own sums are not read so
/// (`cancelled`).
pub fn simplified(g: &mut Graph, nodes: &[NodeId], ctx: &Ctx) -> Option<Vec<NodeId>> {
    const SIMPLIFIED_TERMS: usize = 64;
    let (base, _) = Reading::read_reduced(g, ctx, nodes)?;
    let moves = |p: &Poly| p.0.keys().flatten().any(|&(a, _)| g.depends_on(a.node(), |v| matches!(v, Var::T) || matches!(v, Var::Param(k) if ctx.p_spans.get(k).is_some())));
    let base_moving = base.iter().filter(|p| moves(p)).count();
    let polys = if base_moving > 0
        && let Some((expanded, _)) = Reading::read_reduced_in(Reading::for_simplify(g, ctx), nodes)
        && expanded.iter().all(|p| p.0.len() <= SIMPLIFIED_TERMS)
        && expanded.iter().filter(|p| moves(p)).count() < base_moving
    {
        expanded
    } else {
        base
    };
    if polys.iter().any(|p| p.0.len() > SIMPLIFIED_TERMS) {
        return None;
    }
    polys
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            p.emit(g, |g, i, c| {
                let iv = c.to_interval();
                if !(iv.lo.is_finite() && iv.hi.is_finite()) {
                    return None;
                }
                if iv.lo == iv.hi {
                    Some(g.constant(iv.lo))
                } else if c.is_exact() {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    ("simplified", nodes[idx], i, iv.lo.to_bits(), iv.hi.to_bits()).hash(&mut h);
                    Some(g.within(iv.lo, iv.hi, iv.mid().clamp(iv.lo, iv.hi), h.finish()))
                } else {
                    None
                }
            })
        })
        .collect()
}

/// Each sum of a field whose moving terms cancel, written as what is left: to
/// within the rounding of what the evaluator computes for it (`Rounding`), which is
/// written beside it, and not at all where that has no bound. (A + 4) - A is 4 in
/// real numbers and 0 in floats where A + 4 rounds to A: within a few roundings of
/// 2 A + 4, so neither is taken for it.
pub fn cancelled(g: &mut Graph, roots: &[NodeId], ctx: &Ctx, reads: &dyn Fn(Var) -> bool) -> HashMap<NodeId, NodeId> {
    let limit = crate::stop::Limit::current();
    cancelled_until(g, roots, ctx, reads, || limit.reached())
}

fn cancelled_until(g: &mut Graph, roots: &[NodeId], ctx: &Ctx, reads: &dyn Fn(Var) -> bool, stopped: impl Fn() -> bool + Copy) -> HashMap<NodeId, NodeId> {
    let nodes = g.reachable(roots);
    let mut moving: HashSet<NodeId> = HashSet::new();
    let mut map: HashMap<NodeId, NodeId> = HashMap::new();
    let mut reader = Reading::new(g, ctx);
    let mut values = HashMap::with_capacity(nodes.len());
    // Nodes are only added, so what one was read as stays so: a sum built on another reads it once.
    let mut read_as = HashMap::new();
    for &n in &nodes {
        if stopped() {
            break;
        }
        let node = g.nodes[n as usize];
        let (ch, k) = node.children();
        let moves = matches!(node, Node::Var(v) if reads(v)) || ch[..k].iter().any(|c| moving.contains(c));
        let probe = reader.probe(n, moves, &values);
        values.insert(n, probe);
        if !moves {
            continue;
        }
        moving.insert(n);
        if probe.varies() || !matches!(g.construction(n), Node::Bin(BinOp::Add | BinOp::Sub, ..)) {
            continue;
        }
        let p = {
            let mut read = Reading::new(g, ctx);
            read.memo = std::mem::take(&mut read_as);
            let p = read.poly_until(n, stopped);
            read_as = read.memo;
            let Some(p) = p else { continue };
            p
        };
        if !p.0.iter().all(|(m, c)| {
            let iv = c.to_interval();
            (iv.lo <= 0.0 && 0.0 <= iv.hi) || !m.iter().any(|&(a, _)| moving.contains(&a.node()))
        }) {
            continue;
        }
        let met = {
            let mut read = Reading::new(g, ctx);
            let Some(_) = read.poly_until(n, stopped) else { continue };
            read.atoms
        };
        let left: BTreeSet<Atom> = p.0.keys().flat_map(|m| m.iter().map(|&(a, _)| a)).collect();
        let finite = |a: &Atom| {
            if stopped() {
                return false;
            }
            let b = atom_bounds(*a, &ink_core::tape::Tape::new(g, a.node()), ctx);
            b.lo.is_finite() && b.hi.is_finite()
        };
        if !met.difference(&left).all(finite) {
            continue;
        }
        // Read again with its rounding bounded: only a sum that is written needs it.
        let round = {
            let mut read = Reading::rounded(g, ctx);
            read.poly_until(n, stopped).and_then(|_| read.rounding(n))
        };
        let Some(round) = round else { continue };
        drop(reader);
        let new = p.emit(g, |g, i, c| {
            let c = c.to_interval();
            if !(c.lo.is_finite() && c.hi.is_finite()) {
                return None;
            }
            Some(if c.lo == c.hi {
                g.constant(c.lo)
            } else {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                ("cancelled", n, i).hash(&mut h);
                g.within(c.lo, c.hi, c.mid().clamp(c.lo, c.hi), h.finish())
            })
        });
        if let Some(new) = new.and_then(|new| round.beside(g, new, n)) {
            moving.remove(&n);
            let new = if map.is_empty() { new } else { g.replace_equal(new, &map) };
            map.insert(n, new);
        }
        reader = Reading::new(g, ctx);
    }
    map
}

pub fn frame_delta(g: &Graph, ctx: &Ctx, s: &[NodeId; 12], q: &[NodeId; 12], w: &[NodeId; 12]) -> Option<([I; 9], [I; 3])> {
    let mut read = Reading::for_delta(g, ctx);
    let mut polys = |ns: &[NodeId; 12]| -> Option<Vec<Poly>> { ns.iter().map(|&n| read.poly(n)).collect() };
    let (s, q, w) = (polys(s)?, polys(q)?, polys(w)?);
    let r = |p: &[Poly], i: usize, j: usize| p[3 * i + j].clone();
    let t = |p: &[Poly], i: usize| p[9 + i].clone();
    let mut m = Vec::with_capacity(9);
    for i in 0..3 {
        for j in 0..3 {
            let mut x = Poly::default().add(&r(&q, j, i), -1.0)?;
            for k in 0..3 {
                x = x.add(&r(&w, k, i).mul(&r(&s, k, j))?, 1.0)?;
            }
            m.push(x);
        }
    }
    let mut d = Vec::with_capacity(3);
    for i in 0..3 {
        let mut x = Poly::default();
        for k in 0..3 {
            x = x.add(&r(&w, k, i).mul(&t(&s, k).add(&t(&w, k), -1.0)?)?, 1.0)?;
            x = x.add(&r(&q, k, i).mul(&t(&q, k))?, 1.0)?;
        }
        d.push(x);
    }
    let finite = read.finite()?;
    let mut atoms = HashMap::new();
    let mut value = |p: Poly| bound(g, ctx, &finite, &mut atoms, p);
    let m: Vec<I> = m.into_iter().map(&mut value).collect::<Option<_>>()?;
    let d: Vec<I> = d.into_iter().map(&mut value).collect::<Option<_>>()?;
    Some((m.try_into().ok()?, d.try_into().ok()?))
}

pub fn constant_over(g: &Graph, n: NodeId, ctx: &Ctx) -> Option<f64> {
    if let Some((v, b)) = g.enclosed_constant(n)
        && b.lo == b.hi
    {
        return v.is_finite().then_some(v);
    }
    let (mut ps, _) = Reading::read_reduced(g, ctx, &[n])?;
    let p = ps.pop().unwrap();
    match p.0.len() {
        0 => Some(0.0),
        1 => p.0.get(&Vec::new()).map(|c| c.to_interval()).filter(|c| c.lo == c.hi).map(|c| c.lo),
        _ => None,
    }
}

pub fn same_entries_over(g: &Graph, a: &[NodeId], b: &[NodeId], ctx: &Ctx) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a == b {
        return true;
    }
    let mut both = Vec::with_capacity(a.len() + b.len());
    both.extend_from_slice(a);
    both.extend_from_slice(b);
    let Some((ps, _)) = Reading::read_reduced(g, ctx, &both) else { return false };
    let (pa, pb) = ps.split_at(a.len());
    pa.iter().zip(pb).all(|(x, y)| x.0.values().all(|c| c.is_exact()) && y.0.values().all(|c| c.is_exact()) && x.add(y, -1.0).is_some_and(|d| d.0.is_empty()))
}

pub fn nearly_constant(g: &Graph, n: NodeId, ctx: &Ctx) -> Option<(f64, f64)> {
    let (mut ps, finite) = Reading::read_reduced_in(Reading::for_delta(g, ctx), &[n])?;
    let p = ps.pop().unwrap();
    let moving = |x: NodeId| g.depends_on(x, |v| matches!(v, Var::T) || matches!(v, Var::Param(k) if ctx.p_spans.get(k).is_some()));
    let mut atoms: HashMap<Atom, I> = HashMap::new();
    let (mut value, mut d) = (I::point(0.0), 0.0);
    for (m, k) in &p.0 {
        let (mut fixed, mut moves) = (k.to_interval(), false);
        for &(a, e) in m {
            match a {
                Atom::Cos(x) | Atom::Sin(x) | Atom::CosRad(x) | Atom::SinRad(x) if finite.contains(&x) && moving(x) => moves = true,
                Atom::Cos(x) | Atom::Sin(x) | Atom::CosRad(x) | Atom::SinRad(x) if finite.contains(&x) => {
                    let b = *atoms.entry(a).or_insert_with(|| atom_bounds(a, &ink_core::tape::Tape::new(g, x), ctx));
                    fixed = mul_o(fixed, ipow(b, e));
                }
                _ => return None,
            }
        }
        if moves {
            d = interval::add_up(d, interval::mag(fixed));
        } else {
            value = add_o(value, fixed);
        }
    }
    let c = value.mid();
    d = interval::add_up(d, interval::mag(sub_o(value, I::point(c))));
    (c.is_finite() && d.is_finite()).then_some((c, d))
}

pub fn winding(g: &Graph, x: NodeId, y: NodeId, ctx: &Ctx) -> Option<Vec<(NodeId, i32)>> {
    winding_near(g, x, y, ctx).filter(|w| w.1 == 0.0).map(|w| w.0)
}

pub fn winding_near(g: &Graph, x: NodeId, y: NodeId, ctx: &Ctx) -> Option<(Vec<(NodeId, i32)>, f64)> {
    winding_over(g, x, y, ctx, &|_| true)
}

pub fn carried(g: &Graph, x: NodeId, y: NodeId, ctx: &Ctx, moving: impl Fn(NodeId) -> bool) -> Option<Vec<(NodeId, i32)>> {
    let (w, error) = winding_over(g, x, y, ctx, &moving)?;
    (error == 0.0).then_some(w)
}

fn winding_over(g: &Graph, x: NodeId, y: NodeId, ctx: &Ctx, moving: &dyn Fn(NodeId) -> bool) -> Option<(Vec<(NodeId, i32)>, f64)> {
    let (ps, finite) = Reading::read_reduced(g, ctx, &[x, y])?;
    let [px, py]: [Poly; 2] = ps.try_into().ok()?;
    let mut degree: BTreeMap<NodeId, u32> = BTreeMap::new();
    for m in px.0.keys().chain(py.0.keys()) {
        let mut d: BTreeMap<NodeId, u32> = BTreeMap::new();
        for &(a, k) in m {
            match a {
                Atom::Cos(n) | Atom::Sin(n) if finite.contains(&n) => {
                    if moving(n) {
                        *d.entry(n).or_default() += k as u32;
                    }
                }
                Atom::Other(n) if !moving(n) => {}
                _ => return None,
            }
        }
        for (n, k) in d {
            let e = degree.entry(n).or_default();
            *e = (*e).max(k);
        }
    }
    let angles: Vec<(NodeId, u32)> = degree.into_iter().collect();
    if angles.len() > 3 || angles.iter().any(|&(_, d)| d == 0 || d > 64) {
        return None;
    }
    let one = Poly::constant(I::point(1.0));
    let cmul = |(a, b): &(Poly, Poly), (c, d): &(Poly, Poly)| -> Option<(Poly, Poly)> { Some((a.mul(c)?.add(&b.mul(d)?, -1.0)?, a.mul(d)?.add(&b.mul(c)?, 1.0)?)) };
    let varies = |m: &Mono| m.iter().any(|(a, _)| moving(a.node()));
    let off = |p: &Poly| {
        p.0.iter()
            .filter(|(m, _)| varies(m))
            .fold(0.0, |s, (m, c)| if m.iter().any(|(a, _)| matches!(a, Atom::Other(_))) { f64::INFINITY } else { interval::add_up(s, interval::mag(c.to_interval())) })
    };
    let mut found: Option<(Vec<(NodeId, i32)>, f64)> = None;
    let mut tied = false;
    for signs in 0..1u32 << angles.len() {
        let mut w = (one.clone(), Poly::default());
        for (i, &(a, d)) in angles.iter().enumerate() {
            let sin = if signs >> i & 1 == 1 { Poly::default().add(&Poly::atom(Atom::Sin(a)), -1.0)? } else { Poly::atom(Atom::Sin(a)) };
            let base = (Poly::atom(Atom::Cos(a)), sin);
            for _ in 0..d {
                w = cmul(&w, &base)?;
            }
        }
        let (wr, wi) = w;
        let re = px.mul(&wr)?.add(&py.mul(&wi)?, 1.0)?.reduced(&|n| finite.contains(&n))?;
        let im = py.mul(&wr)?.add(&px.mul(&wi)?, -1.0)?.reduced(&|n| finite.contains(&n))?;
        let w = re.0.keys().chain(im.0.keys()).any(|m| !varies(m));
        let e = interval::add_up(off(&re), off(&im));
        if !(w && e.is_finite()) || found.as_ref().is_some_and(|f| f.1 < e) {
            continue;
        }
        tied = found.as_ref().is_some_and(|f| f.1 == e);
        found = Some((angles.iter().enumerate().map(|(i, &(a, d))| (a, if signs >> i & 1 == 1 { -(d as i32) } else { d as i32 })).collect(), e));
    }
    found.filter(|_| !tied)
}

pub fn own_turn(g: &Graph, r: &[[NodeId; 3]; 3], ctx: &Ctx, moving: impl Fn(NodeId) -> bool) -> Option<Vec<(NodeId, i32)>> {
    let mut read = Reading::new(g, ctx);
    let mut wound: Option<Vec<(NodeId, i32)>> = None;
    for row in r {
        let (px, py, pz) = (read.poly(row[0])?, read.poly(row[1])?, read.poly(row[2])?);
        if pz.0.keys().flatten().any(|(a, _)| moving(a.node())) {
            return None;
        }
        if px.0.is_empty() && py.0.is_empty() {
            continue;
        }
        let (w, error) = winding_over(g, row[0], row[1], ctx, &moving)?;
        if error != 0.0 {
            return None;
        }
        if wound.as_ref().is_some_and(|v| *v != w) {
            return None;
        }
        wound = Some(w);
    }
    wound
}
