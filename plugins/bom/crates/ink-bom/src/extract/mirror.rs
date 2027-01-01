//! Hands: whether a placement turns its part inside out (a mirror), and whether a part is its own
//! mirror image, so a mirrored copy of it is the same part to make or buy.
//!
//! The second is proven, never sampled: a small off-centre hole that sampling misses is exactly
//! what makes a part handed. A shape's field is written in a canonical form (sums of terms with
//! their coefficients, `min`/`max` as sets, `|a|` and `a²` read the same as `|-a|` and `(-a)²`);
//! the field reflected across a candidate plane is written the same way; the
//! two forms being one is the proof that the solid is its own mirror image. Constants are compared
//! to 1e-9 (a picometre on a length in mm). A fillet blends its two fields in a frame; in a rigid
//! frame the blend of `a` and `b` reflected is the blend of `a` and `b` reflected, so it reads as
//! the pair of their forms. A form that differs, or a field the canonical form does not read (a
//! grid, a fillet in a frame that is not rigid), is not proven, and the part keeps both hands.

use super::{eval, graph, lang, tape};
use eval::Ctx;
use graph::{BinOp, Graph, Node, NodeId, UnOp};
use lang::Xf;
use std::collections::HashMap;

/// Most nodes of a field the proof reads, all passes over it together; a larger field is not proven.
const MAX_NODES: usize = 2_000_000;
/// Mirror planes tried per axis: those the most pairs of the field's linear terms agree on.
const PLANES_PER_AXIS: usize = 6;
/// Constants are compared on a grid of 1e-9.
const GRID: f64 = 1e9;

/// Whether `xf` turns what it places inside out (its determinant below zero): a mirror image,
/// which no turning makes.
pub(super) fn inside_out(g: &Graph, xf: &Xf, ctx: &Ctx) -> bool {
    let mut r = [[0.0_f64; 3]; 3];
    for (i, row) in xf.r.iter().enumerate() {
        for (j, &n) in row.iter().enumerate() {
            let Some(v) = eval_scalar(g, n, ctx) else { return false };
            r[i][j] = v;
        }
    }
    let det = r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0]) + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0]);
    det < 0.0
}

/// Whether the solid `shape` is proven its own mirror image: its field unchanged by a reflection
/// across a candidate plane. Shapes are proven once each (`proven`).
pub(super) fn own_mirror_image(g: &Graph, shape: NodeId, ctx: &Ctx, proven: &mut HashMap<NodeId, bool>) -> bool {
    *proven.entry(shape).or_insert_with(|| Canon::new(g, ctx).symmetric(shape).unwrap_or(false))
}

/// A canonical sum's id.
type Id = u32;

/// A term no sum or scaling rewrites, over canonical sums.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Atom {
    Un(UnOp, Id),
    Bin(BinOp, Id, Id),
    /// Commutative, associative operations. Only emax needs multiplicities.
    Set(BinOp, Vec<Id>),
    Select(Id, Id, Id),
    /// A fillet of radius `r` where `guard` is below 0, blending the pair of fields (`fillet`).
    Fillet(Id, Id, Id, Id),
}

/// `Σ coefficient · atom + a·(x, y, z) + b`, its atoms in id order, none twice, none times 0.
#[derive(Clone)]
struct Sum {
    terms: Vec<(f64, u32)>,
    lin: [f64; 4],
}

type Key = (Vec<(i64, u32)>, [i64; 4]);

fn grid(v: f64) -> Option<i64> {
    (v.is_finite() && v.abs() < GRID).then(|| (v * GRID).round() as i64)
}

impl Sum {
    fn key(&self) -> Option<Key> {
        let terms = self.terms.iter().map(|&(c, a)| Some((grid(c)?, a))).collect::<Option<Vec<_>>>()?;
        Some((terms, [grid(self.lin[0])?, grid(self.lin[1])?, grid(self.lin[2])?, grid(self.lin[3])?]))
    }
}

