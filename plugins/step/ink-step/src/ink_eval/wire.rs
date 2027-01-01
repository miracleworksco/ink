//! A round wire is the union of constant-radius distances to segments and
//! circular arcs. Keep these as fields until the union proves a single path.

use std::sync::OnceLock;

use super::*;
use crate::math::{add3, normalize3, sub3};
use solidcore_ops::sweep::{self, Curve, SweepFrame, SweepRoute};

type Point = [f64; 3];

#[derive(Clone, Debug)]
pub struct Piece {
    curve: Curve,
    radius: Option<f64>,
    cap: Option<HalfSpaceVal>,
}

fn distance(curve: Curve) -> Val {
    Val::Wire(Box::new(Piece { curve, radius: None, cap: None }))
}

// Only a translated evaluation point, never a stretched or folded field.
fn origin(v: &Val) -> Option<Point> {
    let Val::Vec(v) = v else { return None };
    let [Val::Linear(x), Val::Linear(y), Val::Linear(z)] = v.as_slice() else { return None };
    ([x.a, y.a, z.a] == [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]).then_some([-x.c, -y.c, -z.c])
}

fn call<'a>(expr: &'a SExpr, op: &str) -> Option<&'a [SExpr]> {
    let SExpr::List(items) = expr else { return None };
    let [SExpr::Sym(head), args @ ..] = items.as_slice() else { return None };
    (head == op).then_some(args)
}

impl InkEvaluator {
    // select(mod(atan2(b,a), tau) - sweep, hypot(hypot(a,b)-R,h),
    //        min(norm(p-start), norm(p-end))). Check both arms of the
    // selection against the same orthonormal frame, including its origin.
    pub(super) fn arc_distance(&mut self, args: &[SExpr], env: &Rc<Env>, file: &Path) -> Option<Val> {
        let [test, inside, outside] = args else { return None };
        let [angle, sweep] = call(test, "-")? else { return None };
        let [rho, h] = call(inside, "len2")? else { return None };
        let [ab, radius] = call(rho, "-")? else { return None };
        let [a, b] = call(ab, "len2")? else { return None };
        let [first, last] = call(outside, "min")? else { return None };
        let [first] = call(first, "norm")? else { return None };
        let [last] = call(last, "norm")? else { return None };
        if ["-", "len2", "min", "norm"].iter().any(|s| self.binding(env, s).is_some()) {
            return None;
        }
        let recipe = if let SExpr::Sym(s) = angle { Some(env.recipe(s)?) } else { None };
        let (expr, scope, source) = recipe.as_ref().map_or((angle, env, file), |r| (&r.expr, &r.env, r.file.as_path()));
        let [theta, period] = call(expr, "mod")? else { return None };
        let [y, x] = call(theta, "atan2")? else { return None };
        if ["mod", "atan2"].iter().any(|s| self.binding(scope, s).is_some()) || as_num(&self.eval_expr(period, scope, source).ok()?).ok()? != 2.0 * PI {
            return None;
        }
        let Val::Linear(x) = self.eval_expr(x, scope, source).ok()? else { return None };
        let Val::Linear(y) = self.eval_expr(y, scope, source).ok()? else { return None };
        let mut val = |e| self.eval_expr(e, env, file).ok();
        let Val::Linear(z) = val(h)? else { return None };
        let radius = as_num(&val(radius)?).ok()?;
        let end = as_num(&val(sweep)?).ok()?;
        let axis = cross3(x.a, y.a);
        if !matches!(val(a)?, Val::Linear(l) if l == x)
            || !matches!(val(b)?, Val::Linear(l) if l == y)
            || !(radius > 0.0
                && end > 0.0
                && end < 2.0 * PI
                && (norm3(x.a) - 1.).abs() < EPS
                && (norm3(y.a) - 1.).abs() < EPS
                && dot3(x.a, y.a).abs() < EPS
                && norm3(sub3(axis, z.a)) < EPS)
        {
            return None;
        }
        let center = scale3(add3(add3(scale3(x.a, x.c), scale3(y.a, y.c)), scale3(z.a, z.c)), -1.);
        let curve = Curve::Arc { center, axis, reference: x.a, radius, start: 0., end };
        if !near(at(&curve, 0.).0, origin(&val(first)?)?) || !near(at(&curve, 1.).0, origin(&val(last)?)?) {
            return None;
        }
        Some(distance(curve))
    }
}

