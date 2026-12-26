//! A moving belt or chain drawn as what it is made of (`Options::pieces`).
//!
//! A drive's body says its solid a second way, `(attr rigid-pieces ...)` (std.ink): what repeats along its path (a tooth,
//! a link) and what is the same all along it (a belt's band). Drawn as one shape that reads t it is marched at every
//! picture; drawn so, each piece is a still body fitted once, and train.rs places them. It is the same solid: teeth and
//! links are rigid in the body too, and the band is straight slabs on its runs and sectors of a ring on its wraps.
//! Only what is drawn changes: the design still has one belt.
use super::V;
use super::bodies::reads_t_any;
use super::catalog::Product;
use super::motion::Swept;
use crate::train::{At, Seg, Train, Trains};
use ink::eval::{Ctx, eval_times_many};
use ink::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink::lang::{Doc, Item, Value, Xf};
use ink::tape::Tape;
use ink_carried::{PathPiece, RigidPieces};
use std::collections::HashMap;

/// After a body's name, in the name of a piece of it.
const PIECE: &str = " piece ";
/// How far a slab or a sector runs on past its path piece's ends, mm: as std's band does, so no crack shows.
const LAP: f64 = 0.2;
/// How far a loop's own length may be from its path's, mm, for its pieces to be spread along it.
const CLOSES: f64 = 0.02;
const MOST: usize = 8192;

/// The body a piece's name says it is of.
pub(super) fn whole_name(name: &str) -> &str {
    name.split_once(PIECE).map_or(name, |(whole, _)| whole)
}

/// A frame of a path, tracked with the placed bodies: where it is, and how far from it anything it carries reaches.
pub(super) struct Frame {
    pub(super) at: Xf,
    pub(super) reach: (V, V),
}

#[derive(Default)]
pub(super) struct Pieces {
    /// For each item now that is a piece of a belt, the item that stands for it: its first piece, or the whole kept.
    pub(super) of: Vec<Option<usize>>,
    pub(super) frames: Vec<Frame>,
    /// Their members are items.
    pub(super) trains: Trains,
}

struct Belt {
    shapes: Vec<NodeId>,
    /// Which shape, and where.
    members: Vec<(usize, At)>,
    train: Train,
    frames: Vec<Frame>,
}

/// Each item whose shape reads t and says its pieces becomes those, or (`keep`) is followed by them.
pub(super) fn expand(doc: &mut Doc, items: &mut Vec<Item>, products: &mut Vec<Option<Product>>, sweep: Option<&Swept>, ctx: &Ctx, times: &[f64], keep: bool) -> Pieces {
    let mut out = Pieces::default();
    let (mut all, mut all_products) = (Vec::with_capacity(items.len()), Vec::with_capacity(items.len()));
    for (it, product) in std::mem::take(items).into_iter().zip(std::mem::take(products)) {
        let Some(belt) = belt(doc, &it, sweep, ctx, times) else {
            all.push(it);
            all_products.push(product);
            out.of.push(None);
            continue;
        };
        let (name, _) = it.instance.as_ref().expect("a belt is placed");
        let (zero, one) = (doc.g.constant(0.0), doc.g.constant(1.0));
        let still = Xf { r: [[one, zero, zero], [zero, one, zero], [zero, zero, one]], t: [zero; 3] };
        let first = all.len();
        if keep {
            all.push(it.clone());
            all_products.push(None);
            out.of.push(None);
        }
        let mut train = belt.train;
        train.first = out.frames.len();
        for (shape, at) in belt.members {
            train.members.push((all.len(), at));
            all.push(Item { shape: belt.shapes[shape], instance: Some((format!("{name}{PIECE}{shape}"), still)), ..it.clone() });
            all_products.push(None);
            out.of.push(Some(first));
        }
        all_products[first] = product;
        out.frames.extend(belt.frames);
        out.trains.trains.push(train);
    }
    out.trains.frames = out.frames.len();
    (*items, *products) = (all, all_products);
    out
}