/// Canonical forms, one table for every pass over a shape so equal forms are one id.
struct Canon<'a> {
    g: &'a Graph,
    ctx: &'a Ctx,
    atoms: HashMap<Atom, u32>,
    atom_list: Vec<Atom>,
    sums: HashMap<Key, Id>,
    sum_list: Vec<Sum>,
    /// Values of the nodes that read no x, y or z.
    numbers: HashMap<NodeId, Option<f64>>,
    /// Each field read with x, y and z as given linear forms.
    forms: HashMap<(NodeId, [i64; 12]), Option<Id>>,
    /// Nodes read so far, against `MAX_NODES`.
    work: usize,
}

impl<'a> Canon<'a> {
    fn new(g: &'a Graph, ctx: &'a Ctx) -> Self {
        Canon { g, ctx, atoms: HashMap::new(), atom_list: Vec::new(), sums: HashMap::new(), sum_list: Vec::new(), numbers: HashMap::new(), forms: HashMap::new(), work: 0 }
    }

    fn symmetric(&mut self, shape: NodeId) -> Option<bool> {
        let axes = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        let own = self.form(shape, axes)?;
        let original = self.sum_list.len();
        for k in 0..3 {
            for c in self.planes(k) {
                let mut map = axes;
                map[k][k] = -1.0;
                map[k][3] = 2.0 * c;
                match self.form(shape, map) {
                    Some(id) if id == own => return Some(true),
                    None if self.work > MAX_NODES => return None,
                    _ => {}
                }
            }
        }
        // Only the original field proposes planes, never the intermediate sums of failed reflections.
        for map in oblique_reflections(&self.sum_list[..original]) {
            match self.form(shape, map) {
                Some(id) if id == own => return Some(true),
                None if self.work > MAX_NODES => return None,
                _ => {}
            }
        }
        Some(false)
    }

    /// The canonical form of `root` with x, y and z read as `map`'s linear forms.
    fn form(&mut self, root: NodeId, map: [[f64; 4]; 3]) -> Option<Id> {
        let key = (root, map.as_flattened().iter().map(|&v| grid(v)).collect::<Option<Vec<_>>>()?.try_into().ok()?);
        if let Some(&id) = self.forms.get(&key) {
            return id;
        }
        let id = self.order(root).and_then(|order| self.pass(&order, root, map));
        self.forms.insert(key, id);
        id
    }