pub(super) fn evaluate(name: &str, args: &[Val]) -> Option<Val> {
    match (name, args) {
        ("segment-distance-at", [here, a, b]) if origin(here)? == [0.; 3] => {
            let point = |p: &Val| {
                let Val::Vec(v) = p else { return None };
                let [a, b, c] = v.as_slice() else { return None };
                Some([as_num(a).ok()?, as_num(b).ok()?, as_num(c).ok()?])
            };
            Some(distance(Curve::Line { start: point(a)?, end: point(b)? }))
        }
        ("-", [Val::Wire(p), Val::Num(r, _)]) if p.radius.is_none() && *r > 0. => {
            let mut piece = p.clone();
            piece.radius = Some(*r);
            Some(Val::Wire(piece))
        }
        ("max", [Val::Wire(p), cap]) if p.radius.is_some() && p.cap.is_none() => {
            if matches!(cap, Val::Num(k, _) if *k < 0.) {
                return Some(Val::Wire(p.clone()));
            }
            let mut piece = p.clone();
            let clips = to_clip_item(cap)?;
            let [ClipItem::HalfSpace(plane)] = clips.as_slice() else { return None };
            piece.cap = Some(plane.clone());
            Some(Val::Wire(piece))
        }
        ("min", _) => {
            let pieces = args
                .iter()
                .map(|v| match v {
                    Val::Wire(p) => Some(&**p),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            Some(match build(&pieces) {
                Ok(body) => SolidVal::prim(body, "round-wire"),
                Err(msg) => Val::Opaque(refuse(msg)),
            })
        }
        _ => None,
    }
}

fn refuse(why: impl Into<String>) -> Refusal {
    Refusal::new("wire", "class-2-sweep", why, "Use a tangent line and arc path with square ends, or export mesh via `ink mesh`.")
}

impl Piece {
    pub(super) fn refusal(&self) -> Refusal {
        let r = refuse("A wire piece needs a complete capped path.");
        if matches!(self.curve, Curve::Line { .. }) { builtins::std_refusal_hint("segment-distance-at", r) } else { r }
    }
}

// Allow only arithmetic roundoff at joins, independent of verifier tolerances.
const EPS: f64 = 64. * f64::EPSILON;
fn near(a: Point, b: Point) -> bool {
    let size = norm3(a).max(norm3(b));
    size.is_finite() && norm3(sub3(a, b)) <= EPS * size.max(1.)
}

// Position and forward unit tangent at fractional station t.
fn at(c: &Curve, t: f64) -> (Point, Point) {
    match *c {
        Curve::Line { start, end } => {
            let d = sub3(end, start);
            (add3(start, scale3(d, t)), normalize3(d))
        }
        Curve::Arc { center, axis, reference, radius, end, .. } => {
            let (s, c) = (t * end).sin_cos();
            let u = add3(scale3(reference, c), scale3(cross3(axis, reference), s));
            (add3(center, scale3(u, radius)), cross3(axis, u))
        }
        _ => unreachable!(),
    }
}

// On a line or a bend of at most pi the swept disks lie between the
// endpoint tangent planes. Adjacent spans therefore meet only at the
// common disk. Bound every other pair by balls enclosing their entire
// centre lines. Subdivision only proves clearance, never builds geometry.
#[derive(Clone, Copy)]
struct Span<'a> {
    curve: &'a Curve,
    mid: f64,
    half: f64,
    reach: f64,
}

impl Span<'_> {
    fn clear(self, other: Self, diameter: f64, depth: usize) -> bool {
        let gap = norm3(sub3(at(self.curve, self.mid).0, at(other.curve, other.mid).0));
        if gap > self.reach + other.reach + diameter {
            return true;
        }
        if gap <= diameter || depth == 0 {
            return false;
        }
        let (a, b) = if self.reach > other.reach { (self, other) } else { (other, self) };
        let half = a.half * 0.5;
        [a.mid - half, a.mid + half].into_iter().all(|mid| Self { mid, half, reach: a.reach * 0.5, ..a }.clear(b, diameter, depth - 1))
    }
}

