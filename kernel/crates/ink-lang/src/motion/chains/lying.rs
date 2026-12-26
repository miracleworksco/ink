//! What lies in a cable chain, against its links and what lies beside it.
//!
//! No frame sees a wire and the links round it at rest: each link rolls in and out of the bend, and the wire bends in it as
//! it does. But seen from a link all of that is little. The wire's line goes through it nearly straight, and over the whole
//! motion the line keeps to a thin band of the plane it bends in. The band is found here from the links as they are placed
//! and the wire's own line, over pieces of the motion and not at moments of it, and the wire's jacket is within a wire's
//! radius of that band: a shape that stands still to the link. Links of one kind are asked of in one.
//!
//! Two wires beside each other keep to one line, each its own way off it. How far off that line a point is changes by no
//! more than the point moves, so two wires are nowhere nearer than their places in the chain are.
use super::*;
use crate::Value;
use ink_core::eval::eval_interval_by_rates;
use ink_core::graph::Graph;

const LIES: &str = "asked of where the wire is in a link, as it sees it, at any moment of the whole motion";

/// How far apart the band is found, along a link, mm.
const STEP: f64 = 0.75;
/// How much more than it is at the moments looked at the band is taken to be, mm.
const MORE: f64 = 0.01;

/// A piece of a line: straight, or round a centre from `f` on, about `u`.
#[derive(Clone, Copy)]
pub(crate) enum Piece {
    Straight([u32; 3], [u32; 3]),
    Round { c: [u32; 3], u: [u32; 3], r: u32, f: [u32; 3], sweep: u32 },
}

/// The pieces of a path of std's, all straight or round.
pub(crate) fn pieces_of(path: &Value) -> Option<Vec<Piece>> {
    fn list(v: &Value) -> Option<&[Value]> {
        if let Value::Vec(v) = v { Some(v) } else { None }
    }
    fn number(v: &Value) -> Option<u32> {
        if let Value::Field(f, _) = v { Some(*f) } else { None }
    }
    fn point(v: &Value) -> Option<[u32; 3]> {
        match v {
            Value::Point(p) => Some(*p),
            v => list(v)?.iter().map(number).collect::<Option<Vec<_>>>()?.try_into().ok(),
        }
    }
    let piece = |p: &Value| match list(p)? {
        [_, _, a, b] => Some(Piece::Straight(point(a)?, point(b)?)),
        [_, _, c, u, r, f, sweep, _] => Some(Piece::Round { c: point(c)?, u: point(u)?, r: number(r)?, f: point(f)?, sweep: number(sweep)? }),
        _ => None,
    };
    list(list(path)?.first()?)?.iter().map(piece).collect()
}

/// What of a chain a side of a claim is.
#[derive(Clone)]
pub(super) enum Of {
    Wire { chain: String, at: [f64; 2], radius: f64, line: Vec<Piece> },
    Link { chain: String, kind: usize },
}

/// The two sides of a claim, where one is wires in a cable chain and the other its links, other wires in it, or both.
pub(super) fn sides(v: &mut ModelView, a: u32, b: u32) -> Option<[Vec<Of>; 2]> {
    let chain = match [a, b].iter().find_map(|&n| wire(&v.doc, n))? {
        Of::Wire { chain, .. } | Of::Link { chain, .. } => chain,
    };
    // (By their places and not by what they are called: one that lies where its body was drawn is that body too.)
    let kinds = chain_at(&v.doc, &chain)?.shapes.len();
    let items = v.doc.items(&chain).ok()?;
    let links: std::collections::HashMap<u32, usize> = items.iter().enumerate().map(|(k, item)| (v.doc.placed_field(item), k % kinds)).collect();
    let sides = [side(&v.doc, a, &chain, &links)?, side(&v.doc, b, &chain, &links)?];
    let wires = sides.iter().any(|s| s.iter().all(|o| matches!(o, Of::Wire { .. })));
    wires.then_some(sides)
}

