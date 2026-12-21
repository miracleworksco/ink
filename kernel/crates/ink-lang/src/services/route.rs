//! Find a clear corridor for a row of pins, then relax the loom inside it.
//! Both passes check the actual pieces, including the leads, over their
//! whole length. No sampling pitch to step over a thin wall.
mod elastic;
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

static ROUTE_CACHE: std::sync::Mutex<Vec<(u128, Vec<Vec<Piece>>)>> = std::sync::Mutex::new(Vec::new());
const ROUTE_CACHE_MAX: usize = 64;

fn cached_route(key: u128) -> Option<Vec<Vec<Piece>>> {
    ROUTE_CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|k| k.0 == key).map(|k| k.1.clone())
}

fn keep_route(key: u128, paths: &[Vec<Piece>]) {
    let mut cache = ROUTE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.iter().any(|k| k.0 == key) {
        return;
    }
    if cache.len() >= ROUTE_CACHE_MAX {
        cache.remove(0);
    }
    cache.push((key, paths.to_vec()));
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
    fn clear(&self, field: &Tape, p: Piece, depth: u32, slots: &mut Vec<I>) -> bool {
        let reach = self.radius + self.gap;
        if self.by_solid {
            let (a, b) = (eval_point(field, &self.ctx, p.a), eval_point(field, &self.ctx, p.b));
            // The value's proof holds by the solid too: where its box holds no material, no material is in reach.
            return a > 0.0 && b > 0.0 && ((a > reach && b > reach && self.clear_rec(field, p, depth, slots)) || self.clear_solid(field, p));
        }
        if !(eval_point(field, &self.ctx, p.a) > reach && eval_point(field, &self.ctx, p.b) > reach) {
            return false;
        }
        self.clear_rec(field, p, depth, slots)
    }

    /// No material within reach of the piece: its padded box cut into cells of space, the longest side halved,
    /// each dropped where the field shows no material in it or the cell lies farther than reach from the piece.
    /// A cell still open at a sixty-fourth of the reach, or past SOLID_CELLS, is blocked: this can refuse a
    /// clear piece, never pass a blocked one.
    fn clear_solid(&self, field: &Tape, p: Piece) -> bool {
        let reach = self.radius + self.gap;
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

    fn clear_rec(&self, field: &Tape, p: Piece, depth: u32, slots: &mut Vec<I>) -> bool {
        let reach = self.radius + self.gap;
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
        depth > 0 && eval_point(field, &self.ctx, l.b) > reach && self.clear_rec(field, l, depth - 1, slots) && self.clear_rec(field, r, depth - 1, slots)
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
        paths.iter().find_map(|path| path.iter().enumerate().find(|&(_, &p)| !self.clear(&sub, p, 13, slots)).map(|(i, p)| (i, *p)))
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

    /// A point or direction, as numbers. Where `live` a coordinate may read t (a port on a moving part): it is
    /// read where the model loads, and its formula given back too.
    fn route_live(&mut self, e: &Sexp, v: &Value, live: bool) -> R<(V3, Option<[NodeId; 3]>)> {
        let Value::Vec(v) = v else { return Err(self.err(e, "expected a 3D point or direction")) };
        let [x, y, z] = v.as_slice() else { return Err(self.err(e, "expected a 3D point or direction")) };
        let mut out = [0.0; 3];
        let mut nodes = [0; 3];
        let mut moves = false;
        for (i, c) in [x, y, z].into_iter().enumerate() {
            let f = self.as_field(c.clone(), e)?;
            nodes[i] = f;
            if live && self.g.depends_on_t(f) && !self.g.depends_on_spatial(f) {
                let t0 = self.load_ctx_for(&[f]).t;
                let t0 = self.g.constant(t0);
                let at_load = self.g.subst(f, &[(Var::T, t0)]);
                out[i] = self.route_number(e, &Value::Field(at_load, None))?;
                moves = true;
            } else {
                out[i] = self.route_number(e, c)?;
            }
        }
        Ok((out, moves.then_some(nodes)))
    }

    /// A connector's port, and where it reads t (a port on a moving part) its point, exit and row as formulas.
    fn route_port(&mut self, e: &Sexp, env: &mut Env) -> R<(Port, Option<[[NodeId; 3]; 3]>)> {
        let port = self.list(e, env)?;
        let [point, exit, lead, row] = port.as_slice() else { return Err(self.err(e, "expected (cable-port point exit lead row)")) };
        let (point, p_t) = self.route_live(e, point, true)?;
        let (exit, e_t) = self.route_live(e, exit, true)?;
        let exit = unit(exit);
        let lead = self.route_number(e, lead)?;
        let (row, r_t) = self.route_live(e, row, true)?;
        let row = unit(row);
        if exit == [0.0; 3] || row == [0.0; 3] || dot(exit, row).abs() > 1e-8 || lead < 0.0 {
            return Err(self.err(e, "cable-port needs perpendicular exit and row directions and a nonnegative lead"));
        }
        let live = (p_t.is_some() || e_t.is_some() || r_t.is_some()).then(|| {
            let still = |me: &mut Self, v: V3| v.map(|x| me.g.constant(x));
            let p = p_t.unwrap_or_else(|| still(self, point));
            let x = e_t.unwrap_or_else(|| still(self, exit));
            let r = r_t.unwrap_or_else(|| still(self, row));
            [p, x, r]
        });
        Ok((Port { point, exit, lead, row }, live))
    }

    /// A cable is routed once, where the model loads. Where its port at `end` ("from" or "to") reads t, it is
    /// claimed to stay where the cable was routed to over the motion, its point, its exit and its row: value =
    /// -(|p - p0| + |exit - exit0| + |row - row0|) >= 0, decided to 1e-6. And the model is told so as it loads.
    fn route_follows(&mut self, end: &str, port: Port, live: [[NodeId; 3]; 3]) {
        // Where the model's own file asks for the cable: the innermost call from outside std.
        let (file, line) = match self.calls.iter().rev().find(|c| &*c.1 != "std") {
            Some((_, file, line)) => (file.clone(), *line),
            None => (self.file.clone(), 0),
        };
        let scope = self.files.iter().position(|f| *f.name == *file).map_or(self.scope, |i| Scope { file: i as u32 });
        let short = std::path::Path::new(&*file).file_name().map_or(file.to_string(), |n| n.to_string_lossy().into_owned());
        let site = format!("{short}:{line}");
        let name = format!("cable:{site}/{end}");
        if self.asserts.iter().any(|x| x.name == name) {
            return;
        }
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
             To wire a moving part, set its pose by a param and route at each pose (--param), or give a bought cable (length MM) and lay it at each pose"
        ));
    }

    fn route_refusal(&self, e: &Sexp, no: Refusal, length: Option<f64>, bend: f64) -> InkError {
        use slack::Why;
        let Refusal { why, near, wire } = no;
        let mm = |x: f64| if x < 1e12 { format!("{:.1} mm", (x * 10.0).ceil() / 10.0) } else { format!("{x:e} mm") };
        let (msg, hint) = match (why, length) {
            (Some((Why::Short, need)), Some(l)) => (
                match need {
                    Some(n) => format!("cable length {} is too short: the shortest clear route found needs {}", mm(l), mm(n)),
                    None => format!("cable length {} is too short to reach the far port clear of obstacles", mm(l)),
                },
                match need {
                    Some(n) => format!("use a cable at least {} long, or bring the ports closer", mm(n)),
                    None => "use a longer cable, or bring the ports closer".into(),
                },
            ),
            (Some((Why::Long, _)), Some(l)) => (
                format!(
                    "cable length {} is more than this router lays out with a {bend} mm bend radius: {} arcs of at most 2.5 radians, about {} of free run",
                    mm(l),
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
                (format!("cable length {} does not lay out here: {trouble}", mm(l)), format!("try another routing direction{shorter}, or give the slack more room"))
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
        let f = self.field(obstacles, env)?;
        self.exact_at_load(obstacles, f)?;
        let ctx = self.load_scope(obstacles, f, "routing around moving obstacles")?;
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
        let length = match bought {
            Some(s) => {
                let v = self.eval(s, env)?;
                let l = self.route_number(s, &v)?;
                if !(l > 0.0) {
                    return Err(self.err(s, "a cable's length must be positive"));
                }
                Some(l)
            }
            None => None,
        };
        // Check simple obstacles first. A tight interval near one heat
        // sink must not re-evaluate every wire at every subdivision.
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
        let mut nodes = Vec::new();
        split_union_nodes(&self.g, f, 16, &mut HashSet::new(), &mut nodes);
        let cacheable = ctx.t_span.is_none() && ctx.p_spans.is_empty();
        let mem_key = cacheable.then(|| {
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
            fp.str("route-pieces-v1").f64(ctx.t).f64(radius).f64(gap).f64(bend).word(count as u64).f64(pitch).f64(a.lead).f64(b.lead);
            for v in [a.point, a.exit, a.row, b.point, b.exit, b.row, bias] {
                for x in v {
                    fp.f64(x);
                }
            }
            for &n in &nodes {
                fp.key(self.route_fps.1[&n]);
            }
            if let Some(l) = length {
                fp.str("length").f64(l);
            }
            fp.value()
        });
        let mut compute = || -> Result<Vec<Vec<Piece>>, Refusal> {
            use rayon::prelude::*;
            let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_tapes.contains_key(n)).collect();
            if !missing.is_empty() {
                let g = &self.g;
                let compiled: Vec<(NodeId, Arc<Tape>)> = missing.into_par_iter().map(|n| (n, Arc::new(Tape::new(g, n)))).collect();
                self.route_tapes.extend(compiled);
            }
            let mut fields: Vec<Arc<Tape>> = nodes.iter().map(|n| self.route_tapes[n].clone()).collect();
            fields.sort_by_key(|t| t.len());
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
        let paths = match mem_key {
            Some(key) => {
                if let Some(hit) = cached_route(key) {
                    Ok(hit)
                } else {
                    let disk_key = ink_kernel::cache::enabled().then(|| {
                        let mut fp = graph::Fingerprint::default();
                        fp.key(crate::code()).key(key);
                        fp.value()
                    });
                    let found = match disk_key.and_then(|k| ink_kernel::cache::load::<Vec<Vec<Piece>>>("route-pieces", k)) {
                        Some(paths) => Ok(paths),
                        None => {
                            let res = compute();
                            if let (Some(k), Ok(paths)) = (disk_key, &res) {
                                ink_kernel::cache::store("route-pieces", k, paths);
                            }
                            res
                        }
                    };
                    if let Ok(ref paths) = found {
                        keep_route(key, paths);
                    }
                    found
                }
            }
            None => compute(),
        }
        .map_err(|no| self.route_refusal(e, no, length, bend))?;
        if let Some(live) = a_live {
            self.route_follows("from", a, live);
        }
        if let Some(live) = b_live {
            self.route_follows("to", b, live);
        }
        Ok(Value::list(paths.into_iter().map(|p| Value::list(p.into_iter().map(|s| s.value(&mut self.g)).collect())).collect()))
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