    /// Nodes of `root` that read x, y or z, children first; `None` past `MAX_NODES` or where a node
    /// is not read. A fillet's fields are read on their own (`form`), in its frame.
    fn order(&mut self, root: NodeId) -> Option<Vec<NodeId>> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![(root, false)];
        while let Some((n, done)) = stack.pop() {
            if done {
                out.push(n);
                continue;
            }
            if !self.g.depends_on_spatial(n) || !seen.insert(n) {
                continue;
            }
            self.work += 1;
            if self.work > MAX_NODES {
                return None;
            }
            stack.push((n, true));
            let (ch, k) = value_children(self.g, self.g.nodes[n as usize])?;
            stack.extend(ch[..k].iter().map(|&c| (c, false)));
        }
        Some(out)
    }

    /// The canonical form of `root` with x, y and z read as `map`'s linear forms.
    fn pass(&mut self, order: &[NodeId], root: NodeId, map: [[f64; 4]; 3]) -> Option<Id> {
        let mut memo: HashMap<NodeId, Id> = HashMap::with_capacity(order.len());
        for &n in order {
            let id = self.node(n, &map, &memo)?;
            memo.insert(n, id);
        }
        match memo.get(&root) {
            Some(&id) => Some(id),
            None => self.number_sum(root),
        }
    }

    fn node(&mut self, n: NodeId, map: &[[f64; 4]; 3], memo: &HashMap<NodeId, Id>) -> Option<Id> {
        let arg = |s: &mut Self, c: NodeId| memo.get(&c).copied().map_or_else(|| s.number_sum(c), Some);
        Some(match self.g.nodes[n as usize] {
            Node::Var(v) => match v.axis() {
                Some(k) => self.sum(Sum { terms: Vec::new(), lin: map[k] })?,
                None => self.number_sum(n)?,
            },
            Node::Frame(_) => self.constant(0.0)?,
            Node::Tag(_, a) | Node::Real(a) | Node::Lipschitz(a, _, _) | Node::Deriv(a, _, _) | Node::Read(_, _, a, _) | Node::Within(_, _, a, _) => arg(self, a)?,
            Node::Un(op, a) => {
                let a = arg(self, a)?;
                match op {
                    UnOp::Neg => self.scale(a, -1.0)?,
                    UnOp::Abs | UnOp::Square => {
                        let (_, a) = self.signed(a)?;
                        self.atom(Atom::Un(op, a))?
                    }
                    _ => self.atom(Atom::Un(op, a))?,
                }
            }
            Node::Bin(op, a, b) => {
                let (a, b) = (arg(self, a)?, arg(self, b)?);
                match op {
                    BinOp::Add => self.add(a, b, 1.0)?,
                    BinOp::Sub => self.add(a, b, -1.0)?,
                    BinOp::Mul => match (self.number(a), self.number(b)) {
                        (Some(k), _) => self.scale(b, k)?,
                        (_, Some(k)) => self.scale(a, k)?,
                        _ => {
                            let ((sa, a), (sb, b)) = (self.signed(a)?, self.signed(b)?);
                            let (p, q) = (a.min(b), a.max(b));
                            let t = if p == q { self.atom(Atom::Un(UnOp::Square, p))? } else { self.atom(Atom::Bin(BinOp::Mul, p, q))? };
                            self.scale(t, sa * sb)?
                        }
                    },
                    BinOp::Div => match self.number(b) {
                        Some(k) if k != 0.0 => self.scale(a, 1.0 / k)?,
                        _ => {
                            let ((sa, a), (sb, b)) = (self.signed(a)?, self.signed(b)?);
                            let t = self.atom(Atom::Bin(BinOp::Div, a, b))?;
                            self.scale(t, sa * sb)?
                        }
                    },
                    BinOp::Min | BinOp::Max | BinOp::Emax => {
                        let mut set = Vec::new();
                        for s in [a, b] {
                            match self.lone_atom(s) {
                                Some(Atom::Set(o, members)) if *o == op => set.extend_from_slice(members),
                                _ => set.push(s),
                            }
                        }
                        set.sort_unstable();
                        // Emax is the norm of the positive entries, or max if none are
                        // positive. Repeated entries count. Bound expansion of shared subtrees.
                        if op == BinOp::Emax {
                            self.work += set.len();
                            if self.work > MAX_NODES {
                                return None;
                            }
                        } else {
                            set.dedup();
                        }
                        if let [only] = set[..] { only } else { self.atom(Atom::Set(op, set))? }
                    }
                    BinOp::Atan2 | BinOp::Pow => self.atom(Atom::Bin(op, a, b))?,
                }
            }
            Node::Select(c, a, b) => {
                let (c, a, b) = (arg(self, c)?, arg(self, a)?, arg(self, b)?);
                self.atom(Atom::Select(c, a, b))?
            }
            Node::CornerReach(ci, r, guard, at) => {
                let Node::Frame(coords) = self.g.nodes[at as usize] else { return None };
                let mut frame = [[0.0; 4]; 3];
                for (row, c) in frame.iter_mut().zip(coords) {
                    let c = arg(self, c)?;
                    let s = &self.sum_list[c as usize];
                    if !s.terms.is_empty() {
                        return None;
                    }
                    *row = s.lin;
                }
                rigid(&frame).then_some(())?;
                let (a, b) = self.g.corners[ci as usize];
                let (a, b) = (self.form(a, frame)?, self.form(b, frame)?);
                let (r, guard) = (arg(self, r)?, arg(self, guard)?);
                self.atom(Atom::Fillet(r, guard, a.min(b), a.max(b)))?
            }
            Node::Const(_) | Node::Grid(..) => return None,
        })
    }

    /// A node that reads no x, y or z, as its number under the context.
    fn number_sum(&mut self, n: NodeId) -> Option<Id> {
        let (g, ctx) = (self.g, self.ctx);
        let v = *self.numbers.entry(n).or_insert_with(|| g.as_const(n).or_else(|| eval_scalar(g, n, ctx)));
        self.constant(v?)
    }

    fn constant(&mut self, v: f64) -> Option<Id> {
        self.sum(Sum { terms: Vec::new(), lin: [0.0, 0.0, 0.0, v] })
    }

    fn number(&self, id: Id) -> Option<f64> {
        let s = &self.sum_list[id as usize];
        (s.terms.is_empty() && s.lin[..3] == [0.0; 3]).then_some(s.lin[3])
    }

    fn lone_atom(&self, id: Id) -> Option<&Atom> {
        match &self.sum_list[id as usize] {
            Sum { terms, lin } if *lin == [0.0; 4] && terms.len() == 1 && terms[0].0 == 1.0 => Some(&self.atom_list[terms[0].1 as usize]),
            _ => None,
        }
    }

    fn sum(&mut self, mut s: Sum) -> Option<Id> {
        s.terms.sort_by_key(|&(_, a)| a);
        let mut terms: Vec<(f64, u32)> = Vec::with_capacity(s.terms.len());
        for (c, a) in s.terms {
            match terms.last_mut() {
                Some((sum, last)) if *last == a => *sum += c,
                _ => terms.push((c, a)),
            }
        }
        terms.retain(|&(c, _)| c != 0.0);
        s.terms = terms;
        let key = s.key()?;
        let next = self.sum_list.len() as Id;
        let id = *self.sums.entry(key).or_insert(next);
        if id == next {
            self.sum_list.push(s);
        }
        Some(id)
    }

    fn atom(&mut self, a: Atom) -> Option<Id> {
        let next = self.atom_list.len() as u32;
        let id = *self.atoms.entry(a.clone()).or_insert(next);
        if id == next {
            self.atom_list.push(a);
        }
        self.sum(Sum { terms: vec![(1.0, id)], lin: [0.0; 4] })
    }

    fn scale(&mut self, id: Id, k: f64) -> Option<Id> {
        let s = &self.sum_list[id as usize];
        let scaled = Sum { terms: s.terms.iter().map(|&(c, a)| (c * k, a)).collect(), lin: s.lin.map(|v| v * k) };
        self.sum(scaled)
    }

    /// `a + k b`.
    fn add(&mut self, a: Id, b: Id, k: f64) -> Option<Id> {
        let (a, b) = (&self.sum_list[a as usize], &self.sum_list[b as usize]);
        let terms = a.terms.iter().copied().chain(b.terms.iter().map(|&(c, t)| (c * k, t))).collect();
        let lin = std::array::from_fn(|i| a.lin[i] + k * b.lin[i]);
        self.sum(Sum { terms, lin })
    }

    /// `id` as `sign · form`, the form of `id` and `-id` with the lower id, so `|a|`, `a²` and
    /// `a b` read one form for `a` and `-a`.
    fn signed(&mut self, id: Id) -> Option<(f64, Id)> {
        let neg = self.scale(id, -1.0)?;
        Some(if neg < id { (-1.0, neg) } else { (1.0, id) })
    }

    /// Planes `x_k = c` the field's linear terms suggest, most suggested first: a reflection
    /// takes `a·p + b` to `a'·p + b + 2 a_k c` (`a'` is `a` with `a_k` turned), which must be one of
    /// the field's own terms.
    fn planes(&self, k: usize) -> Vec<f64> {
        let lins: Vec<[f64; 4]> = self.sum_list.iter().map(|s| s.lin).filter(|l| l[k].abs() > 1e-9).collect();
        let dir = |l: &[f64; 4]| [l[0], l[1], l[2]].map(|v| grid(v).unwrap_or(i64::MAX));
        let mut by_dir: HashMap<[i64; 3], Vec<f64>> = HashMap::new();
        for l in &lins {
            by_dir.entry(dir(l)).or_default().push(l[3]);
        }
        let mut votes: HashMap<i64, (usize, f64)> = HashMap::new();
        let mut pairs = 0usize;
        'lins: for l in &lins {
            let mut turned = *l;
            turned[k] = -turned[k];
            for &b in by_dir.get(&dir(&turned)).into_iter().flatten() {
                let c = (b - l[3]) / (2.0 * l[k]);
                if let Some(at) = grid(c / 1e3) {
                    votes.entry(at).or_insert((0, c)).0 += 1;
                }
                pairs += 1;
                if pairs > 1_000_000 {
                    break 'lins;
                }
            }
        }
        let mut ranked: Vec<(usize, i64, f64)> = votes.into_iter().map(|(at, (n, c))| (n, at, c)).collect();
        ranked.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        ranked.into_iter().take(PLANES_PER_AXIS).map(|(_, _, c)| c).collect()
    }
}

