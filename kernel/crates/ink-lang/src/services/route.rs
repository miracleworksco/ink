//! Find a clear corridor for a row of pins, then relax the loom inside it.
//! Both passes check the actual pieces, including the leads, over their
//! whole length. No sampling pitch to step over a thin wall.
mod elastic;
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
}

struct RouteState {
    last_blocker: usize,
    slots: Vec<I>,
    choices: Vec<u8>,
}

impl Router {
    fn clear(&self, field: &Tape, p: Piece, depth: u32, slots: &mut Vec<I>) -> bool {
        let reach = self.radius + self.gap;
        if !(eval_point(field, &self.ctx, p.a) > reach && eval_point(field, &self.ctx, p.b) > reach) {
            return false;
        }
        self.clear_rec(field, p, depth, slots)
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

    fn candidate_with(&self, state: &mut RouteState, a: Port, b: Port, pins: usize, pitch: f64, extra: f64, offset: V3, ramp: f64) -> Option<Vec<Vec<Piece>>> {
        let mut paths: Vec<Vec<Piece>> = Vec::new();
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
        let span = norm(sub(b.point, a.point));
        let extra = self.bend.min(span * 0.1);
        let mut state = RouteState { last_blocker: 0, slots: Vec::new(), choices: Vec::new() };
        for lead in [extra, extra * 0.25, self.bend * 2.0] {
            if let Some(path) = self.candidate_with(&mut state, a, b, pins, pitch, lead, [0.0; 3], 0.0) {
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
                    if let Some(mut paths) = self.candidate_with(&mut state, a, b, pins, pitch, self.bend, scale(dir, hi), ramp) {
                        // Refine the last blocked/clear bracket. Keep the
                        // actual successful trial even for non-monotone gaps.
                        for _ in 0..9 {
                            let h = (lo + hi) / 2.0;
                            if let Some(shorter) = self.candidate_with(&mut state, a, b, pins, pitch, self.bend, scale(dir, h), ramp) {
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
        if let Value::Vec(v) = v
            && let [x, y, z] = v.as_slice()
        {
            return Ok([self.route_number(e, x)?, self.route_number(e, y)?, self.route_number(e, z)?]);
        }
        Err(self.err(e, "expected a 3D point or direction"))
    }

    fn route_port(&mut self, e: &Sexp, env: &mut Env) -> R<Port> {
        let port = self.list(e, env)?;
        let [point, exit, lead, row] = port.as_slice() else { return Err(self.err(e, "expected (cable-port point exit lead row)")) };
        let point = self.route_vector(e, point)?;
        let exit = unit(self.route_vector(e, exit)?);
        let lead = self.route_number(e, lead)?;
        let row = unit(self.route_vector(e, row)?);
        if exit == [0.0; 3] || row == [0.0; 3] || dot(exit, row).abs() > 1e-8 || lead < 0.0 {
            return Err(self.err(e, "cable-port needs perpendicular exit and row directions and a nonnegative lead"));
        }
        Ok(Port { point, exit, lead, row })
    }

    pub(crate) fn route_pieces(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let [from, to, obstacles, radius, gap, bend, count, pitch, bias] = args else {
            return Err(self.err(e, "usage: (route-pieces from to obstacles radius gap bend count pitch bias)"));
        };
        let a = self.route_port(from, env)?;
        let b = self.route_port(to, env)?;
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
            fp.value()
        });
        let mut compute = || -> Option<Vec<Vec<Piece>>> {
            use rayon::prelude::*;
            let missing: Vec<NodeId> = nodes.iter().copied().filter(|n| !self.route_tapes.contains_key(n)).collect();
            if !missing.is_empty() {
                let g = &self.g;
                let compiled: Vec<(NodeId, Arc<Tape>)> = missing.into_par_iter().map(|n| (n, Arc::new(Tape::new(g, n)))).collect();
                self.route_tapes.extend(compiled);
            }
            let mut fields: Vec<Arc<Tape>> = nodes.iter().map(|n| self.route_tapes[n].clone()).collect();
            fields.sort_by_key(|t| t.len());
            let router = Router { fields, ctx: ctx.clone(), radius, gap, bend };
            let paths = router.route(a, b, count as usize, pitch, bias)?;
            // Tight passages may have no room to gather or drape. Keep the
            // already certified route if any constraint rejects the new one.
            Some(router.elastic(a, b, &paths, pitch).unwrap_or(paths))
        };
        let paths = match mem_key {
            Some(key) => {
                if let Some(hit) = cached_route(key) {
                    Some(hit)
                } else {
                    let disk_key = ink_kernel::cache::enabled().then(|| {
                        let mut fp = graph::Fingerprint::default();
                        fp.key(crate::code()).key(key);
                        fp.value()
                    });
                    let found = disk_key.and_then(|k| ink_kernel::cache::load::<Vec<Vec<Piece>>>("route-pieces", k)).or_else(|| {
                        let res = compute();
                        if let (Some(k), Some(paths)) = (disk_key, &res) {
                            ink_kernel::cache::store("route-pieces", k, paths);
                        }
                        res
                    });
                    if let Some(ref paths) = found {
                        keep_route(key, paths);
                    }
                    found
                }
            }
            None => compute(),
        }
        .ok_or_else(|| {
            self.err_hint(
                e,
                "no clear cable route found with these leads and bend radius",
                Some("check port clearance (omit the mating housings), or try another routing direction".into()),
            )
        })?;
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
        let mut router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 1., gap: 0.4, bend: 8. };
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
}
