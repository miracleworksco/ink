//! What a cable chain's links stay within. Each rolls its own way, so no frame sees them at rest, and what is asked of them
//! turns with every one. Seen from a clamp the whole chain keeps to its two runs and the bend between them: found here over
//! pieces of the motion, for its links as they are drawn, and asked of in their place.
use super::*;
use ink_core::eval::eval_interval_scope;
use ink_core::interval::I;
use ink_core::v3;
use std::collections::BTreeMap;

mod lying;
mod support;
pub(crate) use lying::{Piece, pieces_of};
pub(super) use support::supported;

/// From and to, along the way the chain leaves a clamp, toward its other run, and along its pins.
type Box3 = [[f64; 2]; 3];

/// Halves of the motion's pieces at most: a millionth of it.
const HALVES: u32 = 20;
/// How near a link's place is known at a moment before its piece is cut no more, mm.
const FINE: f64 = 0.02;
/// Moments a link is looked at before.
const LOOKS: usize = 256;
/// Views a link is seen from about its pins, each its four sides: it lies within what they bound.
const VIEWS: usize = 8;

/// More than the corners of what a link is within are rounded by, mm.
const ROUND: f64 = 1e-9;

const WITHIN: &str = "asked of what the links of a cable chain stay within over the whole motion, seen from one of its clamps";

/// Whether what a claim keeps apart is so of what its chains' links stay within. Only a yes is the claim's.
pub(super) fn clear(v: &mut ModelView, claim: &Claim, span: (f64, f64), opts: ClaimOptions) -> Result<Option<Check>, InkError> {
    let (Claim::Disjoint(a, b) | Claim::Clearance(a, b, _)) = *claim else { return Ok(None) };
    if let Some([a, b]) = lying::sides(v, a, b) {
        return lying::clear(v, claim, &a, &b, span, opts);
    }
    let links = links_in(v, &[a, b]);
    if links.is_empty() {
        return Ok(None);
    }
    for end in [0, 1] {
        let mut within = std::collections::HashMap::new();
        for (path, nodes) in &links {
            let Some((room, of)) = room_of(v, path, end, span) else { continue };
            within.extend(nodes.iter().filter(|&&n| v.doc.placement_of(n).is_some_and(|p| of.contains(&(p.shape, p.at)))).map(|&n| (n, room)));
        }
        let [p, q] = [a, b].map(|f| v.doc.g.replace(f, &within));
        if [p, q] == [a, b] {
            return Ok(None);
        }
        let asked = match *claim {
            Claim::Clearance(_, _, gap) => Claim::Clearance(p, q, gap),
            _ => Claim::Disjoint(p, q),
        };
        let c = claims::check(v, asked, None, ClaimOptions { beside: false, ..opts })?;
        let outright = matches!(claim, Claim::Clearance(_, _, gap) if *gap > 0.0) || c.held == Some(claims::Held::Outright);
        if holds_throughout(&c) && outright {
            let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
            return Ok(Some(Check { motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }), note: Some(WITHIN), ..c }));
        }
    }
    Ok(None)
}

/// The rolling links these read as they are, joined or cut and no more, by the path of the chain they are of. Its end links
/// lie still on its clamps, and wires come out through them: each is asked of as it is.
fn links_in(v: &ModelView, sides: &[u32]) -> BTreeMap<String, Vec<u32>> {
    let mut out: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    if !v.doc.assemblies.iter().any(|a| a.chain.is_some()) {
        return out;
    }
    let (mut stack, mut seen) = (sides.to_vec(), std::collections::HashSet::new());
    while let Some(n) = stack.pop() {
        if !seen.insert(n) || !v.doc.g.depends_on_t(n) {
            continue;
        }
        if let Some((path, k)) = v.doc.placed_labels.get(&n).and_then(|l| l.rsplit_once("/link-"))
            && let (Ok(k), Some(chain)) = (k.parse::<usize>(), chain_at(&v.doc, path))
        {
            if k > 0 && k + 1 < chain.links {
                out.entry(path.to_string()).or_default().push(n);
            }
            continue;
        }
        match v.doc.g.nodes[n as usize] {
            Node::Bin(BinOp::Min | BinOp::Max, a, b) => stack.extend([a, b]),
            Node::Tag(_, a) => stack.push(a),
            _ => {}
        }
    }
    let pass = |n: Node| matches!(n, Node::Bin(BinOp::Min | BinOp::Max, ..) | Node::Tag(..));
    out.values_mut().for_each(|links| links.retain(|&n| read_through(&v.doc.g, sides, n, pass)));
    out.retain(|_, links| !links.is_empty());
    out
}

fn chain_at(doc: &crate::Doc, path: &str) -> Option<std::sync::Arc<crate::model::CableChain>> {
    assembly_at(doc, path)?.chain.clone()
}

/// The assembly placed at this path.
fn assembly_at<'a>(doc: &'a crate::Doc, path: &str) -> Option<&'a crate::Assembly> {
    let mut names = path.split('/');
    let mut def = doc.assembly(names.next()?)?;
    for name in names {
        def = doc.assembly(&def.instances.iter().find(|i| i.name == name)?.child)?;
    }
    Some(def)
}