fn side(doc: &crate::Doc, f: u32, chain: &str, links: &std::collections::HashMap<u32, usize>) -> Option<Vec<Of>> {
    let (mut out, mut stack): (Vec<Of>, _) = (Vec::new(), vec![f]);
    while let Some(n) = stack.pop() {
        if let Some(&kind) = links.get(&n) {
            // (Links of one kind are one.)
            if !out.iter().any(|o| matches!(o, Of::Link { kind: k, .. } if *k == kind)) {
                out.push(Of::Link { chain: chain.into(), kind });
            }
            continue;
        }
        if let Some(of) = wire(doc, n) {
            out.push(of);
            continue;
        }
        match doc.g.nodes[n as usize] {
            Node::Bin(BinOp::Min, a, b) => stack.extend([a, b]),
            Node::Tag(_, a) => stack.push(a),
            _ => return None,
        }
    }
    out.iter().all(|o| matches!(o, Of::Wire { chain: c, .. } | Of::Link { chain: c, .. } if c == chain)).then_some(out)
}

/// The wire in a chain that this is, where it lies.
fn wire(doc: &crate::Doc, n: u32) -> Option<Of> {
    let (above, name) = doc.placed_labels.get(&n)?.rsplit_once('/')?;
    let (under, wiring) = above.rsplit_once('/')?;
    let wiring = assembly_at(doc, under)?.wirings.iter().find(|w| w.name == wiring)?;
    let (wire, s) = wiring.wires.iter().flat_map(|w| w.stretches.iter().map(move |s| (w, s))).find(|(_, s)| s.body == name)?;
    let (chain, at) = s.chain.as_ref()?;
    Some(Of::Wire { chain: format!("{under}/{chain}"), at: *at, radius: wire.make.radius, line: pieces_of(s.line.as_ref()?)? })
}

/// Whether the wires of one side keep off the links and wires of the other. Only a yes is the claim's.
pub(super) fn clear(v: &mut ModelView, claim: &Claim, a: &[Of], b: &[Of], span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let gap = if let Claim::Clearance(_, _, gap) = *claim { gap } else { 0.0 };
    let mut held: Option<Check> = None;
    let mut all = Vec::new();
    for (a, b) in a.iter().flat_map(|a| b.iter().map(move |b| (a, b))) {
        let sides = match (a, b) {
            (Of::Wire { chain, line, radius, .. }, Of::Link { kind, .. }) | (Of::Link { kind, .. }, Of::Wire { chain, line, radius, .. }) => {
                let Some(sides) = in_link(v, chain, line, *radius, *kind, gap, span) else { return Ok(None) };
                sides
            }
            (Of::Wire { chain, at, radius, .. }, Of::Wire { at: other, radius: thick, .. }) => {
                // Off a bend tighter than its place is deep, no line keeps its distance.
                let deep = at[1].max(other[1]);
                if chain_at(&v.doc, chain).is_none_or(|c| c.tightest < deep + 1.0) {
                    return Ok(None);
                }
                [(*at, *radius), (*other, *thick)].map(|([across, high], r)| {
                    let g = &mut v.doc.g;
                    let off = [(Var::X, 0.0), (Var::Y, high), (Var::Z, across)].map(|(axis, at)| {
                        let (axis, at) = (g.var(axis), g.constant(at));
                        let d = g.sub(axis, at);
                        g.un(UnOp::Square, d)
                    });
                    let sum = g.add(off[0], off[1]);
                    let sum = g.add(sum, off[2]);
                    let (far, r) = (g.un(UnOp::Sqrt, sum), g.constant(r));
                    g.sub(far, r)
                })
            }
            (Of::Link { .. }, Of::Link { .. }) => return Ok(None),
        };
        all.push(sides);
    }
    for [p, q] in all {
        let asked = if gap > 0.0 { Claim::Clearance(p, q, gap) } else { Claim::Disjoint(p, q) };
        let c = claims::check(v, asked, None, ClaimOptions { beside: false, ..opts })?;
        if !holds_throughout(&c) {
            return Ok(None);
        }
        // The yes that is least sure is the whole's.
        if held.as_ref().is_none_or(|h| c.accuracy > h.accuracy) {
            held = Some(c);
        }
    }
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Ok(held.map(|c| Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), note: Some(LIES), ..c }))
}

