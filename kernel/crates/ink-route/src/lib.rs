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
mod ruled;
mod slack;
pub use bunch::{Bunch, DRAWN, ON, is_on, mouth, neat, rim, stands, straight};
use ink_core::V3;
use ink_core::eval::{self, Ctx, eval_point};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::interval::{self, I};
use ink_core::tape::{self, Tape};
use ink_core::v3::{add, cross, direction, dot, mid, norm, scale, sub, unit};
pub use ruled::{Never, never, too_short};
pub use slack::{MOST_ARCS, Why, path_length};
use std::sync::Arc;

/// Where a wire ends: its point, the way it leaves, how far it goes straight, and how the row of pins runs.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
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

// Round boxes out and distances down at the scale of their operands.
const ROUND: f64 = 1e-10;

impl Piece {
    pub fn length(self) -> f64 {
        self.arc.map_or_else(|| norm(sub(self.b, self.a)), |(_, _, r, angle)| r * angle)
    }

    fn sagitta(self) -> f64 {
        self.arc.map_or(0., |(_, _, r, angle)| 2. * r * libm::sin(angle * 0.25).powi(2))
    }

    fn split(self) -> (Self, Self) {
        let mut half = self;
        let centre = match self.arc {
            None => mid(self.a, self.b),
            Some((c, axis, r, angle)) => {
                half.arc = Some((c, axis, r, angle / 2.0));
                // A nearly straight arc can lose its whole bow when the
                // radius is added back to a distant centre.
                add(mid(self.a, self.b), scale(unit(cross(sub(self.b, self.a), axis)), self.sagitta()))
            }
        };
        (Self { b: centre, ..half }, Self { a: centre, ..half })
    }

    /// How far a point is from it.
    pub fn away(self, p: V3) -> f64 {
        let ends = norm(sub(p, self.a)).min(norm(sub(p, self.b)));
        match self.arc {
            None => {
                let along = sub(self.b, self.a);
                let at = (dot(sub(p, self.a), along) / dot(along, along)).clamp(0., 1.);
                if at.is_finite() { norm(sub(p, add(self.a, scale(along, at)))) } else { ends }
            }
            Some((c, axis, r, angle)) => {
                let (from, to) = (sub(self.a, c), sub(p, c));
                let turned = libm::atan2(dot(cross(from, to), axis), dot(from, to)).rem_euclid(std::f64::consts::TAU);
                let up = dot(to, axis);
                if turned <= angle { libm::hypot(norm(sub(to, scale(axis, up))) - r, up) } else { ends }
            }
        }
    }

    /// It in pieces of at most `most` each.
    pub fn cuts(self, most: f64) -> Vec<Self> {
        if !(self.length() > most) {
            return vec![self];
        }
        let (a, b) = self.split();
        [a.cuts(most), b.cuts(most)].concat()
    }