/// `s` as its rods (strands.rs): each a still rod along x, `ROD` long and in radius, the first standing for them all. `stood`: the body they are drawn in place of, whose
/// look, material and product are theirs, but for paint that is not the same all over it.
pub(super) fn rods(
    doc: &mut Doc,
    s: &crate::strands::Strand,
    stood: Option<(Item, Option<Product>)>,
    items: &mut Vec<Item>,
    products: &mut Vec<Option<Product>>,
    of: &mut Vec<Option<usize>>,
) {
    let g = &mut doc.g;
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (yy, zz) = (g.un(UnOp::Square, y), g.un(UnOp::Square, z));
    let (sum, one, half) = (g.add(yy, zz), g.constant(1.0), g.constant(0.5 * crate::strands::ROD));
    let radius = g.constant(crate::strands::ROD);
    let (far, long) = (g.un(UnOp::Sqrt, sum), g.un(UnOp::Abs, x));
    let (side, end) = (g.sub(far, radius), g.sub(long, half));
    let shape = g.bin(BinOp::Max, side, end);
    let zero = g.constant(0.0);
    let still = Xf { r: [[one, zero, zero], [zero, one, zero], [zero, zero, one]], t: [zero; 3] };
    let color = s.color.map(|c| Value::Field(g.constant(f64::from(c.clamp(0.0, 1.0))), None));
    let roughness = g.constant(f64::from(s.roughness.clamp(0.0, 1.0)));
    let own = [("color".to_string(), Value::list(color.to_vec())), ("roughness".to_string(), Value::Field(roughness, None))];
    let even = |v: &Value| match v {
        Value::Field(f, _) => g.as_const(*f).is_some(),
        Value::Vec(c) => c.iter().all(|c| matches!(c, Value::Field(f, _) if g.as_const(*f).is_some())),
        _ => true,
    };
    let (stood, mut product) = stood.map_or((None, None), |(it, p)| (Some(it), p));
    let mut attrs: Vec<(String, Value)> = stood.iter().flat_map(|it| it.attrs.iter()).filter(|(k, v)| k != "grain" && k != "rigid-pieces" && even(v)).cloned().collect();
    // (Its own colour is for a strand that stands for no body, or a painted one.)
    let bare = stood.is_none();
    attrs.extend(own.into_iter().filter(|(k, _)| bare || k == "color").filter(|(k, _)| attrs.iter().all(|(had, _)| had != k)).collect::<Vec<_>>());
    let (attrs, links) = (std::sync::Arc::new(attrs), stood.map(|it| it.links).unwrap_or_default());
    let first = items.len();
    for _ in 0..crate::strands::PIECES {
        items.push(Item { label: s.path.clone(), shape, attrs: attrs.clone(), instance: Some((format!("{}{PIECE}rod", s.path), still)), links: links.clone() });
        products.push(product.take());
        of.push(Some(first));
    }
}

/// Numbers of a path, each at every moment asked.
struct Numbers {
    index: HashMap<NodeId, usize>,
    rows: Vec<f64>,
    each: usize,
}

impl Numbers {
    fn at(&self, moment: usize, n: NodeId) -> f64 {
        self.rows[moment * self.each + self.index[&n]]
    }

    fn first(&self, n: NodeId) -> f64 {
        self.at(0, n)
    }

    fn range(&self, n: NodeId) -> (f64, f64) {
        (0..self.rows.len() / self.each).map(|m| self.at(m, n)).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
    }

    fn still(&self, n: NodeId) -> bool {
        let (lo, hi) = self.range(n);
        lo == hi
    }
}

fn cross(g: &mut Graph, a: [NodeId; 3], b: [NodeId; 3]) -> [NodeId; 3] {
    std::array::from_fn(|k| {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        let (p, q) = (g.mul(a[i], b[j]), g.mul(a[j], b[i]));
        g.sub(p, q)
    })
}

/// `x` then `at`: a frame of the body's, in the world's coordinates.
fn placed(g: &mut Graph, at: &Xf, axes: [[NodeId; 3]; 3], origin: [NodeId; 3]) -> Xf {
    let mut turn = |v: [NodeId; 3]| -> [NodeId; 3] {
        std::array::from_fn(|i| {
            let p: [NodeId; 3] = std::array::from_fn(|j| g.mul(at.r[i][j], v[j]));
            let s = g.add(p[0], p[1]);
            g.add(s, p[2])
        })
    };
    let (cols, o) = (axes.map(&mut turn), turn(origin));
    Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| cols[j][i])), t: std::array::from_fn(|i| g.add(o[i], at.t[i])) }
}