fn build(pieces: &[&Piece]) -> Result<Body, String> {
    let Some(w) = pieces.first().and_then(|p| p.radius) else { return Err("Wire needs a positive radius".into()) };
    if !w.is_finite() || pieces.len() < 2 {
        return Err("Wire needs a finite radius and two capped ends".into());
    }
    // Two adjacent half-turns can return to the common tangent plane
    // and touch again at their free ends. Keep the end disks apart.
    if pieces.len() == 2 && norm3(sub3(at(&pieces[0].curve, 0.).0, at(&pieces[1].curve, 1.).0)) <= 2. * w {
        return Err("Cannot prove clearance between wire ends".into());
    }
    let mut spans = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        if p.radius != Some(w) {
            return Err("Wire radius varies along the path".into());
        }
        let (start, tangent) = at(&p.curve, 0.);
        if i > 0 {
            let (end, dir) = at(&pieces[i - 1].curve, 1.);
            if !near(end, start) || !near(dir, tangent) {
                return Err("Wire pieces must meet end to end and tangentially".into());
            }
        }
        let (length, turn) = match p.curve {
            Curve::Line { start, end } => (norm3(sub3(end, start)), 0.),
            Curve::Arc { radius, end, .. } if radius > w => (radius * end, end),
            _ => return Err("Wire reaches its bend axis".into()),
        };
        // Each half of a join's endpoint ball is already inside the
        // adjoining sweep if the latter runs at least one radius past it
        // (angularly, asin(w/R) on a bend).
        if !length.is_finite() || length < w || matches!(p.curve, Curve::Arc { radius, .. } if turn < (w / radius).asin()) {
            return Err("Wire piece too short to cover its join".into());
        }
        if i == 0 || i + 1 == pieces.len() {
            let Some(cap) = &p.cap else { return Err("Wire is missing a flat end".into()) };
            let (point, normal) = if i == 0 { (start, scale3(tangent, -1.)) } else { at(&p.curve, 1.) };
            if turn > PI || !near(cap.normal, normal) || !((dot3(point, normal) - cap.offset).abs() <= EPS * norm3(point).max(1.)) {
                return Err("A wire cap must cut only the free end at its tangent plane".into());
            }
        } else if p.cap.is_some() {
            return Err("A local clip inside the wire path is not replayed".into());
        }
        let n = if turn > PI { 2 } else { 1 };
        let half = 0.5 / n as f64;
        for j in 0..n {
            let span = Span { curve: &p.curve, mid: (2 * j + 1) as f64 * half, half, reach: length * half };
            if spans.iter().take(spans.len().saturating_sub(1)).any(|&other| !span.clear(other, 2. * w, 24)) {
                return Err("Cannot prove clearance between wire bends".into());
            }
            spans.push(span);
        }
    }
    let path: Vec<_> = pieces.iter().map(|p| p.curve.clone()).collect();
    let (center, axis) = at(&path[0], 0.);
    let up = if axis[2].abs() < 0.9 { [0., 0., 1.] } else { [0., 1., 0.] };
    let reference = normalize3(cross3(axis, up));
    let profile = [Curve::Arc { center, axis, reference, radius: w, start: 0., end: 2. * PI }];
    exact_sweep(&profile, &path)
}

fn exact_sweep(profile: &[Curve], path: &[Curve]) -> Result<Body, String> {
    let (body, _, route) = sweep::sweep_placed(profile, path, SweepFrame::Follow, true).map_err(|e| format!("Wire sweep: {e}"))?;
    match route {
        SweepRoute::Segments | SweepRoute::Line | SweepRoute::Arc => Ok(body),
        SweepRoute::Curve(_) => Err("Wire needs an exact sweep".into()),
    }
}

/// A cable as Ink routed it, and each of its wires' solids, for every walk of one export.
pub(crate) struct Routed {
    value: JsonVal,
    solids: OnceLock<Vec<Result<(Body, bool), String>>>,
}

