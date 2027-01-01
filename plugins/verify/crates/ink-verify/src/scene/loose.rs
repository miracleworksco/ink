//! The hardware a bought part comes with and is drawn on: the nut and washer that hold a connector, a switch or a gland in
//! its panel, and the rear half that goes on it from behind.
//!
//! The catalog draws such a part as it is fitted, in one body, and tags what comes off it `panel-nut`, `panel-washer` or
//! `panel-rear`. Fitted, that is one thing. Put together, it is not: the nut goes on after the panel.

use super::{AssemblyScene, LocalShape, PlacedPart, ThreadedReceiverKind};
use crate::rigid::RigidTransform;
use ink_core::V3;
use ink_core::graph::{BinOp, Graph, Node, NodeId, UnOp, Var};
use ink_core::tape::Tape;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// The tags that say a piece of a part comes off it.
const NUT: &str = "panel-nut";
/// What of it goes on from behind the panel, in one piece.
const REAR: &str = "panel-rear";
const TAGS: [&str; 3] = [NUT, "panel-washer", REAR];
/// Operands of one part looked through, at most.
const OPERANDS: usize = 4096;
/// Directions round an axis, and steps out along each, that a thread is looked for at.
const ROUND: usize = 48;
const OUT: usize = 200;
/// Places along an axis a ring is looked for at.
const ALONG: usize = 80;

/// A nut, a washer or a rear half, and the part it is drawn on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Loose {
    pub part: usize,
    pub on: usize,
    /// How deep the two threads are in each other, and how far from the axis: `z` of the nut's own frame.
    pub thread_mm: f64,
    pub radius_mm: f64,
    /// A nut's shape as it is turned, its corners all the way round: what stands beside it stops a spanner's turn, and not only its way.
    pub turning: Option<usize>,
    /// The part's shape without what of it is drawn inside its rear half, which the two share. It is this only against that half:
    /// against all else the part is as drawn.
    pub without: Option<usize>,
}

/// A ring round an axis: its own frame, in the middle of it with `z` along the axis, and what it is on.
struct Ring {
    frame: RigidTransform,
    /// As [`Loose`]'s.
    thread_mm: f64,
    radius_mm: f64,
    /// How wide its hole is, how far out its corners are, and how far along it they reach either way.
    hole_mm: f64,
    corner_mm: f64,
    half_mm: f64,
    /// Does what it is on stand in half of its height, as far out as its hole?
    held: bool,
}

/// `nut` in its own frame, and the ring its corners sweep.
fn turning(g: &mut Graph, nut: NodeId, ring: &Ring) -> NodeId {
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let (xx, yy) = (g.mul(x, x), g.mul(y, y));
    let sum = g.add(xx, yy);
    let r = g.un(UnOp::Sqrt, sum);
    let [hole, corner, half] = [ring.hole_mm, ring.corner_mm, ring.half_mm].map(|mm| g.constant(mm));
    let (out, within, up) = (g.sub(r, corner), g.sub(hole, r), g.un(UnOp::Abs, z));
    let up = g.sub(up, half);
    let round = g.max(out, within);
    let swept = g.max(round, up);
    g.min(nut, swept)
}