/// What it is drawn as, or none: a body drawn as it is where it says no pieces, stands still, is painted by where on it a
/// point is, or is a loop that does not close.
fn belt(doc: &mut Doc, it: &Item, sweep: Option<&Swept>, ctx: &Ctx, times: &[f64]) -> Option<Belt> {
    let (_, at) = it.instance.as_ref()?;
    let mut said = RigidPieces::in_attrs(&doc.g, &it.attrs)?;
    if !reads_t_any(doc, &[it.shape]) || it.attrs.iter().any(|(k, _)| k == "grain") {
        return None;
    }
    if ink::lang::look::Look::of(&it.attrs).channels().into_iter().flatten().any(|n| doc.g.as_const(n).is_none()) {
        return None;
    }
    if let Some(s) = sweep {
        each_node(&mut said, &mut |n| *n = s.root(doc, *n));
    }
    let mut nodes = Vec::new();
    each_node(&mut said, &mut |n| nodes.push(*n));
    if doc.solves_read(&nodes).iter().any(|&i| doc.solves[i].on_t) {
        return None;
    }
    // Each number at every moment asked.
    let index: HashMap<NodeId, usize> = nodes.iter().enumerate().map(|(k, &n)| (n, k)).collect();
    let shapes: Vec<NodeId> = said.repeats.iter().map(|r| r.shape).chain(said.section).collect();
    let numbers: Vec<NodeId> = nodes.iter().map(|&n| if shapes.contains(&n) { doc.g.constant(0.0) } else { n }).collect();
    let mut rows = Vec::new();
    eval_times_many(&Tape::from_roots(&doc.g, &numbers), ctx, [0.0; 3], times, &mut rows);
    if rows.iter().any(|v| !v.is_finite()) || shapes.iter().any(|&f| doc.g.depends_on_t(f)) {
        return None;
    }
    let num = Numbers { index, rows, each: numbers.len() };
    let path = &said.path;
    let up: V = path.up.map(|n| num.first(n));
    let mut segs = Vec::new();
    for p in &path.pieces {
        segs.push(match p {
            PathPiece::Line { .. } => Seg::Line,
            PathPiece::Arc { u, r, sweep, rho, .. } => {
                if !num.still(*r) || !num.still(*rho) || num.range(*sweep).0 * num.range(*sweep).1 < 0.0 {
                    return None;
                }
                let along: f64 = (0..3).map(|k| num.first(u[k]) * up[k]).sum();
                Seg::Arc { r: num.first(*r), rho: num.first(*rho), way: (along * num.range(*sweep).1).signum() }
            }
        });
    }
    let pitch = num.first(said.pitch);
    if !path.up.iter().chain(&said.pitches).chain([&said.pitch]).all(|&n| num.still(n)) {
        return None;
    }
    let stretch: Vec<f64> = said.pitches.iter().map(|&q| num.first(q) / pitch).collect();
    // The material the path holds, which is the belt's own all through the motion.
    let holds = |m: usize| path.lengths.iter().zip(&stretch).map(|(&l, s)| num.at(m, l) / s).sum::<f64>();
    let whole = holds(0);
    if !(0..times.len()).all(|m| (holds(m) - whole).abs() <= CLOSES) {
        return None;
    }

    let g = &mut doc.g;
    let var = |g: &mut Graph, v: Var| g.var(v);
    let mut belt =
        Belt { shapes: Vec::new(), members: Vec::new(), train: Train { first: 0, segs: segs.clone(), stretch, closed: path.closed, members: Vec::new() }, frames: Vec::new() };
    // What repeats.
    let mut far = 0f64;
    for r in &said.repeats {
        let (every, off, shift) = (num.first(r.every), num.first(r.off), num.first(said.shift));
        if !(num.still(r.every) && num.still(r.off) && every > 0.0 && whole / every < MOST as f64) {
            return None;
        }
        let tape = std::sync::Arc::new(Tape::new(g, r.shape));
        let (lo, hi, _) = ink::query::bounds_quick(&tape, ctx, [-500.0; 3], [500.0; 3])?;
        far = (0..3).fold(far, |m, k| m.max(-lo[k]).max(hi[k]));
        let chord = r.chord.then_some(0.5 * pitch);
        let shape = belt.shapes.len();
        belt.shapes.push(r.shape);
        if path.closed {
            let n = (whole / every).round();
            if n < 1.0 || (n * every - whole).abs() > CLOSES {
                return None;
            }
            // (Spread as the path is: a loop within its fit is not a whole number of them to the last digit.)
            belt.members.extend((0..n as usize).map(|k| (shape, At::Material { u: off + k as f64 * (whole / n), chord })));
            continue;
        }
        if !num.still(said.shift) {
            return None;
        }
        // An open chain is whole links and pins, those on it from its first pin to its last.
        if said.section.is_none() {
            let (from, to) = (((-off - shift) / every - 1e-6).ceil() as i64, ((whole - off - shift) / every + 1e-6).floor() as i64);
            belt.members.extend((from..=to).map(|k| (shape, At::Material { u: off + k as f64 * every, chord })));
            continue;
        }
        // An open belt is cut flat at its ends, through whatever stands there.
        let from = ((-hi[0] - off - shift) / every).ceil() as i64;
        let to = ((whole - lo[0] - off - shift) / every).floor() as i64;
        for k in from..=to {
            let u = off + k as f64 * every;
            let s = u + shift;
            let x = var(g, Var::X);
            let mut cut = r.shape;
            if s + lo[0] < 0.0 {
                let c = g.constant(-s);
                let c = g.sub(c, x);
                cut = g.max(cut, c);
            }
            if s + hi[0] > whole {
                let c = g.constant(whole - s);
                let c = g.sub(x, c);
                cut = g.max(cut, c);
            }
            let mut which = shape;
            if cut != r.shape {
                which = belt.shapes.len();
                belt.shapes.push(cut);
            }
            belt.members.push((which, At::Material { u, chord }));
        }
    }
    // What is the same all along.
    let mut alike: HashMap<[u64; 5], usize> = HashMap::new();
    let last = segs.len() - 1;
    for (i, seg) in segs.iter().enumerate() {
        let Some(section) = said.section else { break };
        let size = match &path.pieces[i] {
            PathPiece::Line { .. } => num.range(path.lengths[i]),
            PathPiece::Arc { sweep, .. } => {
                let (a, b) = num.range(*sweep);
                (a.abs().min(b.abs()), a.abs().max(b.abs()))
            }
        };
        // Alike pieces, each the least it ever is, that lap to cover the most (between the moments asked too).
        let least = if matches!(seg, Seg::Line) { 0.5 } else { 0.05 };
        let (size, n) = if size.1 - size.0 <= 1e-9 * size.1 { (size.1, 1) } else { (size.0.max(least), (1.02 * size.1 / size.0.max(least)).ceil() as usize + 1) };
        // (Two wraps alike but for rounding are one shape.)
        let size = (size * 1e9).round() * 1e-9;
        if n > MOST {
            return None;
        }
        let (before, after) = (if i == 0 && !path.closed { 0.0 } else { LAP }, if i == last && !path.closed { 0.0 } else { LAP });
        let (r, way) = if let Seg::Arc { r, way, .. } = *seg { (r, way) } else { (0.0, 0.0) };
        let shape = *alike.entry([size, before, after, r, way].map(f64::to_bits)).or_insert_with(|| {
            let (x, y) = (var(g, Var::X), var(g, Var::Y));
            let half_plane = |g: &mut Graph, kx: f64, ky: f64, k0: f64| {
                let (kx, ky, k0) = (g.constant(kx), g.constant(ky), g.constant(k0));
                let (px, py) = (g.mul(kx, x), g.mul(ky, y));
                let s = g.add(px, py);
                g.sub(s, k0)
            };
            let made = match *seg {
                Seg::Line => {
                    let (a, b) = (half_plane(g, -1.0, 0.0, before), half_plane(g, 1.0, 0.0, size + after));
                    let ends = g.max(a, b);
                    g.max(section, ends)
                }
                Seg::Arc { r, way, .. } => {
                    let (xx, yy) = (g.mul(x, x), g.mul(y, y));
                    let rr = g.add(xx, yy);
                    let rr = g.un(UnOp::Sqrt, rr);
                    let (r_n, way_n) = (g.constant(r), g.constant(way));
                    let in_by = g.sub(r_n, rr);
                    let left = g.bin(BinOp::Mul, way_n, in_by);
                    let ring = g.subst(section, &[(Var::Y, left)]);
                    let (a, b) = (-before / r, size + after / r);
                    if b - a >= std::f64::consts::TAU {
                        ring
                    } else {
                        let (from, to) = (half_plane(g, a.sin(), -way * a.cos(), 0.0), half_plane(g, -b.sin(), way * b.cos(), 0.0));
                        let ends = if b - a <= std::f64::consts::PI { g.max(from, to) } else { g.min(from, to) };
                        g.max(ring, ends)
                    }
                }
            };
            belt.shapes.push(made);
            belt.shapes.len() - 1
        });
        belt.members.extend((0..n).map(|k| (shape, At::Cover { seg: i, k, n, size })));
    }
    if belt.members.is_empty() || belt.members.len() > MOST {
        return None;
    }
    // The path's own frames.
    far += 1.0;
    let zero = g.constant(0.0);
    for (i, p) in path.pieces.iter().enumerate() {
        let (x, o, reach) = match p {
            PathPiece::Line { a, b } => {
                let along: [NodeId; 3] = std::array::from_fn(|k| {
                    let d = g.sub(b[k], a[k]);
                    g.bin(BinOp::Div, d, path.lengths[i])
                });
                (along, *a, ([0.0, -far, -far], [num.range(path.lengths[i]).1, far, far]))
            }
            PathPiece::Arc { c, f, .. } => {
                let r = if let Seg::Arc { r, .. } = segs[i] { r + far } else { far };
                (*f, *c, ([-r, -r, -far], [r, r, far]))
            }
        };
        let y = cross(g, path.up, x);
        belt.frames.push(Frame { at: placed(g, at, [x, y, path.up], o), reach });
    }
    let point = |g: &mut Graph, o: [NodeId; 3], at: &Xf| {
        let one = g.constant(1.0);
        Frame { at: placed(g, at, [[one, zero, zero], [zero, one, zero], [zero, zero, one]], o), reach: ([0.0; 3], [0.0; 3]) }
    };
    if !path.closed {
        let PathPiece::Line { b, .. } = path.pieces[last] else { return None };
        belt.frames.push(point(g, b, at));
    }
    let one = g.constant(1.0);
    let still_at = Xf { r: [[one, zero, zero], [zero, one, zero], [zero, zero, one]], t: [zero; 3] };
    belt.frames.push(point(g, [said.shift, zero, zero], &still_at));
    Some(belt)
}