// Routing is a load-time query on arbitrary Ink fields. Ask Ink for the
// selected path, including any earlier cables it routed around. Replace
// only the fields in the returned value, preserving pin order and cuts.
impl InkEvaluator {
    pub(super) fn routed_cable(&self, name: &str, op: &str) -> Result<Val, EvalError> {
        let cached = self.routed_cache.lock().unwrap_or_else(|e| e.into_inner()).get(name).cloned();
        let routed = match cached {
            Some(r) => r,
            None => {
                let params = self.param_overrides.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>();
                let mut args = crate::ink_cli::common_args(None, &params);
                args.extend(["--name".into(), name.into()]);
                let mut check = crate::ink_cli::run_ink(&crate::ink_cli::InkCtx::default(), "check", &self.entry_file, &args).map_err(EvalError::Runtime)?;
                let r = Arc::new(Routed { value: check["value"].take(), solids: OnceLock::new() });
                Arc::clone(self.routed_cache.lock().unwrap_or_else(|e| e.into_inner()).entry(name.to_string()).or_insert(r))
            }
        };
        let mut cable = json_to_val(routed.value.clone());
        let invalid = || EvalError::Runtime(format!("Expected paths, shapes, colours and section from `{name}`"));
        let Val::Vec(parts) = &mut cable else { return Err(invalid()) };
        let [Val::Vec(paths), Val::Vec(shapes), Val::Vec(colors), Val::Vec(_)] = parts.as_mut_slice() else {
            return Err(invalid());
        };
        if paths.is_empty() || paths.len() != shapes.len() || paths.len() != colors.len() {
            return Err(invalid());
        }
        if self.counting() {
            return Ok(cable);
        }
        // Every walk of the model reads them, if only to count the wires: swept once for all, side by side.
        let solids = routed.solids.get_or_init(|| {
            let (value, freeform) = (&routed.value, self.freeform);
            let sweep = |i: &usize| {
                let Val::Vec(section) = json_to_val(value[3].clone()) else { return Err("Expected a cable section".into()) };
                routed_solid(&json_to_val(value[0][*i].clone()), &section, freeform)
            };
            crate::step_io::par_then(&(0..paths.len()).collect::<Vec<_>>(), |i| (sweep(i), Vec::<()>::new()), |()| ()).0
        });
        let refused = |why: &str| Val::Opaque(Refusal::new(op, "class-2-sweep", why, "Use a tangent route without ribbon twist, or export a mesh via `ink mesh`."));
        for (shape, solid) in shapes.iter_mut().zip(solids) {
            *shape = match solid {
                Ok((body, fitted)) => SolidVal::prim(body.copy().map_err(|e| EvalError::Runtime(e.to_string()))?, if *fitted { "freeform" } else { op }),
                Err(why) => refused(why),
            };
        }
        Ok(cable)
    }
}

fn routed_solid(path: &Val, section: &[Val], freeform: bool) -> Result<(Body, bool), String> {
    let point = |v: &Val| match v {
        Val::Vec(xyz) => match xyz.as_slice() {
            [Val::Num(x, _), Val::Num(y, _), Val::Num(z, _)] => Ok([*x, *y, *z]),
            _ => Err("Expected a point on the cable"),
        },
        _ => Err("Expected a point on the cable"),
    };
    let Val::Vec(path) = path else { return Err("Expected a cable path".into()) };
    let [Val::Vec(pieces), row, ..] = path.as_slice() else { return Err("Expected cable pieces and a pin row".into()) };
    let mut runs = vec![(point(row)?, Vec::new())];
    let mut folds = Vec::new();
    for p in pieces {
        let Val::Vec(p) = p else { return Err("Expected a cable piece".into()) };
        let piece = match p.as_slice() {
            [Val::Num(0., _), _, a, b] => CablePiece::Line { start: point(a)?, end: point(b)? },
            [Val::Num(1., _), _, c, n, Val::Num(r, _), u, Val::Num(angle, _), _] => {
                CablePiece::Arc { center: point(c)?, axis: point(n)?, radius: *r, start_dir: point(u)?, sweep_rad: *angle }
            }
            [Val::Num(2., _), _, c, n, Val::Num(r, _), u, Val::Num(angle, _), Val::Num(climb, _)] => {
                CablePiece::Helix { center: point(c)?, axis: point(n)?, radius: *r, start_dir: point(u)?, sweep_rad: *angle, climb: *climb }
            }
            _ => return Err("Expected a line, a bend or a fold".into()),
        };
        piece.append(&mut runs, &mut folds)?;
    }
    if !folds.is_empty() {
        let [Val::Num(w, _), Val::Num(h, _), Val::Num(0., _)] = section else { return Err("Expected a folded ribbon".into()) };
        return folded(runs, &folds, *w, *h, freeform);
    }
    let (reference, mut curves) = runs.pop().ok_or("Empty cable path")?;
    // moving-path keeps the bows used by moving-wire after the ordinary
    // path entries. The latter deliberately perturb curvature to avoid a
    // division by zero as a bow goes straight, so their ends need not meet.
    if let ([Val::Num(_, _)], Some(Val::Vec(bows))) = (section, path.get(6)) {
        let [Curve::Line { .. }, bends @ .., Curve::Line { .. }] = curves.as_mut_slice() else {
            return Err("Expected two straight leads on a moving wire".into());
        };
        if bends.len() != bows.len() {
            return Err("Expected one bow per moving wire bend".into());
        }
        for (bend, bow) in bends.iter_mut().zip(bows) {
            let Val::Vec(bow) = bow else { return Err("Expected a moving wire bow".into()) };
            let [a, t, k, b, u, ..] = bow.as_slice() else { return Err("Expected bow ends, tangents and curvature".into()) };
            let (start, end, tangent, curvature, last) = (point(a)?, point(b)?, point(t)?, point(k)?, point(u)?);
            let normal = cross3(tangent, curvature);
            let turn = norm3(cross3(tangent, last)).atan2(dot3(tangent, last));
            *bend = if turn <= EPS {
                Curve::Line { start, end }
            } else {
                let axis = normalize3(normal);
                let reference = cross3(tangent, axis);
                let radius = 1. / norm3(normal);
                Curve::Arc { center: sub3(start, scale3(reference, radius)), axis, reference, radius, start: 0., end: turn }
            };
        }
    }
    finish_route(curves, reference, section, freeform)
}