/// A link of this kind, about its middle, and what the wire is in at any moment, as links of that kind see it.
fn in_link(v: &mut ModelView, path: &str, line: &[Piece], radius: f64, kind: usize, gap: f64, span: (f64, f64)) -> Option<[u32; 2]> {
    let chain = chain_at(&v.doc, path)?;
    let (link, middle) = (chain.shapes[kind], chain.middles[kind]);
    let at: Vec<Xf> = assembly_at(&v.doc, path)?.instances.iter().skip(kind).step_by(chain.shapes.len()).map(|i| i.at).collect();
    let at: Vec<Xf> = at.iter().map(|at| v.doc.compose(&middle, at)).collect();
    let seen: Vec<Seen> = at.iter().map(|at| Seen::of(v, line, at)).collect();
    let (lo, hi, _) = v.bounds_checked(link).ok()??;
    let near = radius + gap + 0.1;
    let mut reads: Vec<u32> = seen.iter().flat_map(|s| s.nodes.iter().copied()).collect();
    reads.extend([span.0, span.1, lo[0] - near, hi[0] + near, hi[1] + near].map(|n| v.doc.g.constant(n)));
    let band = v.per_body("wire-in-link", reads[0], &reads[1..], None, |v| Band::found(v, &seen, [lo[0] - near, hi[0] + near], hi[1] + near, span));
    let (across, faces) = band.as_ref().as_ref()?;
    let all = faces.iter().map(|f| round(&mut v.doc.g, f, *across, radius)).collect::<Vec<_>>();
    Some([link, all.into_iter().reduce(|a, b| v.doc.g.min(a, b))?])
}

/// All within `r` of a face `across` the link: from one of its sides to the other, and round each of its edges.
fn round(g: &mut Graph, face: &[[f64; 2]; 4], across: f64, r: f64) -> u32 {
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let less = |g: &mut Graph, a: u32, k: f64| {
        let k = g.constant(k);
        g.sub(a, k)
    };
    let times = |g: &mut Graph, a: u32, k: f64| {
        let k = g.constant(k);
        g.mul(a, k)
    };
    let side = less(g, z, across);
    let square = g.un(UnOp::Square, side);
    let off = g.un(UnOp::Abs, side);
    let mut within = less(g, off, r);
    let mut all = Vec::new();
    for (k, p) in face.iter().enumerate() {
        let q = face[(k + 1) % 4];
        let d = [q[0] - p[0], q[1] - p[1]];
        let long = d[0].hypot(d[1]);
        let from = [less(g, x, p[0]), less(g, y, p[1])];
        if long > 0.0 {
            // (Its corners go round to the left: what is right of an edge is out of it.)
            let [a, b] = [times(g, from[0], d[1] / long), times(g, from[1], d[0] / long)];
            let out = g.sub(a, b);
            within = g.max(within, out);
        }
        let [a, b] = [0, 1].map(|i| times(g, from[i], if long > 0.0 { d[i] / (long * long) } else { 0.0 }));
        let along = g.add(a, b);
        let [zero, one] = [0.0, 1.0].map(|n| g.constant(n));
        let along = g.max(along, zero);
        let along = g.min(along, one);
        let mut far = square;
        for i in 0..2 {
            let to = times(g, along, d[i]);
            let off = g.sub(from[i], to);
            let off = g.un(UnOp::Square, off);
            far = g.add(far, off);
        }
        let far = g.un(UnOp::Sqrt, far);
        all.push(less(g, far, r));
    }
    all.into_iter().fold(within, |a, b| g.min(a, b))
}

/// A wire's line as one link sees it, as numbers of t: how far across the link it is, and of each piece what follows.
/// Straight, its two ends, x along the link and y toward the inside of its bend, and which way it goes, x and y. Round, its
/// centre and radius, and which way it goes at its two ends, x of each.
struct Seen {
    nodes: Vec<u32>,
    tape: Tape,
    round: Vec<bool>,
}

