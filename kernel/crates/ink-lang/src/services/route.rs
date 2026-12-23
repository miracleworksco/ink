//! Find a clear corridor for a row of pins, then relax the loom inside it.
//! Both passes check the actual pieces, including the leads, over their
//! whole length. No sampling pitch to step over a thin wall.
mod elastic;
mod folds;
mod moving;
mod slack;
use super::*;
use ink_core::v3::{add, cross, direction, dot, mid, norm, scale, sub, unit};

#[derive(Clone, Copy)]
struct Port {
    point: V3,
    exit: V3,
    lead: f64,
    row: V3,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Piece {
    a: V3,
    b: V3,
    // For a bend, (centre, unit axis, radius, positive angle in radians).
    arc: Option<(V3, V3, f64, f64)>,
}

impl Piece {
    fn length(self) -> f64 {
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
    fn bounds(self, pad: f64) -> [I; 3] {
        let sag = self.arc.map_or(0.0, |(_, _, r, angle)| 2.0 * r * (angle * 0.25).sin().powi(2));
        std::array::from_fn(|i| {
            let e = sag + pad + 1e-10 * (1.0 + self.a[i].abs() + self.b[i].abs() + self.length());
            I::new(self.a[i].min(self.b[i]) - e, self.a[i].max(self.b[i]) + e)
        })
    }

    fn value(self, g: &mut Graph) -> Value {
        fn number(g: &mut Graph, x: f64) -> Value {
            Value::Field(g.constant(x), None)
        }
        fn point(g: &mut Graph, p: V3) -> Value {
            Value::list(p.into_iter().map(|x| number(g, x)).collect())
        }
        Value::list(match self.arc {
            None => vec![number(g, 0.0), number(g, self.length()), point(g, self.a), point(g, self.b)],
            Some((c, axis, r, angle)) => {
                vec![number(g, 1.0), number(g, self.length()), point(g, c), point(g, axis), number(g, r), point(g, unit(sub(self.a, c))), number(g, angle), number(g, r)]
            }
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
        pieces.push(Piece { a: end, b: start, arc: Some((centre, axis, radius, norm(n).atan2(cos))) });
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

/// Why a route was refused: a bought length's trouble (and the shortest clear route found), where the straight
/// run meets material, or, between turned pin rows, the wire (from 0) of how many that finds no route clear of
/// those before it.
struct Refusal {
    why: Option<(slack::Why, Option<f64>)>,
    near: Option<V3>,
    wire: Option<(usize, usize)>,
}

/// A route as it is kept: a bundle's wires, one folded ribbon, or a bundle followed as its ends move.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Laid {
    Wires(Vec<Vec<Piece>>),
    Folded(Vec<folds::Part>),
    /// A cable whose ends move (`moving`).
    Followed(moving::Followed),
}

static ROUTE_CACHE: std::sync::Mutex<Vec<(u128, Laid)>> = std::sync::Mutex::new(Vec::new());
const ROUTE_CACHE_MAX: usize = 64;

/// The route kept for this key, in memory or on disk, or found now and kept.
fn kept_route<E>(key: Option<u128>, find: impl FnOnce() -> Result<Laid, E>) -> Result<Laid, E> {
    let Some(key) = key else { return find() };
    let cache = || ROUTE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache().iter().find(|k| k.0 == key) {
        return Ok(hit.1.clone());
    }
    let disk_key = ink_kernel::cache::enabled().then(|| {
        let mut fp = graph::Fingerprint::default();
        fp.key(crate::code()).key(key);
        fp.value()
    });
    let laid = match disk_key.and_then(|k| ink_kernel::cache::load::<Laid>("route-pieces", k)) {
        Some(laid) => laid,
        None => {
            let laid = find()?;
            if let Some(k) = disk_key {
                ink_kernel::cache::store("route-pieces", k, &laid);
            }
            laid
        }
    };
    let mut cache = cache();
    if !cache.iter().any(|k| k.0 == key) {
        if cache.len() >= ROUTE_CACHE_MAX {
            cache.remove(0);
        }
        cache.push((key, laid.clone()));
    }
    Ok(laid)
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
                    let ring = (norm(sub(q, scale(axis, h))) - r).hypot(h);
                    let sag = 2.0 * r * (angle * 0.25).sin().powi(2);
                    ring.max(seg(p.a, p.b) - sag)
                }
            }
        };
        let mut cells = vec![p.bounds(reach)];
        let mut spent = 0;
        while let Some(cell) = cells.pop() {
            spent += 1;
            if spent > SOLID_CELLS {
                return false;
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
                return false;
            }
            let k = (0..3).max_by(|&i, &j| (cell[i].hi - cell[i].lo).total_cmp(&(cell[j].hi - cell[j].lo))).unwrap();
            let (lo, hi) = (cell[k].lo, cell[k].hi);
            if hi - lo < floor {
                return false;
            }
            let m = 0.5 * (lo + hi);
            let (mut a, mut b) = (cell, cell);
            a[k] = I::new(lo, m);
            b[k] = I::new(m, hi);
            cells.extend([a, b]);
        }
        true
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

    fn separated(&self, path: &[Piece], paths: &[Vec<Piece>]) -> bool {
        for (j, &piece) in path.iter().enumerate() {
            let mut local = std::f64::consts::PI * self.bend;
            for &prev in path[..j].iter().rev() {
                if !apart(prev, piece, 2.0 * self.radius, local, 26) {
                    return false;
                }
                local -= prev.length();
            }
            if paths.iter().flatten().any(|&other| !apart(other, piece, 2.0 * self.radius + self.gap, 0.0, 26)) {
                return false;
            }
        }
        true
    }

    /// The loom's wires along one corridor: the same corners, each moved along its pins' rows. Each kept its gap
    /// from the wires before it and from those `placed` already.
    fn loom(&self, a: Port, b: Port, pins: usize, pitch: f64, extra: f64, offset: V3, ramp: f64, placed: &[Vec<Piece>]) -> Option<Vec<Vec<Piece>>> {
        let mut paths: Vec<Vec<Piece>> = placed.to_vec();
        for i in 0..pins {
            let d = pitch * (i as f64 - (pins - 1) as f64 / 2.0);
            let start = add(a.point, scale(a.row, d));
            let end = add(b.point, scale(b.row, d));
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
            if !self.separated(&path, &paths) {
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
        choices.resize(f.len(), crate::tape::BOTH);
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
    pub(super) fn blocked_in(&self, paths: &[Vec<Piece>], slots: &mut Vec<I>, choices: &mut Vec<u8>) -> Option<(&Tape, usize, Piece)> {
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
            let (ai, bi) = (Port { point: add(a.point, scale(a.row, d)), ..a }, Port { point: add(b.point, scale(b.row, d)), ..b });
            let mut path = self.route_with(ai, bi, 1, 0.0, bias, &placed).ok_or(i)?;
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

/// A length a cable needs, rounded up to a tenth.
fn mm(x: f64) -> String {
    if x < 1e12 { format!("{:.1} mm", (x * 10.0 - 1e-9).ceil() / 10.0) } else { format!("{x:e} mm") }
}

/// The length a cable was given, in the fewest decimals that say it to the nanometre and as less than what it needs.
fn given(x: f64, need: f64) -> String {
    let says = |s: &String| s.parse().is_ok_and(|v: f64| (v - x).abs() < 1e-6 && v < need);
    if x < 1e12 { (1..=17).map(|d| format!("{x:.d$}")).find(says).unwrap_or_else(|| x.to_string()) + " mm" } else { format!("{x:e} mm") }
}

impl Doc {
    fn route_number(&mut self, e: &Sexp, v: &Value) -> R<f64> {
        let f = self.as_field(v.clone(), e)?;
        let n = self.const_of(e, f)?;
        if !n.is_finite() {
            return Err(self.err(e, "routing needs finite dimensions and directions"));
        }
        Ok(n)
    }

    fn route_vector(&mut self, e: &Sexp, v: &Value) -> R<V3> {
        Ok(self.route_live(e, v, false)?.0)
    }

    /// A point or direction, as numbers and as formulas. Where `live` a coordinate may read t (a port on a moving
    /// part): it is read where the model loads.
    fn route_live(&mut self, e: &Sexp, v: &Value, live: bool) -> R<(V3, [NodeId; 3])> {
        let Value::Vec(v) = v else { return Err(self.err(e, "expected a 3D point or direction")) };
        let [x, y, z] = v.as_slice() else { return Err(self.err(e, "expected a 3D point or direction")) };
        let mut out = [0.0; 3];
        let mut nodes = [0; 3];
        for (i, c) in [x, y, z].into_iter().enumerate() {
            let f = self.as_field(c.clone(), e)?;
            nodes[i] = f;
            if live && self.g.depends_on_t(f) && !self.g.depends_on_spatial(f) {
                let t0 = self.load_ctx_for(&[f]).t;
                let t0 = self.g.constant(t0);
                let at_load = self.g.subst(f, &[(Var::T, t0)]);
                out[i] = self.route_number(e, &Value::Field(at_load, None))?;
            } else {
                out[i] = self.route_number(e, c)?;
            }
        }
        Ok((out, nodes))
    }

    /// A connector's port where the model loads, and its point, exit and row as formulas. What params it reads are
    /// noted as a cable's (`by_cable`).
    fn route_port(&mut self, e: &Sexp, env: &mut Env) -> R<(Port, [[NodeId; 3]; 3])> {
        let port = self.list(e, env)?;
        let [point, exit, lead, row] = port.as_slice() else { return Err(self.err(e, "expected (cable-port point exit lead row)")) };
        let lead = self.route_number(e, lead)?;
        self.by_cable(|me| {
            let (point, p) = me.route_live(e, point, true)?;
            let (exit, x) = me.route_live(e, exit, true)?;
            let exit = unit(exit);
            let (row, r) = me.route_live(e, row, true)?;
            let row = unit(row);
            if exit == [0.0; 3] || row == [0.0; 3] || dot(exit, row).abs() > 1e-8 || lead < 0.0 {
                return Err(me.err(e, "cable-port needs perpendicular exit and row directions and a nonnegative lead"));
            }
            Ok((Port { point, exit, lead, row }, [p, x, r]))
        })
    }

    fn ports_read_t(&self, end: &[[NodeId; 3]; 3]) -> bool {
        end.iter().flatten().any(|&n| self.g.depends_on_t(n))
    }

    /// What moves a cable over a range known here: the param a viewer sweeps, where its ports or obstacles read
    /// it, or t, where its ports do and the motion is stated. With it the values its ports are read at, and where its
    /// obstacles are: over all they range over (`load_scope`) but the drive. None: it is laid out once.
    fn route_drive(&mut self, e: &Sexp, ends: &[[[NodeId; 3]; 3]; 2], obstacles: &[NodeId], over: &Ctx) -> R<Option<(moving::Drive, Ctx, Ctx)>> {
        let ports: Vec<NodeId> = ends.iter().flatten().flatten().copied().collect();
        let read = [ports.as_slice(), obstacles].concat();
        let reads_t = ends.iter().any(|x| self.ports_read_t(x));
        let (mut still, mut around) = (Ctx::new(0.0, self.load_params()), over.clone());
        let swept = self.sweeping().cloned();
        // By its whole name: this runs in std, which sees none of the model's.
        let param = swept.and_then(|s| Some((self.params.iter().position(|p| p.name == s.name)?, s))).filter(|(k, _)| self.params_read(&read).contains(k));
        let mut drive = if let Some((k, s)) = param {
            (still.t, around.t) = (s.t, s.t);
            // A cable that follows t too is held at the moment, and its obstacles with it.
            around.t_span = over.t_span.filter(|_| !reads_t).map(|(a, b)| (a.min(s.t), b.max(s.t)));
            around.p_spans = ink_core::eval::ParamSpans::new(over.p_spans.iter().filter(|x| x.k != k as u32).map(|x| (x.k, x.span)));
            moving::Drive { var: Var::Param(k as u32), lo: s.lo, hi: s.hi, at: still.params[k], tol: self.params[k].tol.map_or((0.0, 0.0), |(a, b)| (a.min(0.0), b.max(0.0))) }
        } else {
            let file = crate::Scope { file: self.running.last().copied().unwrap_or(self.scope.file) };
            let Some((a, b)) = self.span_of(file).filter(|_| reads_t) else { return Ok(None) };
            around.t_span = None;
            moving::Drive { var: Var::T, lo: a.min(0.0), hi: b.max(0.0), at: 0.0, tol: (0.0, 0.0) }
        };
        let name = self.drive_name(&drive);
        if !(drive.lo < drive.hi) {
            return Ok(None);
        }
        drive.at = drive.at.clamp(drive.lo, drive.hi);
        if !(moving::LONG[0]..=moving::LONG[1]).contains(&(drive.hi - drive.lo)) {
            return Err(self.err(e, format!("a cable does not follow {name} in [{:e}, {:e}]: the range is too narrow or too wide to work out a motion over", drive.lo, drive.hi)));
        }
        // Where a solve puts its unknowns is known here for one moment alone (an estimate's is always 0).
        let moves = |&&i: &&usize| {
            let s = &self.solves[i];
            match drive.var {
                Var::Param(k) => s.reads.contains(&(k as usize)) || s.on_t && still.t != 0.0,
                _ => s.on_t,
            }
        };
        if self.solves_read(&read).iter().filter(moves).any(|&i| crate::estimate::Estimate::of(&self.ext[self.solves[i].ext]).is_none()) {
            return Err(self.err_hint(
                e,
                format!("a cable does not follow {name} where a solve reads it: what the cable runs to or past is placed by one"),
                Some("place the ports and obstacles by formulas of it, or leave what the solve moves out of the obstacles".into()),
            ));
        }
        Ok(Some((drive, still, around)))
    }

    /// A port as formulas of the drive alone, all else at the values the model loads with.
    fn route_end(&mut self, nodes: [[NodeId; 3]; 3], lead: f64, drive: &moving::Drive, still: &Ctx) -> moving::End {
        let read = self.params_read(&nodes.concat());
        let mut held: Vec<(Var, NodeId)> =
            read.into_iter().map(|k| (Var::Param(k as u32), still.params[k])).filter(|(v, _)| *v != drive.var).map(|(v, x)| (v, self.g.constant(x))).collect();
        if drive.var != Var::T {
            let t = self.g.constant(still.t);
            held.push((Var::T, t));
        }
        let nodes = nodes.map(|v| v.map(|n| self.g.subst(n, &held)));
        moving::End::new(&self.g, nodes, lead)
    }

    /// Where the model's own file asks for the cable, the innermost call from outside std: its file, line and
    /// scope, and how it is said.
    fn route_site(&self) -> (Arc<str>, u32, Scope, String) {
        let (file, line) = match self.calls.iter().rev().find(|c| &*c.1 != "std") {
            Some((_, file, line)) => (file.clone(), *line),
            None => (self.file.clone(), 0),
        };
        let scope = self.files.iter().position(|f| *f.name == *file).map_or(self.scope, |i| Scope { file: i as u32 });
        let short = std::path::Path::new(&*file).file_name().map_or(file.to_string(), |n| n.to_string_lossy().into_owned());
        let site = format!("{short}:{line}");
        (file, line, scope, site)
    }

    /// A cable is routed once, where the model loads. Where its port at `end` ("from" or "to") reads t, it is
    /// claimed to stay where the cable was routed to over the motion, its point, its exit and its row: value =
    /// -(|p - p0| + |exit - exit0| + |row - row0|) >= 0, decided to 1e-6. And the model is told so as it loads.
    fn route_follows(&mut self, end: &str, port: Port, live: [[NodeId; 3]; 3]) {
        let (file, line, scope, site) = self.route_site();
        let norm3 = |me: &mut Self, v: [NodeId; 3]| {
            let sq: Vec<NodeId> = v.iter().map(|&c| me.g.un(UnOp::Square, c)).collect();
            let s = me.g.add(sq[0], sq[1]);
            let s = me.g.add(s, sq[2]);
            me.g.un(UnOp::Sqrt, s)
        };
        let off = |me: &mut Self, v: [NodeId; 3], at: V3, unit: bool| {
            let v = if unit {
                let n = norm3(me, v);
                v.map(|c| me.g.bin(BinOp::Div, c, n))
            } else {
                v
            };
            let d = std::array::from_fn(|i| {
                let k = me.g.constant(at[i]);
                me.g.sub(v[i], k)
            });
            norm3(me, d)
        };
        let moved = off(self, live[0], port.point, false);
        let turned = off(self, live[1], port.exit, true);
        let rolled = off(self, live[2], port.row, true);
        let sum = self.g.add(moved, turned);
        let sum = self.g.add(sum, rolled);
        let value = self.g.neg(sum);
        // One line can make many cables, each at ports of its own. The value holds the port it was routed to: the
        // same formula is the same claim.
        let stated = format!("cable:{site}/{end}");
        if self.asserts.iter().any(|x| x.name.starts_with(&stated) && matches!(x.claim, Claim::Value(v, ..) if v == value)) {
            return;
        }
        let name = self.route_claim(stated);
        let text = "the cable's end stays on its port over the motion: value = -(|point - point0| + |exit - exit0| + |row - row0|) >= 0. \
                    A cable is routed once, where the model loads, and does not follow a port that moves"
            .to_string();
        let terms = vec![("moved-mm".to_string(), moved), ("turned".to_string(), turned), ("rolled".to_string(), rolled)];
        self.asserts.push(AssertDef {
            name: name.clone(),
            claim: Claim::Value(value, Cmp::Ge, 0.0),
            text,
            bound: None,
            res: None,
            accuracy: Some(1e-6),
            quantity: None,
            file,
            scope,
            line,
            terms,
            fixed: Vec::new(),
        });
        self.warn_once(format!(
            "{site}: the cable's '{end}' port reads t: the cable is routed once, where the model loads, and does not follow it (claim {name} checks it stays). \
             State the motion, (t-span A B), before a wire-bundle, ribbon-cable or route-path to have it follow; a (folded RADIUS) ribbon does not"
        ));
    }

    /// The name, or the first of name-2, name-3 .. no claim has yet.
    fn route_claim(&self, name: String) -> String {
        let taken = |n: &String| self.asserts.iter().any(|x| x.name == *n);
        if taken(&name) { (2..).map(|i| format!("{name}-{i}")).find(|n| !taken(n)).expect("a free name") } else { name }
    }

    /// The rows of a cable laid out once, as it was laid out: where one reads t, where the model loads. A ribbon
    /// drawn from the live row would turn, though its path stays.
    fn route_rows(&mut self, ports: [Port; 2], live: [[[NodeId; 3]; 3]; 2]) -> [Value; 2] {
        std::array::from_fn(|i| {
            let row = live[i][2];
            let still = !row.iter().any(|&n| self.g.depends_on_t(n));
            Value::list((0..3).map(|k| Value::Field(if still { row[k] } else { self.g.constant(ports[i].row[k]) }, None)).collect())
        })
    }

    /// The claims of a cable laid out once (`route_follows`), at each end that reads t.
    fn route_held(&mut self, ports: [Port; 2], live: [[[NodeId; 3]; 3]; 2]) {
        for ((end, port), live) in ["from", "to"].into_iter().zip(ports).zip(live) {
            if self.ports_read_t(&live) {
                self.route_follows(end, port, live);
            }
        }
    }

    /// A cable followed over all its drive takes: formulas of it.
    #[allow(clippy::too_many_arguments)]
    fn route_followed(
        &mut self,
        e: &Sexp,
        drive: moving::Drive,
        around: Ctx,
        ends: [moving::End; 2],
        nodes: &[NodeId],
        [radius, gap, bend]: [f64; 3],
        order: moving::Order,
    ) -> R<Value> {
        let key = {
            let mut fp = graph::Fingerprint::default();
            fp.str("route-followed-v3").f64(around.t).word(order.count as u64).word((drive.var == Var::T) as u64);
            for (a, b) in [around.t_span.unwrap_or((f64::NAN, f64::NAN)), drive.tol] {
                fp.f64(a).f64(b);
            }
            // A param is known by its value, so one that takes many by which of them it is: two at one value now are
            // not one later.
            let mut params = around.params.clone();
            let mut stands = |k: u32, i: usize| params[k as usize] = f64::from_bits(0x7ff8_5eed_0000_0000 | i as u64);
            fp.word(around.p_spans.iter().count() as u64);
            for (i, s) in around.p_spans.iter().enumerate() {
                fp.f64(s.span.0).f64(s.span.1);
                stands(s.k, 1 + i);
            }
            if let Var::Param(k) = drive.var {
                stands(k, 0);
            }
            for x in [radius, gap, bend, order.pitch, drive.lo, drive.hi, drive.at, ends[0].lead, ends[1].lead].into_iter().chain(order.bias).chain(order.length) {
                fp.f64(x);
            }
            let roots: Vec<NodeId> = ends.iter().flat_map(|x| x.nodes.concat()).chain(nodes.iter().copied()).collect();
            for x in self.g.fingerprint_roots(&roots, &params, false) {
                fp.key(x);
            }
            fp.value()
        };
        let fields = self.route_fields(nodes);
        let value = Router { fields, ctx: around, radius, gap, bend, by_solid: false };
        let solid = Router { fields: value.fields.clone(), ctx: value.ctx.clone(), radius, gap, bend, by_solid: true };
        let ends = [&ends[0], &ends[1]];
        let found = kept_route(Some(key), || moving::follow([&value, &solid], &drive, ends, order).map(Laid::Followed));
        let Laid::Followed(cable) = found.map_err(|(lost, need)| self.route_lost(e, &drive, lost, need, order.length, bend))? else {
            return Err(self.err(e, "a moving cable's route was kept as a still one's"));
        };
        if drive.var == Var::T {
            self.load_t.push(((drive.lo, drive.hi), self.form_at.clone()));
        }
        self.route_kept_length(&cable, &drive);
        Ok(Value::list(cable.values(&mut self.g, &drive, ends, order, radius)))
    }

    /// How a drive is said: "t", or the param swept.
    fn drive_name(&self, drive: &moving::Drive) -> String {
        match drive.var {
            Var::Param(k) => self.params[k as usize].name.clone(),
            _ => "t".into(),
        }
    }

    /// What was proven of a moving cable as the model loaded, as a claim: how far any conductor strays from its
    /// length, as it is an arc's joints that are followed and not its length.
    fn route_kept_length(&mut self, cable: &moving::Followed, drive: &moving::Drive) {
        let (file, line, scope, site) = self.route_site();
        let name = self.route_claim(format!("cable:{site}/length"));
        let text = format!(
            "every conductor keeps its {} mm for all {} in [{}, {}]: value = the most any is off it, in mm, bounded over the whole range as the model loaded, <= {}",
            cable.length,
            self.drive_name(drive),
            drive.lo,
            drive.hi,
            moving::OFF
        );
        let (off, bend) = (self.g.constant(cable.off), self.g.constant(cable.bend));
        self.asserts.push(AssertDef {
            name,
            claim: Claim::Value(off, Cmp::Le, moving::OFF),
            text,
            bound: None,
            res: None,
            accuracy: Some(1e-6),
            quantity: None,
            file,
            scope,
            line,
            terms: vec![("tightest-bend-mm".to_string(), bend)],
            fixed: Vec::new(),
        });
    }

    fn route_lost(&self, e: &Sexp, drive: &moving::Drive, lost: moving::Lost, need: Option<(f64, f64)>, length: Option<f64>, bend: f64) -> InkError {
        use moving::Loss;
        use slack::Why;
        let name = self.drive_name(drive);
        let when = |u: f64| if u.abs() < 1e12 { format!("{name} = {}", (u * 1e4).round() / 1e4) } else { format!("{name} = {u:e}") };
        let over = format!("over {name} in [{}, {}]", drive.lo, drive.hi);
        let cable = length.map_or("this cable".to_string(), |l| format!("cable length {}", given(l, need.map_or(f64::INFINITY, |n| n.0))));
        if let Some((need, at)) = need {
            return self.err_hint(
                e,
                format!("{cable} is too short for its motion, from {}: {over} the shortest clear layout found needs {} (at {})", when(lost.at), mm(need), when(at)),
                Some(format!("use a cable at least {} long, or bring the ports closer there", mm(need))),
            );
        }
        let (trouble, hint) = match lost.why {
            Loss::Pose(Why::Short) => ("it is too short to reach the far port".to_string(), "use a longer cable, or bring the ports closer there"),
            Loss::Pose(Why::Long) => (
                format!("it is more than this router lays out with a {bend} mm bend radius: {} arcs of at most 2.5 radians", slack::MOST_ARCS),
                "check the length's units, or route it as shorter cables joined at a connector",
            ),
            Loss::Pose(Why::Leads) => (
                "a straight lead of it meets an obstacle, which no length clears".to_string(),
                "check port clearance (omit the mating housings), or move the obstacle back from the ports",
            ),
            Loss::Pose(Why::Blocked) => {
                ("it meets an obstacle".to_string(), "check port clearance (omit the mating housings), give the slack more room, or try another routing direction")
            }
            Loss::Pose(Why::Bend) => (format!("it would bend tighter than the {bend} mm bend radius"), "try another length or routing direction, or give the slack more room"),
            Loss::Pose(Why::Crowded) => ("its wires cannot keep their gap".to_string(), "try another length or routing direction, or turn the ports less"),
            Loss::Pose(Why::Reach) => ("no layout of it meets the far port".to_string(), "try another length, or turn the ports less"),
            Loss::Leans(i) => (
                format!("the '{}' port's row is not square to its exit", ["from", "to"][i]),
                "give the port an exit and a row that stay perpendicular as it moves, such as two axes of one frame (port-at)",
            ),
            Loss::Jumps => (
                "it jumps there from one shape to another, as a cable pressed past an edge or turned too far does".to_string(),
                "try another length or routing direction, or a gentler motion",
            ),
        };
        self.err_hint(e, format!("{cable} does not follow its ports {over}: at {} {trouble}", when(lost.at)), Some(hint.into()))
    }

    fn route_refusal(&self, e: &Sexp, no: Refusal, length: Option<f64>, bend: f64) -> InkError {
        use slack::Why;
        let Refusal { why, near, wire } = no;
        let (msg, hint) = match (why, length) {
            (Some((Why::Short, need)), Some(l)) => (
                match need {
                    Some(n) => format!("cable length {} is too short: the shortest clear route found needs {}", given(l, n), mm(n)),
                    None => format!("cable length {} is too short to reach the far port clear of obstacles", given(l, f64::INFINITY)),
                },
                match need {
                    Some(n) => format!("use a cable at least {} long, or bring the ports closer", mm(n)),
                    None => "use a longer cable, or bring the ports closer".into(),
                },
            ),
            (Some((Why::Long, _)), Some(l)) => (
                format!(
                    "cable length {} is more than this router lays out with a {bend} mm bend radius: {} arcs of at most 2.5 radians, about {} of free run",
                    given(l, f64::INFINITY),
                    slack::MOST_ARCS,
                    mm(slack::MOST_ARCS as f64 * 2.5 * bend)
                ),
                "check the length's units, or route it as shorter cables joined at a connector".into(),
            ),
            (Some((Why::Leads, _)), _) => (
                "a cable's straight lead meets an obstacle: no length can clear it".into(),
                "check port clearance (omit the mating housings), or move the obstacle back from the ports".into(),
            ),
            (Some((why, found)), Some(l)) => {
                let trouble = match why {
                    Why::Bend => format!("its slack would bend tighter than the {bend} mm bend radius"),
                    Why::Crowded => "its wires cannot keep their gap".into(),
                    Why::Blocked => "its slack meets an obstacle in every direction tried".into(),
                    _ => "no layout of it meets the far port".into(),
                };
                let shorter = found.map_or(String::new(), |f| format!(", a shorter cable (the shortest clear route found is {})", mm(f)));
                (
                    format!("cable length {} does not lay out here: {trouble}", given(l, f64::INFINITY)),
                    format!("try another routing direction{shorter}, or give the slack more room"),
                )
            }
            _ => match wire {
                Some((i, n)) => (
                    format!(
                        "wire {} of {n} finds no route clear of {} with these leads and bend radius: the pin rows are turned, so the wires must cross, each bridging those before it",
                        i + 1,
                        if i == 1 { "wire 1".to_string() } else { format!("wires 1 to {i}") },
                    ),
                    "give the wires room to bridge (fewer obstacles over the run, a smaller bend radius), or turn a header so the rows are parallel".into(),
                ),
                None => (
                    format!(
                        "no clear cable route found with these leads and bend radius{}",
                        near.map_or(String::new(), |p| format!(": the straight run meets material near ({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]))
                    ),
                    "check port clearance (omit the mating housings), or try another routing direction".into(),
                ),
            },
        };
        self.err_hint(e, msg, Some(hint))
    }

    pub(crate) fn route_pieces(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let (args, bought) = match args {
            [rest @ .., length] if rest.len() == 9 => (rest, Some(length)),
            _ => (args, None),
        };
        let [from, to, obstacles, radius, gap, bend, count, pitch, bias] = args else {
            return Err(self.err(e, "usage: (route-pieces from to obstacles radius gap bend count pitch bias [length])"));
        };
        let (a, a_live) = self.route_port(from, env)?;
        let (b, b_live) = self.route_port(to, env)?;
        let obstacles_at = self.field(obstacles, env)?;
        let (nodes, ctx) = self.by_cable(|me| me.route_obstacles(obstacles, obstacles_at))?;
        let mut number = |s: &Sexp| {
            let v = self.eval(s, env)?;
            self.route_number(s, &v)
        };
        let (radius, gap, bend, count, pitch) = (number(radius)?, number(gap)?, number(bend)?, number(count)?, number(pitch)?);
        let v = self.eval(bias, env)?;
        let bias = unit(self.route_vector(bias, &v)?);
        if radius <= 0.0 || gap < 0.0 || bend <= radius || bias == [0.0; 3] {
            return Err(self.err(e, "routing needs a positive radius, nonnegative gap, bend radius greater than section reach and a nonzero bias"));
        }
        if !(1.0..=256.0).contains(&count) || count.fract() != 0.0 || (count > 1.0 && pitch <= 2.0 * radius + gap) {
            return Err(self.err(e, "expected 1 to 256 pins with pitch greater than wire diameter plus clearance"));
        }
        let length = self.route_length(bought, env)?;
        if let Some((drive, still, around)) = self.route_drive(e, &[a_live, b_live], &nodes, &ctx)? {
            let (from, to) = (self.route_end(a_live, a.lead, &drive, &still), self.route_end(b_live, b.lead, &drive, &still));
            if !moving::holds(&drive, [&from, &to], &still) || drive.var != Var::T {
                let order = moving::Order { count: count as usize, pitch, bias, length };
                return self.route_followed(e, drive, around, [from, to], &nodes, [radius, gap, bend], order);
            }
        }
        let key = self.route_key("route-pieces-v2", &nodes, &ctx, [a, b], bias, length, &[radius, gap, bend, count, pitch]);
        let mut compute = || -> Result<Vec<Vec<Piece>>, Refusal> {
            let fields = self.route_fields(&nodes);
            let pins = count as usize;
            let value = Router { fields, ctx: ctx.clone(), radius, gap, bend, by_solid: false };
            let solid = Router { fields: value.fields.clone(), ctx: ctx.clone(), radius, gap, bend, by_solid: true };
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
        };
        let Laid::Wires(paths) = kept_route(key, || compute().map(Laid::Wires)).map_err(|no| self.route_refusal(e, no, length, bend))? else {
            return Err(self.err(e, "a wire's route was kept as another's"));
        };
        self.route_held([a, b], [a_live, b_live]);
        let [near, far] = self.route_rows([a, b], [a_live, b_live]);
        Ok(Value::list(paths.into_iter().map(|p| Value::list(vec![near.clone(), far.clone(), Value::list(p.into_iter().map(|s| s.value(&mut self.g)).collect())])).collect()))
    }

    /// The radius of the one pair among a ribbon's options, which has to be std's (folded RADIUS).
    pub(crate) fn fold_radius(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let [option] = args else { return Err(self.err(e, "usage: (fold-radius option)")) };
        match self.list(option, env)?.as_slice() {
            [Value::Str(tag), radius] if tag == "folded" => Ok(radius.clone()),
            _ => Err(self.err(e, "a ribbon's options are a routing direction (vec x y z), (length MM) and (folded RADIUS)")),
        }
    }

    /// A flat ribbon that bends about its width and folds, never twisting: its rows and its path's pieces.
    pub(crate) fn route_folds(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let (args, bought) = match args {
            [rest @ .., length] if rest.len() == 9 => (rest, Some(length)),
            _ => (args, None),
        };
        let [from, to, obstacles, width, thickness, gap, bend, crease, bias] = args else {
            return Err(self.err(e, "usage: (route-folds from to obstacles width thickness gap bend crease bias [length])"));
        };
        let (a, a_live) = self.route_port(from, env)?;
        let (b, b_live) = self.route_port(to, env)?;
        let f = self.field(obstacles, env)?;
        let (nodes, ctx) = self.route_obstacles(obstacles, f)?;
        // It is folded once, for the params it loads with.
        let ports: Vec<NodeId> = [a_live, b_live].iter().flatten().flatten().copied().collect();
        self.pin(&self.params_read(&ports));
        let mut number = |s: &Sexp| {
            let v = self.eval(s, env)?;
            self.route_number(s, &v)
        };
        let (width, thickness, gap, bend, crease) = (number(width)?, number(thickness)?, number(gap)?, number(bend)?, number(crease)?);
        let v = self.eval(bias, env)?;
        let bias = unit(self.route_vector(bias, &v)?);
        if width <= 0.0 || thickness <= 0.0 || gap < 0.0 || bias == [0.0; 3] {
            return Err(self.err(e, "a folded ribbon needs a positive width and thickness, a nonnegative gap and a nonzero bias"));
        }
        for (what, r) in [("bend", bend), ("fold", crease)] {
            if !(r > 0.5 * thickness) {
                return Err(self.err_hint(
                    e,
                    format!("a {what} of {r} mm radius would press a ribbon {thickness} mm thick through itself: its radius must be more than half the thickness"),
                    Some("give the radius of the ribbon's middle, as its maker rates it: often 3 to 10 times the thickness for a crease made once".into()),
                ));
            }
        }
        let length = self.route_length(bought, env)?;
        let key = self.route_key("route-folds-v1", &nodes, &ctx, [a, b], bias, length, &[width, thickness, gap, bend, crease]);
        let mut fold = || folds::Folder { fields: self.route_fields(&nodes), ctx: ctx.clone(), width, thickness, gap, bend, crease, bias }.route(a, b, length);
        let laid = kept_route(key, || fold().map(Laid::Folded)).map_err(|(msg, hint)| self.err_hint(e, msg, Some(hint)))?;
        let Laid::Folded(parts) = laid else { return Err(self.err(e, "a ribbon's route was kept as a wire's")) };
        self.route_held([a, b], [a_live, b_live]);
        let [near, far] = self.route_rows([a, b], [a_live, b_live]);
        Ok(Value::list(vec![near, far, Value::list(parts.iter().map(|p| p.value(&mut self.g)).collect())]))
    }

    /// The obstacles as fields of their own, and where they are read. Check simple obstacles first: a tight
    /// interval near one heat sink must not re-evaluate every wire at every subdivision.
    fn route_obstacles(&mut self, e: &Sexp, f: NodeId) -> R<(Vec<NodeId>, Ctx)> {
        fn split_union_nodes(g: &Graph, f: NodeId, depth: u32, seen: &mut HashSet<NodeId>, out: &mut Vec<NodeId>) {
            // A named assembly can hide hundreds of independent parts.
            if depth > 0
                && let graph::Node::Tag(_, child) = g.nodes[f as usize]
            {
                split_union_nodes(g, child, depth - 1, seen, out);
            } else if depth > 0
                && let graph::Node::Bin(BinOp::Min, a, b) = g.nodes[f as usize]
            {
                split_union_nodes(g, a, depth - 1, seen, out);
                split_union_nodes(g, b, depth - 1, seen, out);
            } else if seen.insert(f) {
                out.push(f);
            }
        }
        self.exact_at_load(e, f)?;
        let ctx = self.load_scope(e, f, "routing around moving obstacles")?;
        let mut nodes = Vec::new();
        split_union_nodes(&self.g, f, 16, &mut HashSet::new(), &mut nodes);
        Ok((nodes, ctx))
    }

    fn route_length(&mut self, bought: Option<&Sexp>, env: &mut Env) -> R<Option<f64>> {
        let Some(s) = bought else { return Ok(None) };
        let v = self.eval(s, env)?;
        let l = self.route_number(s, &v)?;
        if !(l > 0.0) {
            return Err(self.err(s, "a cable's length must be positive"));
        }
        Ok(Some(l))
    }

    /// What a route depends on, as a key to keep it by; none where the obstacles are read over a span.
    fn route_key(&mut self, kind: &str, nodes: &[NodeId], ctx: &Ctx, ends: [Port; 2], bias: V3, length: Option<f64>, sizes: &[f64]) -> Option<u128> {
        if ctx.t_span.is_some() || !ctx.p_spans.is_empty() {
            return None;
        }
        let mut pfp = graph::Fingerprint::default();
        pfp.word(ctx.params.len() as u64);
        for &p in &ctx.params {
            pfp.f64(p);
        }
        let params_key = pfp.value();
        if self.route_fps.0 != params_key {
            self.route_fps = (params_key, FxMap::default());
        }
        let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_fps.1.contains_key(n)).collect();
        if !missing.is_empty() {
            let computed = self.g.fingerprint_roots(&missing, &ctx.params, false);
            for (&n, fp_val) in missing.iter().zip(computed) {
                self.route_fps.1.insert(n, fp_val);
            }
        }
        let mut fp = graph::Fingerprint::default();
        fp.str(kind).f64(ctx.t);
        for &x in sizes.iter().chain(&[ends[0].lead, ends[1].lead]) {
            fp.f64(x);
        }
        for v in ends.iter().flat_map(|p| [p.point, p.exit, p.row]).chain([bias]) {
            for x in v {
                fp.f64(x);
            }
        }
        for n in nodes {
            fp.key(self.route_fps.1[n]);
        }
        if let Some(l) = length {
            fp.str("length").f64(l);
        }
        Some(fp.value())
    }

    /// The obstacles' tapes, the shortest first.
    fn route_fields(&mut self, nodes: &[NodeId]) -> Vec<Arc<Tape>> {
        use rayon::prelude::*;
        let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_tapes.contains_key(n)).collect();
        if !missing.is_empty() {
            let g = &self.g;
            let compiled: Vec<(NodeId, Arc<Tape>)> = missing.into_par_iter().map(|n| (n, Arc::new(Tape::new(g, n)))).collect();
            self.route_tapes.extend(compiled);
        }
        let mut fields: Vec<Arc<Tape>> = nodes.iter().map(|n| self.route_tapes[n].clone()).collect();
        fields.sort_by_key(|t| t.len());
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                        let (s, cs) = (theta * t).sin_cos();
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