/// What is left of a part's shape without the hardware tagged in it (none where it is all that), and each piece of it with its tag.
fn taken_off(g: &mut Graph, shape: NodeId) -> Option<(Option<NodeId>, Vec<(NodeId, &'static str)>)> {
    let (mut body, mut off, mut open) = (Vec::new(), Vec::new(), vec![shape]);
    while let Some(f) = open.pop() {
        if body.len() + open.len() > OPERANDS {
            return None;
        }
        let union = |g: &Graph, n: NodeId| match g.nodes[g.peel_tags(n) as usize] {
            Node::Bin(BinOp::Min, a, b) => Some((a, b)),
            _ => None,
        };
        let tag = |g: &Graph, n: NodeId| match g.nodes[n as usize] {
            Node::Tag(t, _) => TAGS.into_iter().find(|tag| *tag == &*g.tag_names[t as usize]),
            _ => None,
        };
        if let Some(tag) = tag(g, f) {
            off.push((f, tag));
            continue;
        }
        match g.nodes[f as usize] {
            Node::Tag(_, a) => open.push(a),
            Node::Bin(BinOp::Min, a, b) => open.extend([b, a]),
            // One cut out of all of them is out of each.
            Node::Bin(op @ (BinOp::Max | BinOp::Emax), a, b) => {
                let (of, cut) = if tag(g, a).is_some() || union(g, a).is_some() { (a, b) } else { (b, a) };
                if let Some(tag) = tag(g, of) {
                    off.push((g.bin(op, of, cut), tag));
                } else if let Some((x, y)) = union(g, of) {
                    open.extend([y, x].map(|n| g.bin(op, n, cut)));
                } else {
                    body.push(f);
                }
            }
            _ => body.push(f),
        }
    }
    if off.is_empty() {
        return None;
    }
    Some((body.into_iter().reduce(|a, b| g.min(a, b)), off))
}

impl AssemblyScene {
    /// This scene with the nut and washer a bought part is drawn on taken off it, each a part of its own named for the part
    /// and its tag.
    pub fn with_loose_hardware(mut self) -> Self {
        let Some(fields) = &self.fields else { return self };
        let mut graph = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
        let g = &mut *graph;
        if !TAGS.iter().any(|tag| g.tag_names.iter().any(|name| &**name == *tag)) {
            drop(graph);
            return self;
        }
        let ctx = &self.ctx;
        let local = |g: &Graph, id: usize, label: &str, node: NodeId| whole_shape(g, id, label, node, ctx);
        let (mut found, mut shapes) = (FxHashMap::default(), Vec::new());
        // Shapes that are nothing but such hardware: a nut the catalog gives a body of its own.
        let mut alone = Vec::new();
        for p in &self.parts {
            if found.contains_key(&p.shape_id) || self.shapes[p.shape_id].depends_on_t {
                continue;
            }
            let split = taken_off(g, fields.shapes[p.shape_id]).and_then(|(body, off)| {
                let (rear, off): (Vec<_>, Vec<_>) = off.into_iter().partition(|o| o.1 == REAR);
                let rear = rear.into_iter().map(|o| o.0).reduce(|a, b| g.min(a, b));
                let Some(body) = body else {
                    if off.iter().any(|o| o.1 == NUT) {
                        alone.push(p.shape_id);
                    }
                    return None;
                };
                let bare = local(g, 0, &p.name, body);
                let mut whole = body;
                let base = self.shapes.len() + shapes.len();
                let mut pieces: Vec<Off> = Vec::new();
                let mut own = Vec::new();
                for (node, tag) in off {
                    let shape = local(g, 0, &p.name, node);
                    if shape.bounds_proven && shape.local_aabb.extents().iter().all(|e| *e <= 0.0) {
                        continue;
                    }
                    let ring = axis(&shape, &|p| bare.is_solid_local(p, ctx), ctx).filter(|r| shape.bounds_proven && (tag != NUT || r.held));
                    let Some(ring) = ring else {
                        whole = g.min(whole, node);
                        continue;
                    };
                    // The piece in its own frame, its axis along z.
                    let back = ring.frame.inverse();
                    let (r, t) = (back.r.map(|row| row.map(|x| g.constant(x))), back.t.map(|x| g.constant(x)));
                    let node = crate::fields::placed(g, node, r, t);
                    let mut add = |g: &Graph, node| {
                        let id = base + 1 + own.len();
                        own.push(local(g, id, &p.name, node));
                        id
                    };
                    let shape_id = add(g, node);
                    let turning = (tag == NUT).then(|| turning(g, node, &ring)).map(|node| add(g, node));
                    pieces.push(Off { shape_id, tag, turning, frame: ring.frame, turns_on: Some((ring.thread_mm, ring.radius_mm)), without: None });
                }
                if let Some(rear) = rear {
                    let shape_id = base + 1 + own.len();
                    own.push(local(g, shape_id, &p.name, rear));
                    let out = g.neg(rear);
                    let front = g.max(whole, out);
                    own.push(local(g, shape_id + 1, &p.name, front));
                    pieces.push(Off { shape_id, tag: REAR, turning: None, frame: RigidTransform::IDENTITY, turns_on: None, without: Some(shape_id + 1) });
                }
                if !pieces.is_empty() {
                    shapes.push(local(g, base, &p.name, whole));
                    shapes.append(&mut own);
                }
                Some((base, pieces))
            });
            // A piece that is no ring, or a nut off its thread, stays on the part, which then goes on with it or not at all.
            found.insert(p.shape_id, split.filter(|(_, pieces)| !pieces.is_empty()));
        }
        drop(graph);
        self.shapes.extend(shapes);
        for k in 0..self.parts.len() {
            let Some(Some((body, pieces))) = found.get(&self.parts[k].shape_id) else { continue };
            let whole = self.parts[k].clone();
            self.parts[k].shape_id = *body;
            self.parts[k].world_aabb = whole.pose.apply_aabb(&self.shapes[*body].local_aabb);
            for &Off { shape_id, tag, turning, frame, turns_on, without } in pieces {
                let id = self.parts.len();
                let pose = whole.pose.compose(&frame);
                let named = |n: usize| if n < 2 { format!("{}[{tag}]", whole.name) } else { format!("{}[{tag}-{n}]", whole.name) };
                let name = (1..).map(named).find(|name| !self.name_to_index.contains_key(name)).expect("a number is free");
                self.name_to_index.insert(name.clone(), id);
                let (thread_mm, radius_mm) = turns_on.unwrap_or_default();
                self.loose.push(Loose { part: id, on: k, thread_mm: if tag == NUT { thread_mm } else { 0.0 }, radius_mm, turning, without });
                self.parts.push(PlacedPart {
                    id,
                    name,
                    shape_id,
                    pose,
                    world_aabb: pose.apply_aabb(&self.shapes[shape_id].local_aabb),
                    time_xf: whole.time_xf.clone().map(|xf| xf.then(&frame)),
                    // Not one unit with the part it comes with, as two bodies of a motor are.
                    record_id: None,
                    sourced_hardware: false,
                    fit_family: None,
                    fastener: None,
                    bearing: None,
                    contacts: None,
                    thread_stud: None,
                    sheet: None,
                    declared_fastener: turns_on.is_some() || whole.declared_fastener,
                    receiver_kind: (tag == NUT).then_some(ThreadedReceiverKind::Nut),
                    ..whole.clone()
                });
            }
        }
        let mut spun: FxHashMap<usize, usize> = FxHashMap::default();
        let nuts: Vec<usize> = (0..self.parts.len()).filter(|&k| alone.contains(&self.parts[k].shape_id)).collect();
        for k in nuts {
            let part = &self.parts[k];
            let near = (0..self.parts.len()).filter(|&j| j != k && self.parts[j].world_aabb.intersect(&part.world_aabb).is_some());
            let threads = near.filter_map(|on| {
                let (shape, other) = (&self.shapes[self.parts[on].shape_id], &self.parts[on].pose);
                let solid = |p: V3| shape.is_solid_local(other.inv_apply_point(part.pose.apply_point(p)), &self.ctx);
                let ring = axis(&self.shapes[part.shape_id], &solid, &self.ctx)?;
                // It is turned about its own z, as every nut in the catalog is drawn.
                let own = ring.frame.r[2][2] > 0.999 && ring.frame.t[0] == 0.0 && ring.frame.t[1] == 0.0;
                (own && ring.held).then_some((on, ring))
            });
            // What it is on fills its hole the most.
            let on = threads.max_by(|a, b| a.1.thread_mm.total_cmp(&b.1.thread_mm));
            if let Some((on, ring)) = on {
                // Two bodies of one record, and not one unit: it goes on after the panel.
                self.parts[k].record_id = None;
                (self.parts[k].declared_fastener, self.parts[k].receiver_kind) = (true, Some(ThreadedReceiverKind::Nut));
                let shape = self.parts[k].shape_id;
                let turning = match (spun.get(&shape), &self.fields) {
                    (Some(id), _) => Some(*id),
                    (None, Some(fields)) => {
                        let mut g = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
                        // It is turned in the frame it is drawn in, its middle where its ring's is.
                        let up = g.constant(ring.frame.t[2]);
                        let z = g.var(Var::Z);
                        let (up, down) = (g.add(z, up), g.sub(z, up));
                        let middle = g.subst(fields.shapes[shape], &[(Var::Z, up)]);
                        let turned = turning(&mut g, middle, &ring);
                        let node = g.subst(turned, &[(Var::Z, down)]);
                        self.shapes.push(whole_shape(&g, self.shapes.len(), &self.parts[k].name, node, &self.ctx));
                        Some(self.shapes.len() - 1)
                    }
                    _ => None,
                };
                spun.extend(turning.map(|id| (shape, id)));
                self.loose.push(Loose { part: k, on, thread_mm: ring.thread_mm, radius_mm: ring.radius_mm, turning, without: None });
            }
        }
        self.joints = Default::default();
        self
    }
}

/// One piece of a part taken off it.
struct Off {
    shape_id: usize,
    tag: &'static str,
    turning: Option<usize>,
    frame: RigidTransform,
    /// A ring's: how deep its thread is, and how far from the axis.
    turns_on: Option<(f64, f64)>,
    /// As [`Loose`]'s.
    without: Option<usize>,
}

fn whole_shape(g: &Graph, id: usize, label: &str, node: NodeId, ctx: &ink_core::eval::Ctx) -> LocalShape {
    let tape = Arc::new(Tape::new(g, node));
    let (aabb, proven) = super::loader::compute_local_aabb(&tape, ctx, ([-500.0; 3], [500.0; 3]));
    LocalShape::new(id, label.to_string(), tape, aabb, proven, false)
}

/// The ring `shape` is, if it is one, round `on`.
fn axis(shape: &LocalShape, on: &dyn Fn(V3) -> bool, ctx: &ink_core::eval::Ctx) -> Option<Ring> {
    let (b, e) = (shape.local_aabb, shape.local_aabb.extents());
    // The axis a ring is round has nothing of it all along: through the middle of its box, or, with a tail to one side as a
    // solder lug has, one of the axes it is drawn about.
    let open = |k: usize, c: V3| {
        (1..10).all(|i| {
            let mut p = c;
            p[k] = b.lo[k] + e[k] * i as f64 / 10.0;
            !shape.is_solid_local(p, ctx)
        })
    };
    let on_axis = |k: usize| std::array::from_fn(|i| if i == k { b.center()[k] } else { 0.0 });
    let ring = |c: &dyn Fn(usize) -> V3| (0..3).filter(|&k| open(k, c(k))).min_by(|&i, &j| e[i].total_cmp(&e[j])).map(|k| (k, c(k)));
    let (k, c) = ring(&|_| b.center()).or_else(|| ring(&on_axis))?;
    let (mut x, mut z) = ([0.0; 3], [0.0; 3]);
    (x[(k + 1) % 3], z[k]) = (1.0, 1.0);
    let y = ink::v3::cross(z, x);
    // A box is not padded evenly, and what the catalog turns about an axis it draws on one of its own.
    let middle = std::array::from_fn(|i| if i != k && c[i].abs() < 0.05 * e[i] { 0.0 } else { c[i] });
    let mut frame = RigidTransform::from_rt(std::array::from_fn(|i| [x[i], y[i], z[i]]), middle);
    let out = (0..3).filter(|&i| i != k).map(|i| (b.hi[i] - middle[i]).max(middle[i] - b.lo[i]).powi(2)).sum::<f64>().sqrt();
    let step = out / OUT as f64;
    let at = |frame: &RigidTransform, r: f64, turn: usize, z: f64| -> V3 {
        let (s, c) = (std::f64::consts::TAU * turn as f64 / ROUND as f64).sin_cos();
        frame.apply_point([r * c, r * s, z])
    };
    // A thin ring's box is padded by as much as it is thick: its middle is where it is.
    let there = |z: f64| (0..ROUND).step_by(4).any(|turn| (0..=OUT).step_by(2).any(|i| shape.is_solid_local(at(&frame, i as f64 * step, turn, z), ctx)));
    let zs = || (0..=ALONG).map(|i| (i as f64 / ALONG as f64 - 0.5) * e[k]);
    let (lo, hi) = (zs().find(|&z| there(z))?, zs().rev().find(|&z| there(z))?);
    frame = frame.compose(&RigidTransform::from_translation([0.0, 0.0, 0.5 * (lo + hi)]));
    let tall = (hi - lo).max(e[k] / ALONG as f64);
    let levels = [-0.3, -0.22, -0.13, -0.05, 0.02, 0.11, 0.19, 0.28].map(|up| up * tall);
    // The first radius there is something of `of` at each way round, at one level, or the last no further than `most`.
    let reach = |of: &dyn Fn(V3) -> bool, z: f64, most: f64, first: bool| -> Vec<f64> {
        let one = |turn: usize| {
            let mut steps = (0..=OUT).map(|i| i as f64 * step).take_while(|r| *r <= most);
            let solid = |r: &f64| of(at(&frame, *r, turn, z));
            if first { steps.find(solid) } else { steps.filter(solid).last() }
        };
        (0..ROUND).filter_map(one).collect()
    };
    let own = |p: V3| shape.is_solid_local(p, ctx);
    // Its hole is from its narrowest to where its thread is cut to; the part's own thread is what fills that.
    let hole: Vec<f64> = levels.iter().flat_map(|&z| reach(&own, z, out, true)).collect();
    // A ring is there most of the way round, though a slot may be cut through it.
    if 4 * hole.len() < 3 * levels.len() * ROUND {
        return None;
    }
    let (narrow, wide) = hole.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), &r| (lo.min(r), hi.max(r)));
    // A nut drawn with a plain bore stands in the whole height of that thread.
    let crests = levels.map(|z| reach(on, z, 1.25 * wide, false).into_iter().fold(0.0, f64::max));
    let crest = crests.into_iter().fold(0.0, f64::max);
    Some(Ring {
        frame,
        thread_mm: (crest - narrow + 2.0 * step).max(0.0),
        radius_mm: wide.max(crest) + step,
        hole_mm: wide + step,
        corner_mm: levels.iter().flat_map(|&z| reach(&own, z, out, false)).fold(0.0, f64::max) + step,
        half_mm: 0.3 * tall,
        held: 2 * crests.iter().filter(|&&c| c >= narrow - 2.0 * step).count() >= levels.len(),
    })
}