impl Seen {
    fn of(v: &mut ModelView, line: &[Piece], link: &Xf) -> Seen {
        let doc = &mut v.doc;
        let axis = |k: usize| [0, 1, 2].map(|i| link.r[i][k]);
        let [x, y, z] = [0, 1, 2].map(axis);
        fn dot(g: &mut Graph, a: [u32; 3], b: [u32; 3]) -> u32 {
            let [p, q, r] = [0, 1, 2].map(|i| g.mul(a[i], b[i]));
            let sum = g.add(p, q);
            g.add(sum, r)
        }
        let less = |g: &mut Graph, a: [u32; 3], b: [u32; 3]| [0, 1, 2].map(|i| g.sub(a[i], b[i]));
        let first = match line[0] {
            Piece::Straight(a, _) => a,
            Piece::Round { c, .. } => c,
        };
        let g = &mut doc.g;
        let from = less(g, first, link.t);
        let mut nodes = vec![dot(g, from, z)];
        for p in line {
            match *p {
                Piece::Straight(a, b) => {
                    let way = less(g, b, a);
                    let long = dot(g, way, way);
                    let long = g.un(UnOp::Sqrt, long);
                    let way = way.map(|w| g.bin(BinOp::Div, w, long));
                    let [a, b] = [a, b].map(|p| less(g, p, link.t));
                    nodes.extend([dot(g, a, x), dot(g, a, y), dot(g, b, x), dot(g, b, y), dot(g, way, x), dot(g, way, y)]);
                }
                Piece::Round { c, u, r, f, sweep } => {
                    // The way it goes: square to what points out, round the axis.
                    let turned = |g: &mut Graph, a: [u32; 3], b: [u32; 3]| {
                        [0, 1, 2].map(|i| {
                            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                            let (p, q) = (g.mul(a[j], b[k]), g.mul(a[k], b[j]));
                            g.sub(p, q)
                        })
                    };
                    let way = turned(g, u, f);
                    let (cos, sin) = (g.un(UnOp::Cos, sweep), g.un(UnOp::Sin, sweep));
                    let last = [0, 1, 2].map(|i| {
                        let (p, q) = (g.mul(cos, way[i]), g.mul(sin, f[i]));
                        g.sub(p, q)
                    });
                    let c = less(g, c, link.t);
                    let [s, e] = [way, last].map(|w| dot(g, w, x));
                    // Where it starts and ends along the link: a radius from the centre, square to the way it goes.
                    let out = [0, 1, 2].map(|i| {
                        let (p, q) = (g.mul(cos, f[i]), g.mul(sin, way[i]));
                        g.add(p, q)
                    });
                    let (cx, cy) = (dot(g, c, x), dot(g, c, y));
                    let [from, to] = [f, out].map(|o| {
                        let o = dot(g, o, x);
                        let o = g.mul(r, o);
                        g.add(cx, o)
                    });
                    nodes.extend([cx, cy, r, s, e, from, to]);
                }
            }
        }
        let tape = Tape::from_roots(&doc.g, &nodes);
        Seen { nodes, tape, round: line.iter().map(|p| matches!(p, Piece::Round { .. })).collect() }
    }