/// Two affine terms exchanged by a reflection have equal gradient lengths and agree
/// on the mirror plane. Their difference n·p + d gives the reflection directly:
/// p' = p - 2n(n·p + d)/|n|². This only proposes candidates. The whole field must match.
/// Bound the pair search and try the most frequently suggested planes first.
fn oblique_reflections(sums: &[Sum]) -> Vec<[[f64; 4]; 3]> {
    let mut votes = HashMap::new();
    let terms: Vec<_> = sums.iter().filter(|s| s.terms.is_empty() && s.lin[..3] != [0.; 3]).take(256).map(|s| s.lin).collect();
    let length2 = |v: &[f64; 4]| v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    for (i, a) in terms.iter().enumerate() {
        for b in &terms[..i] {
            if grid(length2(a)) != grid(length2(b)) {
                continue;
            }
            let plane: [f64; 4] = std::array::from_fn(|k| a[k] - b[k]);
            if plane[..3].iter().filter(|v| v.abs() > 1e-9).count() < 2 {
                continue;
            }
            let norm = length2(&plane).sqrt();
            let sign = plane[..3].iter().find(|v| v.abs() > 1e-9).unwrap().signum();
            let key = plane.map(|v| grid(sign * v / norm));
            if key.contains(&None) {
                continue;
            }
            let (count, _) = votes.entry(key).or_insert((0usize, plane));
            *count += 1;
        }
    }
    let mut ranked: Vec<_> = votes.into_iter().collect();
    ranked.sort_unstable_by_key(|(key, (count, _))| (std::cmp::Reverse(*count), *key));
    ranked
        .into_iter()
        .take(3 * PLANES_PER_AXIS)
        .map(|(_, (_, p))| std::array::from_fn(|i| std::array::from_fn(|j| f64::from(u8::from(i == j)) - 2. * p[i] * p[j] / length2(&p))))
        .collect()
}