fn finish_route(curves: Vec<Curve>, reference: Point, section: &[Val], freeform: bool) -> Result<(Body, bool), String> {
    let (center, axis) = at(curves.first().ok_or("Empty cable path")?, 0.);
    let profile = match section {
        [Val::Num(r, _)] => {
            // A round section has no preferred roll. Start its seam on the
            // outer equator of the first bend. Carrying the pin row instead
            // can leave SolidCore unable to recognise a shallow torus.
            let reference = curves
                .iter()
                .find_map(|c| match c {
                    Curve::Arc { axis: normal, .. } => Some(normalize3(cross3(axis, *normal))),
                    _ => None,
                })
                .unwrap_or(reference);
            vec![Curve::Arc { center, axis, reference, radius: *r, start: 0., end: 2. * PI }]
        }
        [Val::Num(w, _), Val::Num(h, _), Val::Num(turn, _)] => {
            if turn.abs() > EPS {
                if !freeform {
                    return Err("A ribbon twisting along a straight run needs --freeform".into());
                }
                return twisted_ribbon(&curves, reference, *w, *h, *turn).map(|body| (body, true));
            }
            rectangle(center, axis, reference, *w, *h)
        }
        _ => return Err("Expected a round or rectangular cable section".into()),
    };
    exact_sweep(&profile, &curves).map(|body| (body, false))
}

fn rectangle(center: Point, axis: Point, reference: Point, w: f64, h: f64) -> Vec<Curve> {
    let x = scale3(reference, w / 2.);
    let y = scale3(cross3(axis, reference), h / 2.);
    let corners = [add3(x, y), sub3(y, x), scale3(add3(x, y), -1.), sub3(x, y)].map(|p| add3(center, p));
    (0..4).map(|i| Curve::Line { start: corners[i], end: corners[(i + 1) % 4] }).collect()
}

/// A half turn of the ribbon round a crease, from std's `path-helix`.
struct Fold {
    centre: Point,
    axis: Point,
    /// From the crease's axis to the ribbon where the fold starts.
    out: Point,
    radius: f64,
    climb: f64,
}

impl Fold {
    /// The way the ribbon goes round where the fold starts.
    fn beyond(&self) -> Point {
        cross3(self.axis, self.out)
    }
}

/// A run of lines and bends between two folds, and the pin row there.
type Run = (Point, Vec<Curve>);

#[derive(serde::Deserialize, Clone, Copy, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum CablePiece {
    Line { start: Point, end: Point },
    Arc { center: Point, axis: Point, radius: f64, start_dir: Point, sweep_rad: f64 },
    Helix { center: Point, axis: Point, radius: f64, start_dir: Point, sweep_rad: f64, climb: f64 },
}

#[derive(serde::Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum CableSection {
    Round { radius: f64 },
    Ribbon { width: f64, thickness: f64, initial_row: Point, end_row: Option<Point>, folded: bool },
}