    /// What of the band this is in a piece of the motion: of each of its cells the least and the most at its two sides. None
    /// where the wire may come back over the link, below `top`.
    fn over(&self, v: &ModelView, xs: &[f64], top: f64, (a, b): (f64, f64)) -> Option<(I, Vec<Option<Cell>>)> {
        let ctx = Ctx { t: 0.5 * (a + b), t_span: (a < b).then_some((a, b)), ..v.ctx.clone() };
        let got = eval_interval_by_rates(&self.tape, &ctx, [I::point(0.0); 3]);
        let mut got = self.tape.output_ids().into_iter().map(|k| got[k]);
        let mut next = || got.next().expect("a number for each");
        let across = next();
        // Its pieces that run along the link: from where to where, and how high they are there.
        let mut along: Vec<([I; 2], Run)> = Vec::new();
        let ends = self.round.len() - 1;
        let reach = I { lo: xs[0], hi: xs[xs.len() - 1] };
        let apart = |a: I, b: I| a.hi < b.lo || b.hi < a.lo;
        for (k, round) in self.round.iter().enumerate() {
            if *round {
                let [cx, cy, r, s, e, from, to] = std::array::from_fn(|_| next());
                if ![cx, cy, r, s, e, from, to].iter().all(|n| n.is_finite()) || r.lo <= 0.0 {
                    return None;
                }
                if interval::sub_o(cy, r).lo > top {
                    continue;
                }
                let sides = [interval::sub_o(cx, r), interval::add_o(cx, r)];
                // Past square to the link it is over its centre.
                if (s.lo <= 0.0 || e.lo <= 0.0) && !apart(interval::hull(sides[0], sides[1]), reach) && cy.lo < top {
                    return None;
                }
                if s.hi > 0.0 || e.hi > 0.0 {
                    let from = if s.lo > 0.0 { from } else { I { lo: sides[0].lo, hi: from.hi.min(sides[0].hi).max(sides[0].lo) } };
                    let to = if e.lo > 0.0 { to } else { I { lo: to.lo.max(sides[1].lo).min(sides[1].hi), hi: sides[1].hi } };
                    along.push(([from, to], Run::Round { x: cx, y: cy, r }));
                }
            } else {
                let [ax, ay, bx, by, dx, dy] = std::array::from_fn(|_| next());
                if ![ax, ay, bx, by, dx, dy].iter().all(|n| n.is_finite()) {
                    return None;
                }
                if dx.lo <= 1e-3 {
                    if !apart(interval::hull(ax, bx), reach) && ay.lo.min(by.lo) < top {
                        return None;
                    }
                    continue;
                }
                // Past its ends it is taken to go straight on.
                let from = if k == 0 { I::point(f64::MIN) } else { ax };
                let to = if k == ends { I::point(f64::MAX) } else { bx };
                along.push(([from, to], Run::Straight { x: ax, y: ay, up: interval::div_o(dy, dx) }));
            }
        }
        if along.is_empty() {
            return Some((across, vec![None; xs.len() - 1]));
        }
        let left = along.iter().map(|a| a.0[0]).reduce(|a, b| I { lo: a.lo.min(b.lo), hi: a.hi.min(b.hi) })?;
        let right = along.iter().map(|a| a.0[1]).reduce(|a, b| I { lo: a.lo.max(b.lo), hi: a.hi.max(b.hi) })?;
        let high = |x: I| {
            let there = along.iter().filter(|([from, to], _)| from.lo <= x.hi && x.lo <= to.hi);
            there.map(|(_, run)| run.high(x)).reduce(interval::hull)
        };
        let sides: Vec<Option<I>> = xs.iter().map(|&x| high(I::point(x))).collect();
        let cell = |j: usize| {
            let x = I { lo: xs[j], hi: xs[j + 1] };
            if x.hi < left.lo || right.hi < x.lo {
                return None;
            }
            let sag = along.iter().filter(|([from, to], _)| from.lo <= x.hi && x.lo <= to.hi).map(|(_, r)| r.sag(x)).fold(0.0, f64::max);
            let whole = left.hi <= x.lo && x.hi <= right.lo && sag.is_finite();
            match (sides[j], sides[j + 1]) {
                // It bends one way: between two sides it is under the straight from one to the other, and that little.
                (Some(a), Some(b)) if whole => Some([a.lo - sag, b.lo - sag, a.hi, b.hi]),
                _ => high(x).map(|y| [y.lo, y.lo, top, top]),
            }
        };
        let cells = (0..xs.len() - 1).map(|j| cell(j).filter(|c| c[0].min(c[1]) < top).map(|c| if c[2].max(c[3]) > top { [c[0], c[1], top, top] } else { c }));
        Some((across, cells.collect()))
    }
}

/// The least at its left and right side, and the most.
type Cell = [f64; 4];

/// A piece of a line along a link.
enum Run {
    Straight { x: I, y: I, up: I },
    Round { x: I, y: I, r: I },
}