fn each_node(p: &mut RigidPieces, f: &mut impl FnMut(&mut NodeId)) {
    for piece in &mut p.path.pieces {
        match piece {
            PathPiece::Line { a, b } => a.iter_mut().chain(b).for_each(&mut *f),
            PathPiece::Arc { c, u, r, f: from, sweep, rho } => c.iter_mut().chain(u).chain([r]).chain(from).chain([sweep, rho]).for_each(&mut *f),
        }
    }
    p.path.up.iter_mut().chain(&mut p.path.lengths).chain(&mut p.pitches).for_each(&mut *f);
    p.repeats.iter_mut().flat_map(|r| [&mut r.shape, &mut r.every, &mut r.off]).for_each(&mut *f);
    [&mut p.pitch, &mut p.shift].into_iter().chain(&mut p.section).for_each(f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink::eval::eval_point;

    const PARTS: &str = "(import \"std\")\n(t-span 0 2s)\n(def s (* 6 (/ t 1s)))\n\
        (fn wheel (n) (subtract (extrude-z (gt-pulley-teeth-2d n 2 0) -3.5 3.5) (cylinder-z 2.5 10)))\n\
        (body p20 (shape (wheel 20)))\n(body p24 (shape (wheel 24)))\n(body p60 (shape (wheel 60)))\n(body slab (shape (box 16 16 7)))\n\
        (body drum (shape (subtract (cylinder-z 8 7) (cylinder-z 2.5 10))))\n\
        (body cog16 (shape (extrude-z (roller-sprocket-2d ANSI-25 16) -1.3 1.3)))\n(body cog32 (shape (extrude-z (roller-sprocket-2d ANSI-25 32) -1.3 1.3)))\n";

    /// The one drive of `asm`, drawn in pieces and as its own body, asked at points all about the pieces.
    fn agrees(asm: &str, bodies: usize, reach: f64) {
        let src = format!("{PARTS}(assembly root {asm})\n");
        let mut doc = Doc::load_str_in(ink::registry(), &src, "belt.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        let mut items = doc.items("root").unwrap();
        let whole = items.iter().find(|i| i.label == "root/belt").unwrap().clone();
        let mut products = vec![None; items.len()];
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let times: Vec<f64> = (0..=64).map(|k| k as f64 / 32.0).collect();
        let made = expand(&mut doc, &mut items, &mut products, None, &ctx, &times, false);
        let [train] = &made.trains.trains[..] else { panic!("{} trains: {asm}", made.trains.trains.len()) };
        let shapes: HashMap<NodeId, Tape> = train.members.iter().map(|&(i, _)| (items[i].shape, Tape::new(&doc.g, items[i].shape))).collect();
        assert!(shapes.len() <= bodies, "{} bodies fitted for {} pieces", shapes.len(), train.members.len());
        // One of them stands for the belt.
        let first = train.members[0].0;
        assert!(made.of.iter().enumerate().all(|(i, of)| *of == (items[i].label == "root/belt").then_some(first)));
        assert!(train.members.iter().all(|&(i, _)| items[i].label == "root/belt" && whole_name(&items[i].instance.as_ref().unwrap().0) == "root/belt"));
        let body = Tape::new(&doc.g, whole.shape);
        let at = whole.instance.as_ref().unwrap().1;
        let entries = |x: &Xf| -> Vec<NodeId> { (0..12).map(|k| if k % 4 < 3 { x.r[k / 4][k % 4] } else { x.t[k / 4] }).collect() };
        let mut seed = 7u64;
        let mut random = move |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            lo + (hi - lo) * (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        let (mut solid, mut wrong) = (0, Vec::new());
        for t in [0.0, 0.37, 1.113, 2.0] {
            let ctx = Ctx { t, ..ctx.clone() };
            let number = |n: NodeId| eval_point(&Tape::new(&doc.g, n), &ctx, [0.0; 3]);
            let xf = |x: &Xf| -> [f32; 12] { entries(x).iter().map(|&n| number(n) as f32).collect::<Vec<_>>().try_into().unwrap() };
            let frames: Vec<[f32; 12]> = made.frames.iter().map(|f| xf(&f.at)).collect();
            let place = xf(&at).map(f64::from);
            let path = train.path(&frames);
            let placed: Vec<([f64; 12], &Tape)> = train.members.iter().map(|(i, at)| (path.place(at), &shapes[&items[*i].shape])).collect();
            let within = |x: &[f64; 12], p: V| -> V {
                let d: V = std::array::from_fn(|k| p[k] - x[k * 4 + 3]);
                std::array::from_fn(|c| (0..3).map(|r| x[r * 4 + c] * d[r]).sum())
            };
            for _ in 0..1500 {
                // Somewhere along it, past its ends too, and a little further from it than it is thick.
                let x = path.place(&At::Material { u: random(-1.0, path.before.last().unwrap() + 1.0), chord: None });
                let l: V = [0.0, random(-reach, reach), random(-1.2 * reach.max(2.7), 1.2 * reach.max(2.7))];
                let p: V = std::array::from_fn(|r| x[r * 4 + 3] + (0..3).map(|c| x[r * 4 + c] * l[c]).sum::<f64>());
                let f = eval_point(&body, &ctx, within(&place, p));
                let pieces = placed.iter().map(|(y, tape)| eval_point(tape, &ctx, within(y, p))).fold(f64::INFINITY, f64::min);
                solid += usize::from(f < 0.0);
                // (To the f32s a picture is drawn in.)
                if (f < -1e-3 && pieces > 0.0) || (f > 1e-3 && pieces < 0.0) {
                    wrong.push((t, p, f, pieces));
                }
            }
        }
        assert!((1000..5000).contains(&solid), "{solid} points in the belt: {asm}");
        assert!(wrong.is_empty(), "{} of 6000 points, {solid} solid, differ: {:?}\n{asm}", wrong.len(), &wrong[..wrong.len().min(6)]);
    }

    #[test]
    fn a_belts_and_a_chains_pieces_are_the_solid_its_body_is() {
        // A loop with an idler on its back, circulating past its own start; tilted, so its frame is not the world's.
        agrees(
            "(instance a p24 (at) (turn z (* (/ 180 pi) (/ s (sync-pitch-r 2 24))))) (instance b p60 (at (move 47 0 0))) (instance i drum (at (move 17 12.472988 0)))\n\
             (drive belt (timing-belt gt2-2mm 6) (pulley a 24) (pulley b 60) (idler i 8) (teeth 92) (advance s))",
            1 + 6,
            1.6,
        );
        // The same a tooth too long, which its body takes up along its runs.
        agrees(
            "(instance a p24 (at)) (instance b p60 (at (move 47 0 0))) (instance i drum (at (move 17 12.472988 0)))\n\
             (drive belt (timing-belt gt2-2mm 6) (pulley a 24) (pulley b 60) (idler i 8) (teeth 93) (advance s))",
            1 + 6,
            1.6,
        );
        // Cut open, both ends held by a carriage that runs along it, its teeth out: two runs that change length as it goes,
        // and a tooth cut through where the belt is.
        agrees(
            "(instance car slab (at (move 40 20 0)) (slide x (* 3 s))) (instance m drum (at)) (instance n drum (at (move 100 0 0)))\n\
             (drive belt (timing-belt gt2-2mm 6) (clamp car (vec -5 -11.624 0)) (idler m 8) (idler n 8) (clamp car (vec 5 -11.624 0)) (length 242.6) (fit 1) (phase 0.7))",
            // A tooth, one cut at each end, three runs and two wraps alike.
            1 + 2 + 3 + 1,
            1.6,
        );
        // A chain: its two kinds of link and its joints.
        agrees(
            "(instance a cog16 (at)) (instance b cog32 (at (move (roller-chain-center-distance ANSI-25 16 32 54) 0 0)))\n\
             (drive belt (chain ANSI-25) (sprocket a 16) (sprocket b 32) (links 54) (advance s))",
            3,
            4.5,
        );
        // One cut and held at both ends by a carriage on its run: whole links at its ends. And a loop held by one.
        for (clamps, links) in [(("(clamp car (vec -12.7 -14 0))", "(clamp car (vec 12.7 -14 0))"), 72), (("", "(clamp car (vec 0 -14 0))"), 76)] {
            agrees(
                &format!(
                    "(instance a cog16 (at)) (instance b cog16 (at (move 190.5 0 0))) (instance car slab (at (move 63.5 (+ 14 (roller-chain-r 6.35 16)) 0)) (slide x (* 5 s)))\n\
                     (drive belt (chain ANSI-25) {} (sprocket a 16) (sprocket b 16) {} (links {links}))",
                    clamps.0, clamps.1
                ),
                3,
                4.5,
            );
        }
    }

    #[test]
    fn a_belt_that_stands_still_is_drawn_as_its_body() {
        let src = format!(
            "{PARTS}(assembly root (instance a p24 (at)) (instance b p60 (at (move 47 0 0))) (instance i drum (at (move 17 12.472988 0)))\n\
             (drive belt (timing-belt gt2-2mm 6) (pulley a 24) (pulley b 60) (idler i 8) (teeth 92)))\n"
        );
        let mut doc = Doc::load_str_in(ink::registry(), &src, "belt.ink", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        let mut items = doc.items("root").unwrap();
        let (n, mut products) = (items.len(), vec![None; items.len()]);
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let made = expand(&mut doc, &mut items, &mut products, None, &ctx, &[0.0, 1.0, 2.0], false);
        assert!(items.len() == n && made.trains.trains.is_empty());
    }
}