/// What the rolling links of the chain at this path stay within, seen from its clamp `end`, where that is; and those links,
/// each its shape and place.
fn room_of(v: &mut ModelView, path: &str, end: usize, span: (f64, f64)) -> Option<(u32, Vec<(u32, Xf)>)> {
    let chain = chain_at(&v.doc, path)?;
    let mut guess = chain.swept.as_ref()?[end].clone();
    if end == 1 {
        guess.iter_mut().for_each(|b| b[1] = [-b[1][1], -b[1][0]]);
    }
    let under = v.doc.target(path)?.above.last()?.2;
    let hinge = Xf { r: std::array::from_fn(|i| chain.axes.map(|a| v.doc.g.constant(a[i]))), t: chain.clamps[end].t };
    let hinge = v.doc.compose(&hinge, &under);
    // Found in the chain's own assembly: seen from a hinge that stands turned, the turn there and back is loose in numbers.
    let back = v.doc.inverse(&chain.hinges[end]);
    let at: Vec<Xf> = assembly_at(&v.doc, path)?.instances.iter().map(|i| i.at).collect();
    let (mut links, mut of) = (Vec::new(), Vec::new());
    for (item, at) in v.doc.items(path).ok()?.into_iter().zip(at).take(chain.links - 1).skip(1) {
        of.push((item.shape, item.instance?.1));
        links.push((item.shape, v.doc.compose(&at, &back)));
    }
    let mut reads: Vec<u32> = links.iter().flat_map(|(shape, at)| [*shape].into_iter().chain(at.entries())).collect();
    reads.extend([span.0, span.1].map(|t| v.doc.g.constant(t)));
    let boxes = v.per_body("chain-room", reads[0], &reads[1..], None, |v| found(v, &links, &guess, chain.pitch, span));
    let mut all = Vec::new();
    for b in boxes.as_ref().as_ref()? {
        all.push(box_field(&mut v.doc.g, b));
    }
    let shape = all.into_iter().reduce(|a, b| v.doc.g.min(a, b))?;
    Some((v.doc.warped(shape, &hinge), of))
}

/// Boxes that hold these links at every moment of the span, parted as `guess` parts what they fill. A piece of the motion
/// is cut only while it would make one greater, by more than is so at a moment of it.
fn found(v: &mut ModelView, links: &[(u32, Xf)], guess: &[Box3], pitch: f64, span: (f64, f64)) -> Option<Vec<Box3>> {
    let mut hulls: std::collections::HashMap<u32, Vec<V3>> = Default::default();
    let mut boxes: Vec<Option<Box3>> = vec![None; guess.len()];
    let size = |b: &Box3| b.iter().map(|[lo, hi]| hi - lo).product::<f64>();
    // The least of the guessed ones it is in, but for how far a link runs on past its hinges; else the one it is least out of.
    let take = |boxes: &mut Vec<Option<Box3>>, seen: Box3| {
        let past = |g: &Box3, i: usize| (g[i][0] - seen[i][0]).max(seen[i][1] - g[i][1]).max(0.0);
        let out_of = |g: &Box3| if past(g, 0) <= pitch && past(g, 1).max(past(g, 2)) <= 5.0 * FINE { 0.0 } else { (0..3).map(|i| past(g, i)).sum() };
        let k = (0..guess.len()).min_by(|&i, &j| out_of(&guess[i]).total_cmp(&out_of(&guess[j])).then(size(&guess[i]).total_cmp(&size(&guess[j]))));
        if let Some(k) = k {
            let b = boxes[k].get_or_insert(seen);
            *b = std::array::from_fn(|i| [b[i][0].min(seen[i][0]), b[i][1].max(seen[i][1])]);
        }
    };
    for (shape, at) in links {
        if !hulls.contains_key(shape) {
            let ctx = Ctx { t: span.0, t_span: None, ..v.ctx.clone() };
            let pins = at.r[2].map(|n| eval_interval_scope(&Tape::new(&v.doc.g, n), &ctx, [I::point(0.0); 3], None).mid());
            let hull = hull(v, *shape, pins)?;
            hulls.insert(*shape, hull);
        }
        let hull = &hulls[shape];
        let tapes = at.entries().map(|n| Tape::new(&v.doc.g, n));
        // What it is in at some moments, and a little more, is most of what it is ever in.
        for k in 0..=LOOKS {
            let ctx = Ctx { t: span.0 + (span.1 - span.0) * k as f64 / LOOKS as f64, t_span: None, ..v.ctx.clone() };
            let (at, _) = seen(hull, &std::array::from_fn(|k| eval_interval_scope(&tapes[k], &ctx, [I::point(0.0); 3], None)));
            if at.iter().flatten().all(|n| n.is_finite()) {
                take(&mut boxes, std::array::from_fn(|i| [at[i][0] - FINE, at[i][1] + FINE]));
            }
        }
        let mut pieces = vec![(span, 0)];
        while let Some(((a, b), halves)) = pieces.pop() {
            if ink_kernel::stop::reached() {
                return None;
            }
            let ctx = Ctx { t: 0.5 * (a + b), t_span: Some((a, b)), ..v.ctx.clone() };
            let (seen, off) = seen(hull, &std::array::from_fn(|k| eval_interval_scope(&tapes[k], &ctx, [I::point(0.0); 3], None)));
            if boxes.iter().flatten().any(|b| (0..3).all(|i| b[i][0] <= seen[i][0] && seen[i][1] <= b[i][1])) {
                continue;
            }
            let finite = seen.iter().flatten().all(|n| n.is_finite());
            if halves < HALVES && (!finite || off > FINE) {
                let mid = 0.5 * (a + b);
                pieces.extend([((mid, b), halves + 1), ((a, mid), halves + 1)]);
                continue;
            }
            if !finite {
                return None;
            }
            take(&mut boxes, seen);
        }
    }
    Some(boxes.into_iter().flatten().collect())
}