impl Run {
    fn high(&self, at: I) -> I {
        match *self {
            Run::Straight { x, y, up } => interval::add_o(y, interval::mul_o(up, interval::sub_o(at, x))),
            Run::Round { x, y, r } => {
                let off = interval::sub_o(at, x);
                let sq = |a: I| interval::un(UnOp::Square, a);
                let under = interval::sub_o(sq(r), sq(off));
                interval::sub_o(y, interval::un(UnOp::Sqrt, I { lo: under.lo.max(0.0), hi: under.hi.max(0.0) }))
            }
        }
    }

    /// How far under the straight from one of its points to another it is between them, at most.
    fn sag(&self, at: I) -> f64 {
        match *self {
            Run::Straight { .. } => 0.0,
            Run::Round { x, r, .. } => {
                let off = interval::mag(interval::sub_o(at, x));
                let under = r.lo * r.lo - off * off;
                if under <= 0.0 { f64::INFINITY } else { (at.hi - at.lo).powi(2) / 8.0 * r.hi * r.hi / under.powf(1.5) + 1e-9 }
            }
        }
    }
}

/// Where the line is, in every link that sees it, at every moment: across the links, and faces, each its corners round to the left.
struct Band;

impl Band {
    #[allow(clippy::type_complexity)]
    fn found(v: &mut ModelView, seen: &[Seen], [from, to]: [f64; 2], top: f64, span: (f64, f64)) -> Option<(f64, Vec<[[f64; 2]; 4]>)> {
        let n = ((to - from) / STEP).ceil().max(1.0) as usize;
        let xs: Vec<f64> = (0..=n).map(|k| from + (to - from) * k as f64 / n as f64).collect();
        let mut cells: Vec<Option<Cell>> = vec![None; n];
        let mut across: Option<I> = None;
        let mut take = |got: (I, Vec<Option<Cell>>), more: f64, cells: &mut Vec<Option<Cell>>| {
            across = Some(across.map_or(got.0, |a| interval::hull(a, got.0)));
            for (c, g) in cells.iter_mut().zip(got.1) {
                let Some([a, b, p, q]) = g else { continue };
                let g = [a - more, b - more, p + more, q + more];
                *c = Some(c.map_or(g, |c| [c[0].min(g[0]), c[1].min(g[1]), c[2].max(g[2]), c[3].max(g[3])]));
            }
        };
        // What it is in at some moments, and a little more, is most of what it is ever in.
        for s in seen {
            for k in 0..=LOOKS {
                let t = span.0 + (span.1 - span.0) * k as f64 / LOOKS as f64;
                take(s.over(v, &xs, top, (t, t))?, MORE, &mut cells);
            }
        }
        for s in seen {
            let mut pieces = vec![(span, 0)];
            while let Some(((a, b), halves)) = pieces.pop() {
                if ink_kernel::stop::reached() {
                    return None;
                }
                let got = s.over(v, &xs, top, (a, b));
                let within = |g: &Option<Cell>, c: &Option<Cell>| match (g, c) {
                    (None, _) => true,
                    (Some(g), Some(c)) => c[0] <= g[0] && c[1] <= g[1] && g[2] <= c[2] && g[3] <= c[3],
                    (Some(_), None) => false,
                };
                let inside = got.as_ref().is_some_and(|g| g.1.iter().zip(&cells).all(|(g, c)| within(g, c)));
                if !inside && halves < HALVES && a < b {
                    let mid = 0.5 * (a + b);
                    pieces.extend([((mid, b), halves + 1), ((a, mid), halves + 1)]);
                    continue;
                }
                take(got?, 0.0, &mut cells);
            }
        }
        // Every link sees it at one place across: they and it keep to one plane.
        let across = across.filter(|a| a.hi - a.lo < 1e-6)?.mid();
        let face = |(k, c): (usize, &Option<Cell>)| c.map(|[a, b, p, q]| [[xs[k], a], [xs[k + 1], b], [xs[k + 1], q], [xs[k], p]]);
        let faces = cells.iter().enumerate().filter_map(face).collect();
        Some((across, faces))
    }
}