/// Whether a frame's linear forms turn and move without stretching: their rows orthonormal.
fn rigid(frame: &[[f64; 4]; 3]) -> bool {
    (0..3).all(|i| (0..3).all(|j| ((0..3).map(|k| frame[i][k] * frame[j][k]).sum::<f64>() - f64::from(u8::from(i == j))).abs() < 1e-9))
}

/// The children a node's value reads (a fillet's: its radius, guard and frame), `None` for a node
/// whose value the canonical form does not read (a grid).
fn value_children(g: &Graph, node: Node) -> Option<([NodeId; 5], usize)> {
    Some(match node {
        Node::Const(_) | Node::Var(_) | Node::Frame(_) => ([0; 5], 0),
        Node::Un(_, a) | Node::Tag(_, a) | Node::Real(a) | Node::Lipschitz(a, _, _) | Node::Deriv(a, _, _) | Node::Read(_, _, a, _) | Node::Within(_, _, a, _) => {
            ([a, 0, 0, 0, 0], 1)
        }
        Node::Bin(_, a, b) => ([a, b, 0, 0, 0], 2),
        Node::Select(c, a, b) => ([c, a, b, 0, 0], 3),
        Node::CornerReach(_, r, guard, at) => match g.nodes[at as usize] {
            Node::Frame([x, y, z]) => ([r, guard, x, y, z], 5),
            _ => return None,
        },
        Node::Grid(..) => return None,
    })
}

/// Evaluate a scalar `NodeId` at the origin (constant fast-path, else evaluated under `ctx`).
pub(super) fn eval_scalar(g: &Graph, node: NodeId, ctx: &Ctx) -> Option<f64> {
    let v = g.as_const(node).unwrap_or_else(|| {
        let tape = tape::Tape::new(g, node);
        eval::eval_grad(&tape, ctx, [0.0; 3])[0]
    });
    v.is_finite().then_some(v)
}