impl CablePiece {
    fn append(self, runs: &mut Vec<Run>, folds: &mut Vec<Fold>) -> Result<(), String> {
        let (row, curves) = runs.last_mut().ok_or("Empty ribbon")?;
        match self {
            Self::Line { start, end } => curves.push(Curve::Line { start, end }),
            Self::Arc { center, axis, radius, start_dir, sweep_rad } => {
                // SolidCore uses increasing parameter in the forward direction.
                let axis = if sweep_rad < 0. { scale3(axis, -1.) } else { axis };
                curves.push(Curve::Arc { center, axis, radius, reference: start_dir, start: 0., end: sweep_rad.abs() });
            }
            Self::Helix { center, axis, radius, start_dir, sweep_rad, climb } => {
                if (sweep_rad - PI).abs() >= EPS {
                    return Err("Expected a half-turn fold".into());
                }
                let next = sub3(scale3(axis, 2. * dot3(axis, *row)), *row);
                folds.push(Fold { centre: center, axis, out: start_dir, radius, climb });
                runs.push((next, vec![]));
            }
        }
        Ok(())
    }
}

fn folded(runs: Vec<Run>, folds: &[Fold], w: f64, h: f64, freeform: bool) -> Result<(Body, bool), String> {
    if !freeform {
        return Err("A folded ribbon needs --freeform: its edges wind round each crease, which no elementary surface follows".into());
    }
    if folds.iter().any(|f| f.radius <= h / 2.) {
        return Err("Expected a fold radius greater than half the ribbon thickness".into());
    }
    folded_ribbon(runs, folds, w, h).map(|body| (body, true))
}

pub(super) fn from_construction(pieces: &[CablePiece], section: &CableSection, freeform: bool) -> Option<Val> {
    let reference = match section {
        CableSection::Ribbon { initial_row, .. } => *initial_row,
        CableSection::Round { .. } => {
            let CablePiece::Line { start, end } = *pieces.first()? else { return None };
            let tangent = normalize3(sub3(end, start));
            normalize3(cross3(tangent, if tangent[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] }))
        }
    };
    let mut runs = vec![(reference, vec![])];
    let mut folds = Vec::new();
    for piece in pieces {
        piece.append(&mut runs, &mut folds).ok()?
    }
    let num = |v| Val::Num(v, false);
    let (body, fitted) = match *section {
        CableSection::Ribbon { width, thickness, folded: true, .. } if !folds.is_empty() => folded(runs, &folds, width, thickness, freeform),
        _ if !folds.is_empty() => return None,
        CableSection::Round { radius } => finish_route(runs.pop()?.1, reference, &[num(radius)], freeform),
        CableSection::Ribbon { width, thickness, end_row, folded, .. } => {
            let curves = runs.pop()?.1;
            // std ribbon-sweep transports the pin row around the bends.
            // Only the residual turn runs along the interior straight spans.
            let turn = if folded {
                0.
            } else {
                let mut row = reference;
                for c in &curves {
                    if let Curve::Arc { axis, end, .. } = c {
                        let (s, cos) = end.sin_cos();
                        row = add3(add3(scale3(row, cos), scale3(cross3(*axis, row), s)), scale3(*axis, dot3(*axis, row) * (1. - cos)));
                    }
                }
                let tangent = at(curves.last()?, 1.).1;
                let end = end_row?;
                dot3(cross3(row, end), tangent).atan2(dot3(row, end))
            };
            finish_route(curves, reference, &[num(width), num(thickness), num(turn)], freeform)
        }
    }
    .ok()?;
    Some(SolidVal::prim(body, if fitted { "freeform" } else { "routed-cable" }))
}

/// A rectangle's outline at an angle round it, `w` by `h`, as shares of each.
fn outline(angle: f64, w: f64, h: f64) -> (f64, f64) {
    let (sin, cos) = angle.sin_cos();
    let r = 0.5 / sin.abs().max(cos.abs());
    (w * r * cos, h * r * sin)
}