/// The box these points are in at any place of the ranges, and how loose it is: the most one of them ranges over, that
/// along the chain, where nothing is near, a fiftieth as much.
fn seen(points: &[V3], at: &[I; 12]) -> (Box3, f64) {
    let (mut seen, mut off) = ([[f64::INFINITY, f64::NEG_INFINITY]; 3], 0.0f64);
    for p in points {
        for i in 0..3 {
            let x = interval::add_o(at[9 + i], interval::dot_o(&[at[3 * i], at[3 * i + 1], at[3 * i + 2]], &p.map(I::point)));
            seen[i] = [seen[i][0].min(x.lo - ROUND), seen[i][1].max(x.hi + ROUND)];
            off = off.max((x.hi - x.lo) / if i == 0 { 50.0 } else { 1.0 });
        }
    }
    (seen, off)
}

/// Points a link is in the hull of: the corners of what bounds it from each side about its pins, at either end of those.
fn hull(v: &mut ModelView, shape: u32, pins: V3) -> Option<Vec<V3>> {
    let w = v3::unit(pins);
    let k = (0..3).min_by(|&i, &j| w[i].abs().total_cmp(&w[j].abs()))?;
    let x = v3::unit(v3::cross(w, std::array::from_fn(|i| f64::from(i == k))));
    let y = v3::cross(w, x);
    let (mut face, mut ends): (Vec<[f64; 2]>, _) = (Vec::new(), [f64::NEG_INFINITY, f64::INFINITY]);
    for i in 0..VIEWS {
        let (sin, cos) = (std::f64::consts::FRAC_PI_2 * i as f64 / VIEWS as f64).sin_cos();
        let to = [[cos, sin], [-sin, cos]];
        let rows = [to[0], to[1]].map(|[a, b]| std::array::from_fn(|i| a * x[i] + b * y[i]));
        let zero = v.doc.g.constant(0.0);
        let turned = Xf { r: [rows[0], rows[1], w].map(|r: V3| r.map(|n| v.doc.g.constant(n))), t: [zero; 3] };
        let shape = v.doc.warped(shape, &turned);
        let (lo, hi, _) = v.bounds_checked(shape).ok()??;
        if i == 0 {
            face = vec![[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]];
        }
        for (k, n) in to.into_iter().enumerate() {
            face = cut(&face, n, hi[k]);
            face = cut(&face, n.map(|n| -n), -lo[k]);
        }
        ends = [ends[0].max(lo[2]), ends[1].min(hi[2])];
    }
    Some(face.iter().flat_map(|&[a, b]| ends.map(|c| std::array::from_fn(|i| a * x[i] + b * y[i] + c * w[i]))).collect())
}

/// What of a convex outline is no further than `d` along `n`.
fn cut(face: &[[f64; 2]], n: [f64; 2], d: f64) -> Vec<[f64; 2]> {
    let over = |p: [f64; 2]| p[0] * n[0] + p[1] * n[1] - d;
    let mut out = Vec::new();
    for (i, &p) in face.iter().enumerate() {
        let q = face[(i + 1) % face.len()];
        let (a, b) = (over(p), over(q));
        if a <= 0.0 {
            out.push(p);
        }
        if (a <= 0.0) != (b <= 0.0) {
            let s = a / (a - b);
            out.push(std::array::from_fn(|k| p[k] + s * (q[k] - p[k])));
        }
    }
    out
}

/// The solid of a box: how far out of it a point is along the axis it is furthest out on.
fn box_field(g: &mut ink_core::graph::Graph, b: &Box3) -> u32 {
    let axes: [u32; 3] = [Var::X, Var::Y, Var::Z].map(|x| g.var(x));
    let mut out = None;
    for (&x, &[lo, hi]) in axes.iter().zip(b) {
        let [lo, hi] = [lo, hi].map(|n| g.constant(n));
        for side in [g.sub(lo, x), g.sub(x, hi)] {
            out = Some(out.map_or(side, |o| g.max(o, side)));
        }
    }
    out.expect("six sides")
}
