//! Find a clear corridor for a row of pins, then relax the loom inside it.
//! Both passes check the actual pieces, including the leads, over their
//! whole length. No sampling pitch to step over a thin wall.
//!
//! What is laid is kept by what was asked and by this crate's `code()` alone (ink-lang's `kept_route`), so it outlives a
//! new build of all else. So an answer is of its arguments and nothing more: not the environment, a global, the clock,
//! or how many threads there are.
mod bunch;
mod elastic;
pub mod folds;
pub mod loose;
pub mod moving;
mod slack;
pub use bunch::{Bunch, DRAWN, stands};
use ink_core::V3;
use ink_core::eval::{self, Ctx, eval_point};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::interval::{self, I};
use ink_core::tape::{self, Tape};
use ink_core::v3::{add, cross, direction, dot, mid, norm, scale, sub, unit};
pub use slack::{MOST_ARCS, Why, path_length};
use std::sync::Arc;

/// Where a wire ends: its point, the way it leaves, how far it goes straight, and how the row of pins runs.
#[derive(Clone, Copy, Debug)]
pub struct Port {
    pub point: V3,
    pub exit: V3,
    pub lead: f64,
    pub row: V3,
}

impl Port {
    /// The pin this far along its row.
    fn beside(self, d: f64) -> Self {
        Self { point: add(self.point, scale(self.row, d)), ..self }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Piece {
    pub a: V3,
    pub b: V3,
    /// For a bend, (centre, unit axis, radius, positive angle in radians).
    pub arc: Option<(V3, V3, f64, f64)>,
}

impl Piece {
    pub fn length(self) -> f64 {
        self.arc.map_or_else(|| norm(sub(self.b, self.a)), |(_, _, r, angle)| r * angle)
    }

    fn split(self) -> (Self, Self) {
        let mut half = self;
        let centre = match self.arc {
            None => mid(self.a, self.b),
            Some((c, axis, r, angle)) => {
                half.arc = Some((c, axis, r, angle / 2.0));
                add(c, scale(unit(add(sub(self.a, c), sub(self.b, c))), r))
            }
        };
        (Self { b: centre, ..half }, Self { a: centre, ..half })
    }

    // Each point of an arc (< pi) is within the sagitta of its chord.
    pub fn bounds(self, pad: f64) -> [I; 3] {
        let sag = self.arc.map_or(0.0, |(_, _, r, angle)| 2.0 * r * libm::sin(angle * 0.25).powi(2));
        std::array::from_fn(|i| {
            let e = sag + pad + 1e-10 * (1.0 + self.a[i].abs() + self.b[i].abs() + self.length());
            I::new(self.a[i].min(self.b[i]) - e, self.a[i].max(self.b[i]) + e)
        })
    }
}

fn rounded(points: &[V3], a: Port, b: Port, radius: f64) -> Option<Vec<Piece>> {
    let mut pieces = Vec::new();
    let mut start = points[0];
    for corner in points.windows(3) {
        let [p, q, s] = [corner[0], corner[1], corner[2]];
        let u = direction(sub(q, p))?;
        let v = direction(sub(s, q))?;
        let n = cross(u, v);
        let cos = dot(u, v);
        if cos <= -1.0 + 1e-12 {
            return None;
        }
        if norm(n) < 1e-12 {
            continue;
        }
        let axis = unit(n);
        let trim = radius * norm(n) / (1.0 + cos);
        let end = sub(q, scale(u, trim));
        if !(dot(sub(end, start), u) > 1e-8) {
            return None;
        }
        pieces.push(Piece { a: start, b: end, arc: None });
        start = add(q, scale(v, trim));
        let centre = add(end, scale(cross(axis, u), radius));
        pieces.push(Piece { a: end, b: start, arc: Some((centre, axis, radius, libm::atan2(norm(n), cos))) });
    }
    let end = *points.last()?;
    pieces.push(Piece { a: start, b: end, arc: None });
    let first = pieces.first()?;
    let last = pieces.last()?;
    if dot(sub(first.b, first.a), a.exit) < a.lead
        || dot(sub(last.a, last.b), b.exit) < b.lead
        || (pieces.len() == 1 && first.length() < a.lead + b.lead)
        || pieces.iter().any(|p| !p.length().is_finite() || p.length() <= 1e-8)
    {
        return None;
    }
    Some(pieces)
}

// Prove separation by recursively bounding pairs of subarcs. On the same
// wire, stations less than half a bend circumference apart are local:
// bounded curvature keeps their normal discs disjoint for reach < bend.
fn apart(a: Piece, b: Piece, gap: f64, local: f64, depth: u32) -> bool {
    if local >= a.length() + b.length() {
        return true;
    }
    let x = a.bounds(0.0);
    let y = b.bounds(0.0);
    if (0..3).map(|i| (x[i].lo - y[i].hi).max(y[i].lo - x[i].hi).max(0.0).powi(2)).sum::<f64>() > gap * gap {
        return true;
    }
    if depth == 0 {
        return false;
    }
    if a.length() > b.length() {
        let (l, r) = a.split();
        apart(l, b, gap, local - r.length(), depth - 1) && apart(r, b, gap, local, depth - 1)
    } else {
        let (l, r) = b.split();
        apart(a, l, gap, local, depth - 1) && apart(a, r, gap, local - l.length(), depth - 1)
    }
}

/// What is wrong with a finished wire by itself.
enum Flaw {
    /// Here a piece does not go on from the one before, or it from or to its pins as they face; or, at its end, it is not as long as it was cut.
    Astray(V3),
    /// Here it bends to this radius: under its own, or through half a turn in one piece.
    Bend(V3, f64),
    /// Here it comes within its own width of itself.
    Doubled(V3),
}

/// Why a route was refused: a bought length's trouble (and the shortest clear route found), where the straight
/// run meets material, or, between turned pin rows, the wire (from 0) of how many that finds no route clear of
/// those before it.
pub struct Refusal {
    pub why: Option<(Why, Option<f64>)>,
    pub near: Option<V3>,
    pub wire: Option<(usize, usize)>,
}

/// What is asked of a cable between two ports, all but what is in its way: `count` wires `pitch` apart, which way it
/// goes round and its slack bows, and the length it is cut to, if it is.
#[derive(Clone, Copy, Debug)]
pub struct Cable {
    pub radius: f64,
    pub gap: f64,
    pub bend: f64,
    pub count: usize,
    pub pitch: f64,
    pub bias: V3,
    pub length: Option<f64>,
}

impl Cable {
    /// Clear by the obstacles' value, and by their solid.
    fn routers(&self, mut fields: Vec<Arc<Tape>>, ctx: &Ctx) -> [Router; 2] {
        fields.sort_by_key(|t| t.len());
        let by = |fields, by_solid| Router { fields, ctx: ctx.clone(), radius: self.radius, gap: self.gap, bend: self.bend, by_solid };
        [by(fields.clone(), false), by(fields, true)]
    }

    /// Lay it out once.
    pub fn route(&self, [a, b]: [Port; 2], fields: Vec<Arc<Tape>>, ctx: &Ctx) -> Result<Vec<Vec<Piece>>, Refusal> {
        let Cable { count: pins, pitch, bias, length, .. } = *self;
        let [value, solid] = self.routers(fields, ctx);
        // Clearance by the obstacles' value first: every route that finds is the route it always was. Only
        // where it finds none, by their solid; then, for a bundle whose one corridor crosses its wires, each
        // wire a route of its own.
        let mut each = None;
        // Pin rows that are parallel and run the same way keep a loom's wires apart; any others cross them.
        let turned = norm(sub(a.row, b.row)) > 1e-9;
        let found = match value.route(a, b, pins, pitch, bias) {
            Some(p) => Some((p, &value, true)),
            None => match solid.route(a, b, pins, pitch, bias) {
                Some(p) => Some((p, &solid, true)),
                None if pins > 1 && turned => match solid.route_each(a, b, pins, pitch, bias) {
                    Ok(p) => Some((p, &solid, false)),
                    Err(i) => {
                        each = Some(i);
                        None
                    }
                },
                None => None,
            },
        };
        if let Some(length) = length {
            let (corridor, router) = match &found {
                Some((p, r, _)) => (Some(p.as_slice()), *r),
                None => (None, &solid),
            };
            let refused = |why| Refusal { why: Some(why), near: None, wire: None };
            return match router.fixed(a, b, corridor, pins, pitch, bias, length) {
                Ok(p) => Ok(p),
                Err(_) if !router.by_solid => solid.fixed(a, b, corridor, pins, pitch, bias, length).map_err(refused),
                Err(why) => Err(refused(why)),
            };
        }
        match found {
            // Tight passages may have no room to gather or drape. Keep the
            // already certified route if any constraint rejects the new one.
            Some((paths, router, true)) => Ok(router.elastic(a, b, &paths, pitch).unwrap_or(paths)),
            Some((paths, _, false)) => Ok(paths),
            None => {
                let wire = each.filter(|&i| i > 0).map(|i| (i, pins));
                Err(Refusal { why: None, near: wire.is_none().then(|| solid.blocked_near(a, b, pins, pitch)).flatten(), wire })
            }
        }
    }

    /// Follow it over the whole motion of its ends.
    pub fn follow(&self, drive: &moving::Drive, ends: [&moving::End; 2], fields: Vec<Arc<Tape>>, ctx: &Ctx) -> Result<moving::Followed, (moving::Lost, Option<(f64, f64)>)> {
        let [value, solid] = self.routers(fields, ctx);
        moving::follow([&value, &solid], drive, ends, *self)
    }
}

struct Router {
    fields: Vec<Arc<Tape>>,
    ctx: Ctx,
    radius: f64,
    gap: f64,
    bend: f64,
    /// Clear where no material lies within reach of a piece, shown by the field's sign in cells of space; else
    /// where the field's value exceeds the reach. A cut's value in its mouth is the tool's overshoot, a lower
    /// bound of the distance to the metal: the value test refuses a box's open top that the sign test passes.
    by_solid: bool,
}

/// Cells of space a piece's clearance by the field's sign may take before it is called blocked.
const SOLID_CELLS: usize = 1 << 14;

struct RouteState {
    last_blocker: usize,
    slots: Vec<I>,
    choices: Vec<u8>,
}

impl Router {
    fn clear(&self, field: &Tape, p: Piece, reach: f64, depth: u32, slots: &mut Vec<I>) -> bool {
        if self.by_solid {
            let (a, b) = (eval_point(field, &self.ctx, p.a), eval_point(field, &self.ctx, p.b));
            // The value's proof holds by the solid too: where its box holds no material, no material is in reach.
            return a > 0.0 && b > 0.0 && ((a > reach && b > reach && self.clear_rec(field, p, reach, depth, slots)) || self.clear_solid(field, p, reach));
        }
        if !(eval_point(field, &self.ctx, p.a) > reach && eval_point(field, &self.ctx, p.b) > reach) {
            return false;
        }
        self.clear_rec(field, p, reach, depth, slots)
    }

    /// No material within reach of the piece: its padded box cut into cells of space, the longest side halved,
    /// each dropped where the field shows no material in it or the cell lies farther than reach from the piece.
    /// A cell still open at a sixty-fourth of the reach, or past SOLID_CELLS, is blocked: this can refuse a
    /// clear piece, never pass a blocked one.
    fn clear_solid(&self, field: &Tape, p: Piece, reach: f64) -> bool {
        self.blocked_at(field, p, reach).is_none()
    }

    /// Where a piece is blocked by `clear_solid`'s rule: the middle of the cell that could not be cleared.
    fn blocked_at(&self, field: &Tape, p: Piece, reach: f64) -> Option<V3> {
        let floor = reach / 64.0;
        // The least distance from x to the piece: a line's, or for an arc the more of its circle's and its
        // chord's less the sagitta, each no more than the arc's.
        let near = |x: V3| -> f64 {
            let seg = |a: V3, b: V3| {
                let (d, w) = (sub(b, a), sub(x, a));
                let t = (dot(w, d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
                norm(sub(w, scale(d, t)))
            };
            match p.arc {
                None => seg(p.a, p.b),
                Some((c, axis, r, angle)) => {
                    let q = sub(x, c);
                    let h = dot(q, axis);
                    let ring = libm::hypot(norm(sub(q, scale(axis, h))) - r, h);
                    let sag = 2.0 * r * libm::sin(angle * 0.25).powi(2);
                    ring.max(seg(p.a, p.b) - sag)
                }
            }
        };
        let mut cells = vec![p.bounds(reach)];
        let mut spent = 0;
        while let Some(cell) = cells.pop() {
            spent += 1;
            if spent > SOLID_CELLS {
                return Some(std::array::from_fn(|i| 0.5 * (cell[i].lo + cell[i].hi)));
            }
            let v = eval::eval_interval(field, &self.ctx, cell, None);
            if v.lo > 0.0 {
                continue;
            }
            let centre: V3 = std::array::from_fn(|i| 0.5 * (cell[i].lo + cell[i].hi));
            let half = 0.5 * (0..3).map(|i| (cell[i].hi - cell[i].lo).powi(2)).sum::<f64>().sqrt();
            let d = near(centre);
            if d - half > reach {
                continue;
            }
            // Material throughout a cell wholly within reach of a line (an arc's distance here is only a bound).
            if v.hi < 0.0 && p.arc.is_none() && d + half <= reach {
                return Some(centre);
            }
            let k = (0..3).max_by(|&i, &j| (cell[i].hi - cell[i].lo).total_cmp(&(cell[j].hi - cell[j].lo))).unwrap();
            let (lo, hi) = (cell[k].lo, cell[k].hi);
            if hi - lo < floor {
                return Some(centre);
            }
            // A cut that ends flush with a face leaves a sheet of zeros there, and no material.
            if hi - lo < reach && (ink_core::sign::air(field, &self.ctx, cell) || ink_core::sign::none_inside_where_faces_meet(field, &self.ctx, cell)) {
                continue;
            }
            let m = 0.5 * (lo + hi);
            let (mut a, mut b) = (cell, cell);
            a[k] = I::new(lo, m);
            b[k] = I::new(m, hi);
            cells.extend([a, b]);
        }
        None
    }

    fn clear_rec(&self, field: &Tape, p: Piece, reach: f64, depth: u32, slots: &mut Vec<I>) -> bool {
        // Test the field on the centreline and the solid on the expanded
        // box. A user field need not be a Euclidean distance function.
        let expanded = p.bounds(reach);
        if eval::eval_interval_plain_in(field, &self.ctx, expanded, None, slots).lo > reach {
            return true;
        }
        let lower = eval::eval_interval(field, &self.ctx, expanded, None).lo;
        if lower > reach {
            return true;
        }
        if lower > 0.0 {
            let core = p.bounds(0.0);
            if eval::eval_interval_plain_in(field, &self.ctx, core, None, slots).lo > reach || eval::eval_interval(field, &self.ctx, core, None).lo > reach {
                return true;
            }
        }
        let (l, r) = p.split();
        depth > 0 && eval_point(field, &self.ctx, l.b) > reach && self.clear_rec(field, l, reach, depth - 1, slots) && self.clear_rec(field, r, reach, depth - 1, slots)
    }

    /// What is wrong with a finished wire by itself, LENGTH long where it was cut to one: the check every engine's
    /// wire passes (corridors, `elastic`, `slack`, `moving`, `loose`), read from its pieces and never from the
    /// engine's own numbers.
    fn flaw(&self, path: &[Piece], a: Port, b: Port, length: Option<f64>) -> Option<Flaw> {
        const OFF: f64 = 1e-6;
        // Radians: a taut wire's pins may face this far off its way.
        const FACING: f64 = 2e-3;
        let (mut at, mut way, mut may) = (a.point, a.exit, FACING);
        for p in path {
            // Its ways in and out; none for a lead of no length.
            let ways = match p.arc {
                Some((c, axis, r, turn)) => {
                    if !(r >= self.bend * (1. - 1e-9) && turn > 0. && turn < std::f64::consts::PI) {
                        return Some(Flaw::Bend(p.a, r));
                    }
                    let (from, side) = (sub(p.a, c), cross(axis, sub(p.a, c)));
                    let (sin, cos) = libm::sincos(turn);
                    // A nearly straight arc's centre is far off, and so rounded.
                    if !(norm(sub(add(c, add(scale(from, cos), scale(side, sin))), p.b)) <= OFF + 1e-14 * r) {
                        return Some(Flaw::Astray(p.a));
                    }
                    Some((scale(side, 1. / r), scale(sub(scale(side, cos), scale(from, sin)), 1. / r)))
                }
                None => direction(sub(p.b, p.a)).filter(|_| p.length() > OFF).map(|d| (d, d)),
            };
            if !(norm(sub(p.a, at)) <= OFF) || ways.is_some_and(|(first, _)| !(norm(sub(first, way)) <= may)) {
                return Some(Flaw::Astray(p.a));
            }
            at = p.b;
            if let Some((_, last)) = ways {
                (way, may) = (last, OFF);
            }
        }
        if !(norm(sub(at, b.point)) <= OFF && norm(add(way, b.exit)) <= FACING) || length.is_some_and(|l| !((slack::path_length(path) - l).abs() <= OFF)) {
            return Some(Flaw::Astray(b.point));
        }
        let doubles = path.iter().enumerate().find(|(j, piece)| {
            let mut local = std::f64::consts::PI * self.bend;
            path[..*j].iter().rev().any(|before| {
                let clear = apart(*before, **piece, 2.0 * self.radius, local, 26);
                local -= before.length();
                !clear
            })
        });
        doubles.map(|(_, p)| Flaw::Doubled(p.a))
    }

    /// Whether a wire keeps its gap from the others of its make.
    fn clear_of(&self, path: &[Piece], others: &[Vec<Piece>]) -> bool {
        path.iter().all(|&p| others.iter().flatten().all(|&q| apart(q, p, 2.0 * self.radius + self.gap, 0.0, 26)))
    }

    /// Whether a bundle's finished wires, PITCH apart along their pins' rows, are each sound, clear of each other and of the obstacles.
    fn checked(&self, paths: &[Vec<Piece>], a: Port, b: Port, pitch: f64, length: Option<f64>) -> Result<(), slack::Why> {
        for (i, path) in paths.iter().enumerate() {
            let d = pitch * (i as f64 - (paths.len() - 1) as f64 / 2.0);
            match self.flaw(path, a.beside(d), b.beside(d), length) {
                Some(Flaw::Astray(_)) => return Err(slack::Why::Reach),
                Some(Flaw::Bend(..)) => return Err(slack::Why::Bend),
                Some(Flaw::Doubled(_)) => return Err(slack::Why::Crowded),
                None if !self.clear_of(path, &paths[..i]) => return Err(slack::Why::Crowded),
                None => {}
            }
        }
        if self.blocked_in(paths, &mut Vec::new(), &mut Vec::new()).is_some() { Err(slack::Why::Blocked) } else { Ok(()) }
    }

    /// The loom's wires along one corridor: the same corners, each moved along its pins' rows. Each kept its gap
    /// from the wires before it and from those `placed` already.
    fn loom(&self, a: Port, b: Port, pins: usize, pitch: f64, extra: f64, offset: V3, ramp: f64, placed: &[Vec<Piece>]) -> Option<Vec<Vec<Piece>>> {
        let mut paths: Vec<Vec<Piece>> = placed.to_vec();
        for i in 0..pins {
            let d = pitch * (i as f64 - (pins - 1) as f64 / 2.0);
            let (ai, bi) = (a.beside(d), b.beside(d));
            let (start, end) = (ai.point, bi.point);
            let p = add(start, scale(a.exit, a.lead + extra));
            let q = add(end, scale(b.exit, b.lead + extra));
            let mut corners = vec![start, p];
            if offset != [0.0; 3] {
                corners.push(add(add(p, scale(sub(q, p), ramp)), offset));
                corners.push(add(add(q, scale(sub(p, q), ramp)), offset));
            }
            corners.extend([q, end]);
            let path = if norm(sub(a.exit, unit(sub(end, start)))) < 1e-12 && norm(add(b.exit, a.exit)) < 1e-12 && offset == [0.0; 3] {
                rounded(&[start, end], a, b, self.bend)?
            } else {
                rounded(&corners, a, b, self.bend)?
            };
            if self.flaw(&path, ai, bi, None).is_some() || !self.clear_of(&path, &paths) {
                return None;
            }
            paths.push(path);
        }
        Some(paths.split_off(placed.len()))
    }

    fn candidate_with(
        &self,
        state: &mut RouteState,
        a: Port,
        b: Port,
        pins: usize,
        pitch: f64,
        extra: f64,
        offset: V3,
        ramp: f64,
        placed: &[Vec<Piece>],
    ) -> Option<Vec<Vec<Piece>>> {
        let paths = self.loom(a, b, pins, pitch, extra, offset, ramp, placed)?;
        (!self.is_blocked_route(state, &paths)).then_some(paths)
    }

    fn field_blocks(&self, f: &Tape, bounds: [I; 3], paths: &[Vec<Piece>], slots: &mut Vec<I>, choices: &mut Vec<u8>) -> Option<(usize, Piece)> {
        let reach = self.radius + self.gap;
        // Fast reject without initializing or writing branch choices for distant obstacles.
        if eval::eval_interval_plain_in(f, &self.ctx, bounds, None, slots).lo > reach {
            return None;
        }
        choices.clear();
        choices.resize(f.len(), tape::BOTH);
        if eval::eval_interval_plain_in(f, &self.ctx, bounds, Some(choices.as_mut_slice()), slots).lo > reach {
            return None;
        }
        let sub = f.simplify(choices);
        paths.iter().find_map(|path| path.iter().enumerate().find(|&(_, &p)| !self.clear(&sub, p, reach, 13, slots)).map(|(i, p)| (i, *p)))
    }

    fn is_blocked_route(&self, state: &mut RouteState, paths: &[Vec<Piece>]) -> bool {
        use rayon::prelude::*;
        let reach = self.radius + self.gap;
        let Some(bounds) = paths.iter().flatten().map(|p| p.bounds(reach)).reduce(|a, b| std::array::from_fn(|i| interval::hull(a[i], b[i]))) else {
            return false;
        };
        let n = self.fields.len();
        if n == 0 {
            return false;
        }
        // In route() only the boolean blocked/clear outcome matters: checking the
        // previous blocker first rejects consecutive binary-search trials immediately.
        let first = state.last_blocker.min(n - 1);
        if self.field_blocks(&self.fields[first], bounds, paths, &mut state.slots, &mut state.choices).is_some() {
            return true;
        }
        if n >= 64 {
            if let Some(hit) = (0..n).into_par_iter().find_any(|&i| {
                if i == first {
                    return false;
                }
                let mut slots = Vec::new();
                let mut choices = Vec::new();
                self.field_blocks(&self.fields[i], bounds, paths, &mut slots, &mut choices).is_some()
            }) {
                state.last_blocker = hit;
                return true;
            }
            return false;
        }
        for i in 0..n {
            if i == first {
                continue;
            }
            if self.field_blocks(&self.fields[i], bounds, paths, &mut state.slots, &mut state.choices).is_some() {
                state.last_blocker = i;
                return true;
            }
        }
        false
    }

    // Bound the whole loom once. Discard only branches proved inactive
    // throughout this box, then run the same recursive tests on every piece.
    fn blocked_in(&self, paths: &[Vec<Piece>], slots: &mut Vec<I>, choices: &mut Vec<u8>) -> Option<(&Tape, usize, Piece)> {
        use rayon::prelude::*;
        let reach = self.radius + self.gap;
        let bounds = paths.iter().flatten().map(|p| p.bounds(reach)).reduce(|a, b| std::array::from_fn(|i| interval::hull(a[i], b[i])))?;
        if self.fields.len() >= 64 {
            // `find_first` preserves the exact lowest blocking obstacle index deterministically.
            let found = self.fields.par_iter().enumerate().find_first(|(_, f)| {
                let mut s = Vec::new();
                let mut c = Vec::new();
                self.field_blocks(f, bounds, paths, &mut s, &mut c).is_some()
            });
            let (idx, f) = found?;
            let (i, p) = self.field_blocks(f, bounds, paths, slots, choices)?;
            let _ = idx;
            return Some((f.as_ref(), i, p));
        }
        self.fields.iter().find_map(|f| self.field_blocks(f, bounds, paths, slots, choices).map(|(i, p)| (f.as_ref(), i, p)))
    }

    fn route(&self, a: Port, b: Port, pins: usize, pitch: f64, bias: V3) -> Option<Vec<Vec<Piece>>> {
        self.route_with(a, b, pins, pitch, bias, &[])
    }

    /// A loom of pins between two ports, clear of the obstacles and of the wires `placed` already.
    fn route_with(&self, a: Port, b: Port, pins: usize, pitch: f64, bias: V3, placed: &[Vec<Piece>]) -> Option<Vec<Vec<Piece>>> {
        let span = norm(sub(b.point, a.point));
        let extra = self.bend.min(span * 0.1);
        let mut state = RouteState { last_blocker: 0, slots: Vec::new(), choices: Vec::new() };
        for lead in [extra, extra * 0.25, self.bend * 2.0] {
            if let Some(path) = self.candidate_with(&mut state, a, b, pins, pitch, lead, [0.0; 3], 0.0, placed) {
                return Some(path);
            }
        }
        // Grow detours in the preferred direction first, then around
        // the port-to-port axis. Vary ramp length for obstacles near a port.
        let along = direction(sub(b.point, a.point))?;
        let side = direction(cross(along, bias)).or_else(|| direction(cross(along, a.row)))?;
        let up = unit(cross(side, along));
        for ramp in [0.24, 0.14, 0.36] {
            for dir in [up, side, scale(side, -1.0), scale(up, -1.0), unit(add(up, side)), unit(sub(up, side)), unit(sub(side, up)), scale(unit(add(up, side)), -1.0)] {
                let mut lo = 0.0;
                for factor in [0.1, 0.17, 0.25, 0.36, 0.5, 0.75, 1.0] {
                    let mut hi = span * factor;
                    if let Some(mut paths) = self.candidate_with(&mut state, a, b, pins, pitch, self.bend, scale(dir, hi), ramp, placed) {
                        // Refine the last blocked/clear bracket. Keep the
                        // actual successful trial even for non-monotone gaps.
                        for _ in 0..9 {
                            let h = (lo + hi) / 2.0;
                            if let Some(shorter) = self.candidate_with(&mut state, a, b, pins, pitch, self.bend, scale(dir, h), ramp, placed) {
                                hi = h;
                                paths = shorter;
                            } else {
                                lo = h;
                            }
                        }
                        return Some(paths);
                    }
                    lo = hi;
                }
            }
        }
        None
    }

    /// Each wire a route of its own, in pin order, clear of the wires before it: where the pin rows are not
    /// parallel the loom's one corridor crosses its wires, and here a later wire bridges an earlier one. Else
    /// the first wire, from 0, that finds no route.
    fn route_each(&self, a: Port, b: Port, pins: usize, pitch: f64, bias: V3) -> Result<Vec<Vec<Piece>>, usize> {
        let mut placed: Vec<Vec<Piece>> = Vec::with_capacity(pins);
        for i in 0..pins {
            let d = pitch * (i as f64 - (pins - 1) as f64 / 2.0);
            let mut path = self.route_with(a.beside(d), b.beside(d), 1, 0.0, bias, &placed).ok_or(i)?;
            placed.push(path.remove(0));
        }
        Ok(placed)
    }

    /// Where the straight run between the ports first meets material: the point along its first blocked piece
    /// where the blocking field reads least, sampled. For saying where, not for a proof.
    fn blocked_near(&self, a: Port, b: Port, pins: usize, pitch: f64) -> Option<V3> {
        let span = norm(sub(b.point, a.point));
        let paths = self.loom(a, b, pins, pitch, self.bend.min(span * 0.1), [0.0; 3], 0.0, &[])?;
        let (field, _, piece) = self.blocked_in(&paths, &mut Vec::new(), &mut Vec::new())?;
        let at = |k: usize| {
            let t = k as f64 / 64.0;
            match piece.arc {
                None => add(piece.a, scale(sub(piece.b, piece.a), t)),
                Some(_) => {
                    let mut p = piece;
                    let mut u = t;
                    for _ in 0..12 {
                        let (l, r) = p.split();
                        (p, u) = if u < 0.5 { (l, 2.0 * u) } else { (r, 2.0 * u - 1.0) };
                    }
                    p.a
                }
            }
        };
        (0..=64).map(at).min_by(|x, y| eval_point(field, &self.ctx, *x).total_cmp(&eval_point(field, &self.ctx, *y)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wire with two bends is sound, and is not once anything of it is off: whichever engine lays one so, it is refused.
    #[test]
    fn a_finished_wire_is_read_from_its_pieces_alone() {
        let pin = |point, exit| Port { point, exit, row: [0., 0., 1.], lead: 2. };
        let (a, b) = (pin([0.; 3], [1., 0., 0.]), pin([40., 30., 0.], [-1., 0., 0.]));
        let within = |bend| Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.8, gap: 0., bend, by_solid: true };
        let router = within(8.);
        let good = rounded(&[a.point, [20., 0., 0.], [20., 30., 0.], b.point], a, b, 8.).unwrap();
        let long = slack::path_length(&good);
        let flaw = |change: &dyn Fn(&mut Vec<Piece>)| {
            let mut path = good.clone();
            change(&mut path);
            router.flaw(&path, a, b, Some(long))
        };
        assert!(flaw(&|_| ()).is_none());
        let off = |f: Option<Flaw>| matches!(f, Some(Flaw::Astray(_)));
        assert!(off(flaw(&|p| p[2].a[1] += 1e-4)), "a gap");
        assert!(off(flaw(&|p| p[2].b[0] += 1e-4)), "a kink");
        assert!(off(flaw(&|p| p.truncate(4))), "an end short of its pin");
        assert!(off(flaw(&|p| p[1].arc.as_mut().unwrap().3 += 1e-4)), "an arc that turns past its end");
        assert!(off(router.flaw(&good, Port { exit: [0., 1., 0.], ..a }, b, None)), "a pin that faces another way");
        assert!(off(router.flaw(&good, a, b, Some(long + 1e-4))), "longer than it was cut");
        assert!(matches!(within(8.1).flaw(&good, a, b, None), Some(Flaw::Bend(_, r)) if r == 8.), "too tight a bend");
        let end = pin([90., -20., 0.], [-1., 0., 0.]);
        let back = rounded(&[a.point, [60., 0., 0.], [60., 30., 0.], [30., 30., 0.], [30., -20., 0.], end.point], a, end, 8.).unwrap();
        assert!(matches!(router.flaw(&back, a, end, None), Some(Flaw::Doubled(_))), "through itself");
    }

    #[test]
    fn cable_routing_rounds_before_it_checks_clearance() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let offset = g.constant(1.2345);
        let dx = g.sub(x, offset);
        let wall = g.un(UnOp::Abs, dx);
        let z = g.var(Var::Z);
        let height = g.constant(8.0);
        let top = g.sub(z, height);
        let post = g.max(wall, top);
        let a = Port { point: [-50., 0., 0.], exit: [1., 0., 0.], lead: 5., row: [0., 1., 0.] };
        let b = Port { point: [50., 0., 0.], exit: [-1., 0., 0.], ..a };
        let mut router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 1., gap: 0.4, bend: 8., by_solid: false };
        let route = |r: &Router| r.route(a, b, 3, 3., [0., 0., 1.]).unwrap();
        for path in route(&router) {
            assert_eq!(path.len(), 1);
            assert_eq!(path[0].length(), 100.);
        }
        router.fields.push(Arc::new(Tape::new(&g, post)));
        let paths = route(&router);
        for (i, path) in paths.into_iter().enumerate() {
            let first = path[0];
            let last = path[path.len() - 1];
            assert_eq!(first.a, [-50., 3. * (i as f64 - 1.), 0.]);
            assert_eq!(last.b, [50., first.a[1], 0.]);
            assert_eq!(unit(sub(first.b, first.a)), a.exit);
            assert_eq!(unit(sub(last.a, last.b)), b.exit);
            assert!(first.length() >= a.lead && last.length() >= b.lead);
            assert!(path.iter().any(|p| p.arc.is_some()));
            let mut tangent = a.exit;
            let mut point = first.a;
            for p in path {
                assert!(norm(sub(p.a, point)) < 1e-9);
                let at = |t: f64| match p.arc {
                    Some((c, n, r, theta)) => {
                        assert!(r >= router.bend);
                        let f = sub(p.a, c);
                        let (s, cs) = libm::sincos(theta * t);
                        let radial = add(scale(f, cs), scale(cross(n, f), s));
                        (add(c, radial), unit(cross(n, radial)))
                    }
                    None => (add(p.a, scale(sub(p.b, p.a), t)), unit(sub(p.b, p.a))),
                };
                assert!(norm(sub(tangent, at(0.).1)) < 1e-9);
                (point, tangent) = at(1.);
                for j in 0..=500 {
                    let sample = at(j as f64 / 500.).0;
                    assert_eq!(sample[1], first.a[1]);
                    assert!(eval_point(&router.fields[0], &router.ctx, sample) >= router.radius + router.gap);
                }
            }
        }
        router.fields.push(Arc::new(Tape::new(&g, wall)));
        assert!(router.route(a, b, 1, 0., [0., 0., 1.]).is_none());
    }

    /// A box's field as std's box-bounds gives it.
    fn block(g: &mut Graph, lo: V3, hi: V3) -> NodeId {
        let sides: Vec<NodeId> = (0..3)
            .flat_map(|i| {
                let v = g.var([Var::X, Var::Y, Var::Z][i]);
                let (l, h) = (g.constant(lo[i]), g.constant(hi[i]));
                [g.sub(l, v), g.sub(v, h)]
            })
            .collect();
        sides[1..].iter().fold(sides[0], |m, &s| g.max(m, s))
    }

    /// Dogfood round 3, P1-1: an open tray, its pocket cut 1 mm past the rim. In the mouth its value is the cut's
    /// overshoot, under the wire's reach though the walls are 47 mm off, so the value's test refuses the straight run
    /// out; the solid's passes it. With a lid, both refuse.
    #[test]
    fn a_cable_leaves_an_open_box_by_its_solid() {
        let a = Port { point: [0., 0., 20.], exit: [0., 0., 1.], lead: 4., row: [1., 0., 0.] };
        let b = Port { point: [0., 0., 90.], exit: [0., 0., -1.], ..a };
        for (top, open) in [(41., true), (39., false)] {
            let mut g = Graph::new();
            let outer = block(&mut g, [-50., -59., 0.], [50., 59., 40.]);
            let pocket = block(&mut g, [-47.5, -56.5, 3.], [47.5, 56.5, top]);
            let pocket = g.neg(pocket);
            let tray = g.max(outer, pocket);
            let mut router = Router { fields: vec![Arc::new(Tape::new(&g, tray))], ctx: Ctx::new(0., vec![]), radius: 0.7, gap: 0.4, bend: 8., by_solid: false };
            assert!(router.route(a, b, 1, 0., [0., 0., 1.]).is_none(), "top {top}: the value's test");
            router.by_solid = true;
            match router.route(a, b, 1, 0., [0., 0., 1.]) {
                Some(paths) => {
                    assert!(open, "top {top}: a lid is no way out");
                    assert_eq!(paths[0].len(), 1);
                    assert_eq!(paths[0][0].length(), 70.);
                }
                None => {
                    assert!(!open, "top {top}: the open mouth is clear");
                    let near = router.blocked_near(a, b, 1, 0.).unwrap();
                    assert!(near[0] == 0. && near[1] == 0. && (37.0..42.0).contains(&near[2]), "{near:?}");
                }
            }
        }
    }

    /// Dogfood round 3, P1-2: two wires from a header to its twin facing it (rows opposite), to one turned 90 degrees
    /// in the rows' plane, and to one turned 90 degrees about its exit. The loom's one corridor crosses its wires; each
    /// wire routed on its own keeps the bundle's gap from the other along both, piece by piece.
    #[test]
    fn each_wire_between_turned_rows_keeps_its_gap() {
        let a = Port { point: [-50., 0., 0.], exit: [1., 0., 0.], lead: 4., row: [0., 1., 0.] };
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.8, gap: 0.35, bend: 8., by_solid: false };
        for b in [
            Port { point: [50., 0., 0.], exit: [-1., 0., 0.], lead: 4., row: [0., -1., 0.] },
            Port { point: [0., 50., 0.], exit: [0., -1., 0.], lead: 4., row: [1., 0., 0.] },
            Port { point: [50., 0., 0.], exit: [-1., 0., 0.], lead: 4., row: [0., 0., 1.] },
        ] {
            assert!(router.route(a, b, 2, 2.5, [0., 0., 1.]).is_none(), "{:?}", b.row);
            let paths = router.route_each(a, b, 2, 2.5, [0., 0., 1.]).unwrap();
            for (i, path) in paths.iter().enumerate() {
                let d = 2.5 * (i as f64 - 0.5);
                assert!(norm(sub(path[0].a, add(a.point, scale(a.row, d)))) < 1e-9 && norm(sub(path[path.len() - 1].b, add(b.point, scale(b.row, d)))) < 1e-9);
                assert!(path.iter().all(|p| p.arc.is_none_or(|(_, _, r, _)| r >= router.bend)));
            }
            assert!(paths[0].iter().all(|&p| paths[1].iter().all(|&q| apart(p, q, 2. * router.radius + router.gap, 0., 26))), "{:?}", b.row);
        }
    }
}

// Last, so the compiler reads what it hashes after the rest of the crate.
include!(concat!(env!("OUT_DIR"), "/code.rs"));