// Match folded-sweep. A run between two folds sweeps its rectangle along its
// lines and bends, planes and cylinders throughout; the flat beside a fold is
// ruled from its square end to one cut along the crease. A fold is the same
// rectangle, its long side along the crease, carried half round it: its walls
// are fitted, its ends the flats' own. The flats are skinned as it is, though
// their walls are planes: SolidCore joins a drawn prism to a skin with an edge
// that its own check refuses once read back from STEP.
fn folded_ribbon(runs: Vec<Run>, folds: &[Fold], w: f64, h: f64) -> Result<Body, String> {
    let mut bodies = Vec::new();
    for (i, (row, mut curves)) in runs.into_iter().enumerate() {
        let (before, after) = (i.checked_sub(1).map(|i| &folds[i]), folds.get(i));
        // How far along each mm across the ribbon puts the crease.
        let lean = |f: Option<&Fold>, along: Point| f.map_or(0., |f| dot3(f.axis, along) / dot3(f.axis, row));
        let mut flat = |c: Curve, from: Option<&Fold>, to: Option<&Fold>| {
            let Curve::Line { start, end } = c else { return Err("A ribbon meets a fold in a bend, not a flat".to_string()) };
            let (length, along) = (norm3(sub3(end, start)), normalize3(sub3(end, start)));
            let (k0, k1, face) = (lean(from, along), lean(to, along), cross3(along, row));
            // One skin's ends lean one way: a flat that narrows to both its
            // creases is two, square where they meet.
            let half = 0.5 * length;
            let ends: &[_] = if k0 * k1 < 0. { &[(0., k0, half, 0.), (half, 0., length, k1)] } else { &[(0., k0, length, k1)] };
            for &(x0, k0, x1, k1) in ends {
                bodies.push(skin::skin(
                    |a, s| {
                        let (y, z) = outline(a, w, h);
                        let x = (1. - s) * (x0 + k0 * y) + s * (x1 + k1 * y);
                        Ok(add3(start, add3(scale3(along, x), add3(scale3(row, y), scale3(face, z)))))
                    },
                    true,
                )?);
            }
            Ok(())
        };
        if before.is_some() && !curves.is_empty() {
            let alone = curves.len() == 1;
            flat(curves.remove(0), before, if alone { after } else { None })?;
        }
        if after.is_some()
            && let Some(last) = curves.pop()
        {
            flat(last, None, after)?;
        }
        if !curves.is_empty() {
            let (centre, along) = at(&curves[0], 0.);
            bodies.push(exact_sweep(&rectangle(centre, along, row, w, h), &curves)?);
        }
        // In thirds: a skin's sections keep one side to its first's.
        for (third, f) in (0..3).filter_map(|n| Some((f64::from(n), after?))) {
            bodies.push(skin::skin(
                |a, s| {
                    let turn = (third + s) * PI / 3.;
                    let (sin, cos) = turn.sin_cos();
                    let (y, z) = outline(a, std::f64::consts::SQRT_2 * w, h);
                    let out = add3(scale3(f.out, cos), scale3(f.beyond(), sin));
                    Ok(add3(f.centre, add3(scale3(f.axis, f.climb * turn + y), scale3(out, f.radius + z))))
                },
                false,
            )?);
        }
    }
    boolean::union_all(bodies).map_err(|e| format!("joining a ribbon's folds: {e}"))
}

// Match ribbon-sweep: turn with each arc, twist only along the lines
// between the leads, which ribbon-cable makes the first and last pieces.
// Fit each length separately so the change in twist rate stays sharp.
fn twisted_ribbon(curves: &[Curve], mut row: Point, w: f64, h: f64, turn: f64) -> Result<Body, String> {
    let last = curves.len() - 1;
    let length = |i: usize| match curves[i] {
        Curve::Line { start, end } if i > 0 && i < last => norm3(sub3(end, start)),
        _ => 0.,
    };
    let run = (0..curves.len()).map(length).sum::<f64>();
    if run <= 0. {
        return Err("A twisted ribbon needs a straight between its leads".into());
    }
    let mut pieces = Vec::new();
    for (i, c) in curves.iter().enumerate() {
        let (_, axis) = at(c, 0.);
        let (around, angle) = match c {
            Curve::Arc { axis, end, .. } => (*axis, *end),
            _ => (axis, length(i) * turn / run),
        };
        let across = |s: f64| {
            let (sin, cos) = (s * angle).sin_cos();
            add3(add3(scale3(row, cos), scale3(cross3(around, row), sin)), scale3(around, dot3(around, row) * (1. - cos)))
        };
        pieces.push(skin::skin(
            |a, s| {
                let (p, tangent) = at(c, s);
                let u = across(s);
                let v = cross3(tangent, u);
                let (y, z) = outline(a, w, h);
                Ok(add3(p, add3(scale3(u, y), scale3(v, z))))
            },
            false,
        )?);
        row = across(1.);
    }
    boolean::union_all(pieces).map_err(|e| format!("joining ribbon bends: {e}"))
}