    // Each point of an arc (< pi) is within the sagitta of its chord.
    pub fn bounds(self, pad: f64) -> [I; 3] {
        let sag = self.sagitta();
        std::array::from_fn(|i| {
            let e = sag + pad + ROUND * (1.0 + self.a[i].abs() + self.b[i].abs() + self.length());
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
    parted(a, b, gap, local, depth, false)
}

/// [`apart`], and `closely`: to the very gap, as a proof wants it. A search that is told so lays wires with nothing between
/// them and their gap, which no later claim of it can settle.
fn parted(a: Piece, b: Piece, gap: f64, local: f64, depth: u32, closely: bool) -> bool {
    if local >= a.length() + b.length() {
        return true;
    }
    let x = a.bounds(0.0);
    let y = b.bounds(0.0);
    if (0..3).map(|i| (x[i].lo - y[i].hi).max(y[i].lo - x[i].hi).max(0.0).powi(2)).sum::<f64>() > gap * gap {
        return true;
    }
    // Boxes of two arcs side by side on a slant only part once they are cut as short as what is left between them. Seen
    // from between their chords they part as soon as their bows are less than that. Along any direction at all they are no
    // nearer than they look, so how well it is found is only a matter of speed.
    let error = ROUND * (1. + norm(a.a) + norm(a.b) + norm(b.a) + norm(b.b));
    let across = || {
        let (_, on) = between([a.a, a.b], [b.a, b.b]);
        let (_, by) = between([b.a, b.b], [on, on]);
        let n = unit(sub(by, on));
        dot(n, b.a).min(dot(n, b.b)) - dot(n, a.a).max(dot(n, a.b)) - a.sagitta() - b.sagitta() - error
    };
    if closely && across() > gap {
        return true;
    }
    // Two ends this near are no farther apart however they are cut.
    if depth == 0 || local <= 0. && [a.a, a.b].iter().any(|p| [b.a, b.b].iter().any(|q| norm(sub(*p, *q)) + error <= gap)) {
        return false;
    }
    if a.length() > b.length() {
        let (l, r) = a.split();
        parted(l, b, gap, local - r.length(), depth - 1, closely) && parted(r, b, gap, local, depth - 1, closely)
    } else {
        let (l, r) = b.split();
        parted(a, l, gap, local, depth - 1, closely) && parted(a, r, gap, local - l.length(), depth - 1, closely)
    }
}

/// How near two paths come, by their middle lines, and where on the first, if that is under `most`.
pub fn nearest(a: &[Piece], b: &[Piece], most: f64) -> Option<(f64, V3)> {
    // To a hundredth of a micron: a bend this near its chord is taken for it.
    const FINE: f64 = 1e-5;
    fn off(p: Piece) -> f64 {
        p.arc.map_or(0.0, |(_, _, r, angle)| r * (1.0 - libm::cos(0.5 * angle)))
    }
    fn within(a: Piece, b: Piece, best: &mut (f64, V3)) {
        let ((chords, at), x, y) = (between([a.a, a.b], [b.a, b.b]), off(a), off(b));
        if chords - x - y >= best.0 {
            return;
        }
        if x + y <= FINE {
            if chords < best.0 {
                *best = (chords, at);
            }
            return;
        }
        let ([p, q], other, turned) = if x > y { (a.split().into(), b, false) } else { (b.split().into(), a, true) };
        for half in [p, q] {
            if turned { within(other, half, best) } else { within(half, other, best) }
        }
    }
    let boxes = |path: &[Piece]| -> Vec<[I; 3]> { path.iter().map(|p| p.bounds(0.0)).collect() };
    let (of_a, of_b, mut best) = (boxes(a), boxes(b), (most, [f64::NAN; 3]));
    for (p, x) in a.iter().zip(&of_a) {
        for (q, y) in b.iter().zip(&of_b) {
            if (0..3).all(|i| x[i].lo - y[i].hi < best.0 && y[i].lo - x[i].hi < best.0) {
                within(*p, *q, &mut best);
            }
        }
    }
    (best.0 < most).then_some(best)
}

/// How near two segments come, and where on the first.
fn between([a, b]: [V3; 2], [c, d]: [V3; 2]) -> (f64, V3) {
    let foot = |p: V3, [a, b]: [V3; 2]| {
        let (u, w) = (sub(b, a), sub(p, a));
        let along = if dot(u, u) > 0.0 { (dot(w, u) / dot(u, u)).clamp(0.0, 1.0) } else { 0.0 };
        (norm(sub(w, scale(u, along))), add(a, scale(u, along)))
    };
    let ends = [(foot(a, [c, d]).0, a), (foot(b, [c, d]).0, b), foot(c, [a, b]), foot(d, [a, b])];
    let ends = ends.into_iter().min_by(|x, y| x.0.total_cmp(&y.0)).expect("four ends");
    // Within both, where they are not parallel.
    let (u, v, w) = (sub(b, a), sub(d, c), sub(c, a));
    let n = cross(u, v);
    let nn = dot(n, n);
    let (s, t) = (dot(cross(w, v), n), dot(cross(w, u), n));
    let inside = |x: f64| (0.0..=nn).contains(&x);
    let apart = dot(w, n).abs() / nn.sqrt();
    if nn > 0.0 && inside(s) && inside(t) && apart < ends.0 { (apart, add(a, scale(u, s / nn))) } else { ends }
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

/// Whether no material of the solid lies within `reach` of the piece, shown in at most `cells` cells of space, over all of a context's
/// stretch of time: not shown is not the same as blocked.
pub fn shown_clear(field: &Tape, ctx: &Ctx, p: Piece, reach: f64, cells: usize) -> bool {
    blockage(field, ctx, p, reach, cells, Check::Clearance).is_none()
}

enum Check {
    // Only an interior cell can refuse a fixed lead early.
    Material,
    // Every unresolved cell counts against a clearance proof.
    Clearance,
    // Refine in space down to the uncertainty left by motion. At a
    // single pose or the last time slice, only the cell budget limits it.
    Refine(f64),
    // Try subdivision alone before searching for flush cuts.
    Moving,
}

fn finest(reach: f64) -> f64 {
    reach / 64.
}

fn blockage(field: &Tape, ctx: &Ctx, p: Piece, reach: f64, most: usize, check: Check) -> Option<V3> {
    let floor = if let Check::Refine(by) = check { by } else { finest(reach) };
    let count_open = !matches!(check, Check::Material);
    let seams = !matches!(check, Check::Moving);
    // Allow for rounding in both the cell and the distance to the
    // chord. A circle also spends precision on its radius, which can
    // dwarf the entire piece. Then the chord alone gives the bound.
    let error = ROUND * (1. + norm(p.a) + norm(p.b) + p.length() + reach);
    let sag = p.sagitta();
    let circle = p.arc.filter(|&(_, _, r, _)| sag > ROUND * r);
    let near = |x: V3| -> f64 {
        let (d, w) = (sub(p.b, p.a), sub(x, p.a));
        let t = (dot(w, d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
        let chord = norm(sub(w, scale(d, t))) - sag;
        let Some((c, axis, r, _)) = circle else { return chord };
        let q = sub(x, c);
        let h = dot(q, axis);
        let ring = libm::hypot(norm(sub(q, scale(axis, h))) - r, h);
        chord.max(ring - ROUND * r)
    };
    let bound = ink_core::sign::obstacle_cells(field, ctx);
    let mut cells = vec![p.bounds(reach)];
    let mut spent = 0;
    while let Some(cell) = cells.pop() {
        spent += 1;
        if spent > most {
            return count_open.then(|| std::array::from_fn(|i| 0.5 * (cell[i].lo + cell[i].hi)));
        }
        let centre: V3 = std::array::from_fn(|i| 0.5 * (cell[i].lo + cell[i].hi));
        let half = error + 0.5 * (0..3).map(|i| (cell[i].hi - cell[i].lo).powi(2)).sum::<f64>().sqrt();
        let d = near(centre);
        if d - half > reach {
            continue;
        }
        let obstacle = bound(cell);
        let v = obstacle.bound;
        if v.lo > 0.0 {
            continue;
        }
        // Material throughout a cell wholly within reach of a line (an arc's distance here is only a bound).
        if v.hi < 0.0 && p.arc.is_none() && d + half <= reach {
            return Some(centre);
        }
        let k = (0..3).max_by(|&i, &j| (cell[i].hi - cell[i].lo).total_cmp(&(cell[j].hi - cell[j].lo))).unwrap();
        let (lo, hi) = (cell[k].lo, cell[k].hi);
        let m = 0.5 * (lo + hi);
        if !(lo < m && m < hi) || hi - lo < floor {
            if !count_open {
                continue;
            }
            return Some(centre);
        }
        // A cut that ends flush with a face leaves a sheet of zeros there, and no material.
        if seams && hi - lo < reach && obstacle.air() {
            continue;
        }
        let (mut a, mut b) = (cell, cell);
        a[k] = I::new(lo, m);
        b[k] = I::new(m, hi);
        cells.extend([a, b]);
    }
    None
}

struct RouteState {
    last_blocker: usize,
    slots: Vec<I>,
    choices: Vec<u8>,
}

impl Router {
    fn clear(&self, field: &Tape, p: Piece, reach: f64, motion: f64, slots: &mut Vec<I>) -> bool {
        let depth = 13;
        let (a, b) = (eval_point(field, &self.ctx, p.a), eval_point(field, &self.ctx, p.b));
        if !(a > 0. && b > 0.) {
            return false;
        }
        if a > reach && b > reach {
            if self.clear_rec(field, p, reach, depth, slots) {
                return true;
            }
            if motion > 0. && self.by_solid && self.clear_by_slope(field, p, reach, depth) {
                return true;
            }
        }
        if !self.by_solid {
            return false;
        }
        if motion > 0. {
            // Most pieces clear by subdivision alone. When motion still
            // dominates a cell this small, halve time first.
            if blockage(field, &self.ctx, p, reach, SOLID_CELLS, Check::Moving).is_none() {
                return true;
            }
            if motion > finest(reach) {
                return false;
            }
        }
        blockage(field, &self.ctx, p, reach, SOLID_CELLS, Check::Refine(motion)).is_none()
    }

    /// Centre of the first cell that could not be cleared. Split the padded box along its longest side,
    /// dropping each cell where the field shows no material or the cell lies farther than reach from the piece.
    /// A cell still open at a sixty-fourth of the reach, or past SOLID_CELLS, is blocked: this can refuse a
    /// clear piece, never pass a blocked one.
    fn blocked_at(&self, field: &Tape, p: Piece, reach: f64) -> Option<V3> {
        blockage(field, &self.ctx, p, reach, SOLID_CELLS, Check::Clearance)
    }

    // Where the box around a wire catches a corner of another, bound
    // the field along the arc instead. Its Lipschitz bound on the whole
    // expanded box covers every point within reach of the arc.
    fn clear_by_slope(&self, field: &Tape, p: Piece, reach: f64, depth: u32) -> bool {
        let slope = interval::lipschitz(&eval::eval_interval_grad(field, &self.ctx, p.bounds(reach)));
        let need = interval::mul_o(I::point(reach), I::point(slope)).hi;
        need.is_finite() && self.above(field, p, need.max(reach), depth)
    }

    fn above(&self, field: &Tape, p: Piece, need: f64, depth: u32) -> bool {
        if eval::eval_interval(field, &self.ctx, p.bounds(0.), None).lo > need {
            return true;
        }
        let (l, r) = p.split();
        depth > 0 && eval_point(field, &self.ctx, l.b) > need && self.above(field, l, need, depth - 1) && self.above(field, r, need, depth - 1)
    }

    fn clear_rec(&self, field: &Tape, p: Piece, reach: f64, depth: u32, slots: &mut Vec<I>) -> bool {
        // Test the field on the centreline and the solid on the expanded
        // box. A user field need not be a Euclidean distance function.
        let expanded = p.bounds(reach);
        let lower = eval::eval_interval_plain_in(field, &self.ctx, expanded, None, slots).lo;
        if lower > reach {
            return true;
        }
        if lower > 0.0 {
            let core = p.bounds(0.0);
            if eval::eval_interval_plain_in(field, &self.ctx, core, None, slots).lo > reach {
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
        paths.iter().find_map(|path| path.iter().enumerate().find(|&(_, &p)| !self.clear(&sub, p, reach, 0., slots)).map(|(i, p)| (i, *p)))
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

    /// Arcs that run beside each other on a slant, and across: shown apart up to the gap there is, and never past it.
    #[test]
    fn arcs_are_shown_apart_by_no_more_than_they_are() {
        let arc = |c: V3, tilt: f64, r: f64, from: f64, angle: f64| {
            let (sin, cos) = libm::sincos(tilt);
            let (u, v) = ([0.6, 0.8, 0.], [-0.8 * cos, 0.6 * cos, sin]);
            let at = move |t: f64| add(c, scale(add(scale(u, libm::cos(t)), scale(v, libm::sin(t))), r));
            (Piece { a: at(from), b: at(from + angle), arc: Some((c, cross(u, v), r, angle)) }, move |k: usize| at(from + angle * k as f64 / 400.))
        };
        let (a, on_a) = arc([0.; 3], 0., 20., 0.2, 0.5);
        let mut depths = 0;
        for (shift, tilt, r) in [([0., 0., 1.5], 0., 20.), ([0., 0., 1.5], 1e-8, 20.), ([0.3, 0.4, 1.4], 0.05, 20.), ([0., 0., 0.], 0., 21.5), ([0.2, -0.1, 2.], 0.6, 19.)] {
            let (b, on_b) = arc(shift, tilt, r, 0.25, 0.5);
            let true_gap = (0..=400).flat_map(|i| (0..=400).map(move |j| (i, j))).map(|(i, j)| norm(sub(on_a(i), on_b(j)))).fold(f64::INFINITY, f64::min);
            assert!(!parted(a, b, true_gap + 1e-6, 0., 26, true), "{shift:?} are {true_gap} apart");
            // Sampled, it is over what it is by under a sag of a step.
            let shown = (0..26).find(|&d| parted(a, b, true_gap - 1e-3, 0., d, true));
            depths = depths.max(shown.unwrap_or_else(|| panic!("{shift:?} are not shown {true_gap} apart")));
        }
        assert!(depths <= 14, "{depths} halvings");
    }

    #[test]
    fn the_reach_box_of_half_a_bow_can_extend_past_the_whole_bows_box() {
        let h = 5. / std::f64::consts::SQRT_2;
        let p = Piece { a: [-h, 0., 0.], b: [h, 0., 0.], arc: Some(([0., h, 0.], [0., 0., 1.], 5., std::f64::consts::FRAC_PI_2)) };
        let reach = 0.2;
        let edge = p.bounds(reach)[1].lo - 1e-8;
        assert!(p.split().0.bounds(reach)[1].lo < edge);
        // The plane just beyond the bow can be discarded on the first
        // box, but is needed by clear_rec on a half of the bow.
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let [edge, scale, two] = [edge, 1e10, 2.].map(|v| g.constant(v));
        let d = g.sub(y, edge);
        let plane = g.mul(scale, d);
        let twice = g.mul(two, x);
        let (a, b) = (g.add(x, two), g.sub(two, twice));
        let wedge = g.max(a, b);
        let field = g.min(plane, wedge);
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: reach, gap: 0., bend: 1., by_solid: false };
        assert!(!router.clear(&Tape::new(&g, field), p, reach, 0., &mut Vec::new()));
    }

    #[test]
    fn clearance_along_the_wire_accounts_for_the_slope_of_the_field() {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let plane = g.sub(x, y);
        let field = Tape::new(&g, plane);
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.2, gap: 0., bend: 1., by_solid: true };
        // Both centrelines read above 0.2. The plane is only that
        // value divided by sqrt(2) away, and clips the second wire.
        for (value, clear) in [(0.3, true), (0.25, false)] {
            let path = Piece { a: [value, 0., 0.], b: [value + 1., 1., 0.], arc: None };
            assert_eq!(router.clear_by_slope(&field, path, 0.2, 13), clear);
            assert_eq!(router.clear(&field, path, 0.2, 0.01, &mut Vec::new()), clear);
        }
    }

    #[test]
    fn a_motion_that_two_things_share_is_counted_once() {
        // A plane that stays 8 mm below the wire: what it is moved by and moved back by is the same, written two ways.
        let mut g = Graph::new();
        let (y, t) = (g.var(Var::Y), g.var(Var::T));
        let [two, far, eight] = [2., 50., 8.].map(|x| g.constant(x));
        let twice = g.mul(two, t);
        let [once, sin, cos] = [(UnOp::Sin, twice), (UnOp::Sin, t), (UnOp::Cos, t)].map(|(op, x)| g.un(op, x));
        let product = g.mul(sin, cos);
        let again = g.mul(two, product);
        let still = g.sub(once, again);
        let moved = g.mul(far, still);
        let plane = g.add(y, eight);
        let shaken = g.add(plane, moved);
        let ctx = Ctx { t_span: Some((0., 0.3)), ..Ctx::new(0., vec![]) };
        let wire = |y: f64| Piece { a: [0., y, 0.], b: [1., y, 0.], arc: None };
        let clear = |y: f64| shown_clear(&Tape::new(&g, shaken), &ctx, wire(y), 1., SOLID_CELLS);
        assert_eq!([0., -7.5].map(clear), [true, false]);
    }

    #[test]
    fn a_wire_along_a_sloping_face_can_be_closer_than_a_search_cell() {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let edge = g.sub(x, y);
        let half = g.constant(0.5);
        let face = g.mul(edge, half);
        let field = Tape::new(&g, face);
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 1., gap: 0., bend: 1., by_solid: true };
        for (distance, clear) in [(1.01, true), (0.999, false)] {
            let x = distance * std::f64::consts::SQRT_2;
            let path = Piece { a: [x, 0., 0.], b: [x + 0.25, 0.25, 0.], arc: None };
            for motion in [0., 0.001] {
                assert_eq!(router.clear(&field, path, 1. + motion, motion, &mut Vec::new()), clear);
            }
        }
    }

    #[test]
    fn splitting_a_nearly_straight_arc_keeps_its_bow() {
        // The bow of this 1 mm chord is 1.25e-9 mm, less than the
        // spacing of doubles at the centre. It clips the plane.
        let p = Piece { a: [-0.5, 0., 0.], b: [0.5, 0., 0.], arc: Some(([0., 1e8, 0.], [0., 0., 1.], 1e8, 1e-8)) };
        let mut g = Graph::new();
        let (y, at) = (g.var(Var::Y), g.constant(0.2 + 8e-10));
        let plane = g.add(y, at);
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.2, gap: 0., bend: 1., by_solid: true };
        assert!(!router.clear(&Tape::new(&g, plane), p, 0.2, 0.01, &mut Vec::new()));
    }

    #[test]
    fn an_arc_never_clears_a_solid_at_its_bow() {
        let ctx = Ctx::new(0., vec![]);
        for r in [1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9] {
            let h = f64::sqrt(r * r - 0.25);
            let angle = 2. * libm::asin(0.5 / r);
            let p = Piece { a: [-0.5, 0., 0.], b: [0.5, 0., 0.], arc: Some(([0., h, 0.], [0., 0., 1.], r, angle)) };
            // The centre of this speck is just within reach below
            // the bow. Use the chord to find it independently.
            for reach in [1e-6, 1.02e-6, 1e-5, 1e-4, 1e-3, 0.01, 0.2] {
                let mut g = Graph::new();
                let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
                let at = g.constant(0.25 / (r + h) + 0.999 * reach);
                let dy = g.add(y, at);
                let [x, y, z] = [x, dy, z].map(|v| g.un(UnOp::Abs, v));
                let xz = g.max(x, z);
                let xyz = g.max(xz, y);
                let width = g.constant(1e-4 * reach);
                let block = g.sub(xyz, width);
                let field = Tape::new(&g, block);
                assert!(!shown_clear(&field, &ctx, p, reach, SOLID_CELLS), "radius {r}, reach {reach}");
                assert!(shown_clear(&field, &ctx, p, reach / 2., SOLID_CELLS), "radius {r}, reach {reach}");
            }
        }
    }

    #[test]
    fn motion_may_defer_a_flush_cut_but_never_pass_a_thin_wall() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let at = g.constant(0.125);
        let (left, right) = (g.sub(x, at), g.sub(at, x));
        let seam = g.max(left, right);
        let thin = g.constant(1e-6);
        let wall = g.sub(seam, thin);
        let path = Piece { a: [-1., 0., 0.], b: [1., 0., 0.], arc: None };
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.2, gap: 0., bend: 1., by_solid: true };
        let clear = |f, motion| router.clear(&Tape::new(&g, f), path, 0.2, motion, &mut Vec::new());
        assert!(!clear(seam, 0.1));
        assert!(clear(seam, 0.001));
        assert!(clear(seam, 0.));
        assert!(!clear(wall, 0.1));
        assert!(!clear(wall, 0.001));
        assert!(!clear(wall, 0.));
    }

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
